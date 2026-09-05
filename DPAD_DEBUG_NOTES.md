# D-pad / QAM debugging session notes — 2026-09-01

Picking this back up tomorrow. This file captures everything found and
tried tonight so the next session doesn't have to re-derive it.

## Original ask

User reported the QAM's Guide+A chord wasn't opening. While debugging
that, found the "Guide" button they'd been pressing actually sends
`KEY_TAB` via a separate keyboard-emulation interface, not `BTN_MODE` -
a real, separate device on the MSI Claw's USB descriptor. That thread
is still open (never identified which physical button is the real
Guide/`BTN_MODE` one - see "Unresolved: which physical button is
Guide" below).

While chasing that, testing surfaced a much bigger, still-unresolved
issue:

## Current symptom (as of last test tonight)

- **Launcher (Home screen)**: d-pad does nothing at all - no visible
  focus movement, confirmed both with and without touching the stick
  first.
- **Launcher**: left stick moves a pointer fine; A activates whatever
  the pointer is hovering (works reliably to launch apps, e.g.
  gamepad-2048).
- **In-game (gamepad-2048)**: d-pad moves tiles fine. A also works
  in-game (confirmed once, to click an in-game button after hovering
  the pointer over it with the stick).
- Net: **d-pad specifically is dead in the shell's own launcher UI,
  every other input (stick, A) works fine there, and d-pad itself
  works fine once a game owns the screen.** This points at
  `navigate()`/GTK focus handling in `shell/src/main.rs`, not the
  gamepad-reading layer.

## Real bug found and partially fixed: FF busy-loop

Independent discovery, real and confirmed via raw kernel-level
capture and in-process tracing: **the MSI Claw's built-in controller
can get stuck endlessly re-delivering one stale
`ForceFeedback`/`Synchronization` event pair** (identical timestamp,
hundreds/thousands of times in a row) on every `poll()` wakeup. No
crash, no disconnect logged in `dmesg`, no error - the device just
looks perpetually "readable" with garbage. This was severe enough at
one point to make the *entire* controller (d-pad, buttons, stick, both
extra buttons) look completely dead - survived a warm reboot and a
full power-off/power-on cycle, which is what looked like a hardware
fault before this was found.

Confirmed via:
- A tiny throwaway diagnostic binary (`evdump`/`evdump2`/`evdump3`,
  not committed - built with `evdev::Device::open()` + nonblocking +
  a loop over `fetch_events()`) reading `/dev/input` directly,
  bypassing the shell entirely.
- Inline `tracing::info!` on every `EventSummary` gamepad.rs's own
  reading loop saw (temporarily added, since removed - see "Cleanup
  still needed" below).

Fixes applied so far (both committed... actually **not yet committed,
see note in "State of the working tree" below**):

1. `shell/src/gamepad.rs`: `clear_stuck_ff_effects()` - calls
   `EVIOCRMFF` (redefined locally via `nix::ioctl_write_int!`, since
   evdev's own `sys` module isn't `pub`) for every FF effect slot on
   the device, right after opening it in `try_open_device()`. This
   *did* stop the spam immediately after the shell's own (re)start -
   confirmed via journal capture (0 DIAG lines vs. hundreds before).
2. **But the spam came back later in the same session** - confirmed
   via a second capture a few minutes later showing 2700+ lines of
   the same garbage again, after the user had gone launcher → game →
   launcher. Best theory: gamepad-2048 (or whatever it uses for
   native controller support) also opens the device, likely
   read-write, and re-triggers whatever kernel/driver condition
   causes this - the one-time cleanup at gamepad-shell's own open
   time doesn't prevent that.
3. Added a defensive throttle as a backstop:
   `DeviceState::garbage_streak`/`quiet_cycles`/`quiet_until` +
   `record_batch()`/`is_quiet()` in `gamepad.rs`. If 5 consecutive
   `fetch_events()` batches from one device contain nothing but
   non-`Key`/`AbsoluteAxis` noise, that device's fd is excluded from
   the `poll()` set for a cooldown (200ms, doubling up to 2s cap) so
   the busy-loop can't monopolize the reading thread and starve real
   input on other devices. This is a mitigation, not a root-cause fix
   - it stops the *symptom* (starvation) but doesn't stop the kernel
   from producing the garbage in the first place.

**Tried and reverted**: opening the device read-only instead of
read-write (`open_readonly()`) - theory was that a read-write open
engages the kernel's FF subsystem unnecessarily. Confirmed this did
**not** stop the spam on its own (still hundreds of identical
FF/SYN lines with the read-only open in place), so reverted back to
the normal `Device::open()` (read-write) + explicit
`clear_stuck_ff_effects()` instead.

## The still-open mystery

After all of the above, in the **very last test tonight**, checked the
journal for the current process (revision x23, PID 13198) and found:

- **No FF/SYN spam at all** (0 lines) - so the busy-loop was not
  occurring this time.
- **No throttle warning fired** either (`"gamepad device stuck
  delivering only FF/sync noise"` never logged) - consistent with no
  spam.
- **No `navigate()` trace fired either** (`shell/src/main.rs`'s
  `navigate()` has an unconditional `tracing::info!` at its very top -
  see "State of the working tree" below) - meaning either the d-pad
  press never produced a real button event this time, or it never
  reached `handle_gamepad_event`'s dispatch, or (most likely,
  honestly) a **timing/coordination gap**: the user's press didn't
  land inside the specific journal window checked. This exact
  coordination problem (remote async chat, capture window vs. actual
  keypress timing) came up repeatedly all session and was never fully
  ruled out as a contributor to some of the "nothing happened" reports.

So as of stopping tonight: **the FF busy-loop is a real, confirmed,
partially-fixed bug, but it's not proven to be the (sole) explanation
for the launcher's d-pad problem specifically.** The two may be
mostly-unrelated: the busy-loop explains the total-silence episodes;
the launcher-only d-pad dead zone (which persisted even in clean,
spam-free tests) looks more like a `navigate()`/GTK-focus bug in
`main.rs`.

## Next steps for tomorrow

1. **Get a clean, low-coordination-risk repro.** The back-and-forth
   "press now / let me check the log 30 seconds later" pattern
   introduced a lot of ambiguous negative results tonight. Better:
   have the user run `journalctl -f` (or the equivalent through their
   own terminal, not relayed through this chat) themselves while
   pressing buttons, so there's no round-trip lag between the press
   and seeing the result.
2. **Re-add lightweight raw-event tracing** in `gamepad.rs`'s
   `handle_device_readable()` (a one-line `tracing::info!` per
   `EventSummary`, same as what was used tonight, since removed) to
   directly confirm whether d-pad presses in the launcher produce
   *any* kernel-level event at all, with a clean, low-ambiguity test.
3. **If real Key/AbsoluteAxis-HAT events ARE confirmed reaching
   `handle_device_readable()`** but `navigate()` still doesn't visibly
   move anything: instrument `navigate()`'s actual focus-widget
   read (`gtk::prelude::GtkWindowExt::focus(&state.overlay_window)`)
   properly this time - this exact trace was added and removed once
   tonight without ever getting a clean data point back. Specifically
   check what `focus_now.type_().name()` reports right when d-pad is
   pressed in the launcher with nothing else touched first.
4. **Check `state.app_grid.child_focus(direction)`'s actual return
   value** (`navigate()`'s fallback at the end, `shell/src/main.rs`
   ~line 1196) - it's currently called and its `bool` result ignored.
   If it's returning `false` (meaning GTK itself thinks there's
   nothing to focus), that would explain everything without needing
   to look at Mir/compositor focus at all.
5. Confirm whether `show_overlay()`'s existing `focus_first_app()`
   call (already wired for `View::Home`, `shell/src/main.rs` around
   line 1622) is actually running/succeeding on a fresh Home show -
   add a one-line trace there too if step 3/4 doesn't explain it.
6. Separately, still unresolved: **which physical button on the Claw
   is the real Guide/`BTN_MODE`** - the one tested tonight
   (`KEY_TAB` via the keyboard-emulation interface) is not it. The
   Claw has at least one more extra button near it worth trying
   (user mentioned "the top left button" also opened the switcher at
   one point - never followed up on what that one sends).

## State of the working tree (uncommitted!)

As of stopping, `shell/src/main.rs` still has diagnostic
`tracing::info!("DIAG ...")` calls left in from tonight's debugging,
**not yet cleaned up**:
- `handle_gamepad_event()`: logs every raw `GamepadEvent::Button`
  (`"DIAG raw button event"`).
- `navigate()`: logs direction + current view + focus widget name on
  every call (`"DIAG navigate"`).
- `activate_focused()`: same idea (`"DIAG activate_focused"`).
- `toggle_qam()`: logs its own state and which branch it takes
  (`"DIAG toggle_qam"`).
- `handle_guide_button()`: logs press/release and each internal branch
  taken (`"DIAG handle_guide_button"` and friends).
- `View` gained a `#[derive(Debug)]` to support the above.

