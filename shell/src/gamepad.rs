// Gamepad Shell - game controller input
//
// Runs its own background thread (see
// `spawn()`) rather than integrating into a GLib main loop directly - the
// GTK4 application wires the returned `Receiver<GamepadEvent>` into its own
// event handling (e.g. via `glib::MainContext` channel adapters).
//
// Copyright (C) 2026 Canonical Ltd.
// SPDX-License-Identifier: GPL-3.0-or-later

use std::collections::{HashMap, HashSet};
use std::os::fd::{AsFd, BorrowedFd, OwnedFd};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use evdev::{AbsInfo, AbsoluteAxisCode, BusType, Device, EventSummary, KeyCode};
use gio::prelude::*;
use inotify::{EventMask, Inotify, WatchMask};
use nix::poll::{poll, PollFd, PollFlags, PollTimeout};

use crate::handheld::{detect_handheld, HandheldKind};

const DEVICE_DIR: &str = "/dev/input";

/// USB/Bluetooth vendor ID Sony ships on every DualShock/DualSense pad,
/// reported identically over both transports. Anything else (Microsoft,
/// unrecognised third parties, ...) is treated as Xbox-style.
const VENDOR_SONY: u16 = 0x054c;

/// MSI Claw built-in gamepad (USB, same vendor/product over both the A1M
/// and the 8 AI+ variants seen in the wild).
const VENDOR_MSI: u16 = 0x0db0;
const PRODUCT_MSI_CLAW_A: u16 = 0x1901;
const PRODUCT_MSI_CLAW_B: u16 = 0x1902;

/// Lenovo Legion Go S built-in gamepad.
const VENDOR_LENOVO: u16 = 0x17ef;
const PRODUCT_LEGION_GOS_A: u16 = 0x6189;
const PRODUCT_LEGION_GOS_B: u16 = 0x6182;

/// A different Legion Go S revision's built-in gamepad reports over USB
/// through an embedded WCH (QinHeng Electronics) MCU instead - vendor/
/// product confirmed live 2026-09-17 (`F_KIND=Xbox` in `DIAG raw key
/// code` logs, traced back to `/proc/bus/input/devices` showing
/// `Vendor=1a86 Product=e310` for the joystick node, none of which
/// matches `VENDOR_LENOVO` above). Because this reports over USB,
/// `try_open_device()`'s `is_external` check would otherwise also block
/// the DMI-based `host_kind` fallback from ever correcting it - adding
/// the exact vendor/product pair here instead resolves `PadKind`
/// directly, without loosening that USB/Bluetooth "don't mislabel a
/// plugged-in pad" guard for every other device.
const VENDOR_WCH: u16 = 0x1a86;
const PRODUCT_LEGION_GOS_WCH: u16 = 0xe310;

/// ASUS ROG Ally / Ally X built-in gamepad.
const VENDOR_ASUS: u16 = 0x0b05;
const PRODUCT_ROG_ALLY: u16 = 0x1abe;
const PRODUCT_ROG_ALLY_B: u16 = 0x1abf;
const PRODUCT_ROG_ALLY_X: u16 = 0x1b4c;

/// Directional auto-repeat, tuned to feel like a console UI rather than a
/// text cursor: deliberate first step, brisk once you are holding it.
const REPEAT_DELAY: Duration = Duration::from_millis(380);
const REPEAT_PERIOD: Duration = Duration::from_millis(110);

/// Fraction of the left stick's half-range that counts as centre for the
/// analog pointer reading (see `axis_analog()`).
const POINTER_DEADZONE: f64 = 0.20;

/// Pointer pump: how often "stick is pushed this far" becomes a cursor
/// move, and how fast full deflection moves it.
const POINTER_TICK: Duration = Duration::from_millis(16);
const POINTER_MAX_PX_PER_TICK: f64 = 18.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PadButton {
    Up,
    Down,
    Left,
    Right,
    A,
    B,
    X,
    Y,
    L1,
    R1,
    /// Left analog trigger, thresholded from `ABS_Z` into a digital
    /// press/release - see `trigger_pressed()`. Only emitted for the
    /// controller-fix chord (`main.rs`'s `track_controller_fix_chord()`);
    /// nothing else in the shell's own navigation currently reacts to it.
    L2,
    /// Right analog trigger, thresholded from `ABS_RZ` - see `L2`.
    R2,
    Start,
    Select,
    Guide,
    StickClick,
}

