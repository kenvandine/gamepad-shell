# Steam handheld integration

## Status

Developer opt-ins; the default launcher/input behavior is unchanged.
`steam-bridge` provides a small verified SteamOS power API subset and automatic
AppID profiles over existing gamepadd backends. `GAMEPAD_INPUTPLUMBER=1` enables
shell coexistence with an already-running actual InputPlumber daemon;
`GAMEPAD_INPUTPLUMBER=host` uses the packaged host supervisor through gamepadd.
Neither native Steam QAM nor composite input is validated on an Ubuntu Core
image. A compiled host ownership broker and pinned provider adaptation are
provided for gadget/image packaging; they are not an already-installed service.
The remaining deployment gates below are intentional.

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

## 3. Composite controllers

Use actual InputPlumber rather than adding a parallel device stack. Its
documented purpose includes combining source devices and creating virtual
targets:
<https://github.com/ShadowBlip/InputPlumber/blob/4ed1f50c7801e4f91fd17ce1a7b2b9d8d8b82e69/README.md>.

The opt-in client uses its real system-bus `GetManagedObjects` at
`/org/shadowblip/InputPlumber`, excludes `CompositeDevice.SourceDevicePaths`
from evdev/aux-HID readers, and closes already-open readers after ownership
changes. It retains the previous exclusions on bus failure and suspends new
discovery until a complete source list and supported target can be read again;
an empty object tree during provider restart is not permission to reopen the
physical pad. Handover/device removal cancels held shell shortcuts and releases
injected keyboard/mouse state without synthesizing a Guide tap.
It does not disable polkit or
request `ManageAllDevices`, set interception modes, or create its own uinput
controller stack. The real provider performs composition according to its
device/capability-map files.

For the initial integration, configure an evdev-backed `xb360`, `xbox-elite`
or `xbox-series` target in actual InputPlumber. Other gamepad target types
(including UHID DualSense/Steam Deck/unified targets) fail the preflight
explicitly until their shell handling is implemented. Standard uinput reports
do not get physical controller remaps, auxiliary HID readers, or mode-reset
quirks. Recognized provider targets leave Guide/button overlays to Steam;
touchscreen edge gestures remain available. Non-owned physical USB/Bluetooth
controllers keep the existing device paths and quirks.

On a developer classic system with the actual provider installed and authorized,
start InputPlumber with the selected device config first, verify
`inputplumber device 0 info` and `inputplumber device 0 targets list`, then start
the shell with `GAMEPAD_INPUTPLUMBER=1`. Disable the opt-in and stop the provider
to return to direct input. This is not a provider installation command or an
instruction to restart a live handheld without fallback SSH/touch access.
The opt-in initially requires the provider to be reachable for controller
discovery; keyboard/touch navigation is the fallback on authorization failure.
Both direct ObjectManager reads and host CompositeSnapshot reads run on a
single-flight I/O worker, never the gamepad loop. Refresh consumes cached
results without waiting; failure uses bounded 2/4/8-second retry backoff.
After three seconds without a valid result, discovery is suspended and the
last physical-source exclusions remain in force. Keyboard/touch remain the
explicit fallback, not an automatic switch back to potentially owned devices.

An Xbox target does not automatically expose arbitrary paddles or gyro as
native Steam Input capabilities. Verify the selected target's actual report
format and Steam recognition; document whether paddles are remapped buttons
and whether IMU data is available or translated.

