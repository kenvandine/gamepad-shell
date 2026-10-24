// Gamepad Shell - power daemon: Intel RAPL backend (MSI Claw & co.)
//
// Intel's Running Average Power Limit interface, reached through the
// kernel's powercap sysfs (no separate tool needed, unlike AMD - see
// ryzenadj.rs). The "TDP" every handheld's UI means is the package's
// long-term power limit ("PL1", the `long_term` constraint); PL2 (the
// `short_term` boost constraint) follows it with the firmware's own
// headroom, same idea as lenovo_wmi.rs's SPPT/FPPT handling.
//
// Recent Intel mobile parts (Meteor Lake in the MSI Claw A1M, Lunar Lake
// in the Claw 7/8 AI+) expose the package limit through *two* powercap
// control types, both enforced at once:
//
//   /sys/class/powercap/intel-rapl:N        MSR interface (intel_rapl_msr)
//   /sys/class/powercap/intel-rapl-mmio:N   MMIO interface
//                                           (processor_thermal_device_pci)
//
// The package runs at the *lower* of the two, and on these handhelds the
// firmware programs the MMIO one itself - so raising only the MSR limit
// (all this module used to do) is silently capped by whatever MSI's
// firmware left in MMIO. set_watts() therefore writes every package zone
// it found, and current_watts() reports the effective (lowest) PL1.
//
// The MSI Claw has no vendor-blessed firmware knob to prefer here,
// unlike the Legion Go S: msi-wmi-platform exposes no power limits or
// platform_profile (checked on 7.3, and the Claw target still runs 7.0),
// and msi-ec does not support the Claw. RAPL is still a kernel/firmware-
// mediated interface rather than a raw MSR poke - the hardware clamps
// whatever is written to what the package can actually sustain.
//
// Not yet confirmed live on a Claw: in particular which zones its kernel
// exposes, their constraint_*_max_power_uw ranges, and whether the EC
// rewrites MMIO behind our back on AC plug/unplug.
//
// Copyright (C) 2026 Canonical Ltd.
// SPDX-License-Identifier: GPL-3.0-or-later

use std::fs;
use std::path::{Path, PathBuf};

const POWERCAP_ROOT: &str = "/sys/class/powercap";

/// The MSR interface first, so it supplies the reported bounds whenever
/// both are present - it is the one every Intel kernel has.
const CONTROL_TYPES: [&str; 2] = ["intel-rapl", "intel-rapl-mmio"];

const LONG_TERM: &str = "long_term";
const SHORT_TERM: &str = "short_term";

/// Conservative fallback bounds when the kernel does not expose
/// constraint_N_min_power_uw/constraint_N_max_power_uw itself (common on
/// the MSR interface, which often only has the limit and time window) -
/// wide enough to cover any handheld's real range, and still backstopped
/// by RAPL's own firmware clamp underneath whatever this allows through.
const FALLBACK_MIN_WATTS: u32 = 5;
const FALLBACK_MAX_WATTS: u32 = 45;

/// One package zone's PL1/PL2 constraint indices plus the PL2-over-PL1
/// headroom it had when the daemon started.
struct Zone {
    path: PathBuf,
    pl1: u32,
    pl2: Option<u32>,
    headroom_uw: u64,
}

pub struct Rapl {
    zones: Vec<Zone>,
    /// Used for whichever bound the kernel doesn't report - the device's
    /// hardware/devices.toml range when listed, else the wide defaults.
    fallback: (u32, u32),
}

impl Rapl {
    /// `None` unless at least one package zone with a writable-looking
    /// long-term constraint exists.
    pub fn detect() -> Option<Self> {
        let mut rapl = Self::detect_in(Path::new(POWERCAP_ROOT))?;
        if let Some(device) = crate::hardware::current() {
            rapl.fallback = (device.tdp_min, device.tdp_max);
        }
        Some(rapl)
    }

    fn detect_in(root: &Path) -> Option<Self> {
        let entries: Vec<PathBuf> = fs::read_dir(root).ok()?.filter_map(|entry| entry.ok()).map(|entry| entry.path()).collect();
        let mut zones = Vec::new();
        for control_type in CONTROL_TYPES {
            let mut candidates: Vec<&PathBuf> =
                entries.iter().filter(|path| is_package_zone_dir(path, control_type)).collect();
            candidates.sort();
            zones.extend(candidates.into_iter().filter_map(|path| Zone::detect(path.clone())));
        }
        (!zones.is_empty()).then_some(Rapl { zones, fallback: (FALLBACK_MIN_WATTS, FALLBACK_MAX_WATTS) })
    }

    fn primary(&self) -> &Zone {
        &self.zones[0]
    }

