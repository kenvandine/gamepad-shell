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