**Core deployment:** bundling an unmodified binary alone is insufficient:
pinned 0.83.0
[`src/udev/mod.rs`](https://github.com/ShadowBlip/InputPlumber/blob/4ed1f50c7801e4f91fd17ce1a7b2b9d8d8b82e69/src/udev/mod.rs)
writes dynamic `/run/udev/rules.d/*-inputplumber-hide-*.rules`, invokes host
`udevadm control --reload-rules`/`trigger`, and uses chmod/setfacl (optionally
moving nodes to `/dev/inputplumber/sources`). Existing joystick/raw-input/uinput
interfaces do not establish permission for those host mutations.
Its polkit policy, uinput/UHID, IIO/hidraw and physical-device access also need
deployment-specific verification. No broad udev grant, disabled-polkit setting
or fictional store snap is introduced here. The implementation instead provides
a managed host-provider route described below; a strict root snap does not gain
host udev authority merely by running as root.

The direct developer mode declares `dbus-inputplumber-client`. A host provider is not a snap
with a connectable slot: this declaration alone does not establish shell access
on Core. Packaged `=host` mode avoids that nonexistent connection: the host
helper polls the actual ObjectManager and publishes a bounded snapshot,
gamepadd checks its freshness/boot identity, and the shell consumes it over its
already-connected private gamepadd API. A failed/expired snapshot retains source
exclusions rather than reopening physical readers.
Its pc-kernel 26/stable is unpinned; actual uinput/UHID/modules must be checked
on the selected image.

### Managed host provider and gamepadd broker (ABI 1)

`gamepadd/src/bin/gamepad-input-host.rs` is a separate host-root executable,
not an app run through `snap run`. Gadget packaging builds it with
`cargo build --locked --release --manifest-path gamepadd/Cargo.toml --bin gamepad-input-host`,
stages the actual pinned InputPlumber plus its data/runtime dependencies, and
runs `python3 packaging/input-host/adapt-inputplumber.py INPUTPLUMBER_SOURCE`
before building that provider. The script verifies the upstream commit,
replaces the host hide/unhide entrypoints, and relocates configuration lookup.
It is a build-time tool; Core does not need Python.

Model `build.sh` invokes the gadget's shared root setup before player linger.
The immutable host artifact is
`/writable/system-data/gamepad-input/releases/1`, with binaries
`usr/libexec/gamepad-input-host` and `usr/bin/inputplumber`.
The service template is `packaging/input-host/gamepad-input-host.service`.
The gadget must stage the compiled binaries' complete ELF dependency closure
with suitable RPATH, not rely on the snap's private namespace or on a udev
worker inheriting a service's environment. Changes to deployed artifact contents
require a coordinated release-directory/ABI bump, not overwriting release 1.

Only gamepadd gets the `input-host-control` system-files plug, granting write
access to `/writable/system-data/gamepad-input/control`. Model setup explicitly
connects `gamepad-shell:input-host-control`. No host D-Bus service/policy is added
for broker control: a host-owned name has no automatic strict-snap peer grant.
The root-owned directory is mode 0700 and mailbox files are mode 0600;
no-follow opens, owner/type/link checks, bounded reads and atomic durable writes
protect the fixed file protocol. Requests contain only `version: 1`, a bounded
request `id`, and boolean `enabled`; replies acknowledge the same version/id
with `enabled` and a nullable `error`. Paths, commands and rule text are not
accepted. The system-files grant does not expose the journal or host udev tree.

Activation is an explicit administrator action:

```sh
sudo snap run gamepad-shell.input-provider enable
sudo snap run gamepad-shell.input-provider disable
```

These call `com.ubuntu.Gamepad.Daemon1.SetCompositeEnabled(b)`. gamepadd requires
UID 0 and the exact `snap.gamepad-shell.input-provider` AppArmor label, rejecting
unconfined/complain callers and the ordinary shell app. The host helper starts
disabled, recovers before accepting requests, and never replays a persisted
enable after restart. A start acknowledgement means the supervised provider was
spawned, not that hardware composition or shell access has been verified.
Malformed startup/runtime requests are rejected once per changed file and
quarantined as `control/request.rejected.json`, with an explicit error reply.
They queue stop/recovery without terminating the supervisor or touching its
restoration journal. A fresh valid request can be submitted afterwards.
Failed cleanup keeps activation blocked until a later stop/recovery succeeds.
Lifecycle work is serialized on a blocking worker; control and snapshot
publication continue while provider termination or udev cleanup waits.
Transitions immediately invalidate outstanding ready reads and publish an
unavailable snapshot, rather than advertising stale ownership as ready.
CompositeSnapshot itself offloads file access from the daemon's async handler;
the low-sensitivity source-path data has no additional label gate.
The daemon times out unacknowledged requests and cancels pending enables; errors
are not presented as successful activation.

From a maintenance session with SSH/touch/keyboard fallback, stop Steam first.
As the player, set `systemctl --user set-environment GAMEPAD_INPUTPLUMBER=host`
and restart `snap.gamepad-shell.gamepad-shell.service` before enabling the host
provider. This avoids leaving the old direct-input shell's physical FDs open.
The shell waits for a ready broker snapshot without opening physical sources.
After enabling, verify the supported virtual target before launching Steam.
To return to direct input, disable/recover the host provider first, then
`systemctl --user unset-environment GAMEPAD_INPUTPLUMBER` and restart the shell
service. These are explicit maintenance steps, not an automatic session toggle.

Before activation, the administrator must install a root-owned mode-0600
`/etc/gamepad-input/devices.json` allowlist, for example
`{"devices":[{"vendor":6790,"product":58128}]}` for the particular
`1a86:e310` hardware revision, **only after confirming its identity**.
There is no allow-all default or automatic authorization of external pads.
Select/verify an xpad target in the provider device config; the packaged data
is under `releases/1/usr/share/inputplumber`, and root overrides are under
`/etc/gamepad-input/inputplumber`. The provider's XDG data lookup is constrained
to the immutable release. Upstream device maps are not proof of paddle/IMU
support on a given revision.

The root-only helper accepts only numeric `eventN`, `jsN`, or `hidrawN` node
identifiers, resolves physical sysfs ancestry and verifies the allowlist.
It records original mode, access ACL, boot identity, inode, device number and canonical sysfs
identity in `/writable/system-data/gamepad-input/state` before changing anything.
Generated rules use exact validated identities, not caller-supplied matching
expressions, paths or commands. Hiding removes access ACLs through Linux xattrs;
the udev RUN action calls only the fixed helper's `enforce NODE`.
There is no generic command executor or raw rule-upload API.
Node movement (`HIDE_DEVICES_FROM_ROOT`) and IIO hiding are not supported in
ABI 1; reject them rather than claim unsupported root-source isolation.

The adapted provider exits on failed source hiding instead of continuing with
both physical and virtual paths. The supervisor restores on normal exit,
provider crash and shutdown; durable journal recovery runs before subsequent
activation and in `ExecStopPost`. Failed restoration retains ownership for
retry, and no failed recovery is silently replaced by an empty baseline.
Replacement/hotplug nodes never receive an old node's ACL; their normal udev
rules are re-evaluated instead. The service uses `KillMode=control-group`,
does not auto-restart a provider, and its recovery command fails nonzero on
incomplete cleanup. Keep binaries in place until disable/recovery succeeds.

If `state/journal.json` is corrupt, stop Steam and the host service, retain
SSH/touch/keyboard access, and preserve the journal plus
`/run/udev/rules.d/71-gamepad-input-*.rules` for diagnosis. Do not remove the
journal to bypass the recovery gate or rerun enable. With a verified intact
backup, restore it as root:root mode 0600 at the same path, then run
`sudo /writable/system-data/gamepad-input/releases/1/usr/libexec/gamepad-input-host recover`.
Require a zero exit status and verify the affected physical nodes' modes/ACLs
and generated-rule removal before restarting the service and opting in again.
Recovery checks boot/inode/device/sysfs identities; a backup for different
nodes is not proof of restored ACLs. Without an intact backup, a root operator
must audit the recorded devices and generated rules, restore normal per-device
udev permissions/ACLs from trusted system policy, and reconstruct a valid
journal from confirmed facts before retrying recovery. There is intentionally
no force-delete/allow-all recovery switch.

The root unit currently relies on a root-only state/control tree, UMask 0077,
control-group termination and explicit recovery, not a comprehensive provider
sandbox. It must mutate host `/run/udev/rules.d`, reload/trigger host udev,
restore node permissions/ACLs, and access real input/uinput and selected
hardware. No speculative `ProtectSystem`, device/capability restrictions or
home masking are added without testing those exact provider paths on the
image. The pinned third-party provider still executes as full host root;
auditing and establishing a tested least-privilege unit remain rollout gates.

This wires actual provider source code to host ownership operations, not just
broker scaffolding. It is still **not booted-image/hardware validated**:
mailbox visibility/system-files policy, the host provider's upstream bus policy,
selected device maps/targets, host udev/module behavior, open physical
FDs already held by Steam, and abrupt host-service termination need real tests.
Start from a stopped Steam session and retain SSH/touch/keyboard recovery;
permissions cannot revoke already-open physical FDs. Launching the provider
does not automatically restart the shell with `GAMEPAD_INPUTPLUMBER=1`.

Before default rollout, test exact handheld revisions, physical-source hiding
from Steam (not just the shell), hotplug/reconnect, provider stop/restart,
held buttons, force feedback, external Bluetooth, all Guide paths and manual
MSI recovery. The polling handover is not an atomic input interception protocol;
#4 is still required to eliminate timing races. QEMU's single evdev passthrough
cannot validate physical composite/raw-HID behavior or sensors.

## 4. Future: explicit input interception

Replace the EVIOCGRAB ownership transitions in
`shell/src/gamepad.rs::set_grabbed()` and Guide timing arbitration in
`shell/src/main.rs` with an explicit provider protocol once composition is
working. InputPlumber documents the
`org.shadowblip.Input.CompositeDevice` interface with writable unsigned
`InterceptMode`, plus `SourceDevicePaths`, `TargetDevices`, and `DbusDevices`:
<https://github.com/ShadowBlip/InputPlumber/blob/4ed1f50c7801e4f91fd17ce1a7b2b9d8d8b82e69/docs/dbus-interface/composite_device.md>.

Pinned upstream usage documents `InterceptMode`: 0 NONE, 1 PASS (Guide triggers
ALL), 2 ALL, 3 GAMEPAD_ONLY. Verify signal payloads, authorization and
acknowledgement behavior in the actual installed implementation. Do not enable
PASS by default: Guide currently belongs to Steam on built-in pads.
Route shell navigation over the provider
while overlays own input, then return game ownership with held-button release
handling. Keep recovery available after provider restart or shell crash.
Exercise Guide tap/hold/chords, touchscreen overlays, focus changes, external
controllers and device removal. Do not combine this with a second EVIOCGRAB
owner or reintroduce built-in-pad shortcut races.

## 5. Future: telemetry and property change signals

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
cargo test --offline -p gamepad-shell --lib inputplumber::tests
dbus-run-session -- cargo test --offline -p gamepad-shell --lib delayed_dbus -- --ignored
cargo test --offline -p gamepad-shell --lib background_poll::tests
cargo test --offline --manifest-path gamepadd/Cargo.toml --bin gamepad-input-host
cargo test --offline --manifest-path gamepadd/Cargo.toml --lib input_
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
do not constitute real Steam/QAM, firmware or physical composite-device testing.
