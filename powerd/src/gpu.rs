// Gamepad Shell - power daemon: GPU clock scaling (Intel xe)
//
// Pins the xe driver's GT frequency range through its own `freq0` sysfs
// interface - confirmed root-writable on a real MSI Claw:
// /sys/class/drm/card0/device/tile0/gt0/freq0/{min_freq,max_freq}, with
// rp0_freq/rpn_freq/rpe_freq (hardware max/min/"efficient" frequency)
// alongside as read-only reference points. Three fixed profiles rather
// than a raw MHz slider - the useful range is small and highly
// device-specific (rpn_freq/rp0_freq vary per SKU), so a slider would
// mostly just expose numbers with no obvious "safe" default.
//
// i915 and amdgpu are deliberately not implemented here - i915's older
// gt_min_freq_mhz/gt_max_freq_mhz ABI and amdgpu's pp_dpm_sclk are each a
// different sysfs shape, and neither has been checked against real
// hardware from within this daemon. `XeGpu::detect()` returning `None`
// on either (or on any platform with no GPU driver's freq controls at
// all) is the correct, honest answer, not a bug to work around - api.rs
// reports `GpuAvailable: false` in that case, the same graceful-
// degradation shape backend.rs's own `Backend::Unavailable` uses for TDP.
//
// Copyright (C) 2026 Canonical Ltd.
// SPDX-License-Identifier: GPL-3.0-or-later

use std::fs;
use std::path::PathBuf;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GpuProfile {
    BatterySaver,
    Balanced,
    Performance,
}

impl GpuProfile {
    pub fn as_str(self) -> &'static str {
        match self {
            GpuProfile::BatterySaver => "battery-saver",
            GpuProfile::Balanced => "balanced",
            GpuProfile::Performance => "performance",
        }
    }

    pub fn from_str(value: &str) -> Option<Self> {
        match value {
            "battery-saver" => Some(GpuProfile::BatterySaver),
            "balanced" => Some(GpuProfile::Balanced),
            "performance" => Some(GpuProfile::Performance),
            _ => None,
        }
    }
}

pub struct XeGpu {
    path: PathBuf,
    /// Hardware floor ("RPn") - the lowest clock the GPU will ever run
    /// at, used as `min_freq` for every profile.
    rpn_freq: u32,
    /// Hardware ceiling ("RP0") - used as `max_freq` for Balanced and
    /// as both `min_freq`/`max_freq` (pinned) for Performance.
    rp0_freq: u32,
    /// "Efficient" frequency ("RPe") - the driver's own knee-point
    /// between power draw and throughput, used as the `max_freq` ceiling
    /// for Battery Saver. Falls back to `rpn_freq` (a fully-pinned floor)
    /// if a future kernel ever drops this file, rather than failing
    /// detection entirely over one optional reading.
    rpe_freq: u32,
}

impl XeGpu {
    /// Finds the DRM card whose driver symlink resolves to `xe` and has
    /// a `tile0/gt0/freq0` directory - see system_info.rs's
    /// `primary_gpu_device_dir()` in the shell crate for the same
    /// "card0 is not guaranteed to exist, card numbers are a global
    /// counter" reasoning; this does not share that function directly
    /// since this daemon also needs to check the driver name, which that
    /// one does not.
    pub fn detect() -> Option<Self> {
        let entries = fs::read_dir("/sys/class/drm").ok()?;
        for entry in entries.filter_map(|entry| entry.ok()) {
            let name = entry.file_name();
            let Some(name) = name.to_str() else { continue };
            let Some(rest) = name.strip_prefix("card") else { continue };
            if !rest.chars().all(|c| c.is_ascii_digit()) {
                continue;
            }

            let device_dir = entry.path().join("device");
            let driver_name =
                fs::read_link(device_dir.join("driver")).ok().and_then(|link| link.file_name().map(|n| n.to_os_string()));
            if driver_name.as_deref().and_then(|n| n.to_str()) != Some("xe") {
                continue;
            }

            let freq_dir = device_dir.join("tile0/gt0/freq0");
            let read = |file: &str| -> Option<u32> { fs::read_to_string(freq_dir.join(file)).ok()?.trim().parse().ok() };
            let Some(rpn_freq) = read("rpn_freq") else { continue };
            let Some(rp0_freq) = read("rp0_freq") else { continue };
            let rpe_freq = read("rpe_freq").unwrap_or(rpn_freq);

            return Some(XeGpu { path: freq_dir, rpn_freq, rp0_freq, rpe_freq });
        }
        None
    }

    fn read_freq(&self, file: &str) -> Option<u32> {
        fs::read_to_string(self.path.join(file)).ok()?.trim().parse().ok()
    }

