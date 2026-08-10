// Gamepad Shell - system information (Settings > About)
//
// Data gathering for the About page. Split into a pure parsing half
// (tested against fixture text below) and a thin file-reading half.
//
// Copyright (C) 2026 Canonical Ltd.
// SPDX-License-Identifier: GPL-3.0-or-later

const UNKNOWN: &str = "Unknown";

fn read_trimmed(path: &str) -> Option<String> {
    std::fs::read_to_string(path).ok().map(|s| s.trim().to_string())
}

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

/// Via `uname -sr` rather than a libc binding - this runs once per page
/// view, not a hot path.
pub fn kernel_version() -> String {
    let output = std::process::Command::new("uname").arg("-sr").output();
    match output {
        Ok(output) if output.status.success() => {
            String::from_utf8_lossy(&output.stdout).trim().to_string()
        }
        _ => UNKNOWN.to_string(),
    }
}

/// Reads the `PRETTY_NAME` key from `/etc/os-release`.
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

/// /proc/cpuinfo has no fixed schema across architectures; "model name"
/// (x86) and "Hardware"/"model" (arm) are the common cases. First match
/// wins.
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

/// "Used" is MemTotal - MemAvailable, the same estimate `free -h` and
/// most system monitors use - not MemTotal - MemFree, which counts
/// reclaimable page cache as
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

/// Via `nix::sys::statvfs` rather than a raw libc `statvfs` binding.
///
/// Statvfs'ing "/" would be meaningless under strict snap confinement:
/// the snap's mount namespace roots "/" at a private, always-empty tmpfs
/// (sized off RAM), not the device's real root filesystem - so this
/// reported "N GiB free of N GiB" regardless of actual disk usage.
/// `$SNAP_COMMON` (e.g. /var/snap/gamepad-shell/common) sits on the same
/// ext4 writable partition as the rest of the system, so statvfs on it
/// reports real numbers; unset when not running as a snap, so fall back
/// to "/" for that case (a real filesystem there too).
pub fn storage_summary() -> String {
    let path = std::env::var("SNAP_COMMON").unwrap_or_else(|_| "/".to_string());
    let Ok(info) = nix::sys::statvfs::statvfs(path.as_str()) else {
        return UNKNOWN.to_string();
    };

    let total_gib = info.blocks() as f64 * info.fragment_size() as f64 / (1024.0 * 1024.0 * 1024.0);
    let free_gib = info.blocks_available() as f64 * info.fragment_size() as f64 / (1024.0 * 1024.0 * 1024.0);
    format!("{free_gib:.0} GiB free of {total_gib:.0} GiB")
}

/// Best-effort: the kernel driver bound to the primary GPU, read straight
/// from sysfs. Not a renderer/VRAM query - just enough to say "amdgpu" vs
/// "i915" vs
/// "virtio_gpu" at a glance.
pub fn parse_gpu_driver(uevent: &str) -> Option<String> {
    uevent.lines().find_map(|line| line.strip_prefix("DRIVER=").map(str::to_string))
}

/// `/sys/class/drm/cardN`'s `device/` directory for whichever `N` is the
/// real GPU - DRM card numbers come from a global minor-number counter
/// shared by every DRM driver that has ever probed, not a per-boot index
/// starting at 0, so "card0" is not guaranteed to exist even with exactly
/// one GPU (confirmed on real hardware with only a "card1"). Filters out
/// the connector entries sysfs lists alongside the card directories
/// (e.g. "card1-eDP-1"), and picks the lowest surviving card number.
fn primary_gpu_device_dir() -> Option<std::path::PathBuf> {
    let mut cards: Vec<String> = std::fs::read_dir("/sys/class/drm")
        .ok()?
        .filter_map(|entry| entry.ok())
        .filter_map(|entry| entry.file_name().into_string().ok())
        .filter(|name| name.strip_prefix("card").is_some_and(|rest| rest.chars().all(|c| c.is_ascii_digit())))
        .collect();
    cards.sort();
    cards.into_iter().map(|name| std::path::Path::new("/sys/class/drm").join(name).join("device")).next()
}

pub fn gpu_driver() -> String {
    primary_gpu_device_dir()
        .and_then(|dir| std::fs::read_to_string(dir.join("uevent")).ok())
        .and_then(|c| parse_gpu_driver(&c))
        .unwrap_or_else(|| UNKNOWN.to_string())
}

// ------------------------------------------------------- live usage (About)