    pub fn bounds_watts(&self) -> (u32, u32) {
        let zone = self.primary();
        let min = zone.read_constraint_uw(zone.pl1, "min_power_uw").map(uw_to_watts);
        let max = zone.read_constraint_uw(zone.pl1, "max_power_uw").map(uw_to_watts);
        (min.unwrap_or(self.fallback.0), max.unwrap_or(self.fallback.1))
    }

    /// The effective PL1 - the lowest across every package zone, since
    /// that is what the hardware actually enforces.
    pub fn current_watts(&self) -> Option<u32> {
        self.zones.iter().filter_map(|zone| zone.read_constraint_uw(zone.pl1, "power_limit_uw")).min().map(uw_to_watts)
    }

    /// Writes every zone even if an earlier one fails, so one refused
    /// interface does not leave the others stale.
    pub fn set_watts(&self, watts: u32) -> Result<(), String> {
        let (min, max) = self.bounds_watts();
        let pl1_uw = watts.clamp(min, max) as u64 * 1_000_000;
        let errors: Vec<String> = self.zones.iter().filter_map(|zone| zone.set_pl1_uw(pl1_uw).err()).collect();
        if errors.is_empty() { Ok(()) } else { Err(errors.join("; ")) }
    }
}

impl Zone {
    fn detect(path: PathBuf) -> Option<Self> {
        let mut zone = Zone { path, pl1: 0, pl2: None, headroom_uw: 0 };
        zone.pl1 = zone.find_constraint(LONG_TERM)?;
        zone.pl2 = zone.find_constraint(SHORT_TERM);
        zone.read_constraint_uw(zone.pl1, "power_limit_uw")?;
        if let Some(pl2) = zone.pl2 {
            let pl1_uw = zone.read_constraint_uw(zone.pl1, "power_limit_uw").unwrap_or(0);
            let pl2_uw = zone.read_constraint_uw(pl2, "power_limit_uw").unwrap_or(0);
            zone.headroom_uw = pl2_uw.saturating_sub(pl1_uw);
        }
        Some(zone)
    }

    /// Constraint indices are not guaranteed - look them up by name.
    fn find_constraint(&self, name: &str) -> Option<u32> {
        (0..4).find(|index| {
            fs::read_to_string(self.path.join(format!("constraint_{index}_name"))).is_ok_and(|value| value.trim() == name)
        })
    }

    fn constraint_file(&self, index: u32, file: &str) -> PathBuf {
        self.path.join(format!("constraint_{index}_{file}"))
    }

    fn read_constraint_uw(&self, index: u32, file: &str) -> Option<u64> {
        fs::read_to_string(self.constraint_file(index, file)).ok()?.trim().parse().ok()
    }

    fn write_limit_uw(&self, index: u32, uw: u64) -> Result<(), String> {
        let path = self.constraint_file(index, "power_limit_uw");
        fs::write(&path, uw.to_string()).map_err(|error| format!("writing {}: {error}", path.display()))
    }

    /// Keeps PL1 <= PL2 at every intermediate step: raise PL2 before
    /// PL1, lower PL1 before PL2.
    fn set_pl1_uw(&self, pl1_uw: u64) -> Result<(), String> {
        let Some(pl2) = self.pl2 else { return self.write_limit_uw(self.pl1, pl1_uw) };
        let pl2_max = self.read_constraint_uw(pl2, "max_power_uw").unwrap_or(u64::MAX);
        let pl2_uw = pl1_uw.saturating_add(self.headroom_uw).min(pl2_max).max(pl1_uw);
        let raising = self.read_constraint_uw(self.pl1, "power_limit_uw").is_none_or(|current| pl1_uw > current);
        if raising {
            self.write_limit_uw(pl2, pl2_uw)?;
            self.write_limit_uw(self.pl1, pl1_uw)
        } else {
            self.write_limit_uw(self.pl1, pl1_uw)?;
            self.write_limit_uw(pl2, pl2_uw)
        }
    }
}

/// `<control_type>:N` - a top-level zone, not a sub-zone like
/// `intel-rapl:0:0` ("core"/"uncore"), whose `name` reads `package-N`.
/// Sub-zones split the same watts internally, not additional headroom.
fn is_package_zone_dir(path: &Path, control_type: &str) -> bool {
    let Some(name) = path.file_name().and_then(|name| name.to_str()) else { return false };
    let Some(index) = name.strip_prefix(control_type).and_then(|rest| rest.strip_prefix(':')) else { return false };
    if index.is_empty() || !index.bytes().all(|byte| byte.is_ascii_digit()) {
        return false;
    }
    fs::read_to_string(path.join("name")).is_ok_and(|zone_name| zone_name.trim().starts_with("package-"))
}