impl PadButton {
    pub fn as_str(self) -> &'static str {
        match self {
            PadButton::Up => "up",
            PadButton::Down => "down",
            PadButton::Left => "left",
            PadButton::Right => "right",
            PadButton::A => "a",
            PadButton::B => "b",
            PadButton::X => "x",
            PadButton::Y => "y",
            PadButton::L1 => "l1",
            PadButton::R1 => "r1",
            PadButton::L2 => "l2",
            PadButton::R2 => "r2",
            PadButton::Start => "start",
            PadButton::Select => "select",
            PadButton::Guide => "guide",
            PadButton::StickClick => "stick-click",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PadKind {
    Xbox,
    PlayStation,
    /// MSI Claw built-in gamepad — Xbox button layout, Guide shown as "MSI".
    MsiClaw,
    /// Lenovo Legion Go S built-in gamepad — Xbox layout, Guide shown as "Legion".
    LegionGoS,
    /// ASUS ROG Ally / Ally X built-in gamepad — Xbox layout, Guide shown as "Armory".
    RogAlly,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum GamepadEvent {
    Button { button: PadButton, pressed: bool },
    /// Pointer displacement this tick, in pixels - see `POINTER_TICK`.
    StickMotion { dx: f64, dy: f64 },
    DevicesChanged,
    KindChanged,
    /// Hardware volume-up key pressed (e.g. the physical rocker on an MSI
    /// Claw, Legion Go S, or ROG Ally).
    VolumeUp,
    /// Hardware volume-down key pressed.
    VolumeDown,
    /// Hardware mute key pressed.
    VolumeMute,
    /// Hardware power button pressed (KEY_POWER from any input device).
    /// main.rs opens the power dialog in response - same UI as clicking
    /// the top-bar power button, so no separate dialog is needed.
    PowerButton,
    /// Candidate MSI Claw Desktop-Mode drift signal - see
    /// `record_msi_claw_drift_signal()`'s own doc comment for exactly
    /// what this is (and is not) evidence of. Fires at most once per
    /// debounced streak-crossing; `main.rs` owns all further rate-
    /// limiting and the actual decision to request a fix.
    MsiClawDriftDetected,
}

pub enum GamepadCommand {
    SetGrabbed(bool),
}

#[derive(Clone)]
pub struct GamepadHandle {
    commands: Sender<GamepadCommand>,
    /// Updated by the background thread every time the primary
    /// controller's kind changes; read from the main thread whenever a
    /// hint glyph needs relabeling - see `GamepadEvent::KindChanged` and
    /// main.rs's `refresh_hint_glyphs()`.
    kind: Arc<Mutex<PadKind>>,
}

impl GamepadHandle {
    pub fn set_grabbed(&self, grabbed: bool) {
        let _ = self.commands.send(GamepadCommand::SetGrabbed(grabbed));
    }

    pub fn kind(&self) -> PadKind {
        *self.kind.lock().expect("gamepad kind lock poisoned")
    }
}

/// Starts the gamepad thread and returns a handle to control it plus the
/// event receiver. The thread runs until the receiver/handle are dropped
/// and the next internal wakeup notices the channels are gone.
pub fn spawn() -> (GamepadHandle, Receiver<GamepadEvent>) {
    let (event_tx, event_rx) = channel();
    let (command_tx, command_rx) = channel();
    let kind = Arc::new(Mutex::new(PadKind::Xbox));

    let thread_kind = kind.clone();
    std::thread::Builder::new()
        .name("gp-gamepad".into())
        .spawn(move || run(event_tx, command_rx, thread_kind))
        .expect("failed to spawn gamepad thread");

    (GamepadHandle { commands: command_tx, kind }, event_rx)
}

// --------------------------------------------------------------- pure logic

/// `[-1, 1]`, zero within `POINTER_DEADZONE`, rescaled past it so the
/// deadzone edge reads as 0 rather than a sudden jump to some nonzero
/// value.
pub fn axis_analog(info: &AbsInfo, value: i32) -> f64 {
    let centre = (info.maximum() as f64 + info.minimum() as f64) / 2.0;
    let half = (info.maximum() as f64 - info.minimum() as f64) / 2.0;

    if half <= 0.0 {
        return 0.0;
    }

    let normalised = (value as f64 - centre) / half;

    if normalised.abs() < POINTER_DEADZONE {
        return 0.0;
    }

    ((normalised - POINTER_DEADZONE.copysign(normalised)) / (1.0 - POINTER_DEADZONE)).clamp(-1.0, 1.0)
}

/// Thresholds an analog trigger's raw `ABS_Z`/`ABS_RZ` value into a
/// digital press/release, with hysteresis so a value sitting near the
/// threshold does not chatter between `GamepadEvent::Button` sends -
/// `was_pressed` is the caller's own last-reported state (`DeviceState`'s
/// `l2_pressed`/`r2_pressed`), fed back in so the two thresholds (60% to
/// press, 40% to release) straddle each other rather than one shared
/// value. Unlike `axis_analog()`, triggers rest at `info.minimum()` (0 on
/// every xpad-driven controller seen so far) rather than centred - a
/// plain `[0, 1]` fraction of the full range, no deadzone.
pub fn trigger_pressed(info: &AbsInfo, value: i32, was_pressed: bool) -> bool {
    let range = (info.maximum() - info.minimum()) as f64;
    if range <= 0.0 {
        return was_pressed;
    }
    let fraction = (value - info.minimum()) as f64 / range;
    if was_pressed {
        fraction > 0.4
    } else {
        fraction > 0.6
    }
}

/// evdev's HID and xpad drivers already normalise face buttons to these
/// codes, so no per-controller mapping table is needed.
pub fn button_for_key(code: KeyCode) -> Option<PadButton> {
    match code {
        KeyCode::BTN_SOUTH => Some(PadButton::A),
        KeyCode::BTN_EAST => Some(PadButton::B),
        KeyCode::BTN_WEST => Some(PadButton::X),
        KeyCode::BTN_NORTH => Some(PadButton::Y),
        KeyCode::BTN_TL => Some(PadButton::L1),
        KeyCode::BTN_TR => Some(PadButton::R1),
        KeyCode::BTN_START => Some(PadButton::Start),
        KeyCode::BTN_SELECT => Some(PadButton::Select),
        KeyCode::BTN_MODE => Some(PadButton::Guide),
        KeyCode::BTN_THUMBL => Some(PadButton::StickClick),
        // Some pads report the d-pad as buttons rather than a hat.
        KeyCode::BTN_DPAD_UP => Some(PadButton::Up),
        KeyCode::BTN_DPAD_DOWN => Some(PadButton::Down),
        KeyCode::BTN_DPAD_LEFT => Some(PadButton::Left),
        KeyCode::BTN_DPAD_RIGHT => Some(PadButton::Right),
        _ => None,
    }
}

/// The MSI Claw's built-in controller identifies itself over USB as a
/// generic "Xbox360 Controller for Windows" (vendor 0db0, product
/// 1901/1902 - see PRODUCT_MSI_CLAW_A/B, the same pair
/// `pad_kind_for_device()` already uses to resolve `PadKind::MsiClaw`)
/// rather than through a dedicated driver, and that generic XInput-
/// compatibility HID descriptor reports X and Y swapped relative to a
/// genuine Xbox controller - confirmed live on a real Claw: a physical
/// Y press generates BTN_WEST (which `button_for_key()` maps to X) and
/// a physical X press generates BTN_NORTH (mapped to Y). Corrected here,
/// after the raw evdev mapping, rather than by changing
/// `button_for_key()`'s own BTN_WEST/BTN_NORTH assignment - that
/// mapping is correct for every other tested controller (Xbox,
/// DualSense, Steam Controller), and swapping it globally would just
/// move this same bug onto them instead of fixing it here.
pub fn correct_for_kind(kind: PadKind, button: PadButton) -> PadButton {
    match (kind, button) {
        (PadKind::MsiClaw, PadButton::X) => PadButton::Y,
        (PadKind::MsiClaw, PadButton::Y) => PadButton::X,
        // The Claw's real centre Guide/MSI-Center button reports as
        // BTN_START on this joystick interface, not BTN_MODE - confirmed
        // live (DIAG raw button event traced `PadButton::Start` for a
        // press of that exact physical button, nothing else). Left
        // uncorrected, it fell through as a genuine Start press instead:
        // step_switcher() while the shell's own overlay was up, or
        // show_osk() over a running app - the latter colliding directly
        // with Steam's own use of the same physical button as its guide/
        // Steam-button. Routing it to PadButton::Guide instead restores
        // handle_guide_button()'s already-existing tap/hold semantics
        // (Home toggle / switcher) *and* active_app_owns_guide_tap()'s
        // existing "leave a Steam-owned guide tap alone" carve-out - both
        // were simply never reached for this button before, not missing.
        (PadKind::MsiClaw, PadButton::Start) => PadButton::Guide,
        // Same collision as the MSI Claw case just above, on different
        // hardware: this Legion Go S's "3 lines" menu button is the
        // device's own Guide/quick-access button, but reports as raw
        // BTN_START on this joystick interface rather than BTN_MODE -
        // confirmed live 2026-09-17 (`DIAG raw key code` traced
        // `BTN_START` for a press of that exact physical button, and no
        // other evdev node on this hardware, including the wch.cn
        // keyboard-style interface and the "Ideapad extra buttons" ACPI
        // hotkey device, reports anything for it at all - there is no
        // separate Guide button to fall back to). Left uncorrected it
        // only ever reached `show_osk()` (main.rs:1034) and never
        // `handle_guide_button()`, which is exactly the reported bug:
        // OSK opens unconditionally, and nothing raises the switcher.
        // OSK is still reachable without a dedicated hardware button via
        // the Quick Access Menu's own "osk-toggle" tile (main.rs:861),
        // same as on the MSI Claw.
        (PadKind::LegionGoS, PadButton::Start) => PadButton::Guide,
        _ => button,
    }
}

/// Vertical wins ties: grids are taller than they are wide to navigate.
pub fn hat_direction(x: i32, y: i32) -> Option<PadButton> {
    if y < 0 {
        Some(PadButton::Up)
    } else if y > 0 {
        Some(PadButton::Down)
    } else if x < 0 {
        Some(PadButton::Left)
    } else if x > 0 {
        Some(PadButton::Right)
    } else {
        None
    }
}

/// BTN_SOUTH is what the kernel uses to mark a device as a gamepad, and it
/// is what distinguishes one from a keyboard, tablet or touchpad. Requires
/// some analogue or hat axis too, so this does not pick up, say, a remote.
pub fn looks_like_gamepad(has_btn_south: bool, has_abs_x: bool, has_abs_hat0x: bool) -> bool {
    has_btn_south && (has_abs_x || has_abs_hat0x)
}

pub fn pad_kind_for_vendor(vendor: u16) -> PadKind {
    pad_kind_for_device(vendor, 0)
}

/// Resolves the [`PadKind`] for a specific vendor+product pair.  Falls
/// back to [`pad_kind_for_vendor`] (i.e. Sony → PlayStation, anything
/// else → Xbox) when the pair is not one of the known built-in handheld
/// controllers.
pub fn pad_kind_for_device(vendor: u16, product: u16) -> PadKind {
    match (vendor, product) {
        (VENDOR_SONY, _) => PadKind::PlayStation,
        (VENDOR_MSI, PRODUCT_MSI_CLAW_A) | (VENDOR_MSI, PRODUCT_MSI_CLAW_B) => PadKind::MsiClaw,
        (VENDOR_LENOVO, PRODUCT_LEGION_GOS_A) | (VENDOR_LENOVO, PRODUCT_LEGION_GOS_B) => PadKind::LegionGoS,
        (VENDOR_WCH, PRODUCT_LEGION_GOS_WCH) => PadKind::LegionGoS,
        (VENDOR_ASUS, PRODUCT_ROG_ALLY)
        | (VENDOR_ASUS, PRODUCT_ROG_ALLY_B)
        | (VENDOR_ASUS, PRODUCT_ROG_ALLY_X) => PadKind::RogAlly,
        _ => PadKind::Xbox,
    }
}

// ------------------------------------------------------------ device state

struct DeviceState {
    path: PathBuf,
    device: Device,
    abs_x: Option<AbsInfo>,
    abs_y: Option<AbsInfo>,
    /// Left/right analog trigger axes - `None` on a device that does not
    /// report them (only used for the controller-fix chord, see
    /// `trigger_pressed()`; absent on anything not shaped like an
    /// xpad-driven Xbox360-compatible pad).
    abs_z: Option<AbsInfo>,
    abs_rz: Option<AbsInfo>,
    kind: PadKind,

    hat_x: i32,
    hat_y: i32,
    stick_ax: f64,
    stick_ay: f64,
    /// Last-reported digital state of each trigger - see
    /// `trigger_pressed()`'s `was_pressed` parameter.
    l2_pressed: bool,
    r2_pressed: bool,

    repeating: Option<PadButton>,
    /// When the next repeat event for `repeating` is due.
    repeat_deadline: Option<Instant>,

    /// Consecutive `fetch_events()` batches that contained nothing but
    /// `ForceFeedback`/`Synchronization` noise - no `Key`/`AbsoluteAxis`
    /// progress at all. Used only to fire the warning and FF-effect-clear
    /// retry in `record_batch()` exactly once per streak, not to stop
    /// reading the device.
    ///
    /// **Used to also gate an up-to-2s poll-set exclusion for this
    /// device (see git history) - removed 2026-09-17.** That exclusion
    /// was built around the MSI Claw case, where the controller's kernel
    /// driver gets stuck endlessly re-delivering one stale FF/SYN_REPORT
    /// pair forever with no real event ever following again - there,
    /// skipping reads cost nothing. Confirmed live on a Legion Go S that
    /// this same noise condition instead recurs constantly *during*
    /// active play, interleaved with real presses - excluding the fd
    /// while "quiet" was silently delaying (up to the 2s cap) or
    /// dropping real d-pad presses on the one path that still depends on
    /// this shell's own reads once its overlay is hidden:
    /// `forward_pad_as_keyboard_key()`. Every other button reaches a
    /// running game through the kernel's native joystick interface
    /// directly (a separate `open()` of the same device), so it was
    /// never affected - only d-pad-as-arrow-keys was silently starved
    /// this way, which is exactly the reported symptom. The main loop's
    /// `poll()` timeout already bounds this to one extra read+discard per
    /// `POINTER_TICK`, so there is no meaningful CPU cost to just always
    /// keep reading instead.
    garbage_streak: u32,

    /// When `try_open_device()` opened this device - see
    /// `MSI_DRIFT_WARMUP_AFTER_OPEN`. Unread while
    /// `record_msi_claw_drift_signal()` is disabled - see that
    /// function's own doc comment.
    #[allow(dead_code)]
    opened_at: Instant,
    /// Consecutive-ish (see `MSI_DRIFT_SIGNAL_WINDOW`) dpad presses
    /// reaching `update_direction()` on a `PadKind::MsiClaw` device -
    /// see `record_msi_claw_drift_signal()`'s own doc comment for what
    /// this counts and why, and why it's currently unread.
    #[allow(dead_code)]
    msi_drift_streak: u32,
    /// When `msi_drift_streak` was last incremented.
    #[allow(dead_code)]
    msi_drift_last_signal: Option<Instant>,
}

/// How many consecutive garbage-only batches from one device before the
/// stuck-FF/SYN-noise warning and effect-clear retry fire (once per
/// streak, not repeated) - low enough to react quickly once the real
/// stuck-loop pattern starts (which repeats on literally every tick, so
/// this fires within a handful of milliseconds), high enough that a
/// device legitimately quiet for a few ticks (nobody touching it) never
/// trips it by accident.
const GARBAGE_STREAK_THRESHOLD: u32 = 5;

/// How many dpad presses reaching `update_direction()` on a
/// `PadKind::MsiClaw` device, within `MSI_DRIFT_SIGNAL_WINDOW` of each
/// other, before `record_msi_claw_drift_signal()` sends
/// `GamepadEvent::MsiClawDriftDetected` - see that function's own doc
/// comment for the evidence behind why this path firing at all is
/// already anomalous for this specific `PadKind`. Debounced (more than
/// one) for the same reason `GARBAGE_STREAK_THRESHOLD` is: react to a
/// real, repeating pattern, not a single spurious edge.
///
/// Unused while `record_msi_claw_drift_signal()` is disabled (see that
/// function's own doc comment) - kept, with `msi_claw_drift_streak_update()`
/// and its unit tests below, as still-valid debounce machinery for
/// whichever signal eventually replaces the old Desktop-Mode one.
#[allow(dead_code)]
const MSI_DRIFT_STREAK_THRESHOLD: u32 = 3;
/// A press arriving more than this long after the previous one restarts
/// the streak at 1 rather than continuing to accumulate - an old,
/// unrelated press from long ago should not combine with a new one to
/// cross the threshold.
#[allow(dead_code)]
const MSI_DRIFT_SIGNAL_WINDOW: Duration = Duration::from_secs(30);
/// Suppresses drift detection for this long after `try_open_device()`
/// opens the device. Defensive, **not confirmed live**: a freshly
/// (re)opened device replaying stale hat/button state on its very
/// first read is a plausible false-positive source, the same general
/// class of "device-reopen transient" `clear_stuck_ff_effects()`
/// already takes seriously for the unrelated FF-noise problem above -
/// but nobody has deliberately tested that this specific path needs it.
#[allow(dead_code)]
const MSI_DRIFT_WARMUP_AFTER_OPEN: Duration = Duration::from_secs(5);

impl DeviceState {
    fn stop_repeat(&mut self) {
        self.repeating = None;
        self.repeat_deadline = None;
    }

    fn start_repeat(&mut self, button: PadButton) {
        self.repeating = Some(button);
        self.repeat_deadline = Some(Instant::now() + REPEAT_DELAY);
    }

    /// Called once per `fetch_events()` batch with whether it contained
    /// any real `Key`/`AbsoluteAxis` progress - see `garbage_streak`'s own
    /// doc comment for what this is defending against. Never stops this
    /// device from being polled/read - see that same doc comment for why
    /// a past version of this function did, and why that was wrong.
    fn record_batch(&mut self, had_real_event: bool) {
        if had_real_event {
            self.garbage_streak = 0;
            return;
        }

        self.garbage_streak += 1;
        if self.garbage_streak != GARBAGE_STREAK_THRESHOLD {
            return;
        }

        tracing::warn!(path = %self.path.display(), "gamepad device stuck delivering only FF/sync noise");
        // Retry the same best-effort clear `try_open_device()` already did
        // at open time - confirmed live (Legion Go S, 2026-09-17) that
        // this condition recurs *during active play*, not just once per
        // session. Clearing again here costs nothing on a device that was
        // not actually stuck, and gives a real chance of un-sticking it.
        clear_stuck_ff_effects(&self.device);
    }

    /// Called from `update_direction()`'s press branch, only for
    /// `PadKind::MsiClaw` devices, on every dpad press that reaches this
    /// function at all.
    ///
    /// **Disabled as of 2026-09-05 - this signal is now inverted, not
    /// just unverified.** It was built on the premise (confirmed at the
    /// time via live capture, see DPAD_DEBUG_NOTES.md) that while this
    /// controller is correctly in its firmware "Desktop Mode", a dpad
    /// press produces **zero** events on this evdev node - the dpad
    /// instead reporting as keyboard arrow scancodes on a completely
    /// different HID interface - making a press that *does* reach this
    /// function anomalous. This project's target mode changed the same
    /// night this was disabled: a from-scratch investigation found
    /// Desktop Mode's keyboard/mouse-emulation path fundamentally
    /// depends on Wayland/Mir keyboard focus that this compositor cannot
    /// reliably grant to a layer-shell surface, and repointed
    /// `gamepadd/src/msi_claw.rs` at XInput Mode instead (see that
    /// module's own top-level doc comment for the full reasoning,
    /// cross-checked against HHD). Under XInput Mode, a dpad press
    /// reaching this exact function is the **correct, expected**
    /// behavior on every single press - so the streak below would cross
    /// its threshold within moments of any normal play session, not on a
    /// genuine drift. Left as a no-op rather than deleted: the streak-
    /// update state (`msi_drift_streak`/`msi_drift_last_signal` above)
    /// and the pure `msi_claw_drift_streak_update()` function plus its
    /// unit tests below are all still valid, debounced streak-tracking
    /// machinery - what's missing is an XInput-Mode-appropriate *signal*
    /// to feed it (most likely the reverse of the old one: dpad presses
    /// reported as keyboard arrow scancodes on the Desktop-Mode-only
    /// keyboard/mouse HID interfaces, which this module does not
    /// currently open at all, would indicate the controller drifted
    /// *into* Desktop Mode rather than out of XInput Mode). Whoever
    /// designs that signal should reconnect it here rather than
    /// resurrecting the old one.
    fn record_msi_claw_drift_signal(&mut self, _events: &Sender<GamepadEvent>) {}
}

/// Pure streak-update logic behind `record_msi_claw_drift_signal()` -
/// split out so it is directly unit-testable without a real
/// `evdev::Device` (this file's existing convention: only free "pure
/// logic" functions like `trigger_pressed()`/`axis_analog()` above get
/// direct unit tests, since a `DeviceState` needs a real opened device
/// to construct at all). Given the current `(streak, last_signal)` and
/// `now`, returns the updated pair plus whether the threshold was just
/// crossed - the caller sends `GamepadEvent::MsiClawDriftDetected`
/// exactly when this is `true`. A crossing resets the returned streak
/// to 0 (not left sitting at the threshold) so a later, independent
/// drift episode in the same session can still be detected fresh.
///
/// Unused in non-test code while `record_msi_claw_drift_signal()` is
/// disabled - see that function's own doc comment. Kept, and still
/// unit-tested below, as debounce machinery for whichever signal
/// eventually replaces the old Desktop-Mode one.
#[allow(dead_code)]
fn msi_claw_drift_streak_update(streak: u32, last_signal: Option<Instant>, now: Instant) -> (u32, Option<Instant>, bool) {
    let stale = last_signal.is_none_or(|last| now.duration_since(last) > MSI_DRIFT_SIGNAL_WINDOW);
    let streak = if stale { 1 } else { streak + 1 };

    if streak == MSI_DRIFT_STREAK_THRESHOLD {
        (0, Some(now), true)
    } else {
        (streak, Some(now), false)
    }
}

// `EVIOCRMFF` - `_IOW('E', 0x81, int)` in the kernel's own
// linux/input.h, the same request evdev's own (private) sys.rs issues
// internally for `Device::erase_effect()`. Redefined locally since that
// module is not exported - this is stable kernel UAPI, safe to redefine.
nix::ioctl_write_int!(eviocrmff, b'E', 0x81);

/// Removes every uploaded FF (force-feedback/rumble) effect slot on
/// `device`, ignoring errors (an empty slot just errors harmlessly -
/// this is a best-effort clear, not a required step, and requires no
/// write access beyond the ioctl itself). Confirmed live: this Claw's
/// built-in controller can get stuck permanently re-delivering a stale
/// FF/SYN_REPORT pair on every `poll()` wakeup, forever, drowning out
/// every real Key/AbsoluteAxis event behind it (d-pad, buttons, sticks)
/// with no crash and no disconnect - exactly the "controller looks
/// fully connected but nothing responds" symptom this was chased
/// through for hours. This shell has no rumble feature and never
/// uploads an effect itself, so whatever is stuck in these slots was
/// left there by something else entirely (Windows/MSI Center, at some
/// point in this unit's history) - clearing it here, once, before this
/// device is ever treated as "the" gamepad, costs nothing on hardware
/// that was never stuck in the first place.
fn clear_stuck_ff_effects(device: &Device) {
    use std::os::fd::AsRawFd;
    let slots = device.max_ff_effects().max(16);
    for effect_id in 0..slots as u64 {
        let _ = unsafe { eviocrmff(device.as_raw_fd(), effect_id) };
    }
}

fn try_open_device(path: &Path, host_kind: HandheldKind) -> Option<DeviceState> {
    let device = Device::open(path).ok()?;
    clear_stuck_ff_effects(&device);

    let has_btn_south = device
        .supported_keys()
        .is_some_and(|keys| keys.contains(KeyCode::BTN_SOUTH));
    let has_abs_x = device
        .supported_absolute_axes()
        .is_some_and(|axes| axes.contains(AbsoluteAxisCode::ABS_X));
    let has_abs_hat0x = device
        .supported_absolute_axes()
        .is_some_and(|axes| axes.contains(AbsoluteAxisCode::ABS_HAT0X));

    if !looks_like_gamepad(has_btn_south, has_abs_x, has_abs_hat0x) {
        return None;
    }

    let all_abs: Vec<(AbsoluteAxisCode, AbsInfo)> = device.get_absinfo().map(Iterator::collect).unwrap_or_default();
    let abs_x = all_abs.iter().find(|(code, _)| *code == AbsoluteAxisCode::ABS_X).map(|(_, info)| *info);
    let abs_y = all_abs.iter().find(|(code, _)| *code == AbsoluteAxisCode::ABS_Y).map(|(_, info)| *info);
    let abs_z = all_abs.iter().find(|(code, _)| *code == AbsoluteAxisCode::ABS_Z).map(|(_, info)| *info);
    let abs_rz = all_abs.iter().find(|(code, _)| *code == AbsoluteAxisCode::ABS_RZ).map(|(_, info)| *info);

    let evdev_kind = pad_kind_for_device(device.input_id().vendor(), device.input_id().product());
    let kind = if evdev_kind == PadKind::Xbox {
        // evdev VID/PID didn't identify a specific built-in controller.
        // Apply the DMI-detected host model as a fallback *only* for
        // non-USB/Bluetooth devices (i.e. controllers wired over I2C, SPI,
        // or another internal bus) so that an external Xbox pad plugged into
        // a handheld is not incorrectly labelled as the built-in controller.
        let bus = device.input_id().bus_type();
        let is_external = bus == BusType::BUS_USB || bus == BusType::BUS_BLUETOOTH;
        if is_external {
            PadKind::Xbox
        } else {
            match host_kind {
                HandheldKind::MsiClaw => PadKind::MsiClaw,
                HandheldKind::LegionGoS => PadKind::LegionGoS,
                HandheldKind::RogAlly => PadKind::RogAlly,
                HandheldKind::Unknown => PadKind::Xbox,
            }
        }
    } else {
        evdev_kind
    };

    tracing::info!(name = device.name().unwrap_or("unknown"), path = %path.display(), "controller connected");

    Some(DeviceState {
        path: path.to_path_buf(),
        device,
        abs_x,
        abs_y,
        abs_z,
        abs_rz,
        kind,
        hat_x: 0,
        hat_y: 0,
        stick_ax: 0.0,
        stick_ay: 0.0,
        l2_pressed: false,
        r2_pressed: false,
        repeating: None,
        repeat_deadline: None,
        garbage_streak: 0,
        opened_at: Instant::now(),
        msi_drift_streak: 0,
        msi_drift_last_signal: None,
    })
}

/// Opens `path` as a keyboard device if it reports at least one hardware
/// volume/mute key or a power key, otherwise returns `None`.  Used alongside
/// `try_open_device()` to capture the dedicated volume rocker and power button
/// found on handheld gaming PCs (these live on separate evdev nodes from the
/// controller proper).
fn try_open_keyboard(path: &Path) -> Option<Device> {
    let device = Device::open(path).ok()?;
    let keys = device.supported_keys()?;
    let has_relevant_key = keys.contains(KeyCode::KEY_VOLUMEUP)
        || keys.contains(KeyCode::KEY_VOLUMEDOWN)
        || keys.contains(KeyCode::KEY_MUTE)
        || keys.contains(KeyCode::KEY_POWER);
    // TEMPORARY - Legion Go S button-mapping investigation (2026-09-17):
    // opens *any* other key-capable device (not just ones with a
    // volume/power key already), purely so `handle_keyboard_readable()`'s
    // new raw-code log below can see whether the missing switcher button
    // is reporting on a HID interface this shell does not otherwise
    // read at all (e.g. the wch.cn "keyboard" node, or the "Ideapad
    // extra buttons" ACPI hotkey node) - both exist alongside the real
    // joystick node on this hardware. Revert to `if has_relevant_key`
    // once the mapping is sorted; the extra devices opened here still
    // only ever act on the same four recognized codes in
    // `handle_keyboard_readable()`, so this is diagnostic-only.
    if has_relevant_key || keys.iter().next().is_some() {
        tracing::info!(name = device.name().unwrap_or("unknown"), path = %path.display(), has_relevant_key, "volume/power-key device opened");
        Some(device)
    } else {
        None
    }
}

/// Drains one keyboard device's pending events and emits volume events.
/// Returns `true` if the device appears to have been disconnected and
/// should be removed.
fn handle_keyboard_readable(device: &mut Device, events: &Sender<GamepadEvent>) -> bool {
    let summaries = match device.fetch_events() {
        Ok(iter) => iter.map(EventSummary::from).collect::<Vec<_>>(),
        Err(_) => return true, // disconnected
    };

    for summary in summaries {
        if let EventSummary::Key(_, code, value) = summary {
            // TEMPORARY - Legion Go S button-mapping investigation
            // (2026-09-17) - see `try_open_keyboard()`'s own doc comment.
            if value == 1 {
                tracing::info!(name = device.name().unwrap_or("unknown"), ?code, "DIAG kbd raw key code");
            }
            // Only react to key-down (value 1); ignore repeat (2) and up (0).
            if value != 1 {
                continue;
            }
            let ev = match code {
                KeyCode::KEY_VOLUMEUP => GamepadEvent::VolumeUp,
                KeyCode::KEY_VOLUMEDOWN => GamepadEvent::VolumeDown,
                KeyCode::KEY_MUTE => GamepadEvent::VolumeMute,
                KeyCode::KEY_POWER => GamepadEvent::PowerButton,
                _ => continue,
            };
            let _ = events.send(ev);
        }
    }

    false
}

struct Runtime {
    devices: HashMap<PathBuf, DeviceState>,
    /// Order devices were opened in, newest last - drives "newest wins" primary selection.
    order: Vec<PathBuf>,
    primary: Option<PathBuf>,
    grabbed: bool,
    /// Mirrors `current_kind()` for the main thread - see `GamepadHandle::kind()`.
    shared_kind: Arc<Mutex<PadKind>>,
    /// Non-gamepad keyboard devices that carry hardware volume/mute keys
    /// (e.g. the dedicated key row on MSI Claw, Legion Go S, ROG Ally).
    keyboards: HashMap<PathBuf, Device>,
    /// Paths that returned `None` from both `try_open_device` and
    /// `try_open_keyboard` on a previous scan - skipped on future scans
    /// to avoid redundant `Device::open` calls for every non-gamepad,
    /// non-volume-key input device (mice, touchpads, …) on every inotify
    /// CREATE wakeup.  Entries are removed individually via inotify DELETE
    /// or CREATE events so that a device replugged at the same path is
    /// retried without invalidating the whole cache.
    skipped: HashSet<PathBuf>,
    /// The handheld model detected at startup via DMI, used as a fallback
    /// kind for controllers whose evdev VID/PID does not match a known
    /// built-in gamepad entry (e.g. a new variant that exposes a generic
    /// Xbox VID/PID).
    host_kind: HandheldKind,
}

impl Runtime {
    fn new(shared_kind: Arc<Mutex<PadKind>>, host_kind: HandheldKind) -> Self {
        Self { devices: HashMap::new(), order: Vec::new(), primary: None, grabbed: false, shared_kind, keyboards: HashMap::new(), skipped: HashSet::new(), host_kind }
    }

    fn current_kind(&self) -> PadKind {
        self.primary
            .as_ref()
            .and_then(|p| self.devices.get(p))
            .map(|d| d.kind)
            .unwrap_or(PadKind::Xbox)
    }

    /// Newest-connected wins immediately; whichever device is actually
    /// used next then wins back over it if more than one stays connected.
    fn set_primary(&mut self, path: Option<PathBuf>, events: &Sender<GamepadEvent>) {
        let old_kind = self.current_kind();
        self.primary = path;
        let new_kind = self.current_kind();
        if new_kind != old_kind {
            *self.shared_kind.lock().expect("gamepad kind lock poisoned") = new_kind;
            let _ = events.send(GamepadEvent::KindChanged);
        }
    }

    fn scan(&mut self, events: &Sender<GamepadEvent>) {
        let Ok(read_dir) = std::fs::read_dir(DEVICE_DIR) else {
            return;
        };

        let mut any_new = false;

        for entry in read_dir.flatten() {
            let path = entry.path();
            let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
                continue;
            };
            if !name.starts_with("event") {
                continue;
            }

            // Already tracked as a gamepad or keyboard - nothing to do.
            if self.devices.contains_key(&path) || self.keyboards.contains_key(&path) {
                continue;
            }

            // Previously determined to be uninteresting (not a gamepad and
            // no volume/power keys) - skip to avoid redundant Device::open
            // calls for mice, touchpads, etc. on every inotify wakeup.
            if self.skipped.contains(&path) {
                continue;
            }

            if let Some(mut state) = try_open_device(&path, self.host_kind) {
                if self.grabbed {
                    let _ = state.device.grab();
                }
                self.order.push(path.clone());
                self.devices.insert(path.clone(), state);
                self.set_primary(Some(path), events);
                any_new = true;
                continue;
            }

            // A device that is not a gamepad might still carry hardware
            // volume keys or a power key - open it as a keyboard-only
            // listener.
            if let Some(kbd) = try_open_keyboard(&path) {
                self.keyboards.insert(path.clone(), kbd);
                continue;
            }

            // Neither - remember so we skip it on future scans.
            self.skipped.insert(path);
        }

        if any_new {
            let _ = events.send(GamepadEvent::DevicesChanged);
        }
    }

    fn remove(&mut self, path: &Path, events: &Sender<GamepadEvent>) {
        self.keyboards.remove(path);
        // Remove from skipped too: if the device reconnects at the same
        // path we want to re-check it rather than permanently ignoring it.
        self.skipped.remove(path);

        if self.devices.remove(path).is_none() {
            return;
        }
        self.order.retain(|p| p != path);

        if self.primary.as_deref() == Some(path) {
            let next = self.order.last().cloned();
            self.set_primary(next, events);
        }

        let _ = events.send(GamepadEvent::DevicesChanged);
    }

    fn set_grabbed(&mut self, grabbed: bool, events: &Sender<GamepadEvent>) {
        if self.grabbed == grabbed {
            return;
        }
        self.grabbed = grabbed;

        for state in self.devices.values_mut() {
            let result = if grabbed { state.device.grab() } else { state.device.ungrab() };
            if let Err(error) = result {
                tracing::debug!(path = %state.path.display(), %error, "cannot change grab state");
            }

            // A grab change loses any held direction; forget it so the
            // launcher does not scroll forever after the overlay opens.
            if let Some(button) = state.repeating {
                let _ = events.send(GamepadEvent::Button { button, pressed: false });
            }
            state.stop_repeat();
            state.hat_x = 0;
            state.hat_y = 0;
            state.stick_ax = 0.0;
            state.stick_ay = 0.0;
        }
    }

    fn pointer_pump(&self) -> Option<(f64, f64)> {
        let (mut dx, mut dy) = (0.0, 0.0);
        let mut any_active = false;

        for state in self.devices.values() {
            dx += state.stick_ax;
            dy += state.stick_ay;
            if state.stick_ax != 0.0 || state.stick_ay != 0.0 {
                any_active = true;
            }
        }

        if !any_active {
            return None;
        }

        Some((dx * POINTER_MAX_PX_PER_TICK, dy * POINTER_MAX_PX_PER_TICK))
    }
}

fn update_direction(path: &Path, state: &mut DeviceState, events: &Sender<GamepadEvent>) {
    let button = hat_direction(state.hat_x, state.hat_y);

    if button == state.repeating {
        return;
    }

    if let Some(previous) = state.repeating {
        let _ = events.send(GamepadEvent::Button { button: previous, pressed: false });
    }
    state.stop_repeat();

    if let Some(button) = button {
        let _ = events.send(GamepadEvent::Button { button, pressed: true });
        state.start_repeat(button);

        if state.kind == PadKind::MsiClaw {
            state.record_msi_claw_drift_signal(events);
        }
    }

    let _ = path; // kept for symmetry/debugging; not otherwise needed here
}

fn handle_device_readable(path: &Path, runtime: &mut Runtime, events: &Sender<GamepadEvent>) {
    let fetched = {
        let Some(state) = runtime.devices.get_mut(path) else { return };
        match state.device.fetch_events() {
            Ok(iter) => Ok(iter.map(EventSummary::from).collect::<Vec<_>>()),
            Err(error) => Err(error),
        }
    };

    let summaries = match fetched {
        Ok(summaries) => summaries,
        Err(_) => {
            // Unplugged.
            runtime.remove(path, events);
            return;
        }
    };

    if runtime.primary.as_deref() != Some(path) && !summaries.is_empty() {
        runtime.set_primary(Some(path.to_path_buf()), events);
    }

    let Some(state) = runtime.devices.get_mut(path) else { return };

    let had_real_event = summaries.iter().any(|summary| matches!(summary, EventSummary::Key(..) | EventSummary::AbsoluteAxis(..)));

    for summary in summaries {
        match summary {
            EventSummary::Key(_, code, value) => {
                // value 2 is the kernel's own key repeat; this module does its own.
                if value == 2 {
                    continue;
                }
                // TEMPORARY - Legion Go S button-mapping investigation
                // (2026-09-17): logs every raw key code this device
                // reports, mapped or not, so an unrecognized physical
                // button (mapped to `None` below and otherwise silently
                // dropped) or a collision with another button's code can
                // be identified live. Remove once the mapping is sorted.
                tracing::info!(?code, value, kind = ?state.kind, resolved = ?button_for_key(code), "DIAG raw key code");
                let Some(button) = button_for_key(code).map(|button| correct_for_kind(state.kind, button)) else { continue };

                match button {
                    PadButton::Up | PadButton::Down => {
                        state.hat_y = if value != 0 { if button == PadButton::Up { -1 } else { 1 } } else { 0 };
                        update_direction(path, state, events);
                    }
                    PadButton::Left | PadButton::Right => {
                        state.hat_x = if value != 0 { if button == PadButton::Left { -1 } else { 1 } } else { 0 };
                        update_direction(path, state, events);
                    }
                    _ => {
                        let _ = events.send(GamepadEvent::Button { button, pressed: value != 0 });
                    }
                }
            }
            EventSummary::AbsoluteAxis(_, AbsoluteAxisCode::ABS_X, value) => {
                if let Some(info) = state.abs_x {
                    state.stick_ax = axis_analog(&info, value);
                }
            }
            EventSummary::AbsoluteAxis(_, AbsoluteAxisCode::ABS_Y, value) => {
                if let Some(info) = state.abs_y {
                    state.stick_ay = axis_analog(&info, value);
                }
            }
            EventSummary::AbsoluteAxis(_, AbsoluteAxisCode::ABS_HAT0X, value) => {
                state.hat_x = value.signum();
                update_direction(path, state, events);
            }
            EventSummary::AbsoluteAxis(_, AbsoluteAxisCode::ABS_HAT0Y, value) => {
                state.hat_y = value.signum();
                update_direction(path, state, events);
            }
            EventSummary::AbsoluteAxis(_, AbsoluteAxisCode::ABS_Z, value) => {
                if let Some(info) = state.abs_z {
                    let now_pressed = trigger_pressed(&info, value, state.l2_pressed);
                    if now_pressed != state.l2_pressed {
                        state.l2_pressed = now_pressed;
                        let _ = events.send(GamepadEvent::Button { button: PadButton::L2, pressed: now_pressed });
                    }
                }
            }
            EventSummary::AbsoluteAxis(_, AbsoluteAxisCode::ABS_RZ, value) => {
                if let Some(info) = state.abs_rz {
                    let now_pressed = trigger_pressed(&info, value, state.r2_pressed);
                    if now_pressed != state.r2_pressed {
                        state.r2_pressed = now_pressed;
                        let _ = events.send(GamepadEvent::Button { button: PadButton::R2, pressed: now_pressed });
                    }
                }
            }
            // TEMPORARY - Legion Go S button-mapping investigation
            // (2026-09-17): any absolute-axis code not one of the six
            // matched above falls through to here - unlike the `Key`
            // case above, an unrecognized axis previously produced no
            // log at all, so a physical control reporting through an
            // axis code this shell does not already know about (e.g. a
            // trigger/paddle using `ABS_BRAKE`/`ABS_GAS`/`ABS_RX` instead
            // of `ABS_Z`/`ABS_RZ`) was indistinguishable from producing
            // no event whatsoever. Remove once the mapping is sorted.
            EventSummary::AbsoluteAxis(_, code, value) => {
                tracing::info!(?code, value, kind = ?state.kind, "DIAG raw abs code");
            }
            _ => {}
        }
    }

    state.record_batch(had_real_event);
}

/// Acquires a systemd-logind `handle-power-key` *block* inhibitor lock and
/// returns the file descriptor that keeps it alive. `"block"`, not
/// `"delay"`: confirmed live (systemd rejects the request outright with
/// "Delay inhibitors only supported for shutdown and sleep" otherwise) -
/// logind only allows delaying its own `shutdown`/`sleep` actions, never
/// the `handle-*-key` ones. `"block"` instead permanently disables
/// logind's own handling of the power key for as long as the fd is held
/// (i.e. the shell's whole lifetime - see `run()`'s own comment), which is
/// exactly what is wanted here: the shell's `GamepadEvent::PowerButton`
/// popover (driven by its own independent evdev read of the same key, see
/// `poll_devices()`) is meant to fully replace logind's default
/// `HandlePowerKey=poweroff` action, not just buy a few seconds before it
/// still happens anyway.
/// Returns `None` on failure (the shell still works, but logind may race
/// the shell and power off/suspend the machine on power-key press).
fn acquire_power_key_inhibitor() -> Option<OwnedFd> {
    let connection = gio::bus_get_sync(gio::BusType::System, gio::Cancellable::NONE)
        .inspect_err(|error| tracing::warn!(%error, "cannot reach system bus for logind power-key inhibitor"))
        .ok()?;

    let args = glib::Variant::from((
        "handle-power-key",
        "gamepad-shell",
        "Shell presents power-action popover on power-key press",
        "block",
    ));

    let (reply, fd_list) = connection
        .call_with_unix_fd_list_sync(
            Some("org.freedesktop.login1"),
            "/org/freedesktop/login1",
            "org.freedesktop.login1.Manager",
            "Inhibit",
            Some(&args),
            Some(glib::VariantTy::new("(h)").unwrap()),
            gio::DBusCallFlags::NONE,
            -1,
            gio::UnixFDList::NONE,
            gio::Cancellable::NONE,
        )
        .inspect_err(|error| tracing::warn!(%error, "cannot acquire power-key inhibitor from logind"))
        .ok()?;

    let fd_list = fd_list.or_else(|| {
        tracing::warn!("logind Inhibit reply carried no fd list");
        None
    })?;
    // The reply's single member is GVariant type "h" (a *handle*, i.e. an
    // index into `fd_list`, wire-encoded as an int32 but a distinct
    // GVariant type from plain "i") - `.get::<(i32,)>()` silently returns
    // `None` against it because the signatures don't match (confirmed
    // live: every call logged "unexpected logind Inhibit reply type" even
    // though the Inhibit call itself had already succeeded and produced a
    // real fd list, so the lock was acquired by logind but then dropped
    // here without ever being read out).
    let idx: i32 = reply
        .get::<(glib::variant::Handle,)>()
        .map(|(handle,): (glib::variant::Handle,)| handle.into())
        .or_else(|| {
            tracing::warn!("unexpected logind Inhibit reply type");
            None
        })?;
    fd_list
        .get(idx)
        .inspect_err(|error| tracing::warn!(%error, "cannot extract inhibitor fd from logind reply"))
        .ok()
}

fn run(events: Sender<GamepadEvent>, commands: Receiver<GamepadCommand>, shared_kind: Arc<Mutex<PadKind>>) {
    // Acquire a logind power-key block inhibitor so logind never acts on
    // the power key itself - see acquire_power_key_inhibitor()'s own doc
    // comment for why "block", not "delay". Drop the fd only when the
    // thread exits (i.e. hold it for the shell lifetime).
    let _power_key_inhibitor = acquire_power_key_inhibitor();

    let host_kind = detect_handheld();
    let mut runtime = Runtime::new(shared_kind, host_kind);
    runtime.scan(&events);

    if runtime.devices.is_empty() {
        tracing::info!("no game controllers found; keyboard navigation is still available");
    }

    let mut inotify = match Inotify::init() {
        Ok(inotify) => Some(inotify),
        Err(error) => {
            tracing::warn!(%error, "controller hotplug unavailable");
            None
        }
    };
    if let Some(inotify) = &mut inotify {
        if let Err(error) = inotify.watches().add(DEVICE_DIR, WatchMask::CREATE | WatchMask::DELETE) {
            tracing::warn!(%error, "cannot watch {DEVICE_DIR} for controller hotplug");
        }
    }

    let mut last_pump_tick = Instant::now();

    loop {
        while let Ok(command) = commands.try_recv() {
            match command {
                GamepadCommand::SetGrabbed(grabbed) => runtime.set_grabbed(grabbed, &events),
            }
        }

        let mut fds: Vec<PollFd> = Vec::with_capacity(runtime.devices.len() + runtime.keyboards.len() + 1);
        let inotify_fd: Option<BorrowedFd> = inotify.as_ref().map(|i| i.as_fd());
        if let Some(fd) = inotify_fd {
            fds.push(PollFd::new(fd, PollFlags::POLLIN));
        }
        // Every tracked device is always polled - see `garbage_streak`'s
        // own doc comment on `DeviceState` for why an earlier version of
        // this excluded noisy devices here, and why that broke real
        // d-pad delivery on the Legion Go S.
        let device_paths: Vec<PathBuf> = runtime.order.clone();
        for path in &device_paths {
            if let Some(state) = runtime.devices.get(path) {
                fds.push(PollFd::new(state.device.as_fd(), PollFlags::POLLIN));
            }
        }
        // Keyboard (volume-key) devices follow after the gamepad fds.
        let keyboard_paths: Vec<PathBuf> = runtime.keyboards.keys().cloned().collect();
        for path in &keyboard_paths {
            if let Some(dev) = runtime.keyboards.get(path) {
                fds.push(PollFd::new(dev.as_fd(), PollFlags::POLLIN));
            }
        }

        let timeout = PollTimeout::try_from(POINTER_TICK.as_millis() as u16).unwrap_or(PollTimeout::MAX);
        if poll(&mut fds, timeout).is_err() {
            continue;
        }

        // Extract readiness into owned bools before mutating anything:
        // `fds` borrows from both `inotify` and `runtime.devices` via their
        // BorrowedFds, so it has to be gone before either can be touched.
        let offset = if inotify_fd.is_some() { 1 } else { 0 };
        let inotify_ready = inotify_fd.is_some() && fds[0].any().unwrap_or(false);
        let device_ready: Vec<bool> =
            (0..device_paths.len()).map(|i| fds[offset + i].any().unwrap_or(false)).collect();
        let kbd_offset = offset + device_paths.len();
        let keyboard_ready: Vec<bool> =
            (0..keyboard_paths.len()).map(|i| fds[kbd_offset + i].any().unwrap_or(false)).collect();
        drop(fds);

        if inotify_ready {
            if let Some(inotify) = &mut inotify {
                let mut buffer = [0u8; 4096];
                if let Ok(inotify_events) = inotify.read_events(&mut buffer) {
                    // Collect (path, is_delete) pairs before dropping the
                    // iterator, which borrows `buffer`.
                    let changed: Vec<(PathBuf, bool)> = inotify_events
                        .filter_map(|ev| {
                            ev.name.map(|n| {
                                let path = std::path::Path::new(DEVICE_DIR).join(n);
                                let is_delete = ev.mask.contains(EventMask::DELETE);
                                (path, is_delete)
                            })
                        })
                        .collect();
                    for (path, is_delete) in &changed {
                        // Always invalidate this path in `skipped` so a
                        // device reconnected at the same eventN number is
                        // retried on the next scan.
                        runtime.skipped.remove(path);
                        // For DELETE events on tracked devices, proactively
                        // clean up rather than waiting for the fd to signal
                        // disconnect on the next readable wakeup.
                        if *is_delete {
                            runtime.remove(path, &events);
                        }
                    }
                    runtime.scan(&events);
                }
            }
        }

        // Handle keyboard (volume-key) events before gamepad events so
        // that a volume press never races with a gamepad repeat tick.
        let mut disconnected_keyboards: Vec<PathBuf> = Vec::new();
        for (path, ready) in keyboard_paths.iter().zip(keyboard_ready) {
            if ready {
                if let Some(dev) = runtime.keyboards.get_mut(path) {
                    if handle_keyboard_readable(dev, &events) {
                        disconnected_keyboards.push(path.clone());
                    }
                }
            }
        }
        for path in disconnected_keyboards {
            runtime.remove(&path, &events);
        }

        for (path, ready) in device_paths.iter().zip(device_ready) {
            if ready {
                handle_device_readable(path, &mut runtime, &events);
            }
        }

        let now = Instant::now();
        for path in &device_paths {
            let Some(state) = runtime.devices.get_mut(path) else { continue };
            let Some(button) = state.repeating else { continue };
            let Some(deadline) = state.repeat_deadline else { continue };

            if now >= deadline {
                let _ = events.send(GamepadEvent::Button { button, pressed: true });
                // start_repeat() already used REPEAT_DELAY for the first
                // deadline; every re-fire from here on is REPEAT_PERIOD.
                state.repeat_deadline = Some(deadline + REPEAT_PERIOD);
            }
        }

        if now.duration_since(last_pump_tick) >= POINTER_TICK {
            last_pump_tick = now;
            if let Some((dx, dy)) = runtime.pointer_pump() {
                if events.send(GamepadEvent::StickMotion { dx, dy }).is_err() {
                    return;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use evdev::AbsInfo;

    fn absinfo(minimum: i32, maximum: i32) -> AbsInfo {
        AbsInfo::new(0, minimum, maximum, 0, 0, 0)
    }

    #[test]
    fn axis_analog_centre_is_zero() {
        assert_eq!(axis_analog(&absinfo(-100, 100), 0), 0.0);
    }

    #[test]
    fn axis_analog_within_deadzone_is_zero() {
        assert_eq!(axis_analog(&absinfo(-100, 100), 10), 0.0);
        assert_eq!(axis_analog(&absinfo(-100, 100), -10), 0.0);
    }

    #[test]
    fn axis_analog_deadzone_edge_reads_as_zero() {
        assert_eq!(axis_analog(&absinfo(-100, 100), 20), 0.0);
    }

    #[test]
    fn axis_analog_rescales_past_deadzone() {
        assert!((axis_analog(&absinfo(-100, 100), 60) - 0.5).abs() < 1e-9);
        assert!((axis_analog(&absinfo(-100, 100), -60) - -0.5).abs() < 1e-9);
    }

    #[test]
    fn axis_analog_full_deflection_clamps_to_one() {
        assert_eq!(axis_analog(&absinfo(-100, 100), 100), 1.0);
        assert_eq!(axis_analog(&absinfo(-100, 100), -100), -1.0);
        assert_eq!(axis_analog(&absinfo(-100, 100), 1000), 1.0);
    }

    #[test]
    fn axis_analog_degenerate_range_is_zero() {
        assert_eq!(axis_analog(&absinfo(0, 0), 0), 0.0);
    }

    #[test]
    fn trigger_pressed_at_rest_is_false() {
        assert!(!trigger_pressed(&absinfo(0, 255), 0, false));
    }

    #[test]
    fn trigger_pressed_full_pull_is_true() {
        assert!(trigger_pressed(&absinfo(0, 255), 255, false));
    }

    #[test]
    fn trigger_pressed_has_hysteresis() {
        let info = absinfo(0, 255);
        // 50% crosses neither threshold (0.6 to press, 0.4 to release) -
        // whichever state the caller already reported stays put.
        assert!(!trigger_pressed(&info, 128, false));
        assert!(trigger_pressed(&info, 128, true));
    }

    #[test]
    fn trigger_pressed_degenerate_range_keeps_prior_state() {
        assert!(!trigger_pressed(&absinfo(0, 0), 0, false));
        assert!(trigger_pressed(&absinfo(0, 0), 0, true));
    }

    #[test]
    fn msi_claw_drift_streak_below_threshold_does_not_fire() {
        let now = Instant::now();
        let (streak, _, fired) = msi_claw_drift_streak_update(0, None, now);
        assert_eq!(streak, 1);
        assert!(!fired);

        let (streak, last, fired) = msi_claw_drift_streak_update(streak, Some(now), now);
        assert_eq!(streak, 2);
        assert!(!fired);
        assert_eq!(last, Some(now));
    }

    #[test]
    fn msi_claw_drift_streak_fires_exactly_at_threshold() {
        let now = Instant::now();
        let (streak, _, fired) = msi_claw_drift_streak_update(0, None, now);
        assert!(!fired);
        let (streak, _, fired) = msi_claw_drift_streak_update(streak, Some(now), now);
        assert!(!fired);
        let (streak, _, fired) = msi_claw_drift_streak_update(streak, Some(now), now);
        assert_eq!(streak, 0, "a crossing resets the streak so a later episode starts fresh");
        assert!(fired, "the third consecutive press should cross MSI_DRIFT_STREAK_THRESHOLD");
    }

    #[test]
    fn msi_claw_drift_streak_does_not_immediately_refire() {
        let now = Instant::now();
        let (streak, _, _) = msi_claw_drift_streak_update(0, None, now);
        let (streak, _, _) = msi_claw_drift_streak_update(streak, Some(now), now);
        let (streak, _, fired) = msi_claw_drift_streak_update(streak, Some(now), now);
        assert!(fired);
        // Streak was reset to 0 by the crossing above - a fourth press
        // right after starts a fresh count, not an immediate second fire.
        let (_, _, fired_again) = msi_claw_drift_streak_update(streak, Some(now), now);
        assert!(!fired_again);
    }

    #[test]
    fn msi_claw_drift_streak_restarts_after_the_signal_window() {
        let t0 = Instant::now();
        let t1 = t0 + MSI_DRIFT_SIGNAL_WINDOW + Duration::from_millis(1);
        let (streak, _, fired) = msi_claw_drift_streak_update(2, Some(t0), t1);
        assert_eq!(streak, 1, "a press this long after the last one should restart the streak, not continue it");
        assert!(!fired);
    }

    #[test]
    fn button_for_key_known_codes() {
        assert_eq!(button_for_key(KeyCode::BTN_SOUTH), Some(PadButton::A));
        assert_eq!(button_for_key(KeyCode::BTN_EAST), Some(PadButton::B));
        assert_eq!(button_for_key(KeyCode::BTN_WEST), Some(PadButton::X));
        assert_eq!(button_for_key(KeyCode::BTN_NORTH), Some(PadButton::Y));
        assert_eq!(button_for_key(KeyCode::BTN_TL), Some(PadButton::L1));
        assert_eq!(button_for_key(KeyCode::BTN_TR), Some(PadButton::R1));
        assert_eq!(button_for_key(KeyCode::BTN_START), Some(PadButton::Start));
        assert_eq!(button_for_key(KeyCode::BTN_SELECT), Some(PadButton::Select));
        assert_eq!(button_for_key(KeyCode::BTN_MODE), Some(PadButton::Guide));
        assert_eq!(button_for_key(KeyCode::BTN_THUMBL), Some(PadButton::StickClick));
        assert_eq!(button_for_key(KeyCode::BTN_DPAD_UP), Some(PadButton::Up));
        assert_eq!(button_for_key(KeyCode::BTN_DPAD_DOWN), Some(PadButton::Down));
        assert_eq!(button_for_key(KeyCode::BTN_DPAD_LEFT), Some(PadButton::Left));
        assert_eq!(button_for_key(KeyCode::BTN_DPAD_RIGHT), Some(PadButton::Right));
    }

    #[test]
    fn correct_for_kind_swaps_x_and_y_on_msi_claw_only() {
        assert_eq!(correct_for_kind(PadKind::MsiClaw, PadButton::X), PadButton::Y);
        assert_eq!(correct_for_kind(PadKind::MsiClaw, PadButton::Y), PadButton::X);
        // Every other button (and every other PadKind) passes through
        // unchanged - this is a Claw-only quirk, not a general remap.
        assert_eq!(correct_for_kind(PadKind::MsiClaw, PadButton::A), PadButton::A);
        assert_eq!(correct_for_kind(PadKind::Xbox, PadButton::X), PadButton::X);
        assert_eq!(correct_for_kind(PadKind::Xbox, PadButton::Y), PadButton::Y);
        assert_eq!(correct_for_kind(PadKind::PlayStation, PadButton::X), PadButton::X);
        assert_eq!(correct_for_kind(PadKind::RogAlly, PadButton::Y), PadButton::Y);
    }

    #[test]
    fn correct_for_kind_maps_start_to_guide_on_msi_claw_only() {
        assert_eq!(correct_for_kind(PadKind::MsiClaw, PadButton::Start), PadButton::Guide);
        assert_eq!(correct_for_kind(PadKind::Xbox, PadButton::Start), PadButton::Start);
        assert_eq!(correct_for_kind(PadKind::PlayStation, PadButton::Start), PadButton::Start);
        assert_eq!(correct_for_kind(PadKind::RogAlly, PadButton::Start), PadButton::Start);
    }

    #[test]
    fn correct_for_kind_maps_start_to_guide_on_legion_go_s_too() {
        assert_eq!(correct_for_kind(PadKind::LegionGoS, PadButton::Start), PadButton::Guide);
    }

    #[test]
    fn button_for_key_unknown_code_is_none() {
        assert_eq!(button_for_key(KeyCode::BTN_TOOL_PEN), None);
    }

    #[test]
    fn hat_direction_single_axis() {
        assert_eq!(hat_direction(0, -1), Some(PadButton::Up));
        assert_eq!(hat_direction(0, 1), Some(PadButton::Down));
        assert_eq!(hat_direction(-1, 0), Some(PadButton::Left));
        assert_eq!(hat_direction(1, 0), Some(PadButton::Right));
        assert_eq!(hat_direction(0, 0), None);
    }

    #[test]
    fn hat_direction_vertical_wins_ties() {
        assert_eq!(hat_direction(1, -1), Some(PadButton::Up));
        assert_eq!(hat_direction(-1, -1), Some(PadButton::Up));
        assert_eq!(hat_direction(1, 1), Some(PadButton::Down));
        assert_eq!(hat_direction(-1, 1), Some(PadButton::Down));
    }

    #[test]
    fn looks_like_gamepad_requires_btn_south() {
        assert!(!looks_like_gamepad(false, true, true));
    }

    #[test]
    fn looks_like_gamepad_requires_an_axis() {
        assert!(!looks_like_gamepad(true, false, false));
    }

    #[test]
    fn looks_like_gamepad_accepts_stick_axis() {
        assert!(looks_like_gamepad(true, true, false));
    }

    #[test]
    fn looks_like_gamepad_accepts_hat_only() {
        assert!(looks_like_gamepad(true, false, true));
    }

    #[test]
    fn pad_kind_detects_sony_vendor() {
        assert_eq!(pad_kind_for_vendor(VENDOR_SONY), PadKind::PlayStation);
        assert_eq!(pad_kind_for_vendor(0x045e /* Microsoft */), PadKind::Xbox);
    }

    #[test]
    fn pad_kind_detects_msi_claw_by_product() {
        assert_eq!(pad_kind_for_device(VENDOR_MSI, PRODUCT_MSI_CLAW_A), PadKind::MsiClaw);
        assert_eq!(pad_kind_for_device(VENDOR_MSI, PRODUCT_MSI_CLAW_B), PadKind::MsiClaw);
        // Unknown MSI product: falls back to Xbox
        assert_eq!(pad_kind_for_device(VENDOR_MSI, 0x9999), PadKind::Xbox);
    }

    #[test]
    fn pad_kind_detects_legion_go_s_by_product() {
        assert_eq!(pad_kind_for_device(VENDOR_LENOVO, PRODUCT_LEGION_GOS_A), PadKind::LegionGoS);
        assert_eq!(pad_kind_for_device(VENDOR_LENOVO, PRODUCT_LEGION_GOS_B), PadKind::LegionGoS);
        // Unknown Lenovo product: falls back to Xbox
        assert_eq!(pad_kind_for_device(VENDOR_LENOVO, 0x9999), PadKind::Xbox);
    }

    #[test]
    fn pad_kind_detects_legion_go_s_wch_variant() {
        assert_eq!(pad_kind_for_device(VENDOR_WCH, PRODUCT_LEGION_GOS_WCH), PadKind::LegionGoS);
        // Unrelated WCH-chip device: falls back to Xbox, not LegionGoS.
        assert_eq!(pad_kind_for_device(VENDOR_WCH, 0x9999), PadKind::Xbox);
    }

    #[test]
    fn pad_kind_detects_rog_ally_by_product() {
        assert_eq!(pad_kind_for_device(VENDOR_ASUS, PRODUCT_ROG_ALLY), PadKind::RogAlly);
        assert_eq!(pad_kind_for_device(VENDOR_ASUS, PRODUCT_ROG_ALLY_B), PadKind::RogAlly);
        assert_eq!(pad_kind_for_device(VENDOR_ASUS, PRODUCT_ROG_ALLY_X), PadKind::RogAlly);
        // Unknown ASUS product: falls back to Xbox
        assert_eq!(pad_kind_for_device(VENDOR_ASUS, 0x9999), PadKind::Xbox);
    }
}
