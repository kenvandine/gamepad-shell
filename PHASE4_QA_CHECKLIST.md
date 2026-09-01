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

## TDP control (gamepad-powerd)

- [ ] On real Intel hardware: confirm `gamepad-shell:rapl-control` is
      connected (`snap connections gamepad-shell`), then confirm the TDP
      stepper in Settings > Performance and the QAM's Performance tab
      both move `/sys/class/powercap/intel-rapl:0/constraint_0_power_limit_uw`
      by the expected amount, clamped to whatever `constraint_0_min_power_uw`/
      `constraint_0_max_power_uw` (or `powerd`'s 5-45W fallback) actually
      allows.
- [ ] On real AMD hardware: confirm `ryzenadj` actually builds and stages
      correctly (`snap/snapcraft.yaml`'s `ryzenadj` part - flagged in its
      own comment as the least-verified part of this entire change),
      confirm `gamepad-shell:msr-control` is connected, and confirm a
      `SetTdpWatts` call actually changes real power draw (a power meter
      or `ryzenadj -i`'s own STAPM readback, cross-checked against what
      was requested). **Do this cautiously and incrementally** - start
      near the daemon's default clamp (7-25W, see `powerd/src/
      ryzenadj.rs`) rather than pushing straight to either bound, since
      that backend has no kernel/firmware backstop of its own.
- [ ] Confirm `gamepad-powerd` actually starts and reaches `Available:
      true` on both vendors (`journalctl -u snap.gamepad-shell.powerd`,
      or the classic .deb's `systemctl status gamepad-powerd`) - and that
      it reports `Available: false` cleanly (not a crash) on any other
      CPU.
- [ ] Confirm the D-Bus policy files
      (`/etc/dbus-1/system.d/com.ubuntu.Gamepad.Power.conf`) actually
      land and that `gamepad-powerd` can `RequestName` successfully on a
      fresh first boot, not just a warm one - this is exactly the kind
      of ordering race `com.ubuntu.Gamepad.BtInput.conf` already needed
      a retry loop for.

## Brightness control (backlight_manager.rs)

- [ ] Confirm `gamepad-shell:backlight-control` is connected and that the
      QAM's brightness stepper actually changes screen brightness, not
      just the label text (a failed sysfs write that `backlight_manager.rs`
      silently swallows would look identical from the UI alone).
- [ ] Confirm the panel never goes fully dark from the minimum step - the
      5% floor in `backlight_manager.rs`'s `MIN_PERCENT` is meant to
      guarantee this, but has not been checked against a real panel's
      actual minimum-brightness visibility.

## Wake/suspend

- [ ] Suspend (power button / QAM, once wired) and resume - confirm the
      compositor's Wayland socket, the shell's gamepad grab, and
      `gamepad-powerd`'s D-Bus registration all survive or cleanly
      re-establish. `gamepad-powerd` in particular has never been
      through a suspend/resume cycle - RAPL zones and MSR access have
      both been known (on other projects) to need re-initialization
      after a deep sleep on some hardware.

## Controller reconnection

- [ ] Xbox, PS5 (DualSense), and Steam Controller each: pair, suspend/
      resume or physically disconnect and reconnect, and confirm
      `gamepad.rs`'s hotplug handling and `btinputd`'s reconnect logic
      both still work with `gamepad-powerd` now also running as a third
      background daemon alongside `btinputd` - nothing in this change is
      expected to interact with controller input at all, but that
      expectation itself has not been checked live.
