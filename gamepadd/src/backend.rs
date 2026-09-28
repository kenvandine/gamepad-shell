// Gamepad Shell - power daemon: CPU vendor detection and backend dispatch
//
// Picks between lenovo_wmi.rs (Lenovo firmware power limits, whatever the
// CPU vendor), rapl.rs (Intel) and ryzenadj.rs (AMD) at startup and
// hides the split behind one small surface api.rs can stay agnostic
// about - see those modules' own doc comments for how each actually
// talks to hardware and, for ryzenadj.rs, why it should not be trusted
// without real-device verification first.
//
// Copyright (C) 2026 Canonical Ltd.
// SPDX-License-Identifier: GPL-3.0-or-later

use std::fs;

use crate::lenovo_wmi::LenovoWmi;
use crate::rapl::RaplZone;
use crate::ryzenadj::RyzenAdj;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Vendor {
    Intel,
    Amd,
    Unknown,
}

impl Vendor {
    pub fn as_str(self) -> &'static str {
        match self {
            Vendor::Intel => "intel",
            Vendor::Amd => "amd",
            Vendor::Unknown => "unknown",
        }
    }

    fn detect() -> Self {
        let cpuinfo = fs::read_to_string("/proc/cpuinfo").unwrap_or_default();
        if cpuinfo.contains("GenuineIntel") {
            Vendor::Intel
        } else if cpuinfo.contains("AuthenticAMD") {
            Vendor::Amd
        } else {
            Vendor::Unknown
        }
    }
}

pub enum Backend {
    /// Firmware-mediated limits via lenovo-wmi-other - preferred over the
    /// vendor-specific backends below whenever present, see
    /// lenovo_wmi.rs's module doc comment.
    LenovoWmi(LenovoWmi),
    IntelRapl(RaplZone),
    AmdRyzenadj(RyzenAdj),
    /// No supported backend on this hardware - either an unrecognized
    /// CPU vendor, or the expected interface (a RAPL package zone /
    /// the ryzenadj binary) was not found. `available` reads false and
    /// SetTdpWatts fails cleanly rather than this daemon refusing to
    /// start at all - the rest of the shell (Settings, the Quick Access
    /// Menu) still needs to run and show "Unavailable" gracefully.
    Unavailable,
}

impl Backend {
    pub fn detect() -> (Vendor, Self) {
        let vendor = Vendor::detect();
        let backend = LenovoWmi::detect()
            .map(Backend::LenovoWmi)
            .or_else(|| match vendor {
                Vendor::Intel => RaplZone::detect().map(Backend::IntelRapl),
                Vendor::Amd => RyzenAdj::detect().map(Backend::AmdRyzenadj),
                Vendor::Unknown => None,
            })
            .unwrap_or(Backend::Unavailable);
        (vendor, backend)
    }

    /// Which backend was picked - exposed over D-Bus (`TdpBackend`) so the
    /// shell knows a TDP write on "lenovo-wmi" also flips the platform
    /// profile to "custom".
    pub fn name(&self) -> &'static str {
        match self {
            Backend::LenovoWmi(_) => "lenovo-wmi",
            Backend::IntelRapl(_) => "rapl",
            Backend::AmdRyzenadj(_) => "ryzenadj",
            Backend::Unavailable => "none",
        }
    }

    pub fn bounds_watts(&self) -> Option<(u32, u32)> {
        match self {
            Backend::LenovoWmi(wmi) => Some(wmi.bounds_watts()),
            Backend::IntelRapl(zone) => Some(zone.bounds_watts()),
            Backend::AmdRyzenadj(adj) => Some(adj.bounds_watts()),
            Backend::Unavailable => None,
        }
    }

    pub fn current_watts(&self) -> Option<u32> {
        match self {
            Backend::LenovoWmi(wmi) => wmi.current_watts(),
            Backend::IntelRapl(zone) => zone.current_watts(),
            Backend::AmdRyzenadj(adj) => adj.current_watts(),
            Backend::Unavailable => None,
        }
    }

    pub fn set_watts(&self, watts: u32) -> Result<(), String> {
        match self {
            Backend::LenovoWmi(wmi) => wmi.set_watts(watts),
            Backend::IntelRapl(zone) => zone.set_watts(watts).map_err(|error| error.to_string()),
            Backend::AmdRyzenadj(adj) => adj.set_watts(watts),
            Backend::Unavailable => Err("no supported TDP backend on this hardware".to_string()),
        }
    }
}
