# Steam handheld integration

## Status

Developer opt-in; the default launcher/input behavior is unchanged.
`steam-bridge` provides a small verified SteamOS power API subset and automatic
AppID profiles over existing gamepadd backends. Native Steam QAM is not
validated on an Ubuntu Core image. InputPlumber support is tracked separately.

## 1. SteamOS Manager compatibility

Keep privileged hardware writes in gamepadd. Its existing system-bus service is
`com.ubuntu.Gamepad.Daemon`, object `/com/ubuntu/Gamepad/Daemon`, interface
`com.ubuntu.Gamepad.Daemon1` (`gamepadd/src/api.rs`). It exposes capability
properties and setters for TDP, xe GPU profiles, battery charge limit, and
platform profiles. Unsupported hardware must remain unsupported; a GPU profile
is not an arbitrary GPU clock control.

The actual SteamOS Manager source is hosted at
<https://gitlab.steamos.cloud/holo/steamos-manager>, not ShadowBlip.
The inspected Jovian-NixOS package pins upstream v26.4.1 and installs
`com.steampowered.SteamOSManager1.service` on both system and session buses,
plus separate system and user systemd services:
<https://github.com/Jovian-Experiments/Jovian-NixOS/blob/b591469c7c7d4d201625b73c24c8a3da3b3a1663/pkgs/steamos-manager/default.nix>.
The adapter follows the actual upstream
[user interfaces](https://gitlab.steamos.cloud/holo/steamos-manager/-/blob/v26.4.1/steamos-manager/src/manager/user.rs)
and [TDP units](https://gitlab.steamos.cloud/holo/steamos-manager/-/blob/v26.4.1/steamos-manager/src/power.rs):

| Session bus name/path | Interface | Properties |
| --- | --- | --- |
| `com.steampowered.SteamOSManager1`, `/com/steampowered/SteamOSManager1` | `com.steampowered.SteamOSManager1.TdpLimit1` | `TdpLimit` read/write `u` watts; `TdpLimitMin`, `TdpLimitMax` read-only `u` |
| same | `com.steampowered.SteamOSManager1.PerformanceProfile1` | `PerformanceProfile` read/write `s`; `AvailablePerformanceProfiles` read-only `as`; `SuggestedDefaultPerformanceProfile` read-only `s` |

Only interfaces with detected backends are registered. The suggested platform
default is the valid hardware profile observed at adapter startup. Unreadable
TDP is an error, not a guessed wattage. Setters forward to gamepadd with its
existing hardware validation/rate limits. There is no new root hardware service.
The adapter does not emulate legacy Manager interfaces, manual GPU clocks,
SteamOS helper scripts, fan control, firmware updates or Gamescope.
Existing xe presets are not mislabeled as AMD GPU power profiles.

Run `/usr/libexec/steam-bridge --compat` on a developer classic installation, or
`snap run gamepad-shell.steam-bridge --compat` to test name ownership in a snap.
Do not run it alongside the actual SteamOS Manager. The snap starts it as a
per-user daemon (`snap.gamepad-shell.steam-bridge.service`, `--compat` only);
to run it by hand or with `--profiles`, first stop it with
`systemctl --user stop snap.gamepad-shell.steam-bridge.service`.

**Core gate:** Steam's current upstream manifest declares `steam-support`;
upstream snapd gives that client broad D-Bus permission. However snapd's
`dbusConnectedSlotAppArmor` rules grant the receiving strict bridge access
only from a connected consumer plug's label. Owning the service name is not
enough. The inspected Steam manifest has no corresponding D-Bus consumer plug.
Native use therefore requires a real consumer plug/connection or a reviewed,
narrow snapd receiver-policy change. Do not invent a `snap connect` command.
The model already connects `steam:steam-support`, but uses unpinned
`snapd latest/stable`; no selected image/policy artifact was available here.
Inspect the actual installed revision and both AppArmor labels on the image.
Sources: [Steam packaging](https://github.com/canonical/steam-snap/blob/main/snap/snapcraft.yaml),
[steam-support](https://github.com/canonical/snapd/blob/master/interfaces/builtin/steam_support.go),
[D-Bus interface](https://github.com/canonical/snapd/blob/master/interfaces/builtin/dbus.go).

Capture actual Steam client version, introspection and request traces before
claiming supported controls appear in native QAM. The adapter's tests establish
the D-Bus contract, not Steam client's discovery behavior or requirements.

## 2. Per-game performance profiles

`shell/src/main.rs::launch_steam_game_in_gamepadui()` uses
`io.snapcraft.Launcher.OpenURL`; it returns no game PID. Steam launch shortcuts
and launch banners express intent, not a running game. The foreign-toplevel
model in `shell/src/toplevels.rs` contains title, app ID, activation and closure,
but no PID. Neither a generic Steam window nor the Steam launcher lifetime is
sufficient evidence to apply a game profile.

The worker observes same-user processes with executable basename `reaper` and
exact NUL-separated arguments `reaper SteamLaunch AppId=<id> -- <command>`.
This per-game lifetime marker is also used by
[Lutris](https://github.com/lutris/lutris/blob/1f32fe0e46e2a5d92fad9db2846c7cb7becd20c3/lutris/runners/steam.py)
and [OpenGamepadUI](https://github.com/ShadowBlip/OpenGamepadUI/blob/0db5812f21e98d0a5ac70bb1b5a674f2f369c22c/core/systems/launcher/reaper.gd).
It does not depend on the launch path, window titles, focus or Steam client PID.
Process birth timestamps protect against PID reuse; zombies are excluded.
This marker is a lifecycle convention, **not an authentication boundary**:
a same-user process can name its executable `reaper` and copy the arguments.
It could select a configured profile but cannot supply arbitrary power values
through the marker. Only enable profiles for a trusted player session; do not
use this convention to authorize operations beyond the validated profile schema.
Observation failures preserve the current lease instead of pretending the game
exited. No arbitrary game is chosen when multiple AppIDs are initially running;
an existing lease remains until that game exits.

Create a JSON configuration, for example:

```json
{
  "profiles": {
    "730": {
      "tdp_watts": 15,
      "gpu_profile": "balanced"
    },
    "220": {
      "platform_profile": "balanced"
    }
  }
}
```

Run as the player user, not root:

```sh
# Classic developer build; the state directory must already exist.
/usr/libexec/steam-bridge --profiles /path/to/steam-profiles.json \
  --state /path/to/steam-profile-state.json

# Snap build: both files must be in the player's writable snap data.
snap run gamepad-shell.steam-bridge \
  --profiles "$HOME/snap/gamepad-shell/common/steam-profiles.json" \
  --state "$HOME/snap/gamepad-shell/common/steam-profile-state.json"
```

`--compat` may be added to the same process. Only one bridge per player session
may run. Configuration is read at startup; restart to change it. The state
file is an atomic restoration journal, not configuration: do not edit/delete
it while a lease exists. Keep it across restarts and snap refreshes.

Fields are optional but unsupported fields, invalid IDs, unknown GPU presets,
unreadable baselines and out-of-bounds TDP fail explicitly. GPU presets are
`battery-saver`, `balanced`, `performance`, and need the verified xe backend.
Platform choices come from hardware, not a fixed vocabulary. On Lenovo, a TDP
profile requires custom mode; an explicitly conflicting platform profile is
rejected. Baselines are captured before writes; restoration orders TDP before
platform mode and leaves values changed by manual/QAM overrides alone.
Only Lenovo couples TDP restoration to platform ownership; changing a platform
preset on an independent backend does not suppress restoration of its TDP lease.
Partial applications are rolled back, failed restoration is retried, and
journaling preserves ownership across bridge crashes. Shutdown restores before
exit; if a hardware write fails during shutdown, the journal remains for the
next invocation. An override that changes away and back between observations
cannot be distinguished without the future writer/signalling protocol in #5.

The shell re-fetches gamepadd properties on a dedicated I/O worker, at most once
per second on demand with a single request in flight. GTK getters only consume
cached results, including during initial bus connection. Failed reads retry
with bounded 2/4/8-second backoff; unavailable/expired power state is not shown
as current hardware state (the cache expires after ten seconds).
Read generations prevent a reply started before or during an asynchronous
setter from erasing that setter's optimistic state. A subsequent read after all
write callbacks confirms the hardware values; failed writes invalidate the
optimistic cache and log an error. Other writers are therefore no longer
hidden indefinitely behind optimistic caches.
The worker always uses uncached D-Bus reads. Existing image
`dbus-gamepadd-client` and `system-observe` connections cover this path; no
`/proc/*/environ` access is requested. Reaper visibility still needs confirmation
across the actual Steam snap boundary. Unsupported client versions that do
not use this reaper convention are not guessed from generic windows.
Non-Steam direct launches are unchanged.

Journal replacement uses exclusively created, no-follow mode-0600 temporary
files, then file/directory fsync; pre-planted temporary hardlinks or symlinks
are never opened for truncation. A corrupt profile journal fails closed:
stop Steam and the bridge, preserve the corrupt file, and restore a trusted
intact backup at the configured `--state` path before restarting the bridge.
Without a backup, inspect the daemon's actual power values and restore the
desired baseline manually first; archive the corrupt file as evidence and
start a new journal only after accepting that lost restoration history.
Do not delete a journal while its game/bridge is still active.

Refresh is deliberately not accepted in the profile schema: the compositor
currently exposes display-layout selection, not supported per-output refresh
enumeration plus an acknowledged apply/restore API. Add that API before
offering a refresh field. A resolution layout is not a refresh control.

## 3. Future: telemetry and property change signals

Replace the interim uncached/profile and bounded shell-refresh reads with a
shared writer/signalling protocol. `gamepadd/src/api.rs` does not yet emit live
changes. Emit
`org.freedesktop.DBus.Properties.PropertiesChanged` only after successful
backend writes, including coupled changes such as Lenovo TDP selecting custom
platform mode. Subscribe in all shell power clients, invalidate stale optimistic
state, and re-read after service-owner changes. Distinguish unsupported,
temporarily unreadable, requested and measured values.

Add bounded polling only for hardware state that can change externally; select
an explicit cadence and avoid busy-looping sysfs. Telemetry must report actual
backend measurements with units and availability, not invented zero readings
or a requested TDP presented as measured consumption. Test failed writes,
external changes, rate limits, reconnection and subscription cleanup with a
mock bus, then compare measurements against the target hardware.

## Developer checks

```sh
cargo test --offline --manifest-path gamepadd/Cargo.toml --bin steam-bridge
dbus-run-session -- cargo test --offline --manifest-path gamepadd/Cargo.toml \
  --bin steam-bridge -- --ignored
dbus-run-session -- cargo test --offline -p gamepad-shell --lib delayed_dbus -- --ignored
cargo test --offline -p gamepad-shell --lib background_poll::tests
```

The private-bus test exercises actual Properties.Get/Set against the adapter,
backend error propagation, profile apply/restore, journaling/restart, observation
loss, PID reuse, concurrent games, manual Lenovo overrides and failed-write
restoration retry. Provider state tests cover disappearance, incomplete restart
and recovery while retaining source exclusions. Delayed real D-Bus replies
exercise nonblocking input/UI calls and read-after-write cache ordering.
Mailbox tests cover malformed startup/runtime requests, quarantine and restart;
lifecycle tests cover stalled cleanup and recovery failure blocking activation.
Exclusive temporary-file and bounded-backoff regressions exercise both journals
and the polling worker. These checks
do not constitute real Steam/QAM, or firmware testing.
