// Gamepad Shell - power daemon: AMD Ryzen backend (via ryzenadj)
//
// AMD's own kernel driver (amd_energy) only exposes energy *counters*,
// not a write path for the package power limit the way Intel's RAPL
// does - there is no sysfs equivalent to rapl.rs on AMD hardware.
// ryzenadj (github.com/FlyGoat/RyzenAdj) instead pokes the SMU (System
// Management Unit) directly through PCI config space and /dev/cpu/*/msr,
// which is how third-party AMD handheld TDP tools generally do this on
// Linux - there is no vendor-blessed alternative as of this writing.
//
// UNVERIFIED - READ BEFORE TRUSTING THIS MODULE: unlike every other
// hardware-facing module in this codebase (and unlike rapl.rs above),
// none of this has been run against real Ryzen hardware. This project
// was built in a sandbox with no AMD APU, no msr kernel module loaded,
// and no ryzenadj binary installed to test against. The exact CLI flag
// (--stapm-limit) and unit (milliwatts) below are written from
// RyzenAdj's public documentation/README, not confirmed live. Unlike
// RAPL, ryzenadj also has no kernel/firmware backstop of its own - a
// wrong value here is not silently reclamped by anything downstream, so
// MIN_WATTS/MAX_WATTS below are this backend's *only* safety margin, not
// a belt-and-suspenders one. Confirm both the flag and the bounds
// against the actual target device's own safe range before shipping
// this to real hardware.
//
// Copyright (C) 2026 Canonical Ltd.
// SPDX-License-Identifier: GPL-3.0-or-later

use std::process::Command;
use std::sync::atomic::{AtomicU32, Ordering};

/// Deliberately narrow default range - see this module's doc comment on
/// why this clamp is the *only* safety margin on this backend, unlike
/// RAPL's. Roughly covers common handheld APUs' sustained-power range
/// (Steam Deck ~4-15W, ROG Ally ~9-30W) without reaching either
/// extreme, so a wrong guess here degrades performance rather than
/// pushing a chip outside its cooling envelope - narrow further (or make
/// model-specific) once tested against real hardware.
const MIN_WATTS: u32 = 7;
const MAX_WATTS: u32 = 25;

pub struct RyzenAdj {
    binary: String,
    /// Per-device limits from hardware/devices.toml, when this machine is
    /// listed; otherwise the narrow MIN_WATTS/MAX_WATTS default applies.
    bounds: (u32, u32),
    /// The last value this daemon itself set, in watts - ryzenadj has no
    /// stable machine-readable way to read the *current* STAPM limit
    /// back (its `-i`/`--info` output is unstructured human text, not
    /// safe to parse blind), so this is the only "current" value ever
    /// reported: what this daemon told it, not a hardware-confirmed
    /// read-back. 0 means "never set this session."
    last_set_watts: AtomicU32,
}

impl RyzenAdj {
    pub fn detect() -> Option<Self> {
        let binary = which("ryzenadj")?;
        let bounds = crate::hardware::detect().map_or((MIN_WATTS, MAX_WATTS), |d| (d.tdp_min, d.tdp_max));
        Some(RyzenAdj { binary, bounds, last_set_watts: AtomicU32::new(0) })
    }

    pub fn bounds_watts(&self) -> (u32, u32) {
        self.bounds
    }

    pub fn current_watts(&self) -> Option<u32> {
        match self.last_set_watts.load(Ordering::Relaxed) {
            0 => None,
            watts => Some(watts),
        }
    }

    pub fn set_watts(&self, watts: u32) -> Result<(), String> {
        let clamped = watts.clamp(self.bounds.0, self.bounds.1);
        let milliwatts = clamped * 1000;
        let output = Command::new(&self.binary)
            .arg(format!("--stapm-limit={milliwatts}"))
            .output()
            .map_err(|error| error.to_string())?;
        if !output.status.success() {
            return Err(String::from_utf8_lossy(&output.stderr).into_owned());
        }
        self.last_set_watts.store(clamped, Ordering::Relaxed);
        Ok(())
    }
}

/// No `which` crate dependency - this repo's cargo builds are fully
/// offline from a committed vendor/ directory (see .cargo/config.toml),
/// so pulling in a new crate here would mean regenerating and
/// re-committing that vendor tree just for a five-line PATH scan.
fn which(binary: &str) -> Option<String> {
    let path = std::env::var_os("PATH")?;
    std::env::split_paths(&path)
        .map(|dir| dir.join(binary))
        .find(|candidate| candidate.is_file())
        .map(|candidate| candidate.to_string_lossy().into_owned())
}