    fn bounds_for(&self, profile: GpuProfile) -> (u32, u32) {
        match profile {
            GpuProfile::BatterySaver => (self.rpn_freq, self.rpe_freq),
            GpuProfile::Balanced => (self.rpn_freq, self.rp0_freq),
            GpuProfile::Performance => (self.rp0_freq, self.rp0_freq),
        }
    }

    /// Infers the active profile from the currently-written min/max
    /// pair - `None` if it matches none of the three presets exactly
    /// (e.g. a fresh boot before this daemon has ever set anything, or
    /// a value some other tool wrote), which callers should show as
    /// "Unknown" rather than guessing.
    pub fn current_profile(&self) -> Option<GpuProfile> {
        let min = self.read_freq("min_freq")?;
        let max = self.read_freq("max_freq")?;
        [GpuProfile::BatterySaver, GpuProfile::Balanced, GpuProfile::Performance]
            .into_iter()
            .find(|&profile| self.bounds_for(profile) == (min, max))
    }

    /// Writes `min_freq`/`max_freq` in whichever order cannot transiently
    /// invert them (the kernel rejects `min_freq` > `max_freq` at any
    /// point in between, not just the final state) - raises `max_freq`
    /// first when the new floor would otherwise sit above the current
    /// ceiling, otherwise lowers `min_freq` first.
    pub fn set_profile(&self, profile: GpuProfile) -> std::io::Result<()> {
        let (new_min, new_max) = self.bounds_for(profile);
        let current_max = self.read_freq("max_freq").unwrap_or(self.rp0_freq);

        if new_min > current_max {
            fs::write(self.path.join("max_freq"), new_max.to_string())?;
            fs::write(self.path.join("min_freq"), new_min.to_string())?;
        } else {
            fs::write(self.path.join("min_freq"), new_min.to_string())?;
            fs::write(self.path.join("max_freq"), new_max.to_string())?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Real values read from this Claw's own freq0 directory.
    const RPN: u32 = 800;
    const RP0: u32 = 2250;
    const RPE: u32 = 800;

    fn test_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("gp-powerd-gpu-rs-test-{name}-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn test_gpu(dir: PathBuf) -> XeGpu {
        XeGpu { path: dir, rpn_freq: RPN, rp0_freq: RP0, rpe_freq: RPE }
    }

    #[test]
    fn bounds_for_each_profile() {
        let gpu = test_gpu(test_dir("bounds"));
        assert_eq!(gpu.bounds_for(GpuProfile::BatterySaver), (RPN, RPE));
        assert_eq!(gpu.bounds_for(GpuProfile::Balanced), (RPN, RP0));
        assert_eq!(gpu.bounds_for(GpuProfile::Performance), (RP0, RP0));
    }

    #[test]
    fn current_profile_matches_written_bounds() {
        let dir = test_dir("current-profile");
        let gpu = test_gpu(dir.clone());
        fs::write(dir.join("min_freq"), RPN.to_string()).unwrap();
        fs::write(dir.join("max_freq"), RP0.to_string()).unwrap();
        assert_eq!(gpu.current_profile(), Some(GpuProfile::Balanced));
    }

    #[test]
    fn current_profile_none_when_bounds_match_no_preset() {
        let dir = test_dir("current-profile-unknown");
        let gpu = test_gpu(dir.clone());
        fs::write(dir.join("min_freq"), "1200").unwrap();
        fs::write(dir.join("max_freq"), "1800").unwrap();
        assert_eq!(gpu.current_profile(), None);
    }

    #[test]
    fn set_profile_raises_max_first_when_new_min_exceeds_current_max() {
        // BatterySaver's max (RPE=800) sits below Performance's min
        // (RP0=2250) - writing min_freq first here would momentarily
        // ask the kernel for min_freq(2250) > max_freq(800), exactly
        // the inversion set_profile()'s ordering exists to avoid.
        let dir = test_dir("set-profile-raise-max-first");
        let gpu = test_gpu(dir.clone());
        fs::write(dir.join("min_freq"), RPN.to_string()).unwrap();
        fs::write(dir.join("max_freq"), RPE.to_string()).unwrap();
        assert_eq!(gpu.current_profile(), Some(GpuProfile::BatterySaver));

        gpu.set_profile(GpuProfile::Performance).unwrap();
        assert_eq!(gpu.current_profile(), Some(GpuProfile::Performance));
    }

    #[test]
    fn set_profile_round_trip_back_to_battery_saver() {
        let dir = test_dir("set-profile-round-trip");
        let gpu = test_gpu(dir.clone());
        fs::write(dir.join("min_freq"), RP0.to_string()).unwrap();
        fs::write(dir.join("max_freq"), RP0.to_string()).unwrap();
        assert_eq!(gpu.current_profile(), Some(GpuProfile::Performance));

        gpu.set_profile(GpuProfile::BatterySaver).unwrap();
        assert_eq!(gpu.current_profile(), Some(GpuProfile::BatterySaver));
    }
}
