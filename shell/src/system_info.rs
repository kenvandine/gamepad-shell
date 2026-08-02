// Ubuntu Handheld Shell - system information (Settings > About)
//
// Direct port of shell/hh-settings-about.c's data gathering. Split into a
// pure parsing half (tested against fixture text below) and a thin file-
// reading half, the same shape as the rest of this rewrite.
//
// Copyright (C) 2026 Canonical Ltd.
// SPDX-License-Identifier: GPL-3.0-or-later

const UNKNOWN: &str = "Unknown";

fn read_trimmed(path: &str) -> Option<String> {
    std::fs::read_to_string(path).ok().map(|s| s.trim().to_string())
}

/// Direct port of device_model().
pub fn device_model() -> String {
    let vendor = read_trimmed("/sys/class/dmi/id/sys_vendor");
    let product = read_trimmed("/sys/class/dmi/id/product_name");

    match (vendor, product) {
        (Some(vendor), Some(product)) => format!("{vendor} {product}"),
        (Some(vendor), None) => vendor,
        (None, Some(product)) => product,
        (None, None) => UNKNOWN.to_string(),
    }
}

/// Direct port of kernel_version(), via `uname -sr` rather than a libc
/// binding - this runs once per page view, not a hot path.
pub fn kernel_version() -> String {
    let output = std::process::Command::new("uname").arg("-sr").output();
    match output {
        Ok(output) if output.status.success() => {
            String::from_utf8_lossy(&output.stdout).trim().to_string()
        }
        _ => UNKNOWN.to_string(),
    }
}

/// Direct port of os_pretty_name_from_os_release()'s parsing half - reads
/// the `PRETTY_NAME` key `g_get_os_info(G_OS_INFO_KEY_PRETTY_NAME)` also
/// ultimately reads it from.
pub fn parse_os_pretty_name(os_release: &str) -> Option<String> {
    for line in os_release.lines() {
        if let Some(value) = line.strip_prefix("PRETTY_NAME=") {
            return Some(value.trim_matches('"').to_string());
        }
    }
    None
}

pub fn os_pretty_name() -> String {
    for path in ["/etc/os-release", "/usr/lib/os-release"] {
        if let Some(contents) = std::fs::read_to_string(path).ok().and_then(|c| parse_os_pretty_name(&c)) {
            return contents;
        }
    }
    UNKNOWN.to_string()
}

/// Direct port of cpu_model()'s parsing half. /proc/cpuinfo has no fixed
/// schema across architectures; "model name" (x86) and "Hardware"/"model"
/// (arm) are the common cases. First match wins.
pub fn parse_cpu_model(cpuinfo: &str) -> Option<String> {
    for key in ["model name", "Hardware"] {
        for line in cpuinfo.lines() {
            if let Some(rest) = line.strip_prefix(key) {
                if let Some(value) = rest.trim_start().strip_prefix(':') {
                    return Some(value.trim().to_string());
                }
            }
        }
    }
    None
}

pub fn cpu_model() -> String {
    std::fs::read_to_string("/proc/cpuinfo").ok().and_then(|c| parse_cpu_model(&c)).unwrap_or_else(|| UNKNOWN.to_string())
}

/// Direct port of memory_summary()'s parsing half. "Used" is MemTotal -
/// MemAvailable, the same estimate `free -h` and most system monitors
/// use - not MemTotal - MemFree, which counts reclaimable page cache as
/// "used" and reports a number nobody would recognise as their actual
/// free memory.
pub fn parse_meminfo_kib(meminfo: &str) -> Option<(u64, u64)> {
    let mut total_kib = None;
    let mut available_kib = None;

    for line in meminfo.lines() {
        if let Some(rest) = line.strip_prefix("MemTotal:") {
            total_kib = rest.trim().split_whitespace().next()?.parse().ok();
        } else if let Some(rest) = line.strip_prefix("MemAvailable:") {
            available_kib = rest.trim().split_whitespace().next()?.parse().ok();
        }
    }

    match (total_kib, available_kib) {
        (Some(total), Some(available)) if total > 0 && available > 0 && available <= total => Some((total, available)),
        _ => None,
    }
}

pub fn format_memory_summary(total_kib: u64, available_kib: u64) -> String {
    let total_gib = total_kib as f64 / (1024.0 * 1024.0);
    let used_gib = (total_kib - available_kib) as f64 / (1024.0 * 1024.0);
    format!("{used_gib:.1} GiB used of {total_gib:.1} GiB")
}