These are genuinely useful for tomorrow (see "Next steps" #1-3 above)
- **left in place on purpose**, not accidentally forgotten. Search for
  `"DIAG "` in `shell/src/main.rs` to find/strip them all once this is
  actually resolved.

`shell/src/gamepad.rs` changes are the real fixes (FF cleanup +
throttle) and read cleanly - no leftover diagnostic tracing there (the
earlier `"DIAG raw evdev summary"` line was removed when the throttle
logic was added, since `record_batch()` needed to run on every batch
anyway).

**None of tonight's `main.rs`/`gamepad.rs` changes are committed to
git yet.** `git status`/`git diff` will show all of it. Worth a real
look before committing - the diagnostic tracing especially should
probably be gated or removed before this ever ships, but is left as-is
for tomorrow's continued live debugging.

## 2026-09-03: focus-priming fix + a likely explanation for the "it started working" reports

New user report, gathered with a clean head (no FF-busy-loop symptoms
this time): on a cold boot, d-pad does nothing in the Home launcher, but
tapping "the button below Guide" on the MSI Claw makes the launcher
*appear* to gain d-pad focus - Left/Right moves between "items" - but A
never activates anything, and Up never reaches the top bar (Settings/
Power).

That specific combination (Left/Right works, Up/Down and A don't) is not
Home grid behavior at all - it is `navigate()`'s `View::Switcher` early
return (`shell/src/main.rs`'s `navigate()`, the first `if` in the
function): in the Switcher, only Left/Right are wired
(`step_switcher()`), Up/Down do nothing, and `activate_switcher_selection()`
only does anything if a real running app is selected. So the "button
below Guide" is very likely triggering the Switcher (`step_switcher()`
via `"switcher-next"`/`"switcher-prev"` IPC, or a Guide-hold), not
actually fixing Home's own d-pad focus - the user was navigating the
Switcher the whole time, not the launcher. Worth confirming directly
next time: check `state.view.get()` (or the DIAG tracing) at the moment
d-pad "starts working" - if it reads `Switcher`, this theory is
confirmed and the Home-grid bug is still completely unfixed by that
button press. This may also be the missing piece of "which physical
button is Guide" (see item 6 above): a button that lands you in the
Switcher and responds to Left/Right is consistent with
`compositor/window_manager.cpp`'s Alt+Tab-style keyboard shortcut path
(`switcher-next`/`switcher-prev`/`switcher-commit` over IPC) rather than
the gamepad's own `BTN_MODE` → `PadButton::Guide` path in `gamepad.rs` -
i.e. the Claw's extra button may be emitting a real keyboard combo
picked up by the compositor, not a gamepad button at all.

Separately, actually fixed this session: `show_overlay()`'s proactive
`wake_display()` call (added earlier the same day, see the
`896170e` commit) was still not reliable on a real cold boot.
That call is a single, synchronous pointer-motion send made right after
`present()`/`set_visible(true)` - but those only *request* Mir map the
freshly-created layer-shell surface; Mir acking that is a separate,
async round trip, so the single synthetic motion can still be sent
before there is anything for it to land on. `prime_overlay_focus()`
(new function, called right after `wake_display()` in the same
`!was_visible` branch) turns that one shot into a short retry -
resending the wake pulse and re-attempting `focus_first_app()` every
`OVERLAY_FOCUS_PRIME_INTERVAL` (150ms) for up to
`OVERLAY_FOCUS_PRIME_ATTEMPTS` (10) tries, stopping as soon as real GTK
focus lands in the grid, the view moves off Home (e.g. the Switcher
mystery button above), or the overlay is hidden again. This is a
mitigation for the timing race, not a fix for whatever in Mir requires a
real routed input event before it will let this surface actually behave
(still not root-caused - see "next steps" below).

**Still unverified (no real hardware in this environment to test
against):** whether this retry actually closes the gap on the Claw. Next
session with hardware access should confirm on a real cold boot, with
the DIAG tracing (`"DIAG navigate"`/`"DIAG activate_focused"`) still in
place, that: (1) Home's own d-pad focus now works without touching any
other button first, and (2) if it still doesn't, capture what
`state.view.get()` reads when the "other button" is pressed, to confirm
or rule out the Switcher-confusion theory above.

## 2026-09-03 (later, with live hardware access): root cause found - real Mir keyboard focus, not a GTK/pointer race

Live access to the actual device (SSH, journalctl -f, and raw evdev
capture while the user pressed buttons in real time) finally settled
this. The `prime_overlay_focus()` fix from earlier today (commit
`ec80f47`) did **not** fix the reported symptom - confirmed by
reproducing the exact same "d-pad dead in Home until the button below
Guide is pressed, and even then only Left/Right work, not A or Up"
behavior on a fresh cold boot with that fix installed.

**Hard evidence, in order gathered:**

1. `journalctl` with `_SYSTEMD_USER_UNIT=snap.gamepad-shell.gamepad-shell.service`
   showed **zero** `"DIAG raw button event"` lines across an entire
   boot, even while the user was actively mashing the d-pad and A in
   the Home launcher. That log line fires unconditionally for every
   `GamepadEvent::Button` `handle_gamepad_event()` receives - zero
   means `gamepad.rs`'s own evdev reading never produced a button
   event for these presses at all, not a GTK-focus problem downstream
   of it.
2. Raw kernel-level capture (`sudo cat /dev/input/eventN | wc -c` run
   in parallel across every input device node while the user pressed
   buttons) showed **zero bytes ever on `/dev/input/event8`** - the
   "Micro Star International Xbox360 Controller for Windows" joystick
   interface that `gamepad.rs`'s `try_open_device()` opens and treats
   as "the" controller. All activity landed on `/dev/input/event5` and
   `event6` instead - the same physical device's separate "Xbox360
   Controller for Windows Keyboard"/"...Mouse" HID interfaces, which
   Mir's own `input-hub` already owns as ordinary system
   keyboard/mouse devices (`capabilities={keyboard}`/`{pointer}`).
3. Decoding the raw captured bytes from `event5` (24-byte
   `struct input_event` records: `<qqHHi` sec/usec/type/code/value)
   showed literal `EV_KEY` events with `code=105/106/108` - i.e.
   `KEY_LEFT`/`KEY_RIGHT`/`KEY_DOWN`. **This controller's d-pad sends
   real keyboard arrow-key scancodes, not `BTN_DPAD_*`/`ABS_HAT0X/Y`
   on the joystick interface.**

So the whole premise behind `gamepad.rs` treating d-pad input as
"read raw evdev, bypass Mir's focus entirely" (see `wake_display()`'s
now-superseded doc comment) is wrong for this hardware/mode: the
physical d-pad's events go through Mir's completely ordinary
Wayland keyboard-focus-dependent path (`on_overlay_key()` in
`shell/src/main.rs`), exactly like a real keyboard would. That path
only works when the overlay's layer-shell surface actually holds real
Mir keyboard focus.

Checking `compositor/window_manager.cpp` explains why it usually
doesn't, on a cold boot specifically: `advise_new_window()` explicitly
calls `tools.select_active_window()` for application windows (line
~179, already fixed once before for an *identical*-shaped bug - Steam
Input not seeing a clean focus transition without it) but does nothing
of the kind for the shell's own layer-shell surfaces (wallpaper,
launcher overlay, OSK) - it just returns. The overlay's own
`KeyboardMode::Exclusive` request (`shell/src/main.rs`, `show_overlay()`)
is a client-side layer-shell protocol ask, not a guarantee, and
evidently isn't enough on its own for the very first surface Mir ever
maps. `handle_global_event()`'s own doc comment already half-documents
this design gap: "on a handheld a fullscreen app always has focus" -
true once a game is running, but nothing has ever explicitly given the
shell overlay real focus either, so with no application window yet
(fresh boot, Home only) real keyboard focus is left to whatever Mir's
default/last-known policy happens to be. Alt-Tab (the "button below
Guide" mystery button - matches `handle_global_event()`'s
`XKB_KEY_Tab`/`Alt` handling exactly) is the one thing in this
codebase that already does an *explicit* Mir focus change, which is
why pressing it appears to "fix" d-pad navigation - it's actually
just the first time anything ever gave the overlay real focus, and
only Left/Right of that navigation is real Home-grid behavior working
correctly; the rest (A, Up not working) is because that focus grant
lands while `state.view` is `Switcher`, not `Home` (opening the
Switcher is what Alt-Tab does), so Home's own d-pad focus is still
never actually exercised by this workaround.

**Fix applied and confirmed live**: added an explicit
`tools.select_active_window(window_info.window())` call in
`advise_new_window()` for the `!is_application_window` branch (shell
surfaces), mirroring the existing application-window fix immediately
below it for the same reason. Verified on a real cold boot (rev x4,
compositor actually recompiled - the first attempt at x3 silently
reused a cached, unfixed `compositor` part; `snapcraft clean
compositor` before rebuilding was required to pick the source change
up): **Home's own d-pad now works immediately on a fresh boot,
Up/Down/Left/Right and A, with no need to touch Alt-Tab/the mystery
button first.**

