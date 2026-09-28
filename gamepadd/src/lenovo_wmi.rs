// Gamepad Shell - power daemon: Lenovo WMI backend (Legion Go S & co.)
//
// Lenovo's gaming handhelds expose their firmware power limits through
// the kernel's lenovo-wmi-other driver as standard firmware-attributes
// (Documentation/ABI/testing/sysfs-class-firmware-attributes):
//
//   /sys/class/firmware-attributes/lenovo-wmi-other-N/attributes/
//     ppt_pl1_spl    sustained power limit ("TDP")
//     ppt_pl2_sppt   slow package power tracking limit
//     ppt_pl3_fppt   fast package power tracking limit
//
// each with current_value/min_value/max_value/default_value, in watts.
// This is the vendor-blessed path - the same knobs Legion Space drives on
// Windows - so on this hardware it is preferred over ryzenadj.rs's raw
// SMU poke, which the firmware is free to override behind its back.
//
// These limits only apply in the firmware's "custom" thermal mode (the
// lenovo-wmi-gamezone platform_profile): in the preset modes the firmware
// owns them and the driver refuses writes. set_watts() therefore switches
// platform_profile to "custom" first - which is also what the power
// button's LED ring shows (purple on a Legion Go S, versus red for
// "performance"). Picking a preset profile afterwards (Quick Access Menu
// -> Power Profile) hands the limits back to the firmware, by design.
//
// Confirmed live on a Legion Go S (kernel 7.0): all three attributes
// present, 5-33W SPL/SPPT and 5-35W FPPT, firmware defaults 33/33/35W.
//
// Copyright (C) 2026 Canonical Ltd.
// SPDX-License-Identifier: GPL-3.0-or-later

use std::fs;
use std::path::{Path, PathBuf};

const FIRMWARE_ATTRIBUTES_ROOT: &str = "/sys/class/firmware-attributes";
const DRIVER_PREFIX: &str = "lenovo-wmi-other-";
const PLATFORM_PROFILE_FILE: &str = "/sys/firmware/acpi/platform_profile";
const PLATFORM_PROFILE_CHOICES_FILE: &str = "/sys/firmware/acpi/platform_profile_choices";
const CUSTOM_PROFILE: &str = "custom";

const SPL: &str = "ppt_pl1_spl";
const SPPT: &str = "ppt_pl2_sppt";
const FPPT: &str = "ppt_pl3_fppt";

/// One firmware-attribute's numeric bounds, in watts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Bounds {
    min: u32,
    max: u32,
    default: u32,
}

pub struct LenovoWmi {
    attributes: PathBuf,
    platform_profile: PathBuf,
    platform_profile_choices: PathBuf,
}

impl LenovoWmi {
    /// `None` unless a lenovo-wmi-other instance exposes the sustained
    /// limit *and* the platform profile offers "custom" to apply it in -
    /// without the latter, writes would be refused in every mode.
    pub fn detect() -> Option<Self> {
        let attributes = fs::read_dir(FIRMWARE_ATTRIBUTES_ROOT)
            .ok()?
            .filter_map(|entry| entry.ok())
            .filter(|entry| entry.file_name().to_string_lossy().starts_with(DRIVER_PREFIX))
            .map(|entry| entry.path().join("attributes"))
            .find(|attributes| attributes.join(SPL).join("current_value").exists())?;
        let backend = LenovoWmi {
            attributes,
            platform_profile: PathBuf::from(PLATFORM_PROFILE_FILE),
            platform_profile_choices: PathBuf::from(PLATFORM_PROFILE_CHOICES_FILE),
        };
        backend.bounds(SPL)?;
        let choices = fs::read_to_string(&backend.platform_profile_choices).ok()?;
        choices.split_whitespace().any(|choice| choice == CUSTOM_PROFILE).then_some(backend)
    }

    fn read_u32(&self, attribute: &str, file: &str) -> Option<u32> {
        read_u32(&self.attributes.join(attribute).join(file))
    }

    fn bounds(&self, attribute: &str) -> Option<Bounds> {
        let min = self.read_u32(attribute, "min_value")?;
        let max = self.read_u32(attribute, "max_value")?;
        let default = self.read_u32(attribute, "default_value").unwrap_or(max).clamp(min, max);
        (min <= max).then_some(Bounds { min, max, default })
    }

    pub fn bounds_watts(&self) -> (u32, u32) {
        self.bounds(SPL).map(|bounds| (bounds.min, bounds.max)).unwrap_or((0, 0))
    }

    /// The sustained limit the firmware is enforcing right now - in a
    /// preset profile that is the preset's own value, which is still the
    /// honest answer to "what is the TDP".
    pub fn current_watts(&self) -> Option<u32> {
        self.read_u32(SPL, "current_value")
    }