/// A cumulative `(total, idle)` jiffy count read from `/proc/stat`'s
/// leading "cpu" line - meaningless on its own, becomes a usage
/// percentage only as a delta between two samples (see
/// [`cpu_usage_percent`]), the same reason `top`/`htop` always show usage
/// as an average since the last refresh rather than since boot.
pub type CpuTicks = (u64, u64);

/// Parses the aggregate "cpu  user nice system idle iowait irq softirq
/// steal guest guest_nice" line - the first line of `/proc/stat`. Column
/// count varies by kernel version, so this only requires the four
/// guaranteed fields (through `idle`) and folds `iowait` into idle when
/// present, matching what `top` calls "idle".
pub fn parse_proc_stat_ticks(stat: &str) -> Option<CpuTicks> {
    let line = stat.lines().next()?;
    let rest = line.strip_prefix("cpu")?.trim_start();
    let fields: Vec<u64> = rest.split_whitespace().map(|f| f.parse().ok()).collect::<Option<_>>()?;
    if fields.len() < 4 {
        return None;
    }

    let idle = fields[3] + fields.get(4).copied().unwrap_or(0);
    let total = fields.iter().sum();
    Some((total, idle))
}

pub fn cpu_ticks_snapshot() -> Option<CpuTicks> {
    std::fs::read_to_string("/proc/stat").ok().and_then(|c| parse_proc_stat_ticks(&c))
}

/// Percentage of CPU time spent non-idle between two [`CpuTicks`]
/// snapshots. Callers own the sampling interval - this just turns two
/// cumulative counters into the fraction that changed, same approach
/// `top`/`htop` use between their own refreshes.
pub fn cpu_usage_percent(previous: CpuTicks, current: CpuTicks) -> f64 {
    let total_delta = current.0.saturating_sub(previous.0) as f64;
    let idle_delta = current.1.saturating_sub(previous.1) as f64;
    if total_delta <= 0.0 {
        return 0.0;
    }
    ((total_delta - idle_delta) / total_delta * 100.0).clamp(0.0, 100.0)
}

/// A live memory reading: percentage in use alongside the same
/// human-readable summary [`memory_summary`] shows, both derived from one
/// `/proc/meminfo` read - split out so a caller refreshing every second
/// (the About page's live tile) does not read the file twice per tick.
pub struct MemoryUsage {
    pub percent: f64,
    pub summary: String,
}

pub fn memory_usage() -> Option<MemoryUsage> {
    let (total, available) = std::fs::read_to_string("/proc/meminfo").ok().and_then(|c| parse_meminfo_kib(&c))?;
    let percent = (total - available) as f64 / total as f64 * 100.0;
    Some(MemoryUsage { percent, summary: format_memory_summary(total, available) })
}

/// Best-effort GPU load, straight from the `amdgpu` driver's own sysfs
/// counter - other drivers (i915, virtio_gpu, ...) do not expose an
/// equivalent file, so this returns `None` on anything but an amdgpu
/// card, same as [`gpu_driver`]'s "Unknown" fallback for the model name.
pub fn gpu_usage_percent() -> Option<f64> {
    let dir = primary_gpu_device_dir()?;
    read_trimmed(dir.join("gpu_busy_percent").to_str()?).and_then(|s| s.parse::<f64>().ok())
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

    #[test]
    fn proc_stat_ticks_parsing() {
        let stat = "cpu  100 0 100 800 0 0 0 0 0 0\ncpu0 50 0 50 400 0 0 0 0 0 0\n";
        assert_eq!(parse_proc_stat_ticks(stat), Some((1000, 800)));
    }

    #[test]
    fn proc_stat_ticks_folds_iowait_into_idle() {
        let stat = "cpu  100 0 100 800 50 0 0 0 0 0\n";
        assert_eq!(parse_proc_stat_ticks(stat), Some((1050, 850)));
    }

    #[test]
    fn proc_stat_ticks_missing_cpu_line() {
        assert_eq!(parse_proc_stat_ticks("intr 12345\n"), None);
    }

    #[test]
    fn cpu_usage_percent_from_delta() {
        // 200 total jiffies elapsed, 50 of them idle -> 75% busy.
        let previous = (1000, 800);
        let current = (1200, 850);
        assert_eq!(cpu_usage_percent(previous, current), 75.0);
    }

    #[test]
    fn cpu_usage_percent_no_elapsed_time_is_zero() {
        let sample = (1000, 800);
        assert_eq!(cpu_usage_percent(sample, sample), 0.0);
    }
}
