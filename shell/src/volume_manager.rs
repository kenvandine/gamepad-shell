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

/// Shared by every Pulse-compat CLI tool this module shells out to
/// (`pactl` below, `paplay` in `play_test_tone()`) - both link the same
/// libraries and need the same `--server`/`LD_LIBRARY_PATH` environment
/// under this snap's confinement, see the two call sites' own comments
/// for why each piece is needed.
fn pulse_command(bin: &str) -> Command {
    let mut command = Command::new(bin);
    if let Some(server) = pulse_server() {
        command.arg("--server").arg(server);
    }
    if let Some(snap) = std::env::var_os("SNAP") {
        // Links against libpulsecommon-<ver>.so, which libpulse0 ships
        // under a non-standard .../pulseaudio/ subdirectory the dynamic
        // loader does not search by default - confirmed on a real boot
        // ("error while loading shared libraries: libpulsecommon-17.0.so:
        // cannot open shared object file"), same class of "compiled-in
        // path assumption" problem as every other env var override in
        // this snap's packaging. Appended, not replaced - snapd already
        // sets LD_LIBRARY_PATH for this process (to
        // $SNAP/usr/lib/x86_64-linux-gnu among others, which is where
        // libpulse.so.0 itself, this tool's other real dependency,
        // actually lives), and overwriting it wholesale reintroduces
        // exactly that failure instead of fixing it - confirmed on a
        // real boot.
        let mut lib_path = std::env::var_os("LD_LIBRARY_PATH").unwrap_or_default();
        if !lib_path.is_empty() {
            lib_path.push(":");
        }
        lib_path.push(std::path::Path::new(&snap).join("usr/lib/x86_64-linux-gnu/pulseaudio"));
        command.env("LD_LIBRARY_PATH", lib_path);
    }
    command
}

fn pactl(args: &[&str]) -> Option<String> {
    let output = pulse_command("pactl").args(args).output().ok()?;
    output.status.success().then(|| String::from_utf8_lossy(&output.stdout).into_owned())
}

/// Plays `path` (a short local audio file, e.g. Settings > Audio's
/// bundled test tone) on `sink` via `paplay --device=<sink>`. Spawned,
/// not `.output()`'d like `pactl()` above - this can run for a real,
/// human-noticeable duration (the test tone is ~0.6s), and blocking the
/// GTK main thread for that long would freeze the whole shell UI.
/// Fire-and-forget: the caller has no need to know when playback
/// finishes, only whether it started at all (`paplay` exiting
/// immediately with a nonzero status, e.g. an invalid sink name, is the
/// only failure this can realistically detect without waiting on it).
pub fn play_test_tone(sink: &str, path: &std::path::Path) -> bool {
    pulse_command("paplay").arg(format!("--device={sink}")).arg(path).spawn().is_ok()
}

pub fn current() -> Option<VolumeState> {
    let percent = parse_volume_percent(&pactl(&["get-sink-volume", "@DEFAULT_SINK@"])?)?;
    let muted = parse_mute(&pactl(&["get-sink-mute", "@DEFAULT_SINK@"])?)?;
    Some(VolumeState { percent, muted })
}

/// Ceiling for adjust(). pactl's relative `+N%` happily over-amplifies
/// past 100% (distorted, and hard on small handheld speakers), so steps
/// are computed here and applied as an absolute value instead.
const MAX_PERCENT: u32 = 100;

pub fn adjust(delta_percent: i32) -> Option<VolumeState> {
    let percent = parse_volume_percent(&pactl(&["get-sink-volume", "@DEFAULT_SINK@"])?)?;
    let target = step_percent(percent, delta_percent);
    pactl(&["set-sink-volume", "@DEFAULT_SINK@", &format!("{target}%")])?;
    current()
}

/// Applies a relative step, clamped to 0..=MAX_PERCENT. A sink already
/// above the ceiling (raised by something else) only ever comes down.
fn step_percent(percent: u32, delta_percent: i32) -> u32 {
    let target = (percent as i64 + delta_percent as i64).max(0) as u32;
    if delta_percent > 0 { target.min(MAX_PERCENT.max(percent)) } else { target }
}