fn uw_to_watts(uw: u64) -> u32 {
    (uw / 1_000_000) as u32
}

#[cfg(test)]
mod tests {
    use super::*;

    const W: u64 = 1_000_000;

    // Keyed by test name - tests run concurrently in one process, same
    // reasoning as lenovo_wmi.rs's own test helper.
    fn root(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("gp-rapl-test-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// `limits` is (name, power_limit_uw, max_power_uw) per constraint.
    fn zone(root: &Path, dir: &str, zone_name: &str, limits: &[(&str, u64, Option<u64>)]) -> PathBuf {
        let path = root.join(dir);
        fs::create_dir_all(&path).unwrap();
        fs::write(path.join("name"), format!("{zone_name}\n")).unwrap();
        for (index, (name, limit, max)) in limits.iter().enumerate() {
            fs::write(path.join(format!("constraint_{index}_name")), format!("{name}\n")).unwrap();
            fs::write(path.join(format!("constraint_{index}_power_limit_uw")), format!("{limit}\n")).unwrap();
            if let Some(max) = max {
                fs::write(path.join(format!("constraint_{index}_max_power_uw")), format!("{max}\n")).unwrap();
            }
        }
        path
    }

    fn limit(path: &Path, index: u32) -> u64 {
        fs::read_to_string(path.join(format!("constraint_{index}_power_limit_uw"))).unwrap().trim().parse().unwrap()
    }

    #[test]
    fn detects_msr_and_mmio_package_zones_but_not_sub_zones() {
        let root = root("detect");
        zone(&root, "intel-rapl:0", "package-0", &[(LONG_TERM, 17 * W, None), (SHORT_TERM, 30 * W, None)]);
        zone(&root, "intel-rapl:0:0", "core", &[(LONG_TERM, 0, None)]);
        zone(&root, "intel-rapl:1", "psys", &[(LONG_TERM, 0, None)]);
        zone(&root, "intel-rapl-mmio:0", "package-0", &[(LONG_TERM, 15 * W, Some(30 * W))]);
        let rapl = Rapl::detect_in(&root).unwrap();
        assert_eq!(rapl.zones.len(), 2);
        assert!(rapl.primary().path.ends_with("intel-rapl:0"));
        // Effective limit is the lower of the two interfaces.
        assert_eq!(rapl.current_watts(), Some(15));
        assert_eq!(rapl.bounds_watts(), (FALLBACK_MIN_WATTS, FALLBACK_MAX_WATTS));
    }

    #[test]
    fn set_watts_writes_every_zone_and_keeps_pl2_headroom() {
        let root = root("set-watts");
        let msr = zone(&root, "intel-rapl:0", "package-0", &[(LONG_TERM, 17 * W, None), (SHORT_TERM, 30 * W, None)]);
        let mmio = zone(&root, "intel-rapl-mmio:0", "package-0", &[(SHORT_TERM, 20 * W, Some(35 * W)), (LONG_TERM, 15 * W, None)]);
        let rapl = Rapl::detect_in(&root).unwrap();

        rapl.set_watts(25).unwrap();
        assert_eq!((limit(&msr, 0), limit(&msr, 1)), (25 * W, 38 * W));
        // MMIO's PL2 is constraint 0 here - indices are looked up by name.
        assert_eq!((limit(&mmio, 1), limit(&mmio, 0)), (25 * W, 30 * W));
        assert_eq!(rapl.current_watts(), Some(25));

        rapl.set_watts(8).unwrap();
        assert_eq!((limit(&msr, 0), limit(&msr, 1)), (8 * W, 21 * W));
        assert_eq!((limit(&mmio, 1), limit(&mmio, 0)), (8 * W, 13 * W));
    }

    #[test]
    fn requested_watts_are_clamped_to_the_primary_zone_bounds() {
        let root = root("clamp");
        let msr = zone(&root, "intel-rapl:0", "package-0", &[(LONG_TERM, 17 * W, Some(30 * W))]);
        fs::write(msr.join("constraint_0_min_power_uw"), (8 * W).to_string()).unwrap();
        let rapl = Rapl::detect_in(&root).unwrap();
        assert_eq!(rapl.bounds_watts(), (8, 30));
        rapl.set_watts(50).unwrap();
        assert_eq!(limit(&msr, 0), 30 * W);
        rapl.set_watts(2).unwrap();
        assert_eq!(limit(&msr, 0), 8 * W);
    }

    #[test]
    fn no_package_zone_means_no_backend() {
        let root = root("none");
        zone(&root, "intel-rapl:0", "psys", &[(LONG_TERM, 0, None)]);
        assert!(Rapl::detect_in(&root).is_none());
    }
}