    pub fn set_watts(&self, watts: u32) -> Result<(), String> {
        let spl_bounds = self.bounds(SPL).ok_or("cannot read ppt_pl1_spl bounds")?;
        let targets = limit_targets(watts, spl_bounds, self.bounds(SPPT), self.bounds(FPPT));

        let current_profile = fs::read_to_string(&self.platform_profile).map_err(|error| error.to_string())?;
        if current_profile.trim() != CUSTOM_PROFILE {
            fs::write(&self.platform_profile, CUSTOM_PROFILE)
                .map_err(|error| format!("switching platform_profile to custom: {error}"))?;
        }

        // Keep SPL <= SPPT <= FPPT true at every intermediate step, in case
        // the firmware rejects an inverted combination: raise from the top
        // limit down, lower from the sustained limit up.
        let raising = self.current_watts().is_none_or(|current| targets.spl > current);
        let mut writes: Vec<(&str, u32)> = vec![(SPL, targets.spl)];
        if let Some(sppt) = targets.sppt {
            writes.push((SPPT, sppt));
        }
        if let Some(fppt) = targets.fppt {
            writes.push((FPPT, fppt));
        }
        if raising {
            writes.reverse();
        }
        for (attribute, value) in writes {
            fs::write(self.attributes.join(attribute).join("current_value"), value.to_string())
                .map_err(|error| format!("writing {attribute}={value}: {error}"))?;
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct LimitTargets {
    spl: u32,
    sppt: Option<u32>,
    fppt: Option<u32>,
}

/// SPL is the requested TDP; the two boost limits keep the firmware's own
/// default headroom over it (on a Legion Go S: SPPT = SPL, FPPT = SPL + 2W),
/// each clamped to its own range and never below SPL. `None` for a boost
/// limit this device does not expose.
fn limit_targets(watts: u32, spl: Bounds, sppt: Option<Bounds>, fppt: Option<Bounds>) -> LimitTargets {
    let spl_target = watts.clamp(spl.min, spl.max);
    let boost = |bounds: Bounds| {
        let headroom = bounds.default.saturating_sub(spl.default);
        (spl_target + headroom).max(spl_target).clamp(bounds.min, bounds.max)
    };
    LimitTargets { spl: spl_target, sppt: sppt.map(boost), fppt: fppt.map(boost) }
}

fn read_u32(path: &Path) -> Option<u32> {
    fs::read_to_string(path).ok()?.trim().parse().ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    const GO_S_SPL: Bounds = Bounds { min: 5, max: 33, default: 33 };
    const GO_S_SPPT: Bounds = Bounds { min: 5, max: 33, default: 33 };
    const GO_S_FPPT: Bounds = Bounds { min: 5, max: 35, default: 35 };

    fn go_s_targets(watts: u32) -> LimitTargets {
        limit_targets(watts, GO_S_SPL, Some(GO_S_SPPT), Some(GO_S_FPPT))
    }

    #[test]
    fn boost_limits_keep_the_firmware_default_headroom() {
        assert_eq!(go_s_targets(15), LimitTargets { spl: 15, sppt: Some(15), fppt: Some(17) });
    }

    #[test]
    fn requested_watts_are_clamped_to_the_sustained_range() {
        assert_eq!(go_s_targets(2).spl, 5);
        assert_eq!(go_s_targets(50), LimitTargets { spl: 33, sppt: Some(33), fppt: Some(35) });
    }

    #[test]
    fn missing_boost_limits_are_left_alone() {
        assert_eq!(limit_targets(15, GO_S_SPL, None, None), LimitTargets { spl: 15, sppt: None, fppt: None });
    }

    // Keyed by test name - tests run concurrently in one process, same
    // reasoning as platform_profile.rs's own test helper.
    fn fake_device(name: &str, profile: &str) -> LenovoWmi {
        let dir = std::env::temp_dir().join(format!("gp-lenovo-wmi-test-{name}-{}", std::process::id()));
        for (attribute, bounds, current) in [(SPL, GO_S_SPL, 22), (SPPT, GO_S_SPPT, 18), (FPPT, GO_S_FPPT, 35)] {
            let attr = dir.join("attributes").join(attribute);
            fs::create_dir_all(&attr).unwrap();
            fs::write(attr.join("min_value"), format!("{}\n", bounds.min)).unwrap();
            fs::write(attr.join("max_value"), format!("{}\n", bounds.max)).unwrap();
            fs::write(attr.join("default_value"), format!("{}\n", bounds.default)).unwrap();
            fs::write(attr.join("current_value"), format!("{current}\n")).unwrap();
        }
        fs::write(dir.join("platform_profile"), format!("{profile}\n")).unwrap();
        fs::write(dir.join("platform_profile_choices"), "low-power balanced performance custom\n").unwrap();
        LenovoWmi {
            attributes: dir.join("attributes"),
            platform_profile: dir.join("platform_profile"),
            platform_profile_choices: dir.join("platform_profile_choices"),
        }
    }

    #[test]
    fn set_watts_switches_to_custom_and_writes_all_three_limits() {
        let device = fake_device("set-watts", "performance");
        device.set_watts(12).unwrap();
        assert_eq!(fs::read_to_string(&device.platform_profile).unwrap(), "custom");
        assert_eq!(device.current_watts(), Some(12));
        assert_eq!(device.read_u32(SPPT, "current_value"), Some(12));
        assert_eq!(device.read_u32(FPPT, "current_value"), Some(14));
        assert_eq!(device.bounds_watts(), (5, 33));
    }
}