pub fn toggle_mute() -> Option<VolumeState> {
    pactl(&["set-sink-mute", "@DEFAULT_SINK@", "toggle"])?;
    current()
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SinkInfo {
    pub name: String,
    pub description: String,
}

/// Every real output PipeWire currently knows about - the built-in
/// speakers, a 3.5mm jack if the panel has one, and any Bluetooth A2DP
/// device once paired via Settings > Bluetooth (PipeWire/WirePlumber
/// auto-create a sink for it the same way they do for the built-in
/// speakers, no separate wiring needed on this side - confirmed the
/// bluez5 SPA plugin and every major codec (aptX/LDAC/LC3/SBC) are
/// staged in the sibling pipewire snap, though not confirmed against a
/// real paired Bluetooth speaker, which was not available while writing
/// this). Hand-parsed from `pactl list sinks`' plain-text output rather
/// than `--format=json`, matching parse_volume_percent()/parse_mute()'s
/// own style just above - this snap has no JSON crate vendored, and
/// vendoring one just for this would mean regenerating vendor/ (see
/// .cargo/config.toml's offline-build comment) for a handful of fields
/// this text format already gives cleanly.
pub fn list_sinks() -> Vec<SinkInfo> {
    let Some(output) = pactl(&["list", "sinks"]) else { return Vec::new() };
    parse_sink_list(&output)
}

fn parse_sink_list(output: &str) -> Vec<SinkInfo> {
    let mut sinks = Vec::new();
    let mut pending_name: Option<String> = None;

    for line in output.lines() {
        let trimmed = line.trim();
        if let Some(name) = trimmed.strip_prefix("Name: ") {
            pending_name = Some(name.to_string());
        } else if let Some(description) = trimmed.strip_prefix("Description: ") {
            if let Some(name) = pending_name.take() {
                sinks.push(SinkInfo { name, description: description.to_string() });
            }
        }
    }

    sinks
}

pub fn default_sink_name() -> Option<String> {
    pactl(&["get-default-sink"]).map(|output| output.trim().to_string())
}

/// Moves both the system default *and* every currently-playing stream
/// onto `name` - `set-default-sink` alone only affects new streams, so
/// switching output while a game's audio is already running would
/// otherwise leave it stuck on the old sink until the app reopens its
/// stream. `pactl list short sink-inputs` (index, sink, client, driver,
/// format - see this module's own parse_volume_percent()-style plain-
/// text parsing) gives the running stream indices to redirect.
pub fn set_default_sink(name: &str) {
    pactl(&["set-default-sink", name]);
    let Some(sink_inputs) = pactl(&["list", "short", "sink-inputs"]) else { return };
    for line in sink_inputs.lines() {
        let Some(index) = line.split('\t').next() else { continue };
        pactl(&["move-sink-input", index, name]);
    }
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
    fn parses_sink_list_from_real_pactl_output() {
        // Trimmed to the two fields parse_sink_list() actually reads -
        // real `pactl list sinks` output for each block is much longer
        // (Driver/Sample Specification/Properties/Ports/... - see
        // list_sinks()'s own doc comment), captured live from a real
        // Claw with two sinks present.
        let output = "Sink #44\n\
             \tState: SUSPENDED\n\
             \tName: alsa_output.pci-0000_00_1f.3-platform-skl_hda_dsp_generic.stereo-fallback\n\
             \tDescription: Meteor Lake-P HD Audio Controller Stereo\n\
             \tDriver: PipeWire\n\
             \n\
             Sink #52\n\
             \tState: RUNNING\n\
             \tName: bluez_output.AA_BB_CC_DD_EE_FF.1\n\
             \tDescription: WH-1000XM4\n\
             \tDriver: PipeWire\n";
        assert_eq!(
            parse_sink_list(output),
            vec![
                SinkInfo {
                    name: "alsa_output.pci-0000_00_1f.3-platform-skl_hda_dsp_generic.stereo-fallback".to_string(),
                    description: "Meteor Lake-P HD Audio Controller Stereo".to_string(),
                },
                SinkInfo { name: "bluez_output.AA_BB_CC_DD_EE_FF.1".to_string(), description: "WH-1000XM4".to_string() },
            ]
        );
    }

    #[test]
    fn step_percent_clamps_to_range() {
        assert_eq!(step_percent(50, 5), 55);
        assert_eq!(step_percent(98, 5), 100);
        assert_eq!(step_percent(100, 5), 100);
        assert_eq!(step_percent(3, -5), 0);
        assert_eq!(step_percent(150, 5), 150);
        assert_eq!(step_percent(150, -5), 145);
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
