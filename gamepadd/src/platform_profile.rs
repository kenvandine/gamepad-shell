// Gamepad Shell - power daemon: ACPI platform profile (Balanced/
// Performance/Quiet-style presets)
//
// Wraps the kernel's standard `/sys/firmware/acpi/platform_profile` ABI -
// a single read/write file holding one of a device-defined vocabulary
// advertised by the sibling `platform_profile_choices` file (typically
// something like `low-power balanced performance`, though the exact set
// is not standardized - see `choices()`'s own doc comment for why this
// module does not hardcode a fixed enum the way gpu.rs's `GpuProfile`
// does). Ported from the idea behind HHD - Handheld Daemon's own
// `adjustor/core/platform.py` (github.com/hhd-dev/adjustor), which reads
// and writes this same file.
//
// **Not confirmed on real hardware.** The MSI Claw this project has been
// tested against does not expose this interface at all - checked live,
// `/sys/firmware/acpi/platform_profile` does not exist on this unit's
// kernel - so `detect()` returning `None` there is the expected, honest
// answer, not a bug (same reasoning gpu.rs's own module doc comment
// gives for `XeGpu::detect()`, and battery.rs's for the charge-limit
// attribute). This is still worth having: `platform_profile` is a
// mainline, widely-supported ABI (asus-wmi, ideapad-laptop, and several
// others already implement it) - directly relevant if this project ever
// runs on a Legion Go S or ROG Ally, even though it is a no-op on the
// Claw unit this was written against.
//
// Copyright (C) 2026 Canonical Ltd.
// SPDX-License-Identifier: GPL-3.0-or-later

use std::fs;
use std::path::PathBuf;

const PLATFORM_PROFILE_FILE: &str = "/sys/firmware/acpi/platform_profile";
const PLATFORM_PROFILE_CHOICES_FILE: &str = "/sys/firmware/acpi/platform_profile_choices";

pub struct PlatformProfile {
    path: PathBuf,
    choices_path: PathBuf,
}

impl PlatformProfile {
    /// `None` if `/sys/firmware/acpi/platform_profile` does not exist -
    /// no vendor/model gate needed, same reasoning `XeGpu::detect()`
    /// gives: the file's own presence is already a strict enough check.
    pub fn detect() -> Option<Self> {
        let path = PathBuf::from(PLATFORM_PROFILE_FILE);
        if !path.exists() {
            return None;
        }
        Some(PlatformProfile { path, choices_path: PathBuf::from(PLATFORM_PROFILE_CHOICES_FILE) })
    }

    /// The device-defined set of valid values for `set()` - unlike
    /// gpu.rs's `GpuProfile`, this is deliberately not a fixed Rust enum:
    /// the kernel's own ABI never standardized the vocabulary (real
    /// devices report anything from `low-power balanced performance` to
    /// sets including `quiet`/`cool`/`balanced-performance`/`custom`), so
    /// hardcoding one device's set here would silently misclassify every
    /// other. Empty if the choices file cannot be read - callers should
    /// treat that as "no known valid values", not "any value is fine".
    pub fn choices(&self) -> Vec<String> {
        fs::read_to_string(&self.choices_path)
            .map(|content| content.split_whitespace().map(str::to_string).collect())
            .unwrap_or_default()
    }

    /// `None` if the file cannot be read - the caller should show
    /// "unknown" rather than guessing, same convention as
    /// `XeGpu::current_profile()`.
    pub fn current(&self) -> Option<String> {
        fs::read_to_string(&self.path).ok().map(|content| content.trim().to_string())
    }

    /// Rejects anything not currently listed in `choices()` before
    /// writing - the kernel would reject an invalid value too, but with
    /// a bare `EINVAL` and no indication of what *was* valid, which is a
    /// worse error for a caller (e.g. the shell's Settings page) to show
    /// a person.
    pub fn set(&self, profile: &str) -> std::io::Result<()> {
        if !self.choices().iter().any(|choice| choice == profile) {
            return Err(std::io::Error::new(std::io::ErrorKind::InvalidInput, format!("{profile:?} is not one of this device's platform_profile_choices")));
        }
        fs::write(&self.path, profile)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Keyed by test name, not just process id - tests in this module run
    // concurrently in the same process, so a shared path (gpu.rs's own
    // test helper avoids this the same way) would race between them.
    fn test_platform_profile(name: &str) -> PlatformProfile {
        let dir = std::env::temp_dir().join(format!("gp-powerd-platform-profile-rs-test-{name}-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        PlatformProfile { path: dir.join("platform_profile"), choices_path: dir.join("platform_profile_choices") }
    }

    #[test]
    fn choices_splits_the_whitespace_separated_list() {
        let profile = test_platform_profile("splits-whitespace");
        fs::write(&profile.choices_path, "low-power balanced performance\n").unwrap();
        assert_eq!(profile.choices(), vec!["low-power", "balanced", "performance"]);
    }

    #[test]
    fn choices_is_empty_when_unreadable() {
        let profile = test_platform_profile("empty-when-unreadable");
        assert_eq!(profile.choices(), Vec::<String>::new());
    }

    #[test]
    fn current_reads_back_a_written_value() {
        let profile = test_platform_profile("current-reads-back");
        fs::write(&profile.path, "balanced\n").unwrap();
        assert_eq!(profile.current(), Some("balanced".to_string()));
    }

    #[test]
    fn set_accepts_a_listed_choice() {
        let profile = test_platform_profile("set-accepts-listed-choice");
        fs::write(&profile.choices_path, "low-power balanced performance\n").unwrap();
        profile.set("performance").unwrap();
        assert_eq!(profile.current(), Some("performance".to_string()));
    }

    #[test]
    fn set_rejects_an_unlisted_choice() {
        let profile = test_platform_profile("set-rejects-unlisted-choice");
        fs::write(&profile.choices_path, "low-power balanced performance\n").unwrap();
        assert!(profile.set("turbo-nonsense").is_err());
    }
}