Also confirmed, and worth remembering for next time this comes up: the
controller was in the Claw's own **"Desktop Mode"** (a real MSI
firmware feature, normally toggled via MSI Center on Windows) for this
entire debugging arc, not "Gamepad/XInput Mode" - explaining the
KEY_LEFT/RIGHT/DOWN and BTN_LEFT/RIGHT scancodes directly (Desktop
Mode's whole purpose is exactly this: report d-pad as arrow keys and
A/B as mouse clicks, for navigating a desktop OS with no gamepad
support). A reverse-engineered vendor HID command exists to force
Gamepad/XInput Mode (report ID `0x0F`, command byte `0x24`
"switch mode", to `/dev/hidraw0` for this device - see the in-progress
upstream `hid-msi-claw` kernel driver, github.com/SteamFork/hid-msi-claw)
but sending it live on this session temporarily broke stick-as-pointer
input until a reboot reverted it back to Desktop Mode - **not
recommended**: unreliable, reverse-engineered, and unnecessary now
that Desktop Mode works correctly with the focus fix above. No trigger
for an *unwanted* mode change was found this session; the controller
came up in Desktop Mode on every cold boot observed, consistently,
both before and after all of this - it appears to simply be this
unit's persistent firmware-side state (Ubuntu Core has no MSI Center
equivalent to have ever asked it to switch), not something flipping at
random. Decided **not** to pursue bundling InputPlumber/HHD to force
Gamepad Mode - see git log / conversation for the reasoning.

**Left in place, still true and still useful:** the FF busy-loop fix
(`896170e`, `shell/src/gamepad.rs`'s `clear_stuck_ff_effects()` and
`garbage_streak`/`quiet_until` throttle) is a real, separate, correctly
scoped fix - it stops a different failure mode (the whole controller
going deaf after its kernel driver gets stuck re-delivering stale
FF/SYN noise) and should stay. `prime_overlay_focus()` (`ec80f47`) is
probably not doing useful work given the above (it retries a synthetic
*pointer* motion and a GTK-internal `focus_first_app()`, neither of
which is Mir keyboard focus), but is harmless to leave in place unless
it turns out to mask or interfere with the real fix above.

**Still open:** which exact key(s) `A` and the mystery-button-when-not-
Alt-Tab send was not captured this session (the `event6`/mouse-HID
capture came back empty in the run where `A` was pressed) - worth
confirming once the focus fix above is verified, so `on_overlay_key()`
is known to handle every button this controller can actually send
this way, not just the d-pad.

## Earlier in this same session (unrelated, already committed/shipped)

For context, before any of the above, this session also
shipped (all committed, all working, unrelated to the d-pad issue):
audio output sink selection + Airplane Mode, HUD Off/Simple/Detailed
tiers, a Notifications/System State QAM tab, and xe-only GPU clock
scaling in `gamepad-powerd`. See `git log` on `main` for the individual
commits (all from today, 2026-09-01, before this debugging thread
started). Also reverted mid-session: a `toggle_qam()` Switcher-race
fix (commit `d8bf38b`, reverted as `a19cd9b`) that turned out to be
unrelated to the real problem - worth reconsidering once the actual
Guide button is identified, since that fix's own reasoning (about the
380ms hold-timer racing a slow chord press) may still be valid for
whichever button turns out to be the real one.

## 2026-09-04: controller drifted out of Desktop Mode again

Real recurrence of the "wrong mode" failure this file already flagged
as a risk above: this unit came up in a mode other than Desktop Mode
again (previously assumed, per the notes above, to persist reliably
across every cold boot - it does not). Fixed live the same way as last
time - writing the vendor "switch mode" command straight to the
matching hidraw node - but that was a manual, one-off recovery with
nothing to stop it from being needed again after the next drift.

