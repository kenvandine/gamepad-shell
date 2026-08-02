// Ubuntu Handheld Shell - IP address display for remote debugging
//
// Direct port of shell/hh-network-info.c. Only shown when the kernel
// command line carries a debug token - this is meant for a developer who
// booted a debug image and needs the panel's address to `ssh` in, not
// something an ordinary user should ever see.
//
// Copyright (C) 2026 Canonical Ltd.
// SPDX-License-Identifier: GPL-3.0-or-later

use nix::net::if_::InterfaceFlags;

const CMDLINE_DEBUG_TOKEN: &str = "ubuntu-handheld-debug";

/// Direct port of debug_mode_requested()'s token-matching half.
pub fn cmdline_requests_debug_mode(cmdline: &str) -> bool {
    cmdline.split(' ').any(|token| token.trim() == CMDLINE_DEBUG_TOKEN)
}

pub fn debug_mode_requested() -> bool {
    std::fs::read_to_string("/proc/cmdline").is_ok_and(|cmdline| cmdline_requests_debug_mode(&cmdline))
}

/// Direct port of find_ip_addresses(): comma-separated numeric IPv4
/// addresses of every up, non-loopback interface, or `None` if there
/// aren't any yet.
pub fn find_ip_addresses() -> Option<String> {
    let addrs = nix::ifaddrs::getifaddrs().ok()?;

    let mut result = String::new();
    for addr in addrs {
        if addr.flags.contains(InterfaceFlags::IFF_LOOPBACK) {
            continue;
        }
        let Some(ip) = addr.address.as_ref().and_then(|a| a.as_sockaddr_in()).map(|sin| sin.ip()) else {
            continue;
        };

        if !result.is_empty() {
            result.push_str(", ");
        }
        result.push_str(&ip.to_string());
    }

    (!result.is_empty()).then_some(result)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recognizes_the_debug_token_among_other_args() {
        assert!(cmdline_requests_debug_mode("BOOT_IMAGE=/vmlinuz root=/dev/sda1 ubuntu-handheld-debug quiet"));
    }

    #[test]
    fn requires_an_exact_token_match() {
        assert!(!cmdline_requests_debug_mode("BOOT_IMAGE=/vmlinuz ubuntu-handheld-debug=1"));
    }

    #[test]
    fn absent_token_is_not_debug_mode() {
        assert!(!cmdline_requests_debug_mode("BOOT_IMAGE=/vmlinuz root=/dev/sda1 quiet"));
    }
}
