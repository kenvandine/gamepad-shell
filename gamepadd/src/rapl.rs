// Gamepad Shell - power daemon: Intel RAPL backend
//
// Intel's Running Average Power Limit interface, reached through the
// kernel's powercap sysfs (no separate tool needed, unlike AMD - see
// ryzenadj.rs). Writes only the package's long-term power limit ("PL1",
// RAPL's "constraint_0") - the sustained-power knob every handheld's
// "TDP" setting actually means; PL2 (short-term boost, "constraint_1")
// is left at its firmware default rather than also exposed here.
//
// This is the safer of this daemon's two backends: RAPL is a real
// kernel/firmware-mediated interface, not a raw MSR poke, and the
// hardware itself further clamps whatever is written here to what the
// package can actually sustain - confirmed by RAPL's own documented
// behavior (an out-of-range write is silently clamped, not applied
// verbatim or rejected). Unlike ryzenadj.rs, this module's read/write
// paths are standard, well-documented kernel interfaces used broadly for
// exactly this purpose - not a reverse-engineered tool with a single
// point of failure - though it has still not been run against real
// Intel handheld hardware from within this daemon specifically.
//
// Copyright (C) 2026 Canonical Ltd.
// SPDX-License-Identifier: GPL-3.0-or-later

use std::fs;
use std::path::PathBuf;

const POWERCAP_ROOT: &str = "/sys/class/powercap";

/// Conservative fallback bounds when the kernel does not expose
/// constraint_0_min_power_uw/constraint_0_max_power_uw itself (present
/// on modern kernels, but not guaranteed on every RAPL driver version) -
/// wide enough to cover any handheld's real range, and still backstopped
/// by RAPL's own firmware clamp underneath whatever this allows through.
const FALLBACK_MIN_WATTS: u32 = 5;
const FALLBACK_MAX_WATTS: u32 = 45;

pub struct RaplZone {
    path: PathBuf,
}

impl RaplZone {
    /// Finds the first RAPL "package" zone - `intel-rapl:N` (not a
    /// sub-zone like `intel-rapl:N:M`, e.g. "core"/"uncore") whose `name`
    /// file reads `package-N`. That's the top-level socket power limit,
    /// which is what a handheld's "TDP" means in practice - sub-zones
    /// split the same watts internally, not additional headroom.
    pub fn detect() -> Option<Self> {
        let entries = fs::read_dir(POWERCAP_ROOT).ok()?;
        for entry in entries.filter_map(|entry| entry.ok()) {
            let path = entry.path();
            let Some(name) = path.file_name().and_then(|name| name.to_str()) else { continue };
            if !name.starts_with("intel-rapl:") || name.matches(':').count() > 1 {
                continue;
            }
            let Ok(zone_name) = fs::read_to_string(path.join("name")) else { continue };
            if zone_name.trim().starts_with("package-") {
                return Some(RaplZone { path });
            }
        }
        None
    }

    fn read_uw(&self, file: &str) -> Option<u64> {
        fs::read_to_string(self.path.join(file)).ok()?.trim().parse().ok()
    }

    pub fn bounds_watts(&self) -> (u32, u32) {
        let min = self.read_uw("constraint_0_min_power_uw").map(|uw| (uw / 1_000_000) as u32);
        let max = self.read_uw("constraint_0_max_power_uw").map(|uw| (uw / 1_000_000) as u32);
        (min.unwrap_or(FALLBACK_MIN_WATTS), max.unwrap_or(FALLBACK_MAX_WATTS))
    }

    pub fn current_watts(&self) -> Option<u32> {
        self.read_uw("constraint_0_power_limit_uw").map(|uw| (uw / 1_000_000) as u32)
    }

    pub fn set_watts(&self, watts: u32) -> std::io::Result<()> {
        let (min, max) = self.bounds_watts();
        let clamped = watts.clamp(min, max);
        fs::write(self.path.join("constraint_0_power_limit_uw"), (clamped as u64 * 1_000_000).to_string())
    }
}