First attempt put this in `shell/src/gamepad.rs` (an
`ensure_msi_claw_desktop_mode()` called at gamepad-thread startup) -
**wrong layer, moved before landing**: `/dev/hidraw*` nodes are
root:root 0600 by default with no uaccess-style udev rule the way
joystick-class `/dev/input/event*` nodes get one (`ID_INPUT_JOYSTICK`
-> `TAG+="uaccess"` in `70-uaccess.rules`, confirmed on a real
machine), and gamepad-shell's own app runs as the logged-in session
user (`daemon-scope: user`), not root - it would hit `EACCES` opening
the node regardless of the snap interface connection below. Adding a
udev rule to fix that would need to ship through
`pc-gamepad-gadget`'s `content:` role, which is provisioning-time-only
(that repo's own `gadget-amd64.yaml` says so explicitly - "content:
placement does not retroactively apply") and so would never reach an
already-provisioned device via a plain snap refresh anyway.

Landed instead as `powerd/src/msi_claw.rs`'s `ensure_desktop_mode()`,
called once at the top of `gamepad-powerd`'s `main()` before the D-Bus
API starts - that daemon already runs as real root (same reason it
needs to for RAPL/MSR access), so neither problem above applies. It
finds every hidraw node this device exposes (scanning
`/sys/class/hidraw/*/device/uevent` for the MSI vendor/Claw product
IDs also used for evdev matching in `shell/src/gamepad.rs` - duplicated
rather than shared, since `powerd` is a standalone cargo package, not
a member of the shell's workspace) and unconditionally resends the
same 8-byte switch-to-Desktop-Mode report used to fix this by hand:
report ID `0x0F`, command byte `0x24` ("switch mode" - the same pair
already confirmed live above), target mode `0x04` ("desktop"). Byte
layout cross-checked against the in-progress `hid-msi-claw` kernel
driver's own `msi_claw_write_cmd()`/`gamepad_mode` enum
(github.com/SteamFork/hid-msi-claw), not just the two bytes this file
had already confirmed live.

Deliberately unconditional rather than trying to read back the
current mode first: that same reference driver's own "read mode"
code path is unused by anything in it (its `msi_claw_read()` is never
actually called, and the write helper the intended read sequence
needs silently ignores the command-type argument meant to select
between "switch" and "read", so the two-step "ask, then GET_REPORT"
dance it looks like it was meant to do never actually happens) - not
proof a bare feature-report GET_REPORT on 0x0F would fail, just that
nothing here exercises or documents one, and guessing at the response
byte layout without hardware to test against felt like the wrong
place to take a risk. Chose to keep resending unconditionally instead
of building that guess.

Worth being precise about what "safe" actually rests on here, since
an earlier draft of this note overstated it: what's confirmed is that
switching the controller *away* from Desktop Mode while it was
actively in use broke stick-as-pointer input until reboot (see the
2026-09-01 section above) - that's a mode *change*, not a resend of
the mode already active. Resending the same target mode the device is
already in has NOT specifically been stress-tested here beyond the
one manual recovery send that started this section; treating it as
safe rests on the inference that a vendor mode-*set* command is
idempotent (set-to-X twice does what set-to-X once does), not on a
repeated-send test actually being run. That inference is reasonable
enough to ship on - it's also functionally what already happens
implicitly on every normal cold boot, since the device already comes
up in Desktop Mode most of the time - but if a future session ever
sees this resend itself cause a glitch (not just fail to fix a
drifted mode), that assumption is the first thing to revisit.

The `hidraw` interface connection this needs (`gamepad-shell:
hidraw-msi-claw` <-> two slots declared in `pc-gamepad-gadget`'s
`gadget/gadget-amd64.yaml`, one per USB product ID - see that repo)
*is* live snapd state, not a provisioning-time file, so it should take
effect on a plain refresh of both snaps, unlike the udev-rule route
above - but this has only been checked by reading snapd's own
interface source, not confirmed against a real `snap connections`
after an actual refresh. Not yet confirmed against a live recurrence
either (this unit has been back in Desktop Mode, via the manual fix,
since this landed). Next time: check `snap connections gamepad-shell |
grep hidraw` first to confirm the connection actually took (manually
`snap connect gamepad-shell:hidraw-msi-claw pc-gamepad:hidraw-msi-claw-a`
/ `-b` if not), then gamepad-powerd's own log (`sent MSI Claw
switch-to-Desktop-Mode command` / `no matching hidraw node was found` /
an AppArmor DENIED for `/dev/hidraw*`) before reaching for a manual
hidraw write.

## 2026-09-04: recurrence on a freshly reimaged device - both open questions above were the answer

A device that had never had the manual fix applied before (freshly
reimaged, not a drifted-after-uptime case like 09-01/09-04 above) came
up with the dpad broken. Following the "next time" checklist just above
found both things it told this session to check, and both were wrong -
not one or the other:

1. `snap connections gamepad-shell | grep hidraw` showed a bare `-` in
   the Slot column, exactly as the checklist predicted. Confirmed
   `gadget.yaml`'s `connections:` section - the only place
   `hidraw-msi-claw` was ever wired up - genuinely never applies on
   this grade: dangerous model (same root cause already documented
   throughout this project for every other gadget connection). Neither
   connect script (`pc-gamepad-gadget`'s `install-device` hook nor
   `gamepad-model`'s injected `gamepad-connect-setup.sh`) had an
   explicit `connect gamepad-shell:hidraw-msi-claw ...` call to cover
   it, unlike every other interface this appliance needs - simply
   missed when this plug was added, not a regression.

2. New, not predicted by the checklist: `gamepad-powerd`'s own journal
   had zero MSI-Claw-related output at all, not even a "no matching
   hidraw node was found" warning - meaning `ensure_desktop_mode()`
   returned at its very first line, `running_on_msi_claw()`, without
   ever reaching the hidraw code the checklist above was written
   around. Root cause: `running_on_msi_claw()` reads
   `/sys/devices/virtual/dmi/id/{sys_vendor,product_name}` through a
   closure that does `.unwrap_or_default()` on the read, so an
   AppArmor `DENIED` looks identical to "these files were empty" -
   confirmed live via `journalctl -b` showing exactly that denial for
   `gamepad-powerd`. Cause: `snap/snapcraft.yaml`'s `powerd:` app only
   plugs `rapl-control`, `msr-control`, `hidraw-msi-claw` - never
   `hardware-observe`, which is what actually grants
   `/sys/devices/virtual/dmi/id/**` read. `gamepad-shell:
   hardware-observe` *was* already connected (confirmed via `snap
   connections gamepad-shell`) - it just doesn't matter, because
   snapcraft's per-app `plugs:` list is what determines which
   connected interfaces make it into a given app's own AppArmor
   profile, and powerd's list never named it. The main `gamepad-shell`
   app plugs `hardware-observe` for unrelated reasons (see that plug's
   own connect() call in both connect scripts), which is almost
   certainly why this was never caught before - it looks connected at
   the snap level.

Fixed on the live device by hand: `snap connect
gamepad-shell:hidraw-msi-claw pc-gamepad:hidraw-msi-claw-a` (and `-b`),
then manually replaying the same 8-byte `SWITCH_TO_DESKTOP_MODE` report
this file already documented, straight to the matching hidraw node.
Fixed at the source for future flashes/refreshes: added
`hardware-observe` to `powerd:`'s `plugs:` list in
`snap/snapcraft.yaml`, added the `connect gamepad-shell:hidraw-msi-claw
pc-gamepad:hidraw-msi-claw-a`/`-b` calls to both connect scripts
(`pc-gamepad-gadget`'s `install-device` hook and `gamepad-model`'s
`inject_gamepad_connect`), and gave `running_on_msi_claw()`'s early
return a `tracing::debug!` line so a DMI-read denial is distinguishable
from genuinely-not-a-Claw the next time this needs debugging, without
resorting to `journalctl` archaeology for AppArmor denials the way this
session had to.

Not yet confirmed: a real reboot/refresh of a device carrying all three
fixes together, only the live device get everything applied by hand.
Next time this recurs (if it does): the earlier checklist's `snap
connections gamepad-shell | grep hidraw` and `journalctl` checks are
still the right first move, but now also worth checking whether the
*build* actually picked up the `snap/snapcraft.yaml` plugs: change -
`snap connections gamepad-shell` alone won't show a missing per-app
`plugs:` entry, only `snap run --shell gamepad-shell.powerd -c 'cat
/proc/self/attr/current'` or a fresh AppArmor DENIED in the journal
will.

## 2026-09-04 (later the same day): the fix above worked, and broke something worse

Rebuilt and refreshed the `gamepad-shell` snap (`x1` -> `x2`) with both
fixes from the entry above. Confirmed live via `journalctl` this time:
no DMI `DENIED`, `hidraw` connected, `sent MSI Claw
switch-to-Desktop-Mode command` logged cleanly - the two bugs from the
morning's entry really were the whole story for *that* symptom.

But the user's very next report wasn't "dpad still wrong", it was
worse: **dpad AND stick-as-pointer both completely dead, everywhere**,
right after that refresh - not the narrow "dead in Home only, works
in-game" symptom from 09-01, an actual total loss of controller input
needing a reboot to clear. This is exactly the risk this module's own
doc comment already named and left unverified: "Resending the same
target mode the device is already in has NOT specifically been
stress-tested here ... if a future session ever sees this resend
itself cause a glitch (not just fail to fix a drifted mode), that
assumption is the first thing to revisit." It just happened, for real,
on a real device.

Root cause (inferred, not directly instrumented - no reasonable way to
prove it live without risking the same breakage again on purpose):
`gamepad-powerd` is `daemon: simple`, so `snap refresh
gamepad-shell` restarts it - and restarts the compositor/shell app in
the same snap at close to the same time. On a genuine cold boot,
`ensure_desktop_mode()` runs long before the compositor exists to grab
any evdev node with, so a resend there is genuinely a no-op if the
controller's already in the right mode. On a refresh of an
already-running system, the compositor may have already grabbed the
controller's evdev nodes by the time powerd's resend lands - and
unlike a cold-boot resend, that one seems to reset/re-enumerate the
composite USB device's active HID interfaces (switching modes
necessarily does this, even switching to the mode already active,
since there's no confirmed way to no-op a same-mode switch - see this
module's own read-mode discussion above) out from under whatever file
descriptors the compositor already had open, orphaning them until a
full reboot restarts everything in the right order again.

**Fix applied**: `ensure_desktop_mode()` now reads `/proc/uptime`
(`system_uptime_secs()`) and skips the resend entirely - logging at
debug, not attempting anything - if the system has been up longer than
`COLD_BOOT_UPTIME_THRESHOLD_SECS` (90s, generous headroom above any
real cold-boot startup time observed on this hardware). Confirmed live
`/proc/uptime` is readable with zero extra snap interface needed, even
under strict confinement (`snap run --shell gamepad-shell.powerd -c
'cat /proc/uptime'` succeeded, no AppArmor DENIED anywhere in the
journal for it) - it's part of snapd's unconditional default template,
not gated behind hardware-observe or anything else this app plugs.

This trades away the fixup's ability to correct a controller that
drifts into the wrong mode *while already running* (a snap refresh no
longer resends in that case) for no longer being able to break an
already-working session outright - net safer, since the original
"drifted mode" symptom this whole file is about has only ever been
observed *between* boots (i.e. the controller comes up wrong, not that
it drifts while already correctly running and already in active use),
never mid-session. If a future session ever finds a live drift-while-
running case this new guard is now blocking the fix for, that's the
first assumption to revisit - same spirit as the assumption it just
replaced.

Not yet confirmed: a real `snap refresh` after this landed, to verify
the guard actually prevents the resend (and the breakage) rather than
just prevents it in theory. Next time: watch for `"system has been up
a while ... skipping MSI Claw mode resend"` in `gamepad-powerd`'s log
right after a refresh, and confirm dpad/stick-as-pointer both survive
the refresh without needing a reboot.

## 2026-09-04 (later still): even a clean cold-boot resend broke it - automatic fixup removed, replaced with a chord

The 90s-uptime guard above did not hold up. A device rebuilt with it
still came up with dpad **and** stick-as-pointer completely dead after
a plain reboot - not a `snap refresh` racing the compositor this time,
a genuine cold boot with the resend firing early and cleanly (confirmed
in `journalctl`: `sent MSI Claw switch-to-Desktop-Mode command` logged
right at boot, nothing else running yet). The user's own read on it,
which the rest of this entry bears out: the controller may simply need
a reboot *every* time the switch-mode command is sent at all, cold boot
or not, not just when something else is already using it.

### Settling the "can we read the mode instead" question for good

Asked directly whether reading current mode first (only writing when
actually wrong) was possible. Pulled the real `hid-msi-claw` kernel
driver source (github.com/SteamFork/hid-msi-claw, `hid-msi-claw.c`) to
check properly this time, rather than relying on the earlier session's
inference:

- `msi_claw_write_cmd()` takes an `enum msi_claw_command_type` parameter
  it never actually uses - the parameter has no name at all in the
  function signature (`enum msi_claw_command_type,` with nothing after
  the comma), and the report bytes it builds hardcode
  `MSI_CLAW_COMMAND_TYPE_SWITCH_MODE` regardless of what the caller
  passed. `msi_claw_switch_gamepad_mode()`'s second call, meant to be a
  "read gamepad mode" request, is therefore actually a second *switch*-
  mode write - this reference driver's own read path is genuinely
  broken as shipped, confirming what the original 2026-09-04 morning
  entry above already suspected from reading it once.
- The *real* read mechanism the driver defines, `msi_claw_read()`, uses
  `hid_hw_raw_request(..., HID_FEATURE_REPORT, HID_REQ_GET_REPORT)` - a
  GET_FEATURE control transfer, not an output-report write. It is only
  ever reached through a debug-only sysfs file
  (`debug_read_show`/`dev_attr_debug_read`), never through the mode-
  switch path.

Tested this live rather than trusting the driver source alone: wrote a
tiny standalone static Rust binary (`rustc -C target-feature=+crt-static`,
no cargo/cross toolchain needed, copied over scp and run directly as
root - no snap confinement in the way) that issues the same
`HIDIOCGFEATURE` ioctl `msi_claw_read()` uses, against report IDs
`0x0f` and `0x06` on both of the Claw's `hid-generic`-bound hidraw
nodes. Every combination came back `EPIPE` ("Broken pipe") - a real USB
control-endpoint stall, the device firmware itself refusing the
request, not a bug in the probe.

Confirmed *why* with a second tiny static binary dumping each
interface's raw HID report descriptor (`HIDIOCGRDESCSIZE` +
`HIDIOCGRDESC`, also read-only, also standard hidraw ioctls): report ID
`0x0f` on the hidraw node that *does* accept the switch-mode write is
declared **Output-only** (`91 02` - `Input (Data,Var,Abs)`'s sibling
main-item tag, not `Feature`). There is no Feature-type report
anywhere in either interface's descriptor at all. This is not "the
driver doesn't implement a read" - the hardware's own HID descriptor
has nothing to read. **Reading current mode is not possible on this
controller by any standard HID mechanism**, confirmed at the protocol
level, not inferred from an incomplete driver.

(The 63-byte Input report at ID `0x10`, also on the vendor-specific
interface, is the only other candidate - unsolicited telemetry rather
than a queryable Feature report, undecoded, and decoding it would need
exactly the kind of live switch-and-diff experiment this whole entry
is trying to avoid triggering more of. Left alone.)

### Decision: no more automatic fixup, a deliberate chord instead

With reading ruled out and two separate live incidents of the
*automatic* write itself causing worse breakage than the drift it was
meant to fix, kept weighing "when should this auto-resend fire" was no
longer the right question - a proposal to keep some form of it (auto-
fix-then-auto-reboot on every cold boot, doubling every boot's time
forever) was raised and explicitly rejected in favor of something that
only ever runs when a person deliberately asks for it.

Landed: `gamepad-powerd`'s `msi_claw::ensure_desktop_mode()` and its
call from `main()` are gone entirely - `send_switch_to_desktop_mode()`
(the renamed, DMI-check-free, uptime-guard-free hidraw-write loop) is
now reachable only from a new `FixControllerMode` D-Bus method
(`powerd/src/api.rs`), which sends the command and then *always*
reboots via `org.freedesktop.login1.Manager.Reboot` (no attempt to
infer whether the reboot was actually needed - there is no signal
available to base that on, see above). That method is in turn only
ever called from a new chord in the shell itself
(`shell/src/main.rs`'s `track_controller_fix_chord()`/
`trigger_controller_fix()`): **L1+L2+R1+R2 held together for 20
seconds, only while nothing but the shell's own launcher is on screen
(`!apps_running`), and only on `PadKind::MsiClaw`**. Chosen specifically
because it stays reachable even with dpad and stick-as-pointer
completely dead: L1/R1 (`BTN_TL`/`BTN_TR`) and the two trigger axes
(`ABS_Z`/`ABS_RZ`, newly read in `gamepad.rs` for this - previously
unread by this codebase entirely) all arrive through the joystick's own
evdev node (`xpad`-driven, no hidraw at all - a completely separate
kernel driver from the two `hid-generic`-bound interfaces that mediate
Desktop Mode's keyboard/mouse emulation and the vendor command
channel), so a stuck dpad/pointer should not - as far as this session's
own reasoning goes, not yet stress-tested against a real stuck
recurrence - also take the shoulder buttons/triggers down with it.

20 seconds specifically so it cannot plausibly be an accidental hold
(`GUIDE_HOLD` above is 380ms, by contrast, for a chord meant to be
reachable quickly and on purpose); the visible feedback while holding
reuses the existing "Starting…" launch-banner *widgets* directly
(label/spinner), not `show_launch_banner()` itself, since that
function's own text wrapping and `watch_pending_launch()` window-
watchdog are both wrong for "the whole machine is about to reboot."

Not yet confirmed live: a real chord-triggered fix + reboot end to end
on real hardware (this landed as source only - see the corresponding
commits). Next time this needs debugging: `journalctl` for
`gamepad-powerd`'s `"FixControllerMode requested"` / `"sent MSI Claw
switch-to-Desktop-Mode command"` / `"logind Reboot call failed"` lines,
and confirm `snap connections gamepad-shell | grep hidraw` and the new
`shutdown` plug (added to `powerd`'s own `plugs:` list in
`snap/snapcraft.yaml`, needed for the `Reboot` D-Bus call - see that
plug's own comment for why `hardware-observe` was removed from the same
app at the same time, now that nothing in it reads DMI any more) both
actually took effect on whatever build is running.

## 2026-09-04 (evening): the chord's own fallback assumption failed too - the whole controller went deaf, not just dpad/pointer

Confirmed live, on the rev-x3 build carrying everything above: the chord
did not work. Not "wrong bytes" or "timer logic bug" - the shell never
saw a single button event at all while the chord was being held.

Debugged this properly rather than guessing at the shell-side logic
first, since the earlier sessions on this file had already been burned
more than once by assuming a Linux-side bug when the real cause was
somewhere else entirely:

1. `journalctl -f` while the user held L1+L2+R1+R2 for several seconds:
   zero `"DIAG raw button event"` lines (that log line fires
   unconditionally for every single `GamepadEvent::Button`, in
   `handle_gamepad_event()` - see main.rs). Not a chord-detection bug -
   the shell was never even told about a button press to detect a
   chord out of.
2. Went one layer lower: `sudo cat /dev/input/event12 | od -A x -t x1z`
   (the joystick node itself, bypassing gamepad-shell's own process
   entirely) for a full 20 seconds while the user pressed buttons. Zero
   bytes. The **kernel** is not receiving anything from this device
   right now, on any button, on the interface the whole chord design
   was betting would stay alive.

This directly disproves the assumption `track_controller_fix_chord()`'s
own doc comment made explicit: that L1/R1/triggers would keep working
through the joystick's separate (non-hidraw, `xpad`-driven) evdev
interface even when the dpad/pointer's own HID interfaces are the ones
stuck. That assumption held for the *original* 09-01 diagnosis (dpad
dead in Home, everything else fine) - it does not hold for whatever
state this unit is actually in after everything this file documents:
here, the controller was accepting the switch-mode write at the USB
control-transfer level (`hidraw3` again, no I/O error) while producing
zero HID input reports on *any* interface. That looks like the
controller's own firmware being genuinely wedged, not a Linux input-
subsystem or gamepad-shell problem at all - a warm OS reboot does not
necessarily power-cycle a handheld's internal controller MCU the way a
real power-off might, which is consistent with "rebooting didn't fix
it" being reported more than once now. Told the user to try a full
power-off/power-on rather than another reboot; not yet confirmed
whether that recovers it.

**Consequence for the chord's own design**: it is not, and cannot be, a
complete answer. It only ever helps the case where *something* on the
controller still reports input - if the whole thing goes deaf the way
it did this evening, no amount of clever evdev-side chord detection can
reach it, because there is nothing left for evdev to detect. Worth
being honest about this rather than pretending 20 seconds of shoulder
buttons is a universal fix: it covers a real, previously-diagnosed
failure mode (09-01) and may or may not cover whatever tonight's is.

### Added: `gamepad-shell.msi-mode-reset`, an SSH-reachable escape hatch

Per the user's own request once the chord's gap became clear: added a
second binary to the `powerd/` package
(`powerd/src/bin/msi-mode-reset.rs`, exposed as the
`msi-mode-reset:` app in `snap/snapcraft.yaml`) that calls the exact
same `msi_claw::send_switch_to_desktop_mode()` `FixControllerMode`
already uses, but reachable directly as `sudo snap run
gamepad-shell.msi-mode-reset` - no chord, no D-Bus, no dependency on
the controller sending anything at all, since the only thing it needs
working is SSH.

Required promoting `msi_claw` from a private `mod` inside
`powerd/src/main.rs` to a real `powerd/src/lib.rs` module
(`gamepad_powerd::msi_claw`) - a second `src/bin/*.rs` binary in the
same Cargo package cannot see another binary's own private modules,
only the package's shared library target, if it has one. `api.rs`'s one
call site updated from `crate::msi_claw::...` to
`gamepad_powerd::msi_claw::...` accordingly; behavior unchanged, purely
a visibility refactor. `snap/snapcraft.yaml`'s existing `cargo build
--release --manifest-path powerd/Cargo.toml` line already builds both
binaries with no changes needed there (cargo builds every `[[bin]]`/
`src/bin/*.rs` target in a package by default) - only a second
`install -D` line was needed to stage the new binary.

Deliberately does **not** reboot on its own, unlike `FixControllerMode`
- a person already at an SSH prompt can see the outcome for themselves
and `sudo reboot` (or not) as they judge, unlike the chord's own case
(someone stuck holding a controller with genuinely no other feedback
channel). Uses the same `hidraw-msi-claw` plug already connected
snap-wide for `powerd` - no new `snap connect` needed in either connect
script, same lesson as `hardware-observe` two entries above but in the
opposite direction (reusing an existing snap-level connection rather
than needing a new one).

Not yet confirmed live against tonight's actual dead-controller
incident (this landed as source only, same as the chord itself - see
the corresponding commit). Next time: `sudo snap run
gamepad-shell.msi-mode-reset`, watch its own stderr output directly
(it installs a plain `tracing_subscriber::fmt` layer, not
journald-via-init_logging() the way the daemon does, since this always
runs at an interactive terminal) rather than reaching for `journalctl`
first.

## 2026-09-04 (night): retracted the "hardware is bricked" theory - it was never dead, and the report was the wrong size the whole time

Two corrections to the entries above, both from the user directly:

1. **The controller was never actually broken.** It has worked in-game,
   every single time, throughout this entire file's history - the
   "zero bytes, even after a full power-off" finding a few entries up
   was real (confirmed again live: sending the switch-mode command
   *live*, no reboot, immediately breaks input everywhere, games
   included, until reboot - this is the exact live-switch risk this
   file warned about as far back as 09-01), but it was never evidence
   of dead hardware. It was evidence that this session's tests kept
   landing in the "just switched live, not yet rebooted" state, which
   looks identical to a dead controller until the reboot that always
   was the fix. Retracted the RMA/power-off-doesn't-help conclusion
   entirely - it was a misread of a real but different phenomenon.

2. **The report has been the wrong size this whole file.** Prompted by
   the user relaying that HHD (Handheld Daemon,
   github.com/hhd-dev/hhd) supports this device and switches its mode
   live. Fetched HHD's actual MSI Claw driver
   (`src/hhd/device/claw/base.py`) rather than taking that at face
   value, and found two things:
   - `CLAW_SET_DESKTOP = bytes([0x0F, 0x00, 0x00, 0x3C, 0x24, 0x04, 0x00])`
     - 7 bytes, matching this module's own bytes exactly except for
     one extra trailing `0x00` this file's version had.
   - Every command HHD sends gets padded to a full 64 bytes before the
     write: `self.dev.write(cmd + bytes([0x00] * (64 - len(cmd))))`.
     This module has sent a plain 8-byte (now known to be 7 meaningful
     bytes) write, unpadded, for its entire history - and this
     device's own HID report descriptor (dumped live earlier this same
     file, via HIDIOCGRDESC) declares report ID `0x0f` as a 63-byte
     Output report - 64 bytes total including the leading report-ID
     byte. Every switch-mode write this project has ever sent has been
     a short, malformed report against a 64-byte field.

   This is a much better explanation for the actual observed pattern
   than anything considered so far: a malformed report being silently
   "accepted" (hidraw does not reject a short write) while leaving the
   device in a state that needs a reboot to recover, *inconsistently*
   - exactly what a partially-parsed command would produce, and exactly
   what every session in this file has actually seen, rather than a
   device that is simply broken.

   Fixed: `msi_claw.rs` now sends `SWITCH_TO_DESKTOP_MODE_PREFIX` (the
   corrected 7-byte sequence) zero-padded out to `HID_REPORT_SIZE = 64`
   via `switch_to_desktop_mode_report()`. Added tests confirming the
   report is exactly 64 bytes, zero-padded, and starts with HHD's exact
   prefix. Not yet re-tested live against a real recurrence - the
   session ended here for the night. Next time: if this *still* needs
   a reboot even at the correct size, the size was not the whole
   story, and it's worth trying HHD's own approach of reading back an
   ack (commented out in HHD's own code, `# Receive ack` in `write()` -
   even HHD does not currently rely on it) or matching HHD's own
   spacing (`time.sleep(...)` between commands in its `init` sequence)
   in case timing between commands matters, not just their size.

### On bundling vs. referencing HHD

Asked directly whether to bundle HHD itself into this snap, or just
use its code as a reference. Went with **reference only**, not
bundling, for reasons worth recording so a future session does not
re-litigate this from scratch:

- HHD is a full alternative controller-management daemon (Python,
  builds its own virtual `uinput` device, does RGB, and its `adjustor`
  plugin does TDP control) - installing it alongside gamepad-powerd's
  existing Rust RAPL/ryzenadj backend and gamepad-shell's own
  gamepad.rs would mean two independent processes fighting over the
  same hardware (TDP writes racing each other, two different processes
  each trying to own the controller's mode), not a clean addition.
- It would also be a large new dependency surface (a Python runtime,
  its own hidraw/evdev/uinput libraries) to bring into a strict-
  confinement snap that currently has none of that.
- The specific, valuable thing HHD has that this project didn't - a
  correct, production-tested byte-for-byte protocol - is now captured
  directly in `msi_claw.rs`'s own doc comments and the fix above,
  which is all that was actually needed.

**Worth revisiting later, as a real architectural question, not
today's fix:** HHD's own approach doesn't force the controller into
Desktop Mode at all - `set_controller_mode()` only ever sends XInput
or DInput, and its `controller_loop()` actively watches for the
controller *drifting into* Desktop Mode on its own and switches it
straight back to XInput/DInput live, every time it's detected
(`src/hhd/device/claw/base.py` lines ~578-588). HHD gets keyboard/
mouse-style navigation entirely in software (its own uinput virtual
device + button remapping), never by relying on the physical
controller's own firmware-level Desktop Mode redirection the way this
project's entire Desktop-Mode-dependent architecture does. That is a
fundamentally different, probably more robust design - it sidesteps
every single incident in this file, since none of them exist without
Desktop Mode in the picture - but adopting it here would mean
reworking gamepad.rs's own dpad handling to read the joystick's raw
`ABS_HAT0X/Y` (or DInput's own report layout) directly instead of
depending on keyboard-emulated arrow keys, which is exactly the thing
the 09-01 session originally tried and found does not work in XInput
mode on this hardware (see that entry: "not `BTN_DPAD_*`/`ABS_HAT0X/Y`
the way a plain joystick reports it") - it may work in DInput mode
specifically, which 09-01 never tried. Real potential upside, real
unknowns, not a today problem.

### Confirmed live the same night: the fix actually holds

Sent the corrected 64-byte report by hand (not through the snap - the
size fix hadn't been rebuilt/installed yet, so this was a raw `dd`/
`printf` write matching exactly what `switch_to_desktop_mode_report()`
now builds) to both `hidraw3` and `hidraw4` **live, no reboot** -
deliberately the single most demanding case in this entire file: every
previous live-switch attempt with the old short report broke input
until reboot, no exceptions. Both nodes accepted the write this time
(previously `hidraw4` always rejected the short version with `EPIPE`/
"Broken pipe" - accepting the correctly-sized one too is itself a good
sign the device is actually parsing it now, not just tolerating a
truncated report). Controller kept working, confirmed by the user
immediately after, no reboot needed.

On the strength of that, restored the automatic call
(`gamepad-powerd`'s `main()` calls `send_switch_to_desktop_mode()`
again at every startup, unconditional - see `msi_claw.rs`'s own
top-level doc comment, updated in place rather than re-litigated here).
Deliberately did **not** re-add the cold-boot uptime gate from two
entries back: that gate was compensating for the report-size bug
specifically, and keeping it now would just be unexplained complexity
with no live evidence it is still needed. If a third live incident
happens after this, it means the report size was not the whole
explanation after all, and un-restoring this automatic call is the
first thing to do, not tune the gate again.

Not yet tested: a real `snap refresh` after rebuilding with this fix
(the scenario that produced the *first* live incident two entries back,
racing the compositor's own startup) and a resend while an actual game
has the controller open (only "just the launcher" and "nothing, cold
boot" have been tried). Both are more demanding than tonight's single
manual test in different ways worth checking before trusting this
completely.

### Reverted within the hour: a third live incident, plain reboot this time

The untested cases flagged just above didn't even get the chance to be
the ones that failed. A **plain reboot** - no `snap refresh`, no live
resend, nothing else in flight - came up with the controller dead
again. Recovered by running `sudo gamepad-shell.msi-mode-reset` by
hand, which worked immediately (log confirms the by-now-familiar
pattern: `hidraw4` rejects with `EPIPE`, `hidraw3` accepts).

This is a third distinct failure mode across three different
automation strategies now: unconditional-every-startup broke on a
`snap refresh` race, cold-boot-gated broke on a clean cold boot, and
now unconditional-again (with the report-size fix) broke on a plain
reboot with nothing else happening at all. The report-size fix is not
retracted - it demonstrably helped the specific live, already-in-use
case tested a section above, a real result, not nothing - but it is
now clearly not sufficient on its own to make *automatic* resending
safe. Something else about *this specific moment* (early in a fresh
boot, apparently) is still capable of going wrong in a way tonight's
one successful manual test never exercised.

Reverted the automatic call in `main.rs` back out. `msi_claw.rs`'s own
top-level doc comment now carries the full three-incident history in
one place rather than spread across entries, specifically so a future
session sees the whole track record before trying a fourth automation
strategy. Current state, and the one to leave alone until there is a
real theory for *why* boot-time resends keep finding new ways to fail:
manual-only, via the shell's chord or `gamepad-shell.msi-mode-reset`.

Genuinely open question for next time, not guessed at here: what is
different about "freshly booted, gamepad-powerd's very first
`send_switch_to_desktop_mode()` call this boot" that a manual call
later in the same boot (working reliably every time it's been tried
tonight) does not share? Kernel module load ordering? The controller's
own firmware not being fully initialized yet at the point
`gamepad-powerd` happens to start? Worth instrumenting with a real
timestamp/uptime log line before the next automation attempt, not
just re-trying the same unconditional call a fourth time.

## Continuous MSI Claw Desktop-Mode drift detection (planned, then implemented)

Asked directly whether to bundle HHD itself into this snap and let it
own the fix, given HHD supports this device and switches its mode live.
Researched HHD's actual architecture (its `pyproject.toml`, `__main__.py`,
`src/hhd/device/claw/base.py`, its `adjustor` TDP/RGB plugin, and its
own uinput virtual-controller layer) before answering rather than
guessing. **Decision: don't bundle it** - same conclusion this file
already recorded once before, re-confirmed with more evidence this time:
the target device has zero Python anywhere in its runtime image today
(confirmed repeatedly, live, elsewhere in this project's own gadget/
model repos - not just a build-environment note), HHD wants its own
`/etc/hhd` config, its own HTTP server, and its own virtual uinput
controller, and none of `gamepad-shell` (evdev/joystick/raw-input) or
`gamepad-powerd` (hidraw-msi-claw) currently plugs `uinput` at all -
adding all of that would create a second process racing
`gamepad-powerd` for ownership of the same hardware, the exact
conflict this file already flagged as the real reason not to bundle,
not a packaging detail. What HHD actually has worth taking is not its
code but its *architecture idea*: `controller_loop()` never does a
one-shot resend at process startup at all - it runs continuously in a
background thread for the life of the session, checking for a drift
signal on every iteration and correcting immediately if seen. Ported
that idea to Rust instead, targeting the opposite steady state HHD does
(this project wants Desktop Mode; HHD avoids it entirely, remapping in
its own uinput layer instead - reworking this project's whole input
architecture to match is a separate, bigger, still-deferred question).

**Detection signal, and why it's trustworthy enough to build on**:
`shell/src/gamepad.rs`'s `update_direction()` is the one function every
dpad press/release already funnels through, for every `PadKind`. This
file's own live captures already proved that while the MSI Claw is
correctly in Desktop Mode, this exact path produces *zero* events for a
dpad press - the dpad instead reports as keyboard arrow scancodes on a
completely different HID interface `gamepad.rs` never opens. So a real
`PadButton::Up/Down/Left/Right` reaching this function for a
`PadKind::MsiClaw` device is already anomalous by this project's own
confirmed evidence - no new evdev read, no new device open, just
tagging an already-running, already-audited code path. **Still
unconfirmed**: what this same node reports once genuinely drifted into
Gamepad/XInput mode (inferred from the HID descriptor's `ABS_HAT0X`
capability and standard XInput convention, never directly captured) -
if a real recurrence is ever caught with the fix disabled and this
signal does *not* fire, that is what needs revisiting, not the rate
limits below.

**Where detection vs. correction live**: detection in `gamepad-shell`
(already has evdev access, already runs this exact path continuously,
no plug changes needed); correction in `gamepad-powerd` (already root,
already holds `hidraw-msi-claw`), reached via a **new method on the
already-declared** `com.ubuntu.Gamepad.Power1` D-Bus interface
(`FixControllerModeLive` - adding a method needs no new snap interface,
since `dbus` covers the whole bus name, not individual methods). This
satisfies "no new snap interfaces at all" while keeping the same
privilege-separation rationale `msi_claw.rs` already documents.

**Why this doesn't repeat incidents 1-3 above**: not tied to process/
daemon startup in any way - can't race a `snap refresh` restart
(incident 1), doesn't care whether the boot was cold (incident 2, which
still failed anyway), and doesn't touch `gamepad-powerd`'s startup path
at all (the actual cause of incident 3 was never identified, so this
deliberately doesn't guess at it again). It reproduces exactly the one
scenario this file's own testing *did* confirm safe: a live resend,
mid-session, no reboot, controller already in active use.

**Caught during design, before it shipped**: the first draft (from a
planning sub-agent) proposed resetting the drift streak counter on
every dpad *release* as well as incrementing it on press. Checked
against the real `update_direction()`: it fires on both press *and*
release, so a press-then-release cycle (completely normal dpad use)
would have gone streak 0->1->0 every single time, making the threshold
practically unreachable. Fixed before implementing: only increment on
press; a separate time-window check (`MSI_DRIFT_SIGNAL_WINDOW`, 30s)
restarts a stale streak instead, and a firing resets it to 0 for a
later independent episode. Extracted the actual streak math into a
pure, free function (`msi_claw_drift_streak_update()`) rather than a
`DeviceState` method, specifically so it could be unit-tested at all -
this file's own convention (confirmed by inspecting the existing FF-
noise throttle, `record_batch()`) is that `DeviceState` methods don't
get direct unit tests, since building one needs a real opened
`evdev::Device`; only free "pure logic" functions do.

**Safety rails, layered deliberately** (modeled explicitly on a
proposal already considered and rejected earlier tonight - auto-fix-
then-auto-reboot on every single cold boot, forever, with no way to
tell an actually-fixed device from one that keeps drifting):
- `gamepad-powerd`'s `FixControllerModeLive` never reboots (unlike the
  chord's `FixControllerMode`) and is rate-limited to once per 5 minutes
  server-side (`MIN_AUTO_FIX_INTERVAL`).
- `gamepad-shell`'s own caller applies an independent 5-minute cooldown
  (`MSI_DRIFT_FIX_MIN_INTERVAL`) plus a hard cap of 2 automatic attempts
  per process lifetime (`MSI_DRIFT_FIX_MAX_ATTEMPTS_PER_SESSION`) -
  after that, it stops trying and logs that the chord or
  `gamepad-shell.msi-mode-reset` are needed instead. A fresh process
  (next refresh or reboot) gets a fresh counter.
- A staged opt-in, `GAMEPAD_MSI_DRIFT_AUTOFIX` (snapcraft.yaml ships it
  `"0"`), gates whether a detection actually requests a fix or only logs
  it - the observe-before-automate step every one of the three earlier
  incidents skipped. Ships disabled; flip to `"1"` only after a clean
  burn-in period (cold boot, `snap refresh`, and an extended in-game
  session, all with zero false-positive log lines) - not yet done as of
  this entry, since this landed as source only tonight.

Implemented: `shell/src/gamepad.rs` (the detector + tests),
`shell/src/main.rs` (`handle_msi_claw_drift_detected()`, the two rate-
limit fields/constants), `shell/src/tdp_manager.rs`
(`fix_controller_mode_live()`), `powerd/src/api.rs`
(`fix_controller_mode_live()`, the daemon-side rate limit),
`powerd/src/msi_claw.rs` (doc comment only - no logic change),
`snap/snapcraft.yaml` (the `GAMEPAD_MSI_DRIFT_AUTOFIX` environment
variable). All compiled, all existing + new unit tests pass. Not yet
built into a snap or run on real hardware - see this entry's own
Phase 1/2/3 rollout plan (observe-only burn-in, then one controlled
live test with the chord/`msi-mode-reset` fallbacks intact, then trust
for unattended use) before flipping the env var on a real device.

## Renamed: `gamepad-powerd` -> `gamepadd`

Housekeeping, not a debugging entry, but recorded here since every entry
above refers to the daemon this section renames by its old name and a
future reader should know that's deliberate, not stale. Asked directly
whether `gamepad-powerd` still only does power-related work, now that
`msi_claw.rs`'s controller-mode fixup lives in it too (it landed there
purely because it needs root for `/dev/hidraw*`, the same reason RAPL/
MSR access needs root - nothing to do with power). It doesn't, so
renamed it to `gamepadd` - a generic system-helper daemon name, not
scoped to any one of the three things it now does (TDP, GPU clock
scaling, MSI Claw HID fixes).

Full rename, including the D-Bus name (`com.ubuntu.Gamepad.Power`/
`Power1` -> `com.ubuntu.Gamepad.Daemon`/`Daemon1`) and the `dbus-power`/
`dbus-power-client` snap interfaces (-> `dbus-gamepadd`/
`dbus-gamepadd-client`) - that string is also a real runtime AppArmor
policy filename (`/etc/dbus-1/system.d/com.ubuntu.Gamepad.Daemon.conf`
now) written by both `pc-gamepad-gadget`'s `install-device` hook and
`gamepad-model`'s `build.sh`, so both needed matching edits, not just
this repo. `PowerApi`/`TdpManagerClient` (the internal struct names on
each side of the API) were deliberately left alone - still accurate
descriptions of what they mostly do, and renaming them added diff
without changing anything externally visible.

Every prior entry in this file that says "gamepad-powerd" is talking
about what is now `gamepadd` - not rewritten, since this file's own
convention throughout has been append-only, never edit history.

## 2026-09-05: target mode changed from Desktop Mode to XInput Mode

A fresh image (both the rename above and the continuous-drift-detector
PR built in) came up with the d-pad completely dead in the shell from
the very first moment on Home - not just after visiting Settings, and
also dead *inside* Settings (no d-pad nav, B didn't back out) - ruling
out every theory from prior entries that assumed a Home-overlay-specific
focus race.

**Root cause, found by disciplined per-interface capture:** the MSI
Claw's built-in controller was, as always, in its firmware "Desktop
Mode". Capturing `/dev/input/event5` ("...Keyboard"), `event6`
("...Mouse"), and the real joystick interface (`js0`) simultaneously
while the user pressed d-pad/A/B showed real `KEY_UP/DOWN/LEFT/RIGHT`
and `BTN_LEFT/RIGHT` events on the first two - the hardware and kernel
were both working correctly - while the joystick interface
`shell/src/gamepad.rs` actually reads produced **zero bytes**, across
three separate well-synchronized capture windows. So the shell's own
input-reading code was never the problem; the events it needed were
simply never being generated on the node it reads, because Desktop Mode
routes real button/d-pad data through the keyboard/mouse interfaces
instead. (Aside, also confirmed this session: pressing A while in this
state moves/clicks wherever the on-screen pointer happens to be sitting
- literally `BTN_LEFT` at the mouse interface's last cursor position,
not anything gamepad-shaped. The user testing in a game and seeing
input "work" was that same keyboard+mouse emulation being consumed by a
game that simply supports keyboard/mouse controls, not evidence the
joystick interface was alive.)

Before accepting that as final, re-verified the compositor's own
Mir-focus fix from the 09-03 entry above (`advise_new_window()` calling
`select_active_window()` for shell layer-shell surfaces) was actually
present and running in the binary under test - it was (built after both
commits that touch it, confirmed via `git log`). Added temporary DIAG
logging on both sides of the Wayland boundary (this call site, and
`on_overlay_key()`) to check directly: the compositor-side log fired
exactly as expected on every fresh Home overlay, while GTK's own
`EventControllerKey` never saw a single key event. So even a from-
source-confirmed fix for the *Home-overlay-focus* problem does not
actually solve the *Desktop-Mode-dependency* problem - `select_active_window()`
does not reliably grant real Wayland keyboard focus to a layer-shell
surface, a genuine Mir/miral-level gap this project does not control
(see `compositor/window_manager.cpp`'s own updated comment on this
call site). That DIAG logging has since been removed from both files -
this project no longer depends on this path for real MSI Claw input.

**The actual fix**: retarget the controller at **XInput Mode** instead
of Desktop Mode entirely, so real button/d-pad data flows through the
one joystick evdev interface `shell/src/gamepad.rs` already fully
supports (`update_direction()`/`button_for_key()`, both already unit-
tested), sidestepping the Wayland-keyboard-focus dependency altogether.
Cross-checked against HHD - Handheld Daemon
(github.com/hhd-dev/hhd, `src/hhd/device/claw/base.py`):
`CLAW_SET_XINPUT` (target byte `0x01`, HHD's own default) vs.
`CLAW_SET_DINPUT` (`0x02`) vs. `CLAW_SET_DESKTOP` (`0x04`, this
project's mistaken target the whole time). Critically, HHD's own evdev
reader applies its Claw-specific `DINPUT_BUTTON_MAP`/`DINPUT_AXIS_MAP`
remapping *only* when reading DInput mode - XInput mode needs no
special per-device mapping at all, the same generic `BTN_SOUTH`/
`ABS_HAT0X/Y` shape a real Xbox controller or DS4 already reports
natively via `xpad`/`hid-sony`. That makes XInput the one target that
generalizes across the MSI Claw, Legion Go S, and plain Xbox/DS4
controllers alike (not independently verified against real Legion Go S
hardware this session - stated in good faith based on it shipping a
native XInput-compatible gamepad mode by default, worth confirming
directly next time one is available), where Desktop Mode was always a
Claw-only detour.

Confirmed live the same night: sent `CLAW_SET_XINPUT` by hand to the
matching hidraw node (one accepted it, the sibling interface gave the
same `EPIPE`/"Broken pipe" this project has seen every time only one of
the two hidraw nodes actually parses a given command), then rebooted -
exactly like every Desktop-Mode switch attempted all project long, the
live resend alone stopped the *old* mode's keyboard/mouse routing
immediately but did not itself bring the joystick interface up; a
reboot was still needed. After reboot, real d-pad/button navigation
worked immediately in the shell, confirmed by the user, with no other
code change in place at the time.

**Follow-up work landed the same session**: `gamepadd/src/msi_claw.rs`
renamed and retargeted throughout (`send_switch_to_desktop_mode()` ->
`send_switch_to_xinput_mode()`, `SWITCH_TO_DESKTOP_MODE_PREFIX` ->
`SWITCH_TO_XINPUT_MODE_PREFIX` with the `0x01` target byte, tests
renamed to match) - every caller (`api.rs`'s `FixControllerMode`/
`fix_controller_mode_live()`, `msi-mode-reset`) updated accordingly.
`shell/src/gamepad.rs`'s continuous drift detector
(`record_msi_claw_drift_signal()`, from the entry two above this one)
is now **disabled** - its signal (a d-pad press reaching
`update_direction()`) was anomalous evidence of drift *away from*
Desktop Mode, which is now backwards: under XInput Mode that same press
is the *expected* behavior on every single press, so left firing it
would spam false detections during completely normal play. Turned into
a documented no-op rather than deleted - the streak-debounce machinery
(`msi_claw_drift_streak_update()` and its unit tests, the
`MSI_DRIFT_*` constants, the `DeviceState` fields) is still valid and
kept (`#[allow(dead_code)]`) for whichever XInput-Mode-appropriate
signal eventually replaces the old one - most likely the *reverse*:
watching for d-pad presses turning up on the Desktop-Mode-only
keyboard/mouse HID interfaces instead, which nothing in this project
currently opens.

**Not yet done, worth flagging for whoever picks this up next**: this
project's controller-mode automation history (three separate failed
attempts to resend a mode-switch command automatically at daemon
startup, see `msi_claw.rs`'s own top-level doc comment) was all written
against Desktop Mode and never revisited for XInput Mode. If this unit
defaults back to Desktop Mode on some future cold boot the way prior
entries in this file describe, there is currently no automatic recovery
- only the chord and `gamepad-shell.msi-mode-reset`, both manual. Worth
watching for over the next several real boots before investing in a
fourth automation attempt.

## 2026-09-05 (later): re-evaluated HHD for other functionality worth porting

Asked directly whether HHD - Handheld Daemon has other functionality
worth building into `gamepadd`, beyond the controller-mode command this
project already ported the idea of. Went through its plugin/device
source (`src/hhd/plugins/`, `src/hhd/device/`, and the separate
`adjustor` package - github.com/hhd-dev/adjustor - that actually owns
TDP/battery/fan, not the confusingly-named `hhd/plugins/power` which
turned out to be dual-boot/swap-subvolume management instead) to get past
guessing from memory.

**Ported this session** (same "port the idea to Rust, don't bundle"
approach as the controller-mode fix - see the plan-mode entry above):

- **Battery charge limit** (`gamepadd/src/battery.rs`) - the standard
  kernel `charge_control_end_threshold` power_supply attribute, ported
  from `adjustor/drivers/battery`. A single sysfs write, no vendor HID
  quirks.
- **`platform_profile`** (`gamepadd/src/platform_profile.rs`) - the
  standard `/sys/firmware/acpi/platform_profile` ABI, ported from the
  idea in `adjustor/core/platform.py`. Deliberately not a fixed Rust enum
  the way `gpu.rs`'s `GpuProfile` is - the kernel's own vocabulary for
  this file was never standardized across devices, so `PlatformProfile`
  exposes whatever `platform_profile_choices` reports and validates
  against that at write time instead.

**Neither is confirmed on real hardware** - checked live on this
project's own MSI Claw test unit: `/sys/class/power_supply/BAT1/` has no
`charge_control_end_threshold`, and `/sys/firmware/acpi/platform_profile`
does not exist at all on this unit's kernel. Both modules' own doc
comments say so plainly, and both follow `gpu.rs`'s existing
`detect() -> Option<Self>` graceful-degradation shape (same
`*_available` D-Bus properties pattern as `gpu_available`) rather than
assuming presence. Both are genuinely more likely to matter on other
target hardware than on this one - `platform_profile` especially is a
mainline ABI several other handheld vendors' drivers (asus-wmi,
ideapad-laptop) already implement, directly relevant if this project
ever runs on a Legion Go S or ROG Ally. Wired into `snap/snapcraft.yaml`
via two new `system-files` plugs
(`battery-charge-control`/`platform-profile-control`), same escape-hatch
pattern as `rapl-control`/`backlight-control` - also carrying the same
"not yet confirmed on a real boot" caveat those two already do.

**Considered and deliberately not pursued this session** - each is a
real, legitimate HHD feature, but represents a bigger scope decision
than "make the built-in controller report correctly for our own UI",
which is what `gamepadd`/`gamepad.rs` have been narrowly about all
session:

- **Back-paddle (M1/M2) remapping and RGB effects** - present on both
  the Claw and Legion Go. Doing this properly means `gamepadd` becoming
  a software remapping layer sitting between hardware and every game,
  not just a controller-mode-and-power daemon. Worth a deliberate yes/no
  from the project owner, not a default add riding on this session's
  momentum.
- **Gyro-to-mouse** - a real, popular feature, but an in-game aiming
  feature, not something `gamepad-shell`'s own launcher UI needs. Same
  scope question as paddle remapping.
- **Legion Go's own mode-switch quirk** - its `readme.md` documents the
  same class of problem just fixed for the Claw (XINPUT/DINPUT/DUAL/FPS
  modes), and the original (non-S) Legion Go additionally has a
  detach/reattach controller state machine on top of that. Unlike the
  Claw fix, there is no first-hand evidence yet that a Legion Go S
  actually needs this - worth confirming on real hardware before
  assuming it does, not assumed from HHD's source alone.

**Out of scope, not close calls**: HHD's dual-boot-Windows helper
(`efibootmgr` boot-entry switching), btrfs swap-subvolume/hibernation
management (`hhd/plugins/power`, despite the name, not TDP), and
Decky-plugin-disabling are all Steam-Deck/dual-boot-specific and do not
apply to a purpose-built Ubuntu Core appliance. HHD's own web UI/
gamescope overlay is likewise moot - `gamepad-shell` already has its own
Settings UI and QAM.
