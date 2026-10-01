# Phase 4 QA Checklist (UI_UX_POLISH_PLAN.md)

Everything below needs a real handheld (or at minimum a real Mir/Wayland
session with a real GPU and a real controller) and cannot be exercised
in a sandboxed dev environment - that is the whole reason this is a
checklist instead of an automated test suite. Run through it once real
hardware is available, before shipping the Phase 2/3 work this repo's
history covers (Quick Access Menu, TDP control).

## Frame pacing

- [ ] Launch a real 3D game (or `glxgears`/`vkcube` under Xwayland as a
      cheap stand-in) and open/close the Settings overlay repeatedly
      (Guide tap) while it runs. Watch `compositor`'s own frame-time
      histogram (Settings > Performance, or Guide+Y's corner HUD) for a
      spike coinciding with the transition.
- [ ] Same test, but with the Quick Access Menu (Guide+A) instead of
      Settings - this is the one view designed to render *simultaneously*
      with the game underneath (see `qam_ui.rs`'s module doc comment on
      the scrim/panel split), so it's the most likely place a real
      compositing cost would show up that Settings/Switcher (which fully
      cover the game) would not.
- [ ] Confirm the running game's own frame rate is visibly unaffected
      while the QAM is open and idle (not actively being navigated) -
      the whole point of reusing the existing overlay window rather than
      a second layer-shell surface was that this should cost nothing
      extra once mapped, but that has not been measured, only reasoned
      about.

## GPU driver (xe vs i915)

- [ ] On the MSI Claw this was diagnosed on (Meteor Lake, PCI id 7d55):
      confirm `/sys/class/drm/card0/device/driver` still resolves to
      `.../drivers/xe`, `dmesg`/`journalctl -k` shows `"I915 probe
      blocked for Device ID 7d55"`, and the compositor's own log
      (`journalctl`, search for `gbm-kms`) shows `"using driver xe"` and
      the real panel mode (`eDP-1, 1920x1080@120/60Hz`) - the exact
      three checks that confirmed this live originally, worth re-running
      after any kernel/gadget update in case something regresses it.
- [ ] The other four Meteor Lake ids (`7d40`, `7d45`, `7d60`, `7dd5`) -
      sourced from the kernel's own device table, never tested on real
      hardware - need the identical three-part check above on whatever
      device actually reports one of them
      (`cat /sys/class/drm/card0/device/device`).
- [ ] Lunar Lake (MSI Claw 8 AI+, ids `6420`/`64a0`/`64b0`) needs the
      same check, but go in expecting it may already work with **no**
      `gadget-amd64.yaml` change at all: `xe`'s own device table carries
      no `require_force_probe` flag for Lunar Lake (unconditional
      support), and general sources indicate `i915` no longer defaults
      to claiming Lunar Lake hardware either - unlike Meteor Lake, where
      both of those things were confirmed false. If `card0` is already
      on `xe` with neither `force_probe` line present at boot, that's
      real evidence, not a coincidence - update pc-gamepad-gadget's
      comment either way once known.
- [ ] Whichever id(s) get confirmed: watch for any rendering regression
      the driver switch itself could cause that a healthy `gbm-kms` log
      wouldn't surface on its own - a game or two, not just the shell's
      own UI, checking for texture corruption, tearing, or a frame-rate
      drop relative to `i915` on the same content.

## TDP control (gamepadd)

- [ ] On real Intel hardware: confirm `gamepad-shell:rapl-control` is
      connected (`snap connections gamepad-shell`), then confirm the TDP
      stepper in Settings > Performance and the QAM's Performance tab
      both move the `long_term` (PL1) `constraint_N_power_limit_uw` of
      *every* package zone - `/sys/class/powercap/intel-rapl:0` and, on
      Meteor/Lunar Lake (MSI Claw), `intel-rapl-mmio:0` too - by the
      expected amount, clamped to whatever `constraint_N_min_power_uw`/
      `constraint_N_max_power_uw` (or `gamepadd`'s 5-45W fallback) actually
      allows, with `short_term` (PL2) following at its original headroom.
      Check `journalctl` for AppArmor denials on
      `/sys/devices/virtual/powercap` (the resolved path the plug grants),
      and re-check both zones after an AC plug/unplug in case the EC
      rewrites MMIO.
- [ ] On real AMD hardware: confirm `ryzenadj` actually builds and stages
      correctly (`snap/snapcraft.yaml`'s `ryzenadj` part - flagged in its
      own comment as the least-verified part of this entire change),
      confirm `gamepad-shell:msr-control` is connected, and confirm a
      `SetTdpWatts` call actually changes real power draw (a power meter
      or `ryzenadj -i`'s own STAPM readback, cross-checked against what
      was requested). **Do this cautiously and incrementally** - start
      near the daemon's default clamp (7-25W, see `gamepadd/src/
      ryzenadj.rs`) rather than pushing straight to either bound, since
      that backend has no kernel/firmware backstop of its own.
- [ ] Confirm `gamepadd` actually starts and reaches `Available:
      true` on both vendors (`journalctl -u snap.gamepad-shell.gamepadd`,
      or the classic .deb's TDP daemon service, if that packaging still
      uses the pre-rename unit name) - and that
      it reports `Available: false` cleanly (not a crash) on any other
      CPU.
- [ ] Confirm the D-Bus policy files
      (`/etc/dbus-1/system.d/com.ubuntu.Gamepad.Daemon.conf`) actually
      land and that `gamepadd` can `RequestName` successfully on a
      fresh first boot, not just a warm one - this is exactly the kind
      of ordering race `com.ubuntu.Gamepad.BtInput.conf` already needed
      a retry loop for.

## GPU clock scaling (gamepadd, xe only)

Implemented for the `xe` driver only (Intel Meteor Lake/Arc onward,
see this Claw's own [driver switch](#gpu-driver-xe-vs-i915)) -
`i915`/`amdgpu` are not implemented (see `gamepadd/src/gpu.rs`'s module
doc comment), so `GpuAvailable` should read `false` on any device still
on `i915` or on AMD hardware, not error.

- [ ] On real `xe` hardware: confirm `/sys/class/drm/card0/device/
      tile0/gt0/freq0/` exists (path may differ if this is not card0 -
      see `XeGpu::detect()`), and that cycling the QAM's "GPU Clock" row
      through Battery Saver/Balanced/Performance actually writes
      `min_freq`/`max_freq` there and that `act_freq` (under load, e.g.
      `glxgears` or a real game) moves within the new bounds - this was
      built and unit-tested against real values read from this Claw's
      own freq0 directory (`rpn_freq=800`, `rp0_freq=2250`,
      `rpe_freq=800`) but the actual writes have not been exercised
      against the live kernel driver from within `gamepadd`
      itself, only the pure profile/ordering logic in isolation.
- [ ] Confirm `GpuAvailable` reads `false` (not a crash, not a stale
      "Battery Saver") on `i915`-driven hardware and on AMD hardware -
      `XeGpu::detect()` should simply find no `xe`-owned card and return
      `None`, but this has only been checked by reading the real
      `/sys/class/drm/card0/device/driver` symlink by hand, not by
      actually running the daemon against an `i915` box.
- [ ] Confirm the QAM's "GPU Clock" row shows "Unavailable" (not blank,
      not "Battery Saver") and is insensitive when `GpuAvailable` is
      `false`.

**Not implemented** - the other two `UI_UX_POLISH_PLAN.md` §3.2
Performance tab items, investigated live on this Claw and found to need
more than a UI wire-up:
- **Fan Profile** (Quiet/Balanced/Maximum): no writable fan control
  exists anywhere on this hardware's kernel driver stack - the only fan-
  related driver loaded (`msi_wmi_platform`) exposes read-only
  `fan1-4_input` speed sensors via hwmon and nothing else (`lsmod`/
  `find /sys -iname '*cooler*' -o -iname '*fan_mode*'` both confirm
  no PWM/mode-write attribute exists). Implementing this would mean
  guessing at undocumented raw WMI method calls against real hardware
  with no way to verify safety first - not attempted.
- **Framerate Limiter** (FPS cap): the compositor's `frame_timing.cpp`
  only *measures* frame cadence, it has no presentation-pacing
  mechanism to actually delay/cap frames - a real Mir/C++ compositor
  feature, not a Rust shell UI change like everything else on this
  list. Left for a dedicated follow-up.

## Brightness control (backlight_manager.rs)

- [ ] Confirm `gamepad-shell:backlight-control` is connected and that the
      QAM's brightness stepper actually changes screen brightness, not
      just the label text (a failed sysfs write that `backlight_manager.rs`
      silently swallows would look identical from the UI alone).
- [ ] Confirm the panel never goes fully dark from the minimum step - the
      5% floor in `backlight_manager.rs`'s `MIN_PERCENT` is meant to
      guarantee this, but has not been checked against a real panel's
      actual minimum-brightness visibility.

## Audio

SOF firmware (playback actually reaching real hardware) and the
PulseAudio socket bridge (any given app/game actually reaching
PipeWire) are two independent problems, both discovered and fixed live
on the same Claw, in that order - a device can pass the first check and
still fail the second, so don't treat "the shell has sound" as proof a
specific game will too, or vice versa.

- [ ] **SOF firmware, Meteor Lake (this Claw)**: confirm
      `/proc/asound/cards` still lists a real card (`sof-hda-dsp`, not
      empty) and `pactl info`'s `Default Sink` is a real
      `alsa_output.*` node, not `auto_null` - both regress silently if
      a future pc-kernel/gadget update ever changes where
      `/lib/firmware` is sourced from. `PHASE4_QA_CHECKLIST.md`'s own
      git history has the exact `pactl`/`paplay` invocations used to
      diagnose and confirm this the first time, including the
      `PULSE_SERVER`/`LD_LIBRARY_PATH` env needed to reach PipeWire's
      snap-confined socket from a plain shell.
- [ ] **SOF firmware, every other bundled platform**: broader than the
      GPU driver's own id list above - `sof-ipc4/`, `sof-ipc4-tplg/`,
      and `sof-ipc4-lib/` are bundled whole (see
      `pc-gamepad-gadget/snapcraft.yaml`'s `sof-firmware` part), every
      Intel SOF platform the upstream `sof-bin` release ships (Tiger/
      Alder/Raptor/Lunar/Panther Lake, not just Meteor Lake's own `mtl`
      subdirectory), but only `mtl` is confirmed to actually load and
      produce a working card. AMD (Legion Go S, ROG Ally, Steam Deck)
      has **no** firmware bundled at all yet - a real search of
      upstream `linux-firmware.git` turned up nothing for ACP/SOF audio
      DSPs on any AMD APU codename checked, so this needs its own
      from-scratch live diagnosis (dmesg/journalctl -k on real AMD
      hardware), not an assumption that it's covered.
- [ ] **PulseAudio socket bridge**: confirm `gamepad-pulse-bridge.path`
      is enabled and active (`systemctl status gamepad-pulse-bridge.path`)
      after a *fresh* install/preseeded boot, not just a device that was
      manually fixed and never reflashed. Then confirm the *reactive*
      half actually works, not just the boot-time sweep: install (or
      first-launch) a snap with `audio-playback` connected that has
      never run before, and confirm `snap.<name>/pulse/native` appears
      as a symlink within a couple seconds, with no manual intervention
      and no restart of the app needed.
- [ ] **Steam audio specifically**: launch a real game (not just the
      shell's own volume stepper, which has no audible feedback either
      way - see `handle_gamepad_event`/QAM's `refresh_volume` for why
      that alone proves nothing about whether a *game* can be heard) and
      confirm both that Steam's own audio settings list a real output
      device (not empty) and that the game is actually audible - both
      were independently broken and independently fixed this session,
      so both need their own check, not just one implying the other.
- [ ] **Other game/app snaps**: `gamepad-2048` (and any future
      game/app snap added to the model) needs the same "launch it, hear
      it" check as Steam - the pulse-bridge fix is generic by design
      (reacts to any `snap.*` runtime dir, not a Steam-specific
      allowlist), but that genericness itself has only been verified
      with a synthetic test directory, never a second real app.
- [ ] **Bluetooth audio (A2DP)**: not yet tested against a real
      Bluetooth speaker/headset - no such device was available on this
      Claw during development. Everything short of an actual pairing
      is confirmed on-device: `bluez` is `snap connect`ed to
      `pipewire:bluez`, the bluez5 SPA plugin and every major codec
      (aptX/LDAC/LC3/SBC) are staged under
      `/snap/pipewire/current/usr/lib/x86_64-linux-gnu/spa-0.2/bluez5/`,
      `wireplumber.conf` enables `monitor.bluez` by default (no local
      override needed), and its bundled
      `autoswitch-bluetooth-profile.lua` auto-selects the A2DP sink
      profile for playback. Settings > Bluetooth's pairing flow
      (`btinputd`'s `ListDevices`/`Pair`/`Connect`, see
      `btinputd/src/api.rs`) is generic BlueZ device handling, not
      filtered to game controllers (`device_is_unpaired_controller()`
      and friends are used only for the *auto-reconnect* convenience
      path, not to hide other device classes from the list) - so
      pairing a headset works the same way as pairing a controller. And
      the QAM's new Output row (`volume_manager::list_sinks()`) reads
      whatever `pactl list sinks` reports with no BT-specific code, so
      a `bluez_output.*` sink should appear and be selectable the same
      as any other once one exists. What's unverified: that a real
      device actually completes pairing through this flow, that a
      `bluez_output.*` sink actually appears once connected, and that
      audio is actually audible through it.

## Wake/suspend

- [ ] Suspend (power button / QAM, once wired) and resume - confirm the
      compositor's Wayland socket, the shell's gamepad grab, and
      `gamepadd`'s D-Bus registration all survive or cleanly
      re-establish. `gamepadd` in particular has never been
      through a suspend/resume cycle - RAPL zones and MSR access have
      both been known (on other projects) to need re-initialization
      after a deep sleep on some hardware.

## Controller reconnection

- [ ] Xbox, PS5 (DualSense), and Steam Controller each: pair, suspend/
      resume or physically disconnect and reconnect, and confirm
      `gamepad.rs`'s hotplug handling and `btinputd`'s reconnect logic
      both still work with `gamepadd` now also running as a third
      background daemon alongside `btinputd` - nothing in this change is
      expected to interact with controller input at all, but that
      expectation itself has not been checked live.
