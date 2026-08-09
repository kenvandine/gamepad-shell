// Gamepad Shell - system volume control (PipeWire, via its Pulse-compat
// socket)
//
// Shells out to `pactl` (staged by this snap - see snapcraft.yaml)
// rather than talking to PipeWire directly: there is no vetted Rust
// binding for the native protocol, and pactl is a small, focused CLI
// this snap can carry on its own. Talks to the sibling pipewire snap's
// own Pulse-compatible socket - not the default $XDG_RUNTIME_DIR/pulse/
// native path pactl would otherwise pick, which is the real host's and
// unreachable under confinement. Confirmed via this snap's own compiled
// AppArmor profile: the audio-playback/audio-record interfaces grant
// .../snap.pipewire/pulse/native specifically, not a bare pipewire-0
// native socket - which is why this shells out to pactl (the Pulse-
// compat protocol) rather than wpctl (PipeWire's own native-protocol
// CLI, confirmed on a real boot to have no AppArmor grant here at all).
//
// No push notifications for external volume changes - pactl has no
// simple one-shot "watch" mode without a long-running subscriber
// process, and nothing else on this single-purpose appliance changes
// the volume out from under the shell anyway. current() is called
// fresh at startup and after every action, which is the only time this
// UI needs to be accurate.
//
// Copyright (C) 2026 Canonical Ltd.
// SPDX-License-Identifier: GPL-3.0-or-later

use std::process::Command;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VolumeState {
    pub percent: u32,
    pub muted: bool,
}

/// `unix:/run/user/<uid>/snap.pipewire/pulse/native`, only when running
/// under this snap's own confinement (see module doc comment for why
/// that specific path) - `None` on the classic .deb, a real desktop
/// session with no confinement remapping needed, where pactl's own
/// default socket discovery is already correct as-is.
fn pulse_server() -> Option<String> {
    std::env::var_os("SNAP")?;
    let runtime_dir = std::env::var("XDG_RUNTIME_DIR").ok()?;
    Some(format!("unix:{runtime_dir}/snap.pipewire/pulse/native"))
}

fn pactl(args: &[&str]) -> Option<String> {
    let mut command = Command::new("pactl");
    if let Some(server) = pulse_server() {
        command.arg("--server").arg(server);
    }
    if let Some(snap) = std::env::var_os("SNAP") {
        // pactl links against libpulsecommon-<ver>.so, which libpulse0
        // ships under a non-standard .../pulseaudio/ subdirectory the
        // dynamic loader does not search by default - confirmed on a
        // real boot ("error while loading shared libraries:
        // libpulsecommon-17.0.so: cannot open shared object file"),
        // same class of "compiled-in path assumption" problem as every
        // other env var override in this snap's packaging. Appended,
        // not replaced - snapd already sets LD_LIBRARY_PATH for this
        // process (to $SNAP/usr/lib/x86_64-linux-gnu among others,
        // which is where libpulse.so.0 itself, pactl's other real
        // dependency, actually lives), and overwriting it wholesale
        // reintroduces exactly that failure instead of fixing it -
        // confirmed on a real boot.
        let mut lib_path = std::env::var_os("LD_LIBRARY_PATH").unwrap_or_default();
        if !lib_path.is_empty() {
            lib_path.push(":");
        }
        lib_path.push(std::path::Path::new(&snap).join("usr/lib/x86_64-linux-gnu/pulseaudio"));
        command.env("LD_LIBRARY_PATH", lib_path);
    }
    let output = command.args(args).output().ok()?;
    output.status.success().then(|| String::from_utf8_lossy(&output.stdout).into_owned())
}

pub fn current() -> Option<VolumeState> {
    let percent = parse_volume_percent(&pactl(&["get-sink-volume", "@DEFAULT_SINK@"])?)?;
    let muted = parse_mute(&pactl(&["get-sink-mute", "@DEFAULT_SINK@"])?)?;
    Some(VolumeState { percent, muted })
}

/// pactl allows raising past 100% (over-amplification); relative +/-
/// steps naturally stop mattering once a real ceiling is added by a
/// caller, so this does not clamp on its own.
pub fn adjust(delta_percent: i32) -> Option<VolumeState> {
    let sign = if delta_percent >= 0 { '+' } else { '-' };
    pactl(&["set-sink-volume", "@DEFAULT_SINK@", &format!("{sign}{}%", delta_percent.abs())])?;
    current()
}

pub fn toggle_mute() -> Option<VolumeState> {
    pactl(&["set-sink-mute", "@DEFAULT_SINK@", "toggle"])?;
    current()
}

/// `Volume: front-left: 45875 /  70% / -10.86 dB, ...` -> 70. Takes the
/// first channel's percentage - channels can drift apart after
/// independent adjustment (not something this single-slider UI ever
/// does), but this only needs one representative number.
fn parse_volume_percent(output: &str) -> Option<u32> {
    output.split_whitespace().find_map(|token| token.strip_suffix('%')?.parse().ok())
}

/// `Mute: yes` / `Mute: no`.
fn parse_mute(output: &str) -> Option<bool> {
    Some(output.trim().ends_with("yes"))
}

pub fn icon_name(state: &VolumeState) -> &'static str {
    if state.muted || state.percent == 0 {
        "audio-volume-muted-symbolic"
    } else if state.percent < 34 {
        "audio-volume-low-symbolic"
    } else if state.percent < 67 {
        "audio-volume-medium-symbolic"
    } else {
        "audio-volume-high-symbolic"
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_volume_percent_from_pactl_output() {
        let output = "Volume: front-left: 45875 /  70% / -10.86 dB,   front-right: 45875 /  70% / -10.86 dB\n        balance 0.00\n";
        assert_eq!(parse_volume_percent(output), Some(70));
    }

    #[test]
    fn parses_mute_yes_and_no() {
        assert_eq!(parse_mute("Mute: yes\n"), Some(true));
        assert_eq!(parse_mute("Mute: no\n"), Some(false));
    }

    #[test]
    fn icon_name_thresholds() {
        assert_eq!(icon_name(&VolumeState { percent: 0, muted: false }), "audio-volume-muted-symbolic");
        assert_eq!(icon_name(&VolumeState { percent: 50, muted: true }), "audio-volume-muted-symbolic");
        assert_eq!(icon_name(&VolumeState { percent: 20, muted: false }), "audio-volume-low-symbolic");
        assert_eq!(icon_name(&VolumeState { percent: 50, muted: false }), "audio-volume-medium-symbolic");
        assert_eq!(icon_name(&VolumeState { percent: 90, muted: false }), "audio-volume-high-symbolic");
    }
}