pub fn memory_summary() -> String {
    std::fs::read_to_string("/proc/meminfo")
        .ok()
        .and_then(|c| parse_meminfo_kib(&c))
        .map(|(total, available)| format_memory_summary(total, available))
        .unwrap_or_else(|| UNKNOWN.to_string())
}

/// Direct port of storage_summary(), via `nix::sys::statvfs` rather than a
/// raw libc `statvfs` binding.
pub fn storage_summary() -> String {
    let Ok(info) = nix::sys::statvfs::statvfs("/") else {
        return UNKNOWN.to_string();
    };

    let total_gib = info.blocks() as f64 * info.fragment_size() as f64 / (1024.0 * 1024.0 * 1024.0);
    let free_gib = info.blocks_available() as f64 * info.fragment_size() as f64 / (1024.0 * 1024.0 * 1024.0);
    format!("{free_gib:.0} GiB free of {total_gib:.0} GiB")
}

/// Direct port of gpu_driver()'s parsing half. Best-effort: the kernel
/// driver bound to the primary GPU, read straight from sysfs. Not a
/// renderer/VRAM query - just enough to say "amdgpu" vs "i915" vs
/// "virtio_gpu" at a glance.
pub fn parse_gpu_driver(uevent: &str) -> Option<String> {
    uevent.lines().find_map(|line| line.strip_prefix("DRIVER=").map(str::to_string))
}

pub fn gpu_driver() -> String {
    std::fs::read_to_string("/sys/class/drm/card0/device/uevent")
        .ok()
        .and_then(|c| parse_gpu_driver(&c))
        .unwrap_or_else(|| UNKNOWN.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn os_pretty_name_parsing() {
        let release = "NAME=\"Ubuntu\"\nPRETTY_NAME=\"Ubuntu 26.04 LTS\"\nVERSION_ID=\"26.04\"\n";
        assert_eq!(parse_os_pretty_name(release), Some("Ubuntu 26.04 LTS".to_string()));
    }

    #[test]
    fn os_pretty_name_missing_key() {
        assert_eq!(parse_os_pretty_name("NAME=\"Ubuntu\"\n"), None);
    }

    #[test]
    fn cpu_model_x86_style() {
        let cpuinfo = "processor\t: 0\nmodel name\t: AMD Ryzen AI Max+ 395\ncpu MHz\t: 3800\n";
        assert_eq!(parse_cpu_model(cpuinfo), Some("AMD Ryzen AI Max+ 395".to_string()));
    }

    #[test]
    fn cpu_model_arm_style_falls_back_to_hardware() {
        let cpuinfo = "processor\t: 0\nBogoMIPS\t: 108.00\nHardware\t: BCM2835\n";
        assert_eq!(parse_cpu_model(cpuinfo), Some("BCM2835".to_string()));
    }

    #[test]
    fn cpu_model_no_match() {
        assert_eq!(parse_cpu_model("processor\t: 0\n"), None);
    }

    #[test]
    fn meminfo_parsing_and_formatting() {
        let meminfo = "MemTotal:       16384000 kB\nMemFree:         1000000 kB\nMemAvailable:    8192000 kB\n";
        let (total, available) = parse_meminfo_kib(meminfo).expect("should parse");
        assert_eq!(total, 16384000);
        assert_eq!(available, 8192000);

        let summary = format_memory_summary(total, available);
        assert_eq!(summary, "7.8 GiB used of 15.6 GiB");
    }

    #[test]
    fn meminfo_available_greater_than_total_is_rejected() {
        let meminfo = "MemTotal:       1000 kB\nMemAvailable:    2000 kB\n";
        assert_eq!(parse_meminfo_kib(meminfo), None);
    }

    #[test]
    fn meminfo_missing_fields() {
        assert_eq!(parse_meminfo_kib("MemTotal:       1000 kB\n"), None);
    }

    #[test]
    fn gpu_driver_parsing() {
        let uevent = "DRIVER=amdgpu\nPCI_CLASS=30000\n";
        assert_eq!(parse_gpu_driver(uevent), Some("amdgpu".to_string()));
    }

    #[test]
    fn gpu_driver_no_match() {
        assert_eq!(parse_gpu_driver("PCI_CLASS=30000\n"), None);
    }
}
