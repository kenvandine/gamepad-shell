// Gamepad Shell - entry point
//
// Renders the Home view (wallpaper, top bar, app grid, hint bar) under the
// real, unmodified C++ compositor, reusing the exact same style.css, and
// wires it up to the compositor's control socket (gp_shell::ipc) and a
// gamepad (gp_shell::gamepad) for real navigation/launching. See
// tests/visual/ for the baseline screenshots this is measured against.
//
// The settings_*_ui pages themselves live in the gp_shell library crate,
// not here - see lib.rs's doc comment for why. settings_ui.rs (their
// sidebar container), status_ui.rs, and network_info_ui.rs stay
// bin-private: nothing outside this binary needs to build them standalone.
//
// Copyright (C) 2026 Canonical Ltd.
// SPDX-License-Identifier: GPL-3.0-or-later

mod app_store_ui;
mod controller_test_ui;
mod edge_gesture_overlay;
mod hud;
mod lock_screen;
mod network_info_ui;
mod oobe_ui;
mod qam_ui;
mod settings_ui;
mod status_ui;
mod volume_osd;

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::rc::Rc;
use std::time::{Duration, Instant};

use gio::prelude::*;
use gio_unix::prelude::*;
use gtk::prelude::*;
use gtk4 as gtk;
use gtk4_layer_shell::{Edge, KeyboardMode, Layer, LayerShell};
use libadwaita as adw;

use gp_shell::app_catalog::{App, AppCatalog};
use gp_shell::device_profile::LayoutFamily;
use gp_shell::gamepad::{self, GamepadEvent, GamepadHandle, PadButton, PadKind};
use gp_shell::i18n::{fmt, gettext, pgettext};
use gp_shell::ipc::{self, IpcHandle};
use gp_shell::multi_app;
use gp_shell::native_gamepad;
use gp_shell::osk;
use gp_shell::power;
use gp_shell::snapd_client;
use gp_shell::tdp_manager::TdpManagerClient;
use gp_shell::timedate_manager::TimedateManagerClient;
use gp_shell::toplevels::{self, ToplevelClient};
use gp_shell::vkbd::VkbdClient;
use gp_shell::vpointer::VpointerClient;
use gp_shell::CHANNEL_POLL;

const SWITCH_ICON_SIZE: i32 = 72;
// ubuntu-wallpapers' "dark" variant (ubuntu-wallpaper-d.png, what
// org.gnome.desktop.background picture-uri-dark normally points at) is a
// genuinely grayscale duotone source meant to be recolored by GNOME
// Shell's own accent-color shader - nothing in gamepad-shell replicates
// that, so loading it directly just renders flat gray/near-black no
// matter how the wallpaper-scrim/.home-page overlays are tuned (confirmed
// by sampling the file: 0 alpha, max channel saturation of 1 across 20k
// random pixels). warty-final-ubuntu.png is the paired "light" variant
// and is the actual fully-rendered aubergine/magenta art.
const FALLBACK_WALLPAPER: &str = "/usr/share/backgrounds/warty-final-ubuntu.png";
/// How long Guide must be held before it summons the switcher instead of
/// just toggling Home - see handle_gamepad_event()'s Guide handling.
const GUIDE_HOLD: Duration = Duration::from_millis(380);
/// The threshold used instead of `GUIDE_HOLD` while a game/app is running
/// (or Steam otherwise owns the tap) - see `handle_guide_button()`'s doc
/// comment for why a much longer, more deliberate hold is needed here
/// specifically. Only ever reached on an external pad (a generic Xbox
/// controller or a DualShock/DualSense) in the first place - a known
/// handheld's own built-in pad suppresses this button path entirely, see
/// `Quirks::disable_button_overlay_shortcuts`.
const GUIDE_HOLD_IN_GAME: Duration = Duration::from_millis(1500);
/// How long L1+L2+R1+R2 must be held together, with only our own launcher
/// on screen, before `trigger_controller_fix()` fires - see
/// `track_controller_fix_chord()` and DPAD_DEBUG_NOTES.md's chord-trigger
/// entry for why this exists and why it is a long, deliberate hold rather
/// than a quick chord like Guide+Y above: this ends in an unconditional
/// reboot, and there is no way to read the controller's actual mode first
/// to confirm the reboot is even needed (see gamepadd's msi_claw.rs)
/// - 20s is long enough that it cannot plausibly be an accidental grip,
/// unlike GUIDE_HOLD's 380ms.
const CONTROLLER_FIX_HOLD: Duration = Duration::from_secs(20);
/// Shell-side cooldown between automatic `FixControllerModeLive` calls -
/// see `handle_msi_claw_drift_detected()`. Defense-in-depth alongside
/// gamepadd's own `MIN_AUTO_FIX_INTERVAL`: this one avoids even
/// attempting the D-Bus call too often; that one protects the hidraw
/// write itself if some other caller is ever added.
const MSI_DRIFT_FIX_MIN_INTERVAL: Duration = Duration::from_secs(300);
/// Hard cap on automatic drift-fix attempts per `gamepad-shell` process
/// lifetime - modeled explicitly on a proposal already considered and
/// rejected earlier in this project's own debugging history
/// (DPAD_DEBUG_NOTES.md): auto-fix-then-auto-reboot on every single
/// cold boot, forever, with no way to tell an actually-fixed device from
/// one that keeps drifting. An unresolved underlying cause should
/// degrade to "stop trying automatically, tell the operator to use the
/// chord or gamepad-shell.msi-mode-reset" rather than loop forever. A
/// fresh process (next `snap refresh` or reboot) gets a fresh counter.
const MSI_DRIFT_FIX_MAX_ATTEMPTS_PER_SESSION: u32 = 2;
/// How long the stick-driven pointer sits still before it tucks itself
/// away - see `park_pointer_offscreen()` and `on_stick_motion()`.
const POINTER_IDLE_HIDE: Duration = Duration::from_millis(3000);
/// How often, at most, stick and trigger input pokes Mir's idle timer -
/// see `keep_display_awake()`. Far shorter than `MIR_SERVER_IDLE_TIMEOUT`
/// (5 minutes), far longer than the stream of events a moving stick sends.
const ANALOG_WAKE_INTERVAL: Duration = Duration::from_secs(10);
/// How far a stick or trigger has to be pushed to count for
/// `keep_display_awake()`, so a stick resting slightly off centre can't
/// keep the screen on forever.
const ANALOG_WAKE_DEADZONE: f64 = 0.25;
/// How long the shell sits idle at the launcher (no game/app open, no
/// gamepad input) before it suspends the whole machine to RAM - see
/// `reset_auto_suspend_timer()`. Deliberately much longer than Mir's own
/// `MIR_SERVER_IDLE_TIMEOUT` screen-blank (5 minutes, set in
/// gamepad-session.in): blanking is cheap and instantly reversible, a
/// full suspend is not, so this only kicks in once it is very likely the
/// user actually walked away rather than just paused to read something.
const AUTO_SUSPEND_IDLE: Duration = Duration::from_secs(15 * 60);
/// How long the shell sits idle before showing the lock screen if a PIN
/// is set - see `reset_blank_lock_timer()`. Kept equal to
/// `MIR_SERVER_IDLE_TIMEOUT` (gamepad-session.in) on purpose: that is the
/// point the display itself goes blank, and a blanked-then-woken screen
/// must demand the PIN exactly like a real suspend/resume does, not sit
/// there already unlocked underneath. If the two drift apart, update
/// both: an unlocked screen going blank is a worse gap than the lock
/// screen appearing a few seconds before or after the blank does.
const BLANK_LOCK_IDLE: Duration = Duration::from_secs(300);
/// How long the lock screen gets to reach the display before the sleep
/// inhibitor is released - see `wire_modals()`.
const LOCK_BEFORE_SLEEP: Duration = Duration::from_millis(250);
/// How long a display just woken by `wake_display()` gets to come back
/// before a new lock surface is mapped - see `lock_after_display_wake()`.
const LOCK_AFTER_WAKE: Duration = Duration::from_millis(1000);
/// How long to wait for a launched app's first window (or dialog - see
/// compositor/window_manager.cpp's overlay-hide-transient) before giving
/// up and clearing the "Starting..." banner - see PLAN.md's "Launch
/// feedback" bullet, and `watch_pending_launch()`. This is what covers
/// `open_desktop_entry()`'s fire-and-forget D-Bus launch, which has no
/// pid to watch for an early crash.
const LAUNCH_TIMEOUT: Duration = Duration::from_secs(20);
/// Steam game launches outlast `LAUNCH_TIMEOUT`: Steam shows its own
/// launch window, closes it, and only then starts the game itself.
const STEAM_LAUNCH_TIMEOUT: Duration = Duration::from_secs(90);
/// How often the launch watchdog polls a tracked pid for an early exit -
/// see `watch_pending_launch()`.
const LAUNCH_WATCH_INTERVAL: Duration = Duration::from_millis(500);
/// How often `wait_for_seeding_then_activate()` re-checks
/// `snapd.seeded.service` while first-boot snap seeding is still in
/// progress.
const SEEDING_POLL_INTERVAL: Duration = Duration::from_millis(500);
/// How often `prime_overlay_focus()` retries waking the display and
/// re-focusing the Home grid after the overlay's very first show, and how
/// many times it tries before giving up - see that function's own doc
/// comment for why one shot at this isn't reliable.
const OVERLAY_FOCUS_PRIME_INTERVAL: Duration = Duration::from_millis(150);
const OVERLAY_FOCUS_PRIME_ATTEMPTS: u32 = 10;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum View {
    Home,
    Switcher,
    Settings,
    /// The Quick Access Menu overlay - see qam_ui.rs's module doc comment.
    Qam,
    /// Live button/stick/trigger diagnostic view - see
    /// controller_test_ui.rs's module doc comment.
    ControllerTest,
    /// The curated game-install/launch view - see app_store_ui.rs's
    /// module doc comment.
    Store,
}

/// An in-flight launch the "Starting..." banner and its watchdog are
/// tracking - see `show_launch_banner()`/`watch_pending_launch()`.
#[derive(Clone)]
struct PendingLaunch {
    /// Bumped on every `show_launch_banner()` call, so a watchdog timer
    /// left over from a launch that already resolved (or was superseded
    /// by a newer one) recognizes itself as stale and stops instead of
    /// acting on it.
    generation: u64,
    /// Watched for an early exit via `process_alive()`. `None` for
    /// launches with no pid available - `open_desktop_entry()`'s D-Bus
    /// path is fire-and-forget and never gets one - which fall back to
    /// `LAUNCH_TIMEOUT` alone.
    pid: Option<nix::unistd::Pid>,
    started: Instant,
    timeout: Duration,
}

/// Everything the interactive callbacks (gamepad events, IPC commands,
/// button clicks, focus changes) need to share. One instance per process,
/// built once the windows exist, then handed out as `Rc` clones - GTK
/// callbacks are `'static` closures on the main thread, so this is where
/// all of that shared state has to live.
struct ShellState {
    overlay_window: gtk::Window,
    stack: gtk::Stack,
    app_grid: gtk::FlowBox,
    /// Computed once from the panel's height at startup (see
    /// compute_tile_metrics()) and reused by rebuild_app_grid() so a
    /// catalog reload sizes new cards the same as the ones built at
    /// startup - this is a fixed-geometry handheld shell, so the panel
    /// never actually changes size mid-session.
    tile_metrics: TileMetrics,
    /// Always built, visibility toggled by `rebuild_app_grid()`.
    empty_state: gtk::Widget,
    grid_scroller: gtk::Widget,
    /// "Library" vs "All games" - see `rebuild_app_grid()`.
    source_label: gtk::Label,
    /// The Y hint's *text*, which flips between "All apps" and
    /// "Library · hold: pin" depending on `AppCatalog::show_all()` - not
    /// to be confused with its *glyph*, which is in `hint_glyphs` like
    /// every other hint and changes only with controller kind.
    y_hint_label: gtk::Label,
    store_button: gtk::Button,
    settings_button: gtk::Button,
    settings: Rc<settings_ui::SettingsPageState>,
    qam: Rc<qam_ui::QamPageState>,
    controller_test: Rc<controller_test_ui::ControllerTestPageState>,
    store: Rc<app_store_ui::StorePageState>,
    volume_button: gtk::Button,
    volume_popover: gtk::Popover,
    power_button: gtk::Button,
    power_popover: gtk::Popover,
    lock_button: gtk::Button,
    player_button: gtk::Button,
    reboot_button: gtk::Button,
    switcher_strip: gtk::Box,
    switcher_scroller: gtk::Widget,
    switcher_empty: gtk::Widget,
    /// The inner (clickable) button of each switcher card, in the same
    /// order as `ToplevelClient::items()` at the last `rebuild_switcher()`.
    switcher_cards: RefCell<Vec<gtk::Button>>,
    switcher_index: Cell<usize>,
    /// App-card button -> catalog id, for close_selection()'s "X quits the
    /// highlighted Home app" lookup (find_focused_app_id()).
    app_buttons: RefCell<Vec<(gtk::Button, String, gtk::Label)>>,
    /// Every hint glyph label built so far (Home/Switcher/OSK), paired
    /// with the logical button it names - re-labeled in place by
    /// `refresh_hint_glyphs()` whenever the controller kind changes.
    hint_glyphs: RefCell<Vec<(gtk::Label, PadButton)>>,
    /// The switcher's one hint naming both shoulder buttons together -
    /// tracked separately from `hint_glyphs` since its glyph text
    /// ("L1/R1"/"LB/RB") is a pair, not a single `button_glyph()` result.
    shoulder_hint_label: gtk::Label,
    view: Cell<View>,
    catalog: RefCell<AppCatalog>,
    overlay_visible: Cell<bool>,
    /// Y-button tap-vs-hold state - see handle_gamepad_event()'s Y
    /// handling.
    favorite_hold_source: RefCell<Option<glib::SourceId>>,
    favorite_held: Cell<bool>,
    /// `Some` unless the compositor did not offer
    /// zwlr_foreign_toplevel_manager_v1 - see `ToplevelClient::new()`. When
    /// absent, `apps_running` falls back to the compositor's own
    /// "apps-present"/"apps-empty" IPC commands (see
    /// compositor/window_manager.cpp), which is coarser (no
    /// per-app identity) but still correct for the hide/show-overlay guard.
    toplevels: RefCell<Option<ToplevelClient>>,
    apps_running: Cell<bool>,
    /// App id -> PID of the process this shell itself launched it as,
    /// pruned as toplevels close - see prune_launch_pids()/
    /// force_close_toplevel(). Nothing currently inserts into this map:
    /// `launch_app()`'s normal path goes through
    /// io.snapcraft.PrivilegedDesktopLauncher over D-Bus instead (see its
    /// own doc comment), which is fire-and-forget with no pid available.
    /// Apps launched that way still get a force-kill backup, just not
    /// through this map - see `on_force_close_timeout()`'s systemd-scope
    /// fallback.
    launch_pids: RefCell<HashMap<String, nix::unistd::Pid>>,
    /// The floating "Starting <App>..." pill shown while `pending_launch`
    /// is `Some` - see `show_launch_banner()`. A sibling overlay child of
    /// `stack`, not part of it, so it stays visible across whichever view
    /// happens to be showing underneath (normally Home, since that is the
    /// only place a launch can be triggered from).
    launch_banner: gtk::Widget,
    launch_banner_label: gtk::Label,
    launch_banner_spinner: gtk::Spinner,
    /// `Some` from `show_launch_banner()` until the compositor reports a
    /// window (hide_overlay_unconditional()) or `watch_pending_launch()`
    /// gives up - see `PendingLaunch`.
    pending_launch: RefCell<Option<PendingLaunch>>,
    launch_generation: Cell<u64>,
    /// Single-app mode's "close the running app first?" popover, paired
    /// with the app card it is anchored to - see
    /// `confirm_replace_running_app()`.
    launch_confirm: RefCell<Option<(gtk::Popover, gtk::Button)>>,
    /// Bumped per confirmed replace, so a superseded wait in
    /// `replace_running_app()` stops instead of also launching.
    replace_generation: Cell<u64>,
    /// True while `replace_running_app()` waits for the old app to go
    /// away; single-app mode refuses other launches meanwhile.
    replace_in_progress: Cell<bool>,
    /// Single-app mode: the app launched while nothing was running and
    /// when, held until its first window shows up (`set_apps_running()`
    /// or the toplevel list) or `LAUNCH_RESERVATION_TIMEOUT`. Unlike `pending_launch`, which
    /// only drives the banner and clears on overlay-hide, this outlives a
    /// splash screen or a slow start - see `launch_reserved()`.
    launch_reservation: RefCell<Option<(String, Instant)>>,
    /// A Steam game launch (name, start) that hasn't produced a non-Steam
    /// window yet. Steam's own launch window opens and closes before the
    /// game appears; this keeps the shell from showing a bare Home (and
    /// accepting a second launch) in that gap - see
    /// `steam_launch_pending()`. The bool is set once the windows have all
    /// closed after the launch (Steam's launch window going away); the
    /// next window, or the next time they all close, then ends the launch.
    steam_launch: RefCell<Option<(String, Instant, bool)>>,
    ipc: IpcHandle,
    gamepad: GamepadHandle,
    selected: RefCell<Option<gtk::Widget>>,
    /// Guide tap-vs-hold state - see handle_gamepad_event()'s Guide
    /// handling.
    guide_hold_source: RefCell<Option<glib::SourceId>>,
    guide_handled: Cell<bool>,
    /// L1+L2+R1+R2 held-together timer for the MSI Claw controller-mode
    /// fix chord - see `track_controller_fix_chord()`. A dedicated
    /// `TdpManagerClient` rather than sharing settings_perf_ui's own (that
    /// one is only constructed lazily when the Settings page is first
    /// built, and this chord must work even if Settings has never been
    /// opened) - cheap to hold a second idle instance, see that type's own
    /// doc comment on `try_reconnect()` being safe to call often.
    controller_fix_client: TdpManagerClient,
    controller_fix_hold_source: RefCell<Option<glib::SourceId>>,
    controller_fix_l1_down: Cell<bool>,
    controller_fix_r1_down: Cell<bool>,
    controller_fix_l2_down: Cell<bool>,
    controller_fix_r2_down: Cell<bool>,
    /// Whether `handle_msi_claw_drift_detected()` is allowed to actually
    /// request a live fix, or only log the detection - see that
    /// function's own doc comment and DPAD_DEBUG_NOTES.md's continuous-
    /// drift-detection entry for the staged-rollout reasoning. Read once
    /// at startup from `GAMEPAD_MSI_DRIFT_AUTOFIX` (snap/snapcraft.yaml
    /// ships it `"0"` by default).
    drift_autofix_enabled: bool,
    last_msi_drift_fix: Cell<Option<Instant>>,
    msi_drift_fix_attempts: Cell<u32>,
    /// `Some` unless the compositor did not offer
    /// zwp_virtual_keyboard_manager_v1 - see `VkbdClient::new()`. When
    /// absent, the on-screen keyboard still shows (so its Settings-entry
    /// use still works once that lands) but typing into another
    /// application's surface silently does nothing.
    vkbd: Option<Rc<VkbdClient>>,
    /// The one keycode currently held down for keyboard passthrough (see
    /// `forward_pad_as_keyboard_key()`), so a release is delivered even if
    /// the launcher opened while the button was held.
    passthrough_keycode: Cell<Option<evdev::KeyCode>>,
    osk_window: gtk::Window,
    /// The system-wide keyboard - types into whatever app has focus
    /// through `vkbd` (see `osk::VkbdTarget`).
    osk: Rc<osk::Keyboard>,
    osk_visible: Cell<bool>,
    /// `Some` unless the compositor did not offer
    /// zwlr_virtual_pointer_manager_v1 - see `VpointerClient::new()`.
    vpointer: Option<VpointerClient>,
    /// Current stick-driven pointer position, in output pixels. There is
    /// no way to read the compositor's own cursor position back, so this
    /// is authoritative on our side and just mirrored to it.
    pointer_x: Cell<f64>,
    pointer_y: Cell<f64>,
    /// True while the pointer sits in the corner `park_pointer_offscreen()`
    /// tucked it into rather than at `pointer_x`/`pointer_y`.
    pointer_parked: Cell<bool>,
    /// When stick or trigger input last poked Mir's idle timer - see
    /// `keep_display_awake()`.
    last_analog_wake: Cell<Option<Instant>>,
    /// Set on every real stick motion, cleared (and the pointer parked -
    /// see `park_pointer_offscreen()`) once it has sat still for
    /// `POINTER_IDLE_HIDE_MS`.
    pointer_idle_source: RefCell<Option<glib::SourceId>>,
    /// Armed by `reset_auto_suspend_timer()` whenever `apps_running` is
    /// false (i.e. the user is sitting at the launcher, not in a game) and
    /// cleared on every gamepad input - see that function's own doc
    /// comment. `None` while a game/app owns the screen, since we never
    /// want to auto-suspend out from under one.
    auto_suspend_source: RefCell<Option<glib::SourceId>>,
    /// Armed by `reset_blank_lock_timer()` on the same schedule as
    /// `auto_suspend_source` above, just shorter - see that function's own
    /// doc comment.
    blank_lock_source: RefCell<Option<glib::SourceId>>,
    /// The idle-lock timer fired, but the display is most likely blank
    /// and a lock surface mapped onto a powered-off output is rejected by
    /// Mir (see `lock_after_display_wake()`), so the lock waits for the
    /// first input, which wakes the display first.
    lock_pending: Cell<bool>,
    /// The short wait between waking the display and mapping the lock.
    lock_wake_source: RefCell<Option<glib::SourceId>>,
    /// Desktop-file ids of apps that handle raw gamepad input natively
    /// and should not receive keyboard/pointer emulation - see
    /// `gp_shell::native_gamepad`.
    native_gamepad_ids: HashSet<String>,
    /// Snaps with the `joystick` interface connected, from gamepadd - they
    /// read the pad themselves and get no emulation either, see
    /// `refresh_joystick_snaps()` and
    /// `native_gamepad::wants_emulation()`.
    joystick_snaps: RefCell<HashSet<String>>,
    /// How many toplevels were open at the last change, so a new window
    /// opening can be told apart from a title change - see
    /// `refresh_joystick_snaps()`.
    toplevel_count: Cell<usize>,
    /// Kept alive for the process lifetime once `watch_curated_list()`
    /// arms it - dropping a `GFileMonitor` stops its "changed" signal.
    /// `None` if there is no curated list to watch, or the watch itself
    /// could not be set up.
    list_monitor: RefCell<Option<gio::FileMonitor>>,
    /// Debounce timer for `list_monitor`'s "changed" signal - see
    /// `watch_curated_list()`.
    list_reload_source: RefCell<Option<glib::SourceId>>,
    /// The corner performance HUD - see hud.rs. Toggled by the Guide+Y
    /// chord in handle_guide_button()/handle_gamepad_event().
    hud: Rc<hud::Hud>,
    /// Volume on-screen display - see volume_osd.rs. Shown whenever a
    /// hardware volume key fires (VolumeUp/VolumeDown/VolumeMute events
    /// from gamepad.rs's keyboard listener).
    volume_osd: Rc<volume_osd::VolumeOsd>,
    /// Screen-edge gesture guide (the ring + direction/distance arrow) -
    /// see edge_gesture_overlay.rs. Driven by "edge-gesture-*" commands
    /// from the compositor's handle_edge_gesture_touch().
    edge_gesture_overlay: Rc<edge_gesture_overlay::EdgeGestureOverlay>,
    /// Tracks whether Guide is currently held, so Y (or a future chord
    /// button) can tell "this press is part of a Guide chord" apart from
    /// its own normal tap/hold meaning - see handle_guide_button().
    guide_down: Cell<bool>,
    /// Whether Select is currently held, so the Guide+Select chord also
    /// fires when Select lands first (or in the same poll as) Guide - the
    /// Legion Go S's Guide arrives on a separate raw-HID channel, so the
    /// two events have no guaranteed order.
    select_down: Cell<bool>,
    /// Set when a chord fires while Guide is down, so Guide's own release
    /// handler skips its normal tap/hold action instead of *also* toggling
    /// Home or opening the switcher immediately after.
    guide_chord_consumed: Cell<bool>,
    /// The PIN lock screen - see lock_screen.rs. While it is up (like
    /// first-boot setup below), `modal_active()` keeps the launcher,
    /// system keyboard and compositor shortcuts out of the way and every
    /// gamepad press goes to it alone.
    lock: Rc<lock_screen::LockScreen>,
    /// `Some` while first-boot setup is running - see oobe_ui.rs.
    oobe: RefCell<Option<Rc<oobe_ui::Oobe>>>,
    /// Kept alive so logind's PrepareForSleep keeps reaching us - see
    /// `watch_sleep()`.
    sleep_watcher: RefCell<Option<Rc<power::SleepWatcher>>>,
}

/// gtk4-layer-shell hooks Wayland calls by symbol interposition, which only
/// works if it is resolved ahead of the real libwayland-client in the
/// process's global symbol scope. Since shell/src/toplevels.rs links
/// wayland-client directly (to bind zwlr_foreign_toplevel_manager_v1 on
/// GDK's own connection - see its module doc comment), that ordering is no
/// longer guaranteed by plain linking alone, and every layer-shell window
/// silently fails to anchor ("GtkWindow is not a layer surface"). The
/// upstream-documented fix (see libgtk4-layer-shell.so's own "Failed to
/// initialize layer surface" string) is `LD_PRELOAD`; since that has to be
/// set before the dynamic linker resolves the binary's own dependencies,
/// the only place to do it from inside the binary itself is to check for
/// it and, if missing, re-exec with it set.
fn ensure_layer_shell_preloaded() {
    const REEXEC_MARKER: &str = "GAMEPAD_SHELL_LD_PRELOAD_SET";
    if std::env::var_os(REEXEC_MARKER).is_some() {
        return; // already re-exec'd once - never loop.
    }

    let Some(library_path) = find_layer_shell_library() else {
        tracing::warn!("cannot locate libgtk4-layer-shell.so via ldconfig; layer-shell windows may fail to anchor");
        return;
    };

    let mut preload = std::env::var("LD_PRELOAD").unwrap_or_default();
    if preload.split(':').any(|entry| entry == library_path) {
        return; // somehow already set correctly - nothing to do.
    }
    if !preload.is_empty() {
        preload.push(':');
    }
    preload.push_str(&library_path);

    let Ok(exe) = std::env::current_exe() else {
        return;
    };

    use std::os::unix::process::CommandExt;
    let error = std::process::Command::new(exe)
        .args(std::env::args_os().skip(1))
        .env("LD_PRELOAD", preload)
        .env(REEXEC_MARKER, "1")
        .exec(); // replaces this process; only returns on failure to exec

    tracing::error!(%error, "failed to re-exec with LD_PRELOAD set for gtk4-layer-shell");
}

/// `ldconfig -p` output is stable across distros: one "name (arch) =>
/// path" line per cached library, name-sorted, so this needs no
/// architecture-specific multiarch tuple (x86_64-linux-gnu,
/// aarch64-linux-gnu, ...) hardcoded.
fn find_layer_shell_library() -> Option<String> {
    let output = std::process::Command::new("ldconfig")
        .arg("-p")
        .output()
        .ok()?;
    let stdout = String::from_utf8_lossy(&output.stdout);

    stdout.lines().find_map(|line| {
        let (name, path) = line.trim().split_once(" => ")?;
        name.trim()
            .starts_with("libgtk4-layer-shell.so")
            .then(|| path.trim().to_string())
    })
}

/// Routes `tracing` output to journald (or stderr, when no journald socket
/// is reachable) so `tracing::warn!`/`debug!` calls actually show up
/// somewhere - without this, every `tracing` call in this binary is a
/// silent no-op (confirmed live: `RUST_LOG=debug` plus a real power-key
/// failure produced nothing in `journalctl`), which made a real
/// logind-Inhibit failure impossible to diagnose from the outside. Mirrors
/// `btinputd::init_logging()`.
fn init_logging() {
    use tracing_subscriber::prelude::*;

    let env_filter = tracing_subscriber::EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info"));

    let registry = tracing_subscriber::registry().with(env_filter);

    match tracing_journald::layer() {
        Ok(journald) => registry.with(journald).init(),
        Err(_) => registry.with(tracing_subscriber::fmt::layer()).init(),
    }
}

fn main() -> glib::ExitCode {
    init_logging();

    // Forgotten-PIN recovery (see docs/device-pin.md): run as the device
    // user, e.g. over SSH, or through the snap's `reset-pin` app.
    if std::env::args().nth(1).as_deref() == Some("--reset-pin") {
        // Only this account's own (pre-gamepadd) copy. Once gamepadd
        // holds the PIN, resetting it needs root:
        // `sudo gamepad-shell.reset-pin`.
        let store = gp_shell::device_pin::PinStore::default();
        return match store.remove_local() {
            Ok(()) => {
                println!("Local device PIN removed ({}).", store.pin_path().display());
                println!("If the device still asks for a PIN, gamepadd holds it: run `sudo gamepad-shell.reset-pin` (snap) or `sudo /usr/libexec/gamepadd --reset-pin`.");
                glib::ExitCode::SUCCESS
            }
            Err(error) => {
                eprintln!("Could not remove the device PIN ({}): {error}", store.pin_path().display());
                glib::ExitCode::FAILURE
            }
        };
    }

    ensure_layer_shell_preloaded();

    // The chosen language has to be in the environment before GTK (or
    // anything else) reads it; GTK is then told not to call setlocale()
    // itself, so the locale set here is the one in effect.
    gp_shell::language::apply_to_env();
    gp_shell::i18n::set_locale_from_env();
    gp_shell::i18n::init();
    gtk::disable_setlocale();
    tracing::info!(
        lang = ?std::env::var_os("LANG"),
        language = ?std::env::var_os("LANGUAGE"),
        "interface language"
    );

    let app = adw::Application::builder()
        .application_id("com.ubuntu.Gamepad")
        .build();

    app.connect_activate(|app| {
        adw::StyleManager::default().set_color_scheme(adw::ColorScheme::ForceDark);
        gp_shell::style::load_style();
        gp_shell::language::sync_session_locale();

        let connection = gio::bus_get_sync(gio::BusType::System, gio::Cancellable::NONE)
            .inspect_err(|error| tracing::debug!(%error, "cannot reach the system bus"))
            .ok();
        let seeded = connection
            .as_ref()
            .is_none_or(gp_shell::seeding_gate::is_snapd_seeded);

        if seeded {
            activate_main_ui(app);
        } else {
            wait_for_seeding_then_activate(app, connection);
        }
    });

    app.run()
}

/// See seeding_gate's doc comment for why this gate exists at all: on a
/// slow first boot, this shell can start minutes before snapd has
/// finished seeding - Bluetooth/network are not actually broken then,
/// just not installed yet. Holds a plain "Setting up your device..."
/// window up (`build_setting_up_window()`) and re-polls at
/// SEEDING_POLL_INTERVAL until seeding completes, then tears that window
/// down and runs the exact same activation (`activate_main_ui()`) an
/// already-seeded boot would have run immediately.
fn wait_for_seeding_then_activate(app: &adw::Application, connection: Option<gio::DBusConnection>) {
    let gate = build_setting_up_window(app);

    let app = app.clone();
    glib::source::timeout_add_local(SEEDING_POLL_INTERVAL, move || {
        if !connection
            .as_ref()
            .is_none_or(gp_shell::seeding_gate::is_snapd_seeded)
        {
            return glib::ControlFlow::Continue;
        }
        gate.close();
        activate_main_ui(&app);
        glib::ControlFlow::Break
    });
}

/// A plain full-screen "Setting up your device..." window, shown over
/// the compositor's own default (blank) background while
/// wait_for_seeding_then_activate() waits out first-boot snapd seeding -
/// nothing from the real UI (wallpaper, overlay, OSK, gamepad/IPC
/// clients) exists yet at this point, so this is deliberately
/// self-contained rather than reusing build_background_window().
fn build_setting_up_window(app: &adw::Application) -> gtk::Window {
    let window = gtk::Window::new();
    window.init_layer_shell();
    window.set_namespace(Some("gamepad-setting-up"));
    window.set_layer(Layer::Overlay);
    window.set_keyboard_mode(KeyboardMode::Exclusive);
    for edge in [Edge::Left, Edge::Right, Edge::Top, Edge::Bottom] {
        window.set_anchor(edge, true);
    }
    window.set_exclusive_zone(-1);
    window.add_css_class("setting-up-window");

    let content = gtk::Box::new(gtk::Orientation::Vertical, 16);
    content.set_valign(gtk::Align::Center);
    content.set_halign(gtk::Align::Center);
    content.set_vexpand(true);
    content.set_hexpand(true);

    let spinner = gtk::Spinner::new();
    spinner.set_spinning(true);
    spinner.set_width_request(48);
    spinner.set_height_request(48);
    content.append(&spinner);

    let label = gtk::Label::new(Some(&gettext("Setting up your device\u{2026}")));
    label.add_css_class("setting-up-label");
    content.append(&label);

    window.set_child(Some(&content));
    app.add_window(&window);
    window.present();
    window
}

/// Builds and shows the real shell UI - background/overlay/OSK windows,
/// the gamepad/IPC clients, and every callback wired up to them. Run
/// immediately from `connect_activate` when snapd is already seeded (the
/// common case: every boot but a slow first one), or once
/// `wait_for_seeding_then_activate()`'s poll clears otherwise - either
/// way this is the entire app, unconditionally.
fn activate_main_ui(app: &adw::Application) {
    // Before anything below gets a chance to write a setting of its own
    // - see oobe::migrate_existing_install().
    // Device-wide settings (display layout, manual time zone and network
    // time, setup done) move from this account to gamepadd once - see
    // device_settings.rs. Before migrate_existing_install() reads them.
    gp_shell::device_settings::migrate_to_daemon();
    let run_setup = gp_shell::oobe::migrate_existing_install();
    if run_setup && gp_shell::oobe::saved_step().is_none() {
        gp_shell::oobe::save_step(gp_shell::oobe::Step::Language);
    }

    // Deferred to the next idle main-loop tick rather than run in-line
    // here: both do synchronous D-Bus setup (bus connect, proxy
    // construction, possibly systemd-timedated activation) that
    // otherwise runs before any window in this function has a chance to
    // actually get composited. Idle priority (weaker than the frame
    // clock's) is what lets the background/overlay windows built below
    // get their first real frame out to the compositor before this
    // runs.
    glib::source::idle_add_local_once(|| {
        maybe_autodetect_timezone();
        maybe_enable_ntp();
    });

    let catalog = AppCatalog::new();

    // Spawned before the windows exist (unlike the toplevel/vkbd
    // clients below) because build_overlay_window() needs a clone of
    // `ipc` up front: the Settings sidebar's Display page sends
    // "display-select"/"display-list" over it - see settings_ui.rs.
    let (ipc, ipc_events) = ipc::spawn();
    let (gamepad, gamepad_events) = gamepad::spawn();

    // Decoded once and shared between the background window and the
    // overlay's own opaque backdrop - see build_wallpaper_backdrop().
    let wallpaper = load_wallpaper_texture();
    build_background_window(app, wallpaper.as_ref());
    let overlay = build_overlay_window(app, &catalog, ipc.clone(), wallpaper.as_ref());
    let osk_window = build_osk_window(app);
    let hud = hud::build(app, ipc.clone());
    let volume_osd = volume_osd::build(app);
    let edge_gesture_overlay = edge_gesture_overlay::build(app);
    // Hand a PIN kept in this account's own state over to gamepadd
    // (device_pin.rs's doc comment), before anything asks whether one is
    // set.
    gp_shell::device_pin::migrate_to_daemon();
    let lock = lock_screen::build(app);
    let oobe = run_setup.then(|| oobe_ui::build(app));

    // Built after `hud` (the QAM's Performance tab reuses its Rc<Hud>
    // rather than a second HUD instance) and added into the already-built
    // overlay's Stack directly, rather than threaded through
    // build_overlay_window() itself - see qam_ui.rs's module doc comment.
    let qam = qam_ui::build_qam_page(hud.clone());
    overlay.stack.add_named(&qam_ui::widget(&qam), Some("qam"));

    // Same "built after, added into the already-built overlay's Stack
    // directly" shape as `qam` just above - see controller_test_ui.rs's
    // own module doc comment.
    let controller_test = controller_test_ui::build_page();
    overlay.stack.add_named(&controller_test_ui::widget(&controller_test), Some("controller-test"));

    // Same shape again - see app_store_ui.rs's own module doc comment for
    // why this page needs to be wired to main.rs directly (its
    // on_changed callback below) rather than living purely in the
    // gp_shell library crate like qam_ui/controller_test_ui's own pages
    // do not need to.
    let store = app_store_ui::build_store_page();
    overlay.stack.add_named(&with_wallpaper_backdrop(&app_store_ui::widget(&store), wallpaper.as_ref()), Some("store"));

    // Must come after the windows exist: binding either protocol needs
    // a display, and the toplevel manager immediately reports any
    // toplevels already open.
    let display = gtk::prelude::WidgetExt::display(&overlay.window);
    let toplevel_client = ToplevelClient::new(&display);
    let vkbd = VkbdClient::new(&display).map(Rc::new);
    osk_window.target.set_client(vkbd.clone());

    // NULL/None when the compositor does not offer the protocol; the
    // stick then simply does nothing outside the launcher's own
    // d-pad-driven nav.
    let vpointer = VpointerClient::new(&display);
    let (width, height) = output_size(&overlay.window);

    let native_gamepad_ids = native_gamepad::load_native_gamepad_ids();

    let mut hint_glyphs = overlay.hint_glyphs;
    hint_glyphs.extend(qam_ui::hint_glyphs(&qam));
    hint_glyphs.extend(lock.hint_glyphs());
    if let Some(oobe) = &oobe {
        hint_glyphs.extend(oobe.hint_glyphs());
    }

    let state = Rc::new(ShellState {
        overlay_window: overlay.window,
        stack: overlay.stack,
        app_grid: overlay.app_grid,
        tile_metrics: compute_tile_metrics(height),
        empty_state: overlay.empty_state,
        grid_scroller: overlay.grid_scroller,
        source_label: overlay.source_label,
        y_hint_label: overlay.y_hint_label,
        store_button: overlay.store_button,
        settings_button: overlay.settings_button,
        settings: overlay.settings,
        qam,
        controller_test,
        store,
        volume_button: overlay.volume_button,
        volume_popover: overlay.volume_popover,
        power_button: overlay.power_button,
        power_popover: overlay.power_popover,
        lock_button: overlay.lock_button,
        player_button: overlay.player_button,
        reboot_button: overlay.reboot_button,
        switcher_strip: overlay.switcher_strip,
        switcher_scroller: overlay.switcher_scroller,
        switcher_empty: overlay.switcher_empty,
        switcher_cards: RefCell::new(Vec::new()),
        switcher_index: Cell::new(0),
        app_buttons: RefCell::new(overlay.app_buttons.clone()),
        hint_glyphs: RefCell::new(hint_glyphs),
        shoulder_hint_label: overlay.shoulder_hint_label,
        view: Cell::new(View::Home),
        catalog: RefCell::new(catalog),
        overlay_visible: Cell::new(false),
        favorite_hold_source: RefCell::new(None),
        favorite_held: Cell::new(false),
        toplevels: RefCell::new(toplevel_client),
        apps_running: Cell::new(false),
        launch_pids: RefCell::new(HashMap::new()),
        launch_banner: overlay.launch_banner,
        launch_banner_label: overlay.launch_banner_label,
        launch_banner_spinner: overlay.launch_banner_spinner,
        pending_launch: RefCell::new(None),
        launch_generation: Cell::new(0),
        launch_confirm: RefCell::new(None),
        replace_generation: Cell::new(0),
        replace_in_progress: Cell::new(false),
        launch_reservation: RefCell::new(None),
        steam_launch: RefCell::new(None),
        ipc,
        gamepad,
        selected: RefCell::new(None),
        guide_hold_source: RefCell::new(None),
        guide_handled: Cell::new(false),
        controller_fix_client: TdpManagerClient::new(),
        controller_fix_hold_source: RefCell::new(None),
        controller_fix_l1_down: Cell::new(false),
        controller_fix_r1_down: Cell::new(false),
        controller_fix_l2_down: Cell::new(false),
        controller_fix_r2_down: Cell::new(false),
        drift_autofix_enabled: std::env::var("GAMEPAD_MSI_DRIFT_AUTOFIX").as_deref() == Ok("1"),
        last_msi_drift_fix: Cell::new(None),
        msi_drift_fix_attempts: Cell::new(0),
        vkbd,
        passthrough_keycode: Cell::new(None),
        osk_window: osk_window.window,
        osk: osk_window.keyboard,
        osk_visible: Cell::new(false),
        vpointer,
        pointer_x: Cell::new(width as f64 / 2.0),
        pointer_y: Cell::new(height as f64 / 2.0),
        pointer_parked: Cell::new(false),
        last_analog_wake: Cell::new(None),
        pointer_idle_source: RefCell::new(None),
        auto_suspend_source: RefCell::new(None),
        blank_lock_source: RefCell::new(None),
        lock_pending: Cell::new(false),
        lock_wake_source: RefCell::new(None),
        native_gamepad_ids,
        joystick_snaps: RefCell::new(HashSet::new()),
        toplevel_count: Cell::new(0),
        list_monitor: RefCell::new(None),
        list_reload_source: RefCell::new(None),
        hud,
        volume_osd,
        edge_gesture_overlay,
        guide_down: Cell::new(false),
        select_down: Cell::new(false),
        guide_chord_consumed: Cell::new(false),
        lock,
        oobe: RefCell::new(oobe),
        sleep_watcher: RefCell::new(None),
    });

    // Wires the Store page's post-install/remove callback now that
    // `state` (and the curated catalog/app grid it owns) actually exists
    // - see app_store_ui.rs's own module doc comment for why this lives
    // here rather than inside that module.
    {
        let state = state.clone();
        app_store_ui::set_on_changed(&state.store.clone(), move || {
            state.catalog.borrow_mut().reload();
            rebuild_app_grid(&state);
        });
    }

    watch_curated_list(&state);
    refresh_joystick_snaps(&state);

    // Applies the real controller kind (build_hint_bar() defaulted to
    // Xbox glyphs before any device was known) and arms the live
    // refresh for future hotplugs/kind changes.
    refresh_hint_glyphs(&state);

    for (button, id, _) in overlay.app_buttons {
        let state = state.clone();
        button.connect_clicked(move |_| launch_app(&state, &id));
    }

    {
        let store_button = state.store_button.clone();
        let state = state.clone();
        store_button.connect_clicked(move |_| toggle_store(&state));
    }

    {
        let settings_button = state.settings_button.clone();
        let state = state.clone();
        settings_button.connect_clicked(move |_| show_overlay(&state, View::Settings));
    }

    {
        let power_button = state.power_button.clone();
        let state = state.clone();
        power_button.connect_clicked(move |_| {
            if state.power_popover.is_visible() {
                state.power_popover.popdown();
            } else {
                open_power_popover(&state);
            }
        });
    }

    {
        let lock_state = state.clone();
        state.lock_button.connect_clicked(move |_| {
            lock_state.power_popover.popdown();
            lock_device(&lock_state);
        });
    }
    {
        let switch_state = state.clone();
        state.player_button.connect_clicked(move |_| {
            if switch_state.lock.open_switcher() {
                if let Some(oobe) = switch_state.oobe.borrow().as_ref() {
                    oobe.set_suspended(true);
                }
                enter_modal(&switch_state);
            }
        });
    }

    {
        let power_popover = state.power_popover.clone();
        let state = state.clone();
        power_popover.connect_closed(move |_| {
            if state.overlay_visible.get() {
                state.power_button.grab_focus();
            }
        });
    }

    // Volume's own toggle-open/toggle-closed click handler is built
    // in build_top_bar() instead (self-contained there - it never
    // needs ShellState, unlike this one, which needs
    // overlay_visible to avoid grabbing focus while the overlay
    // itself is on its way down).
    {
        let volume_popover = state.volume_popover.clone();
        let state = state.clone();
        volume_popover.connect_closed(move |_| {
            if state.overlay_visible.get() {
                state.volume_button.grab_focus();
            }
        });
    }

    {
        let hide_state = state.clone();
        state.osk.set_on_hide(move || hide_osk(&hide_state));
        let dock_state = state.clone();
        state.osk.set_on_dock(move || {
            let prefs = osk::prefs::prefs();
            let next = if prefs.dock() == osk::prefs::Dock::Top { osk::prefs::Dock::Bottom } else { osk::prefs::Dock::Top };
            prefs.set_dock(next);
            apply_osk_dock(&dock_state.osk_window);
        });
    }

    // Keyboard equivalents for every gamepad action - see
    // on_overlay_key()'s doc comment.
    {
        let overlay_window = state.overlay_window.clone();
        let keys = gtk::EventControllerKey::new();
        let state = state.clone();
        keys.set_propagation_phase(gtk::PropagationPhase::Capture);
        let key_state = state.clone();
        keys.connect_key_pressed(move |_controller, keyval, _keycode, _modifiers| {
            if lock_if_pending(&key_state) {
                return glib::Propagation::Stop;
            }
            on_overlay_key(&key_state, keyval)
        });
        overlay_window.add_controller(keys);

        // A mouse or touch wakes the display on its own too.
        let motion = gtk::EventControllerMotion::new();
        motion.set_propagation_phase(gtk::PropagationPhase::Capture);
        let motion_state = state.clone();
        motion.connect_motion(move |_controller, _x, _y| {
            lock_if_pending(&motion_state);
        });
        state.overlay_window.add_controller(motion);
    }

    wire_focus_highlight(&state);
    wire_channels(&state, ipc_events, gamepad_events);
    reset_auto_suspend_timer(&state);
    reset_blank_lock_timer(&state);

    // Same order as C's on_activate(): build everything, then show.
    show_overlay(&state, View::Home);

    wire_modals(&state);
}

// ------------------------------------------------------ setup and lock

/// Whether the lock screen or first-boot setup owns the screen - see
/// `ShellState::lock`.
fn modal_active(state: &Rc<ShellState>) -> bool {
    state.lock.is_locked() || state.oobe.borrow().is_some()
}

/// Starts first-boot setup (if due), locks the device at startup if a PIN
/// is set - a reboot must not be a way around the lock - and starts
/// watching for sleep.
fn wire_modals(state: &Rc<ShellState>) {
    {
        let weak = Rc::downgrade(state);
        state.lock.set_on_unlock(move || {
            let Some(state) = weak.upgrade() else { return };
            let oobe = state.oobe.borrow().clone();
            match oobe {
                Some(oobe) => oobe.set_suspended(false),
                None => leave_modal(&state),
            }
        });
    }

    let oobe = state.oobe.borrow().clone();
    if let Some(oobe) = oobe {
        let weak = Rc::downgrade(state);
        oobe.set_pad_kind(move || weak.upgrade().map_or_else(PadKind::fallback, |state| state.gamepad.kind()));
        let weak = Rc::downgrade(state);
        oobe.set_on_finish(move || {
            let Some(state) = weak.upgrade() else { return };
            state.oobe.borrow_mut().take();
            leave_modal(&state);
        });
        enter_modal(state);
        oobe.start();
    }

    // Just handed the device over from another player's lock screen,
    // with this player's PIN: start unlocked (see profiles.rs).
    if gp_shell::profiles::consume_unlock() {
        tracing::info!("started by a player switch; skipping the lock screen");
    } else if state.lock.show_player_picker() {
        // Several players: choose who is playing before anything else.
        if let Some(oobe) = state.oobe.borrow().as_ref() {
            oobe.set_suspended(true);
        }
        enter_modal(state);
    } else {
        lock_device(state);
    }

    let weak = Rc::downgrade(state);
    let watcher = power::SleepWatcher::new(move |going_down| {
        let Some(state) = weak.upgrade() else { return };
        if !going_down {
            // Covers a suspend the lock screen somehow missed going
            // down (e.g. no inhibitor could be taken).
            lock_device(&state);
            // A controller wake-up press is consumed by the resume itself
            // (and the pad re-enumerates), so no input event ever reaches
            // Mir to un-blank the display. Nudge it ourselves, repeating
            // briefly since the outputs may still be coming back.
            for delay_ms in [0, 400, 1200] {
                let weak = Rc::downgrade(&state);
                glib::source::timeout_add_local_once(Duration::from_millis(delay_ms), move || {
                    if let Some(state) = weak.upgrade() {
                        wake_display(&state);
                    }
                });
            }
            return;
        }
        lock_device(&state);
        // Give the compositor a moment to put the lock screen on
        // screen before letting the suspend go ahead, so the frame
        // shown on resume is already the lock screen.
        let weak = Rc::downgrade(&state);
        glib::source::timeout_add_local_once(LOCK_BEFORE_SLEEP, move || {
            if let Some(watcher) = weak.upgrade().and_then(|state| state.sleep_watcher.borrow().clone()) {
                watcher.release_inhibitor();
            }
        });
    });
    *state.sleep_watcher.borrow_mut() = watcher;
}

/// Shows the lock screen if a PIN is set; `false` if there is none.
fn lock_device(state: &Rc<ShellState>) -> bool {
    state.lock_pending.set(false);
    if !state.lock.lock() {
        return false;
    }
    if let Some(oobe) = state.oobe.borrow().as_ref() {
        oobe.set_suspended(true);
    }
    enter_modal(state);
    true
}

/// Pops up the power menu, offering "Lock Device" only while a PIN is set
/// (without one there is nothing to unlock with).
fn open_power_popover(state: &Rc<ShellState>) {
    let can_lock = gp_shell::device_pin::PinStore::default().is_set();
    state.lock_button.set_visible(can_lock);
    state.power_popover.popup();
    if can_lock {
        state.lock_button.grab_focus();
    } else {
        state.reboot_button.grab_focus();
    }
}

/// Clears the launcher and system keyboard away for a modal window.
fn enter_modal(state: &Rc<ShellState>) {
    if let Some(source) = state.controller_fix_hold_source.borrow_mut().take() {
        source.remove();
    }
    hide_osk(state);
    hide_overlay_unconditional(state);
    sync_gamepad_grab(state);
    sync_hud_visibility(state);
}

/// Puts things back once the last modal window is gone.
fn leave_modal(state: &Rc<ShellState>) {
    if modal_active(state) {
        return;
    }
    sync_gamepad_grab(state);
    sync_hud_visibility(state);
    if !state.apps_running.get() {
        show_overlay(state, View::Home);
    }
    reset_auto_suspend_timer(state);
    reset_blank_lock_timer(state);
}

// -------------------------------------------------------------- interaction

/// Syncs the HUD visibility with the current game state: only visible
/// while an application/game actually owns the screen (apps_running is true)
/// and the shell overlay is hidden. Never renders over the shell itself.
fn sync_hud_visibility(state: &Rc<ShellState>) {
    let game_active = state.apps_running.get() && !state.overlay_visible.get() && !modal_active(state);
    hud::set_game_active(&state.hud, game_active);
}

/// Updates apps_running, and - if the last app just closed on its own
/// rather than via an explicit hide_overlay()/button-press call (see
/// that function's own `!apps_running` guard for the other half of this
/// same problem) - shows Home so the user isn't left staring at nothing.
/// Confirmed on a real boot this gap was real: quitting Steam from its
/// own UI left the screen blank with no visible way back (Guide still
/// worked, it just wasn't obvious that was the fix, and looked like the
/// shell itself had crashed).
fn set_apps_running(state: &Rc<ShellState>, running: bool) {
    if running {
        let mut pending = state.steam_launch.borrow_mut();
        if pending.as_ref().is_some_and(|(_, _, gap_seen)| *gap_seen) {
            *pending = None;
        }
        drop(pending);
        // The reserved launch produced a window; from here on it is a
        // running app (or, if it exits, nothing), not a pending one.
        state.launch_reservation.borrow_mut().take();
    }
    let was_running = state.apps_running.replace(running);
    // The launch the banner was tracking has produced a window or ended
    // with the app gone; nothing is "starting" any more. (A Steam launch
    // still waiting for its game keeps it - see `steam_launch_pending()`.)
    if state.pending_launch.borrow().is_some() && steam_launch_pending(state).is_none() {
        clear_launch_banner(state);
    }
    if !running {
        let gap_seen = state.steam_launch.borrow().as_ref().is_some_and(|(_, _, gap)| *gap);
        if gap_seen && was_running {
            // The game itself ran and has now quit: nothing left to wait for.
            state.steam_launch.borrow_mut().take();
            clear_launch_banner(state);
        }
        if let Some(name) = steam_launch_pending(state) {
            if let Some(pending) = state.steam_launch.borrow_mut().as_mut() {
                pending.2 = true;
            }
            // Steam's launch window closed before the game's own window
            // opened: keep showing "Starting <game>..." instead of a bare
            // Home that looks like the launch failed.
            if !state.overlay_visible.get() {
                show_overlay(state, View::Home);
            }
            if !state.launch_banner.is_visible() {
                show_launch_banner_with_timeout(state, &name, None, STEAM_LAUNCH_TIMEOUT);
            }
            reserve_single_app_launch(state, &name);
        } else if was_running && !state.overlay_visible.get() {
            show_overlay(state, View::Home);
        }
    }
    // A game opening/closing is exactly when the auto-suspend gate itself
    // changes - see `reset_auto_suspend_timer()`'s own doc comment.
    if was_running != running {
        reset_auto_suspend_timer(state);
        reset_blank_lock_timer(state);
        sync_hud_visibility(state);
    }
}

/// (Re)arms the idle-suspend timer: cancels whatever is currently pending,
/// then - only while `apps_running` is false, i.e. nothing but our own
/// launcher owns the screen - schedules a fresh `AUTO_SUSPEND_IDLE`
/// countdown to `power::suspend()` the machine. Called on every real
/// gamepad input (`handle_gamepad_event()`) and every `apps_running`
/// transition (`set_apps_running()`), so the countdown restarts from
/// scratch on any sign of life and never fires at all while a game is
/// open. The fired timeout re-arms itself once it is done (still gated on
/// `apps_running`) so a device left idle after resuming - e.g. some
/// spurious wakeup with nobody actually there - goes straight back to
/// sleep instead of staying awake indefinitely.
fn reset_auto_suspend_timer(state: &Rc<ShellState>) {
    if let Some(source) = state.auto_suspend_source.borrow_mut().take() {
        source.remove();
    }
    if state.apps_running.get() {
        return;
    }
    let timer_state = state.clone();
    let source = glib::source::timeout_add_local_once(AUTO_SUSPEND_IDLE, move || {
        timer_state.auto_suspend_source.borrow_mut().take();
        let suspend_state = timer_state.clone();
        lock_after_display_wake(&timer_state, move || {
            lock_device(&suspend_state);
            power::suspend();
            reset_auto_suspend_timer(&suspend_state);
        });
    });
    *state.auto_suspend_source.borrow_mut() = Some(source);
}

/// (Re)arms the idle-lock timer: same gating and reset schedule as
/// `reset_auto_suspend_timer()` (called from the same places - see that
/// function's own doc comment - plus `handle_gamepad_event()` directly,
/// since the lock screen's own PIN-pad button presses must rearm this one
/// too, not just unlock), but `BLANK_LOCK_IDLE` instead of
/// `AUTO_SUSPEND_IDLE` and `lock_device()` alone, no `power::suspend()`.
/// `lock_device()` is a no-op without a PIN set, so this costs nothing on
/// a device with none. Doesn't re-arm itself once fired (unlike the
/// suspend timer): `lock_device()` leaves the screen locked, and the next
/// real input - entering the PIN or otherwise - naturally calls this
/// again via `handle_gamepad_event()`.
fn reset_blank_lock_timer(state: &Rc<ShellState>) {
    if let Some(source) = state.blank_lock_source.borrow_mut().take() {
        source.remove();
    }
    state.lock_pending.set(false);
    if state.apps_running.get() {
        return;
    }
    let timer_state = state.clone();
    let source = glib::source::timeout_add_local_once(BLANK_LOCK_IDLE, move || {
        timer_state.blank_lock_source.borrow_mut().take();
        // Mapping the lock surface now would land on an output Mir has
        // just powered off (the same 300s as `MIR_SERVER_IDLE_TIMEOUT`):
        // Mir configures it 0x0, rejects the first commit and drops the
        // whole shell, and with the shell gone nothing wakes the
        // display from a gamepad any more. Seen on an HDMI monitor
        // (handheld panels don't go through that state). Wait for input.
        if gp_shell::device_pin::PinStore::default().is_set() {
            timer_state.lock_pending.set(true);
        }
    });
    *state.blank_lock_source.borrow_mut() = Some(source);
}

/// Runs `then` (which maps the lock surface) a moment after waking the
/// display, so the output is powered on and has its real size by then -
/// see `reset_blank_lock_timer()`. Calls arriving in the meantime are
/// dropped: the first one already has a lock on its way.
fn lock_after_display_wake(state: &Rc<ShellState>, then: impl FnOnce() + 'static) {
    if state.lock_wake_source.borrow().is_some() {
        return;
    }
    wake_display(state);
    let wake_state = state.clone();
    let source = glib::source::timeout_add_local_once(LOCK_AFTER_WAKE, move || {
        wake_state.lock_wake_source.borrow_mut().take();
        then();
    });
    *state.lock_wake_source.borrow_mut() = Some(source);
}

/// First input after the idle-lock timer fired: lock now that the display
/// is coming back. `true` if the input was taken for that and should go
/// no further.
fn lock_if_pending(state: &Rc<ShellState>) -> bool {
    if !state.lock_pending.get() {
        return false;
    }
    let lock_state = state.clone();
    lock_after_display_wake(state, move || {
        lock_device(&lock_state);
    });
    true
}

/// Polls the ipc/gamepad background threads' channels on the GTK main
/// loop. Both crates hand back a plain `std::sync::mpsc::Receiver` (they
/// have no GLib dependency of their own), so bridging them onto the main
/// loop is simplest as a periodic drain rather than a dedicated glib
/// channel - the same 16ms tick gamepad.rs already polls `/dev/input` at.
fn wire_channels(
    state: &Rc<ShellState>,
    ipc_events: std::sync::mpsc::Receiver<String>,
    gamepad_events: std::sync::mpsc::Receiver<GamepadEvent>,
) {
    let state = state.clone();
    glib::source::timeout_add_local(CHANNEL_POLL, move || {
        while let Ok(command) = ipc_events.try_recv() {
            handle_ipc_command(&state, &command);
        }
        while let Ok(event) = gamepad_events.try_recv() {
            handle_gamepad_event(&state, event);
        }

        // Not a background-thread channel like the two above - GDK's own
        // main loop is already reading the socket, this just drains
        // whatever it demultiplexed for our queue. See ToplevelClient's
        // doc comment.
        let changed = state
            .toplevels
            .borrow_mut()
            .as_mut()
            .is_some_and(ToplevelClient::dispatch);
        if changed {
            let count = state
                .toplevels
                .borrow()
                .as_ref()
                .map_or(0, |client| client.items().count());
            if count > state.toplevel_count.replace(count) {
                refresh_joystick_snaps(&state);
            }
            resolve_steam_launch(&state);
            let running = count > 0;
            set_apps_running(&state, running);
            prune_launch_pids(&state);
            update_running_badges(&state);
        }

        glib::ControlFlow::Continue
    });
}

/// Dispatches a command the compositor forwards over the control socket.
fn handle_ipc_command(state: &Rc<ShellState>, command: &str) {
    tracing::debug!(command, "compositor says");

    // Nothing may open over the lock screen or first-boot setup.
    let navigation = command.starts_with("home-")
        || command.starts_with("switcher-")
        || command.starts_with("qam-")
        || command.starts_with("osk-")
        || command.starts_with("edge-gesture-")
        || command == "settings-show";
    if navigation && modal_active(state) {
        tracing::debug!(command, "ignored while locked or in setup");
        return;
    }
    // Ctrl+Alt+Backspace: quitting would take the lock screen (or setup)
    // with it and expose whatever is underneath.
    if command == "quit-request" && modal_active(state) {
        tracing::info!("quit request ignored while locked or in setup");
        return;
    }
    // Belt and braces: the compositor already stops sending these in
    // single-app mode (see its own multi_app flag).
    if command.starts_with("switcher-") && !multi_app::enabled() {
        tracing::debug!(command, "ignored: multi-app is disabled");
        return;
    }

    match command {
        "home-toggle" => toggle_home(state),
        "home-show" => show_overlay(state, View::Home),
        "settings-show" => show_overlay(state, View::Settings),
        "overlay-hide" => hide_overlay(state),
        // Unlike "overlay-hide", not guarded on apps_running: sent for a
        // floating dialog (see advise_new_window in
        // compositor/window_manager.cpp), which can appear and close
        // before any application window ever does - waiting for
        // apps_running to go true first would mean it never actually
        // uncovers the dialog at all.
        "overlay-hide-transient" => hide_overlay_unconditional(state),
        "switcher-next" => step_switcher(state, 1),
        "switcher-prev" => step_switcher(state, -1),
        "switcher-commit" => activate_switcher_selection(state),
        "qam-toggle" => toggle_qam(state),
        "qam-show" => show_qam(state),
        "apps-present" => set_apps_running(state, true),
        "apps-empty" => set_apps_running(state, false),
        "quit-request" => {
            if let Some(app) = state.overlay_window.application() {
                app.quit();
            }
        }
        "osk-toggle" => toggle_osk(state),
        // "-show", not "-toggle" - sent by the bottom-edge swipe gesture
        // (compositor/window_manager.cpp's handle_edge_gesture_touch()),
        // same reasoning as "qam-show"/"home-show" above: a repeated swipe
        "osk-show" => show_osk(state),
        "hud-cycle" => hud::cycle_level(&state.hud),
        cmd if cmd.starts_with("hud-level ") => {
            let level_str = cmd.strip_prefix("hud-level ").unwrap_or("").trim();
            hud::set_level(&state.hud, gp_shell::settings_perf_ui::HudLevel::from_nick(level_str));
        }
        cmd if cmd.starts_with("display-layouts ") || cmd.starts_with("display-current ") => {
            settings_ui::handle_ipc_command(&state.settings, cmd);
        }
        cmd if cmd.starts_with("edge-gesture-") => {
            edge_gesture_overlay::handle_ipc_command(&state.edge_gesture_overlay, cmd);
        }
        // Fans out to both: the Settings > Performance page (if open) and
        // the corner HUD (if raised) each keep their own copy of the
        // latest report/histogram, independently of which one, if either,
        // is currently visible - see hud.rs's module doc comment.
        cmd if cmd.starts_with("perf-report ")
            || cmd.starts_with("perf-histogram ")
            || cmd.starts_with("perf-capture-state ") =>
        {
            settings_ui::handle_ipc_command(&state.settings, cmd);
            hud::handle_ipc_command(&state.hud, cmd);
        }
        _ => tracing::debug!(command, "ignoring unknown compositor command"),
    }
}

/// Pokes the compositor's idle timer without visibly moving the pointer,
/// by resending its already-tracked position - the exact call
/// `on_stick_motion()` makes for a real stick push, which is the *only*
/// path any gamepad input currently has into Mir at all: D-pad/face
/// buttons are consumed entirely as internal shell navigation (or, for
/// keyboard-passthrough apps, forwarded through the virtual keyboard, but
/// only while the overlay is hidden) and never reach Mir's own input
/// dispatch otherwise. Without this, `MIR_SERVER_IDLE_TIMEOUT`'s blanked
/// screen could only ever be woken by moving the stick, never by a button
/// press - see gamepad-session.in's own doc comment on that timeout.
///
/// Resends the parked corner while the pointer is parked: sending the
/// stick's position then would jump it back out, and a game that has
/// captured the mouse turns that jump into a sudden turn of its view.
fn wake_display(state: &Rc<ShellState>) {
    let Some(vpointer) = &state.vpointer else {
        return;
    };
    let (width, height) = output_size(&state.overlay_window);
    let (x, y) = if state.pointer_parked.get() {
        (0.0, 0.0)
    } else {
        (state.pointer_x.get(), state.pointer_y.get())
    };
    vpointer.send_motion_absolute(x, y, width, height);
}

/// Keeps `MIR_SERVER_IDLE_TIMEOUT` from blanking the screen while someone
/// plays with just the sticks and triggers. Buttons wake the display
/// themselves (see handle_gamepad_event()), and the left stick used to
/// through its pointer motion, but an app that reads the pad itself gets
/// none (see native_gamepad::wants_emulation()), and the right stick and
/// triggers never sent any. Throttled to `ANALOG_WAKE_INTERVAL`, since a
/// moving stick sends a stream of events.
fn keep_display_awake(state: &Rc<ShellState>) {
    let now = Instant::now();
    if state
        .last_analog_wake
        .get()
        .is_some_and(|last| now.duration_since(last) < ANALOG_WAKE_INTERVAL)
    {
        return;
    }
    state.last_analog_wake.set(Some(now));
    wake_display(state);
}

/// Backstop for `show_overlay()`'s own proactive `wake_display()` call on
/// the overlay's very first show. That single call is a race, not a fix:
/// `present()`/`set_visible()` only *request* Mir map the freshly-created
/// layer-shell surface, acking that is a separate async round trip, and a
/// synthetic pointer motion sent before Mir finishes it has nothing to
/// land on. Reported live on a real cold boot even with that call in
/// place: d-pad stayed dead in the Home grid until an unrelated button
/// that happens to emit a real hardware key event reached Mir's dispatch
/// first - i.e. exactly the class of event `wake_display()` was already
/// trying to synthesize, just arriving later, by accident, from something
/// else.
///
/// Turns the one shot into a short retry instead of waiting on the user
/// to supply that second event themselves: resends the wake pulse and
/// retries `focus_first_app()` every `OVERLAY_FOCUS_PRIME_INTERVAL` until
/// real GTK focus has landed in the grid, the overlay isn't on Home
/// anymore (e.g. the Switcher opened via its own real key event in the
/// meantime - see DPAD_DEBUG_NOTES.md - which this must not fight), or it
/// has been hidden again, capped at `OVERLAY_FOCUS_PRIME_ATTEMPTS` tries so a
/// permanently-unmapped surface doesn't retry forever.
fn prime_overlay_focus(state: &Rc<ShellState>) {
    let attempts_left = Cell::new(OVERLAY_FOCUS_PRIME_ATTEMPTS);
    let state = state.clone();
    glib::source::timeout_add_local(OVERLAY_FOCUS_PRIME_INTERVAL, move || {
        let focus = gtk::prelude::GtkWindowExt::focus(&state.overlay_window);
        let in_grid = focus.as_ref().is_some_and(|w| w.is_ancestor(&state.app_grid));

        if !state.overlay_visible.get() || state.view.get() != View::Home || in_grid {
            return glib::ControlFlow::Break;
        }

        wake_display(&state);
        focus_first_app(&state);

        attempts_left.set(attempts_left.get() - 1);
        if attempts_left.get() == 0 {
            glib::ControlFlow::Break
        } else {
            glib::ControlFlow::Continue
        }
    });
}

/// Subset of on_pad_button(): D-pad/A/B/L1/R1 navigate the Home grid and
/// switcher, Guide tap-vs-hold toggles Home / summons the switcher, X closes
/// the selection.
/// Y/Select (show-all, favorite-hold) and stick-driven pointer/keyboard
/// passthrough are deferred to when those modules land (task 29+) - there
/// is nothing for them to act on yet.
fn handle_gamepad_event(state: &Rc<ShellState>, event: GamepadEvent) {
    // Every one of these (bar the device-bookkeeping events and the MSI
    // Claw drift signal below, none of which are user activity) is real
    // input - see `reset_auto_suspend_timer()`'s own doc comment.
    // MsiClawDriftDetected is a hardware-condition signal derived from a
    // dpad press already counted as real input when it first arrived
    // (see `record_msi_claw_drift_signal()`), not a second, independent
    // one - counting it again here would just double-reset the timer.
    if !matches!(event, GamepadEvent::KindChanged | GamepadEvent::DevicesChanged | GamepadEvent::MsiClawDriftDetected) {
        if lock_if_pending(state) {
            return;
        }
        reset_auto_suspend_timer(state);
        reset_blank_lock_timer(state);
    }
    match event {
        GamepadEvent::StickAxis { x, y, .. } if x.hypot(y) > ANALOG_WAKE_DEADZONE => keep_display_awake(state),
        GamepadEvent::TriggerAxis { raw, .. } if raw > ANALOG_WAKE_DEADZONE => keep_display_awake(state),
        _ => {}
    }

    let (button, pressed) = match event {
        GamepadEvent::Button { button, pressed } => {
            tracing::info!(?button, pressed, overlay_visible = state.overlay_visible.get(), "DIAG raw button event");
            (button, pressed)
        }
        // Raw analog data Controller Test has use for (see
        // controller_test_ui.rs's own module doc comment), the left
        // stick's deflection for on-screen keyboard navigation (any
        // keyboard that is up - see osk::Keyboard::handle_stick()), plus
        // its X deflection, which the Store's screenshot viewer reads as a
        // flick-to-flip gesture (see app_store_ui::handle_stick_axis())
        // alongside its existing D-pad/L1/R1 navigation. Nothing else
        // below this match (navigation, Guide dispatch, ...) reacts to
        // stick/trigger position at all, so this is a hard return either
        // way, not just while those views are showing.
        GamepadEvent::StickAxis { left, x, y } => {
            if modal_active(state) {
                let oobe = state.oobe.borrow().clone();
                if let (true, false, Some(oobe)) = (left, state.lock.is_locked(), oobe) {
                    oobe.handle_stick(x, y);
                }
            } else if state.view.get() == View::ControllerTest {
                controller_test_ui::handle_event(&state.controller_test, event);
            } else if left && state.osk_visible.get() {
                // The left stick navigates the on-screen keyboard, the
                // same as the D-pad (it drives nothing else while the
                // keyboard is up - see on_stick_motion()).
                state.osk.handle_stick(x, y);
            } else if left && state.overlay_visible.get() && state.view.get() == View::Store {
                app_store_ui::handle_stick_axis(&state.store, x, y);
            } else if left && state.overlay_visible.get() && state.view.get() == View::Settings {
                settings_ui::handle_stick(&state.settings, x, y);
            }
            return;
        }
        GamepadEvent::TriggerAxis { .. } => {
            if state.view.get() == View::ControllerTest {
                controller_test_ui::handle_event(&state.controller_test, event);
            }
            return;
        }
        GamepadEvent::StickMotion { dx, dy } => {
            on_stick_motion(state, dx, dy);
            return;
        }
        GamepadEvent::KindChanged => {
            refresh_hint_glyphs(state);
            return;
        }
        GamepadEvent::DevicesChanged => return,
        GamepadEvent::MsiClawDriftDetected => {
            handle_msi_claw_drift_detected(state);
            return;
        }
        GamepadEvent::VolumeUp => {
            let new_state = gp_shell::volume_manager::adjust(5)
                .or_else(gp_shell::volume_manager::current);
            if let Some(vs) = new_state {
                volume_osd::show(&state.volume_osd, &vs);
                status_ui::update_volume(&state.volume_button);
            }
            return;
        }
        GamepadEvent::VolumeDown => {
            let new_state = gp_shell::volume_manager::adjust(-5)
                .or_else(gp_shell::volume_manager::current);
            if let Some(vs) = new_state {
                volume_osd::show(&state.volume_osd, &vs);
                status_ui::update_volume(&state.volume_button);
            }
            return;
        }
        GamepadEvent::VolumeMute => {
            let new_state = gp_shell::volume_manager::toggle_mute()
                .or_else(gp_shell::volume_manager::current);
            if let Some(vs) = new_state {
                volume_osd::show(&state.volume_osd, &vs);
                status_ui::update_volume(&state.volume_button);
            }
            return;
        }
        GamepadEvent::PowerButton if modal_active(state) => {
            wake_display(state);
            return;
        }
        GamepadEvent::PowerButton => {
            // Wake the display first in case it was blanked, then show
            // the overlay (so the popover's parent widget is visible) and
            // open the power dialog.  Mirrors the top-bar power-button
            // click handler exactly, but also ensures the overlay is up
            // so the popover has a visible anchor.
            wake_display(state);
            if !state.overlay_visible.get() {
                show_overlay(state, View::Home);
            }
            open_power_popover(state);
            return;
        }
    };

    if pressed {
        wake_display(state);
    }

    track_controller_fix_chord(state, button, pressed);

    if button == PadButton::Select {
        state.select_down.set(pressed);
    }

    if modal_active(state) && button == PadButton::Guide {
        // Keep Guide's state true while a modal owns the buttons, and
        // make sure a hold or tap that straddles it opens nothing.
        state.guide_down.set(pressed);
        state.guide_chord_consumed.set(true);
        if let Some(source) = state.guide_hold_source.borrow_mut().take() {
            source.remove();
        }
    }
    if state.lock.is_locked() {
        if pressed {
            state.lock.handle_button(button);
        }
        return;
    }
    let oobe = state.oobe.borrow().clone();
    if let Some(oobe) = oobe {
        oobe.handle_button(button, pressed);
        return;
    }

    // Tracked here unconditionally, not just inside handle_guide_button()
    // below, so the Guide+Select chord immediately below can still
    // detect Guide being held even while Controller Test's own short-
    // circuit further down skips handle_guide_button() entirely.
    if button == PadButton::Guide {
        state.guide_down.set(pressed);
    }

    // Guide+Select: toggle the Controller Test view on/off - see
    // controller_test_ui.rs's own module doc comment for why this is a
    // chord rather than menu navigation. Checked unconditionally
    // (works to enter *and* exit), before the short-circuit below -
    // same chord-detection shape as the existing Guide+Y/Guide+A ones
    // further down (cancels Guide's own pending hold-timer so releasing
    // Guide afterward does not also toggle Home).
    if pressed
        && ((button == PadButton::Select && state.guide_down.get())
            || (button == PadButton::Guide && state.select_down.get()))
    {
        state.guide_chord_consumed.set(true);
        if let Some(source) = state.guide_hold_source.borrow_mut().take() {
            source.remove();
        }
        toggle_controller_test(state);
        return;
    }

    // Guide+X: toggle the Store view on/off - see app_store_ui.rs's own
    // module doc comment. Same chord shape as Guide+A (checked
    // unconditionally so it works to enter and exit, ahead of Controller
    // Test's own short-circuit, and cancels Guide's pending hold-timer so
    // releasing Guide afterward does not also toggle Home) and, like
    // Guide+A, suppressed on a known handheld's own built-in pad (see
    // `Quirks::disable_button_overlay_shortcuts`) - handle_guide_button()
    // gives a plain Guide tap this same destination on those devices
    // instead, rather than risk a *second*, never-tested two-button
    // combo through the same physical button that legion-go-s.toml's own
    // doc comment already confirmed a hard reboot from for Guide+A.
    // toggle_store() itself guards against opening over a live game, so
    // this chord is inert (beyond consuming the hold-timer above) while
    // one owns the screen, rather than covering it with the Store.
    if button == PadButton::X
        && pressed
        && state.guide_down.get()
        && !state.gamepad.kind().quirks().disable_button_overlay_shortcuts
    {
        state.guide_chord_consumed.set(true);
        if let Some(source) = state.guide_hold_source.borrow_mut().take() {
            source.remove();
        }
        toggle_store(state);
        return;
    }

    // Full short-circuit while Controller Test is showing - every
    // button here is otherwise real input the rest of this function
    // would act on (Guide opens Home, Guide+A opens the QAM, Y toggles
    // "all apps", ...), which would make this view actively unusable
    // for its own purpose (watching raw button feedback) if left to
    // also drive navigation underneath it.
    if state.view.get() == View::ControllerTest {
        controller_test_ui::handle_event(&state.controller_test, GamepadEvent::Button { button, pressed });
        return;
    }

    if button == PadButton::Guide {
        handle_guide_button(state, pressed);
        return;
    }

    if state.osk_visible.get() {
        // Releases too: hold-to-repeat and hold-A-for-accents need them.
        state.osk.handle_button(button, pressed);
        return;
    }

    if state.overlay_visible.get() && state.view.get() == View::Settings {
        if !pressed {
            settings_ui::handle_button_release(&state.settings, button);
        } else if settings_ui::handle_button(&state.settings, &state.overlay_window, button)
            == settings_ui::SettingsAction::RequestClose
        {
            hide_overlay(state);
        }
        return;
    }

    if state.overlay_visible.get() && state.view.get() == View::Qam {
        if pressed
            && qam_ui::handle_button(&state.qam, &state.overlay_window, button)
                == qam_ui::QamAction::RequestClose
        {
            hide_overlay(state);
        }
        return;
    }

    if state.overlay_visible.get() && state.view.get() == View::Store {
        if !pressed {
            app_store_ui::handle_button_release(&state.store, button);
        } else if app_store_ui::handle_button(&state.store, &state.overlay_window, button)
            == app_store_ui::StoreAction::RequestClose
        {
            hide_overlay(state);
        }
        return;
    }

    // Y is a tap/hold pair like Guide above it: tapped, it toggles "show
    // all apps" (see toggle_all_apps()); held on a focused card while
    // "show all" is active, it pins that app into the curated library
    // instead (see toggle_focused_favorite()). Needs its own press/release
    // handling here, ahead of the press-only switch below, the same
    // reason Guide does.
    if button == PadButton::Y {
        // Guide+Y: cycle the performance HUD's level (Off -> Simple ->
        // Detailed -> Off, see hud.rs's HudLevel). Checked first, ahead
        // of Y's own tap/hold meaning below, and cancels Guide's pending
        // hold-timer so the switcher does not *also* open once Guide is
        // eventually released - see handle_guide_button()'s
        // guide_chord_consumed check for the other half of that.
        if pressed && state.guide_down.get() {
            state.guide_chord_consumed.set(true);
            if let Some(source) = state.guide_hold_source.borrow_mut().take() {
                source.remove();
            }
            hud::cycle_level(&state.hud);
            return;
        }

        if pressed {
            state.favorite_held.set(false);
            if let Some(source) = state.favorite_hold_source.borrow_mut().take() {
                source.remove();
            }
            let held_state = state.clone();
            let source = glib::source::timeout_add_local_once(GUIDE_HOLD, move || {
                held_state.favorite_hold_source.borrow_mut().take();
                held_state.favorite_held.set(true);
                toggle_focused_favorite(&held_state);
            });
            *state.favorite_hold_source.borrow_mut() = Some(source);
        } else {
            if let Some(source) = state.favorite_hold_source.borrow_mut().take() {
                source.remove();
            }
            if !state.favorite_held.get()
                && state.overlay_visible.get()
                && state.view.get() == View::Home
            {
                toggle_all_apps(state);
            }
        }
        return;
    }

    // Guide+A: open/close the Quick Access Menu (qam_ui.rs) - same
    // chord-detection shape as Guide+Y just above (checked ahead of A's
    // own overlay-only meaning below, and cancels Guide's pending
    // hold-timer so the switcher does not also open once Guide is
    // eventually released). Suppressed on a known handheld's own built-in
    // pad - see `Quirks::disable_button_overlay_shortcuts` - so A simply falls
    // through to its own normal meaning below instead.
    if button == PadButton::A
        && pressed
        && state.guide_down.get()
        && !state.gamepad.kind().quirks().disable_button_overlay_shortcuts
    {
        state.guide_chord_consumed.set(true);
        if let Some(source) = state.guide_hold_source.borrow_mut().take() {
            source.remove();
        }
        toggle_qam(state);
        return;
    }

    // A dedicated Share button (only the Legion Go S has one so far, read
    // via its raw-HID auxiliary channel - see `crate::aux_hid` and
    // `shell/profiles/legion-go-s.toml`) opens the QAM directly, the same
    // destination as the Guide+A chord above, without needing that chord -
    // also suppressed by the same quirk, since the Legion Go S is exactly
    // the kind of handheld whose touchscreen swipe now covers this.
    if button == PadButton::Share
        && pressed
        && !state.gamepad.kind().quirks().disable_button_overlay_shortcuts
    {
        toggle_qam(state);
        return;
    }

    if matches!(
        button,
        PadButton::Up | PadButton::Down | PadButton::Left | PadButton::Right | PadButton::A
    ) {
        forward_pad_as_keyboard_key(state, button, pressed);
    }

    if button == PadButton::StickClickLeft {
        forward_stick_click(state, pressed);
        return;
    }

    if !state.overlay_visible.get() || !pressed {
        return;
    }

    match button {
        PadButton::Up => navigate(state, gtk::DirectionType::Up),
        PadButton::Down => navigate(state, gtk::DirectionType::Down),
        PadButton::Left => navigate(state, gtk::DirectionType::Left),
        PadButton::Right => navigate(state, gtk::DirectionType::Right),
        PadButton::A => activate_focused(state),
        PadButton::B => {
            if let Some((popover, button)) = open_top_bar_popover(state) {
                popover.popdown();
                button.grab_focus();
            } else {
                hide_overlay(state);
            }
        }
        PadButton::X => close_selection(state),
        PadButton::L1 => {
            if state.view.get() == View::Switcher {
                step_switcher(state, -1);
            } else {
                navigate(state, gtk::DirectionType::Up);
            }
        }
        PadButton::R1 => {
            if state.view.get() == View::Switcher {
                step_switcher(state, 1);
            } else {
                navigate(state, gtk::DirectionType::Down);
            }
        }
        PadButton::Start | PadButton::Select if multi_app::enabled() => step_switcher(state, 1),
        _ => {}
    }
}

/// A tap toggles Home, a hold past `GUIDE_HOLD` summons the switcher
/// (landing on index 1 - "the app you were just in"), and releasing
/// after a hold commits whatever is currently selected there. In
/// single-app mode (see `multi_app`) there is no switcher, so the hold
/// opens Home instead and the release does nothing more.
///
/// On a known handheld's own built-in pad, both of those meanings are
/// suppressed entirely (see `Quirks::disable_button_overlay_shortcuts`) -
/// its touchscreen edge-swipe gestures already reach Home/Switcher/QAM,
/// and this is exactly the button Steam's own guide-menu (and plenty of
/// games' own pause menus) want to see land on *them* instead, tap or
/// hold. That leaves a plain tap of the button genuinely unused on these
/// devices - repurposed below as a direct single-button toggle for the
/// Ubuntu Store (see app_store_ui.rs's own module doc comment), which is
/// literally "the Legion button" this feature's design goal calls out by
/// name on the Legion Go S. Deliberately a plain tap, not a Guide+X
/// chord the way non-quirk pads get it (see the Guide+X check in
/// `handle_gamepad_event()`): legion-go-s.toml's own doc comment
/// documents a confirmed hard reboot from a Guide+A press on that
/// hardware's embedded controller, entirely below the OS - nothing rules
/// out another two-button combo through the same physical button
/// tripping the same firmware path, so no *new* Guide-chord is
/// introduced on quirk devices, only this single-button repurposing.
/// `guide_down` above still updates normally either way, so the
/// unrelated Guide+Y (perf HUD) and Guide+Select (Controller Test) chords
/// - checked directly against it in `handle_gamepad_event()`, never
/// routed through this function - keep working regardless.
///
/// On an external pad (no touchscreen of its own to fall back on) the
/// button path stays, but while a game/app is running - or Steam (or a
/// Steam-launched game) otherwise owns the tap - that hold threshold is
/// widened to `GUIDE_HOLD_IN_GAME` instead. Steam reads the same raw
/// press independently of us (see `sync_gamepad_grab()`) and opens its
/// own guide-button menu on an ordinary press - which, confirmed live,
/// routinely runs past `GUIDE_HOLD`'s plain 380ms by the time the button
/// is actually released. Left at 380ms here too, that meant every press
/// meant for Steam's own menu *also* crossed our hold threshold and
/// popped our switcher open right on top of it - the tap carve-out below
/// only ever protected the release-triggered Home toggle, never this
/// hold timer. A clearly longer, deliberate hold still reaches the
/// switcher regardless (e.g. to escape a hung game), it just no longer
/// fires from a normal Steam-menu press.
fn handle_guide_button(state: &Rc<ShellState>, pressed: bool) {
    state.guide_down.set(pressed);

    // See this function's own doc comment: on a known handheld's built-in
    // pad, Guide's tap-to-Home and hold-to-switcher meanings are both
    // suppressed - a plain tap while the shell itself owns the screen
    // instead toggles the Store directly, the one meaningful thing left
    // for this button to do on this hardware. While a game owns the
    // screen instead, it's left alone entirely - guarded inside
    // toggle_store() itself via `apps_running` (not
    // active_app_owns_guide_tap(), which only answers "is this
    // specifically Steam or a Steam-launched game" and would otherwise
    // leave the Store free to pop up over any other, unrecognized game).
    // `guide_chord_consumed` still guards this exactly like that
    // Home-toggle case too: a Guide+Y (HUD) or Guide+Select (Controller
    // Test) chord - the only two still reachable on this hardware, since
    // Guide+X is deliberately not (see that check's own doc comment) -
    // that already fired while this was held must not *also* toggle the
    // Store when Guide is finally released.
    if state.gamepad.kind().quirks().disable_button_overlay_shortcuts {
        if !pressed {
            if state.guide_chord_consumed.get() {
                state.guide_chord_consumed.set(false);
            } else {
                toggle_store(state);
            }
        }
        return;
    }

    if pressed {
        state.guide_handled.set(false);
        state.guide_chord_consumed.set(false);
        if let Some(source) = state.guide_hold_source.borrow_mut().take() {
            source.remove();
        }

        let hold = if !state.overlay_visible.get()
            && (state.apps_running.get() || active_app_owns_guide_tap(state))
        {
            GUIDE_HOLD_IN_GAME
        } else {
            GUIDE_HOLD
        };

        let held_state = state.clone();
        let source = glib::source::timeout_add_local_once(hold, move || {
            held_state.guide_hold_source.borrow_mut().take();
            held_state.guide_handled.set(true);
            if multi_app::enabled() {
                step_switcher(&held_state, 1);
            } else {
                // No switcher in single-app mode; a long hold still has
                // to escape a game that owns the tap (or has hung).
                show_overlay(&held_state, View::Home);
            }
        });
        *state.guide_hold_source.borrow_mut() = Some(source);

        return;
    }

    if let Some(source) = state.guide_hold_source.borrow_mut().take() {
        source.remove();
    }

    // A chord (currently just Guide+Y, for the performance HUD) already
    // did its own thing while Guide was down - releasing Guide afterward
    // must not *also* toggle Home or open the switcher.
    if state.guide_chord_consumed.get() {
        state.guide_chord_consumed.set(false);
        return;
    }

    if state.guide_handled.get() {
        if multi_app::enabled() {
            activate_switcher_selection(state);
        }
    } else if state.overlay_visible.get() || !active_app_owns_guide_tap(state) {
        toggle_home(state);
    }
    // Else: a plain tap while a Steam-owned game is fullscreen (see
    // active_app_owns_guide_tap()) - left alone entirely so Steam's own
    // guide-button hook (which sees the same raw press independently of
    // us, since the device is only exclusively grabbed while our own
    // overlay/OSK is up - see sync_gamepad_grab()) can open its own menu
    // without our Home toggle racing it. A deliberately long hold above
    // still reaches the switcher regardless, via guide_handled above -
    // just past GUIDE_HOLD_IN_GAME rather than GUIDE_HOLD here, so an
    // ordinary press-for-Steam's-own-menu no longer also triggers it.
}

/// Tracks L1+L2+R1+R2 held together for `CONTROLLER_FIX_HOLD` - the MSI
/// Claw's manual controller-mode-fix chord. See
/// DPAD_DEBUG_NOTES.md's chord-trigger entry for why this exists: with no
/// reliable way to read the controller's actual mode
/// (gamepadd/src/msi_claw.rs), and two separate live incidents of
/// an *automatic* resend making things worse, the least risky option left
/// is a mechanism that only ever fires when someone deliberately holds
/// four buttons for a full 20 seconds - not a game control chord anyone
/// would hit by accident, and unlike a QAM/touch action, still reachable
/// even with the dpad and stick-as-pointer completely dead, since L1/R1/
/// L2/R2 arrive through the joystick's own evdev node (`event13`/`js0` in
/// the case this was diagnosed against), a wholly separate USB interface
/// from whichever one is stuck.
///
/// Called unconditionally on every `Button` event (not just L1/L2/R1/R2 -
/// the early `_ => return` below filters those out) so releasing any one
/// of the four always reaches this and cancels a pending timer, even if
/// something else later in `handle_gamepad_event()` would otherwise have
/// swallowed the event first (Guide, OSK, an open overlay, ...).
fn track_controller_fix_chord(state: &Rc<ShellState>, button: PadButton, pressed: bool) {
    match button {
        PadButton::L1 => state.controller_fix_l1_down.set(pressed),
        PadButton::R1 => state.controller_fix_r1_down.set(pressed),
        PadButton::L2 => state.controller_fix_l2_down.set(pressed),
        PadButton::R2 => state.controller_fix_r2_down.set(pressed),
        _ => return,
    }

    let all_held = state.controller_fix_l1_down.get()
        && state.controller_fix_r1_down.get()
        && state.controller_fix_l2_down.get()
        && state.controller_fix_r2_down.get();

    // Only on devices whose profile opts into this chord (the MSI Claw -
    // see `shell/profiles/msi-claw.toml`'s `controller_fix_chord` quirk)
    // - this whole mechanism exists for one specific hardware quirk, and
    // there is no reason to let four shoulder/trigger buttons held for
    // 20s do anything at all on a controller this fix does not apply to.
    let is_msi_claw = state.gamepad.kind().quirks().controller_fix_chord;

    // Not while locked or in setup either: the lock screen and setup
    // get every button, and nothing else may act on them.
    if all_held && is_msi_claw && !state.apps_running.get() && !modal_active(state) {
        if state.controller_fix_hold_source.borrow().is_none() {
            let held_state = state.clone();
            let source = glib::source::timeout_add_local_once(CONTROLLER_FIX_HOLD, move || {
                held_state.controller_fix_hold_source.borrow_mut().take();
                // Re-check everything rather than trusting the state this
                // closure captured 20 seconds ago: a button may have
                // released right at the deadline (the `else` branch below
                // would have cancelled a *later* tick's timer, not this
                // one, which was already armed and in flight), or a game
                // may have launched during the hold.
                let still_held = held_state.controller_fix_l1_down.get()
                    && held_state.controller_fix_r1_down.get()
                    && held_state.controller_fix_l2_down.get()
                    && held_state.controller_fix_r2_down.get();
                if still_held
                    && held_state.gamepad.kind().quirks().controller_fix_chord
                    && !held_state.apps_running.get()
                    && !modal_active(&held_state)
                {
                    trigger_controller_fix(&held_state);
                }
            });
            *state.controller_fix_hold_source.borrow_mut() = Some(source);
        }
    } else if let Some(source) = state.controller_fix_hold_source.borrow_mut().take() {
        source.remove();
    }
}

/// Fires once `track_controller_fix_chord()`'s 20-second hold completes:
/// reuses the launch banner's label/spinner widgets directly (not
/// `show_launch_banner()` itself - that wraps the text as "Starting
/// {name}…" and arms `watch_pending_launch()`'s window-watchdog, neither
/// of which fits "the whole machine is about to reboot") so someone
/// holding four buttons blind for 20 seconds gets *some* on-screen
/// confirmation before the reboot cuts it off, then asks gamepadd
/// to resend the switch-mode command and reboot - fire-and-forget, same
/// as every other TdpManagerClient call.
fn trigger_controller_fix(state: &Rc<ShellState>) {
    tracing::info!("controller-fix chord completed; requesting mode fix + reboot");
    state.launch_banner_label.set_text(&gettext("Fixing controller, rebooting…"));
    state.launch_banner.set_visible(true);
    state.launch_banner_spinner.set_spinning(true);

    // Avoid leaving the UI stuck indefinitely if the reboot request can't be made.
    let watch_state = state.clone();
    glib::source::timeout_add_local_once(Duration::from_secs(30), move || {
        if watch_state.launch_banner_label.text().as_str() == gettext("Fixing controller, rebooting…") {
            clear_launch_banner(&watch_state);
        }
    });

    state.controller_fix_client.try_reconnect();
    state.controller_fix_client.fix_controller_mode();
}

/// Handles `GamepadEvent::MsiClawDriftDetected` - see
/// `record_msi_claw_drift_signal()`'s own doc comment for what the
/// signal actually is (and is not) evidence of, and
/// DPAD_DEBUG_NOTES.md's continuous-drift-detection entry for why this
/// exists as a *live, no-reboot* sibling of `trigger_controller_fix()`
/// rather than reusing that chord's own path: this may fire during
/// active gameplay, where `trigger_controller_fix()`'s visible banner +
/// unconditional reboot would be a serious regression on a false
/// positive, not just an inconvenience.
///
/// Deliberately silent (no banner, no UI) even when it does act -
/// `fix_controller_mode_live()` does not reboot, so there is nothing for
/// a banner to explain or wait out.
fn handle_msi_claw_drift_detected(state: &Rc<ShellState>) {
    if !state.drift_autofix_enabled {
        // Observe-only rollout phase (GAMEPAD_MSI_DRIFT_AUTOFIX unset/
        // "0", the shipped default) - log the candidate signal so a
        // burn-in period can confirm zero false positives during
        // ordinary use before this is ever allowed to act on its own.
        tracing::warn!("MSI Claw drift signal observed (auto-fix disabled; GAMEPAD_MSI_DRIFT_AUTOFIX=1 to enable)");
        return;
    }

    if let Some(last) = state.last_msi_drift_fix.get() {
        if last.elapsed() < MSI_DRIFT_FIX_MIN_INTERVAL {
            tracing::warn!("MSI Claw drift signal observed, but within the cooldown of the last auto-fix; skipping");
            return;
        }
    }

    if state.msi_drift_fix_attempts.get() >= MSI_DRIFT_FIX_MAX_ATTEMPTS_PER_SESSION {
        tracing::warn!(
            attempts = state.msi_drift_fix_attempts.get(),
            "MSI Claw drift signal observed, but this session already used its automatic-fix attempts - use the L1+L2+R1+R2 chord or gamepad-shell.msi-mode-reset"
        );
        return;
    }

    tracing::warn!("MSI Claw drift signal observed; requesting live mode fix (no reboot)");
    state.last_msi_drift_fix.set(Some(Instant::now()));
    state.msi_drift_fix_attempts.set(state.msi_drift_fix_attempts.get() + 1);
    state.controller_fix_client.try_reconnect();
    state.controller_fix_client.fix_controller_mode_live();
}

/// True when the currently focused app should keep the Guide/PS/Xbox
/// button's plain tap entirely to itself: Steam's own client (listed in
/// native-gamepad.list) and any game it launches (identified the same way
/// launch_app() spots one to route through gamepadui - see
/// native_gamepad::steam_uri_from_exec()) both drive their own
/// guide-button menu, and our Home toggle must not race it. Only consulted
/// for the tap case in handle_guide_button() - a long press always reaches
/// the switcher regardless of what is running.
fn active_app_owns_guide_tap(state: &Rc<ShellState>) -> bool {
    let Some(active) = find_active_toplevel(state) else {
        return false;
    };
    let Some(info) = toplevels::resolve_app_info(active.app_id.as_deref()) else {
        return false;
    };
    let Some(id) = info.id() else { return false };

    if !native_gamepad::wants_keyboard_passthrough(&state.native_gamepad_ids, Some(id.as_str())) {
        return true;
    }

    info.downcast_ref::<gio_unix::DesktopAppInfo>()
        .and_then(|info| info.string("Exec"))
        .is_some_and(|exec| native_gamepad::steam_uri_from_exec(&exec).is_some())
}

/// Whichever top-bar popover (Volume or Power) is currently open, paired
/// with the button it should return focus to when it closes - at most
/// one is ever expected to be open at once, since both only ever open
/// via a gamepad A-press on their own anchor button, which can only
/// focus one button at a time. Centralizing this here is what lets
/// on_pad_button()/navigate()/hide_overlay_unconditional()/
/// on_overlay_key() each handle "some top-bar popover is open" as a
/// single case instead of duplicating it per popover.
fn open_top_bar_popover(state: &Rc<ShellState>) -> Option<(gtk::Popover, gtk::Button)> {
    for (popover, button) in [
        (&state.volume_popover, &state.volume_button),
        (&state.power_popover, &state.power_button),
    ] {
        if popover.is_visible() {
            return Some((popover.clone(), button.clone()));
        }
    }
    // Not a top-bar popover, but driven exactly like one - see
    // confirm_replace_running_app().
    state
        .launch_confirm
        .borrow()
        .as_ref()
        .filter(|(popover, _)| popover.is_visible())
        .cloned()
}

fn same_widget(a: Option<&gtk::Widget>, b: Option<&gtk::Widget>) -> bool {
    match (a, b) {
        (Some(a), Some(b)) => a == b,
        (None, None) => true,
        _ => false,
    }
}

/// D-pad navigation: routes to the switcher or power popover if either is
/// showing, otherwise moves plain GTK focus.
fn navigate(state: &Rc<ShellState>, direction: gtk::DirectionType) {
    let focus_now = gtk::prelude::GtkWindowExt::focus(&state.overlay_window);
    tracing::info!(
        ?direction,
        view = ?state.view.get(),
        focus_widget = focus_now.as_ref().map(|w| w.type_().name()).unwrap_or("<none>"),
        "DIAG navigate"
    );
    if state.view.get() == View::Switcher {
        if direction == gtk::DirectionType::Left {
            step_switcher(state, -1);
        } else if direction == gtk::DirectionType::Right {
            step_switcher(state, 1);
        }
        return;
    }

    if let Some((popover, _)) = open_top_bar_popover(state) {
        popover.child_focus(direction);
        return;
    }

    let focus = gtk::prelude::GtkWindowExt::focus(&state.overlay_window);

    // Left-to-right chain across the whole top bar: Player, Volume,
    // Settings, Power - matching their visual order (Volume sits in the
    // status area, to the left of Settings/Power; Player is hidden with
    // a single player, like Volume without PipeWire).
    if same_widget(focus.as_ref(), Some(state.player_button.upcast_ref())) {
        if direction == gtk::DirectionType::Right {
            if state.volume_button.is_visible() {
                state.volume_button.grab_focus();
            } else {
                state.store_button.grab_focus();
            }
        } else if direction == gtk::DirectionType::Down {
            focus_first_app(state);
        }
        return;
    }

    if same_widget(focus.as_ref(), Some(state.volume_button.upcast_ref())) {
        if direction == gtk::DirectionType::Left && state.player_button.is_visible() {
            state.player_button.grab_focus();
        } else if direction == gtk::DirectionType::Right {
            state.store_button.grab_focus();
        } else if direction == gtk::DirectionType::Down {
            focus_first_app(state);
        }
        return;
    }

    if same_widget(focus.as_ref(), Some(state.store_button.upcast_ref())) {
        if direction == gtk::DirectionType::Left && state.volume_button.is_visible() {
            state.volume_button.grab_focus();
        } else if direction == gtk::DirectionType::Left && state.player_button.is_visible() {
            state.player_button.grab_focus();
        } else if direction == gtk::DirectionType::Right {
            state.settings_button.grab_focus();
        } else if direction == gtk::DirectionType::Down {
            focus_first_app(state);
        }
        return;
    }

    if same_widget(focus.as_ref(), Some(state.settings_button.upcast_ref())) {
        // volume_button can be hidden entirely (see status_ui::update_volume) -
        // no PipeWire session reachable, most often. Guarded rather than
        // just calling grab_focus() unconditionally: GTK will not
        // actually focus a hidden widget, so an unguarded call here
        // would silently strand focus on the very first Left press.
        if direction == gtk::DirectionType::Left {
            state.store_button.grab_focus();
        } else if direction == gtk::DirectionType::Right {
            state.power_button.grab_focus();
        } else if direction == gtk::DirectionType::Down {
            focus_first_app(state);
        }
        return;
    }

    if same_widget(focus.as_ref(), Some(state.power_button.upcast_ref())) {
        if direction == gtk::DirectionType::Left {
            state.settings_button.grab_focus();
        } else if direction == gtk::DirectionType::Down {
            focus_first_app(state);
        }
        return;
    }

    state.app_grid.child_focus(direction);

    if same_widget(
        gtk::prelude::GtkWindowExt::focus(&state.overlay_window).as_ref(),
        focus.as_ref(),
    ) {
        if direction == gtk::DirectionType::Up {
            state.settings_button.grab_focus();
            return;
        }
        if focus.is_none() {
            focus_first_app(state);
        }
    }
}

fn activate_focused(state: &Rc<ShellState>) {
    if state.view.get() == View::Switcher {
        activate_switcher_selection(state);
        return;
    }

    let focus_now = gtk::prelude::GtkWindowExt::focus(&state.overlay_window);
    tracing::info!(
        view = ?state.view.get(),
        focus_widget = focus_now.as_ref().map(|w| w.type_().name()).unwrap_or("<none>"),
        "DIAG activate_focused"
    );

    match focus_now {
        Some(widget) => {
            // Not widget.activate() - confirmed live (a standalone
            // gtk4-rs repro against this exact GTK 4.22 build) that
            // gtk_widget_activate() only fires GtkButton's own "activate"
            // signal, never "clicked" - every connect_clicked() handler
            // in this codebase, app cards included, was unreachable by
            // gamepad as a result. Emitting "clicked" directly is what
            // actually triggers them.
            if let Some(button) = widget.downcast_ref::<gtk::Button>() {
                button.emit_clicked();
            }
        }
        None => focus_first_app(state),
    }
}

fn focus_first_app(state: &Rc<ShellState>) {
    let Some(first) = state.app_grid.first_child() else {
        return;
    };
    let target = first
        .downcast_ref::<gtk::FlowBoxChild>()
        .and_then(|child| child.child())
        .unwrap_or(first);
    target.grab_focus();
}

fn sync_gamepad_grab(state: &Rc<ShellState>) {
    state
        .gamepad
        .set_grabbed(state.overlay_visible.get() || state.osk_visible.get() || modal_active(state));
}

// --------------------------------------------------------------- pointer

/// A guess for the pathological case of no monitor reported at all; real
/// use always has exactly one (the panel), which is the whole point of
/// this being a fixed-geometry handheld shell rather than a desktop one.
fn output_size(window: &gtk::Window) -> (i32, i32) {
    let display = gtk::prelude::WidgetExt::display(window);
    let monitor = display
        .monitors()
        .item(0)
        .and_then(|item| item.downcast::<gtk::gdk::Monitor>().ok());

    match monitor {
        Some(monitor) => {
            let geometry = monitor.geometry();
            (geometry.width(), geometry.height())
        }
        None => (1920, 1200),
    }
}

/// A launcher card's icon and outer width, in pixels.
#[derive(Debug, Clone, Copy)]
struct TileMetrics {
    icon_size: i32,
    card_width: i32,
}

/// Every pixel of button.app-card's rendered height that is *not* the
/// icon, at rest (unfocused): 14px margin + 36+28px padding + the
/// card_box's 12px icon-to-label spacing + one line of the 20px
/// .app-name label (~27px, Pango's line-height over font-size). Backed
/// out by hand from style.css/build_app_card() rather than measured
/// live, so it drifts if those change enough to visibly throw off
/// compute_tile_metrics()'s 1/3-height target - the badges are excluded
/// since they're hidden (0 allocated height) for most cards.
const CARD_CHROME_HEIGHT: f64 = 14.0 * 2.0 + 36.0 + 28.0 + 12.0 + 27.0;

/// Never shrink the icon below a legible floor, however small the panel -
/// this is a starting point, not a real constraint, so a pathological
/// height should degrade gracefully rather than produce a negative size.
const MIN_ICON_SIZE: f64 = 48.0;

/// Card art scales with the panel rather than a fixed pixel size, so this
/// reads as a console dashboard on whatever panel it ships on instead of
/// looking tiny on a bigger one or cramped on a smaller one. Starting
/// point: a tile's overall height (icon + label + padding + margin)
/// lands near a third of the panel height - solved directly for the icon
/// size that makes that true, rather than an eyeballed icon:card ratio,
/// so this actually hits the target instead of approximating it.
fn compute_tile_metrics(display_height: i32) -> TileMetrics {
    let target_card_height = display_height as f64 / 3.0;
    let icon_size = (target_card_height - CARD_CHROME_HEIGHT)
        .max(MIN_ICON_SIZE)
        .round() as i32;
    let card_width = (icon_size as f64 * 1.55).round() as i32;
    TileMetrics {
        icon_size,
        card_width,
    }
}

fn find_active_toplevel(state: &Rc<ShellState>) -> Option<toplevels::Toplevel> {
    state
        .toplevels
        .borrow()
        .as_ref()?
        .items()
        .find(|toplevel| toplevel.activated)
        .cloned()
}

/// Resolves the toplevel's actual `GAppInfo` first (same normalization
/// `resolve_app_info()` already does for the switcher/toplevel identity),
/// rather than comparing the raw Wayland app id directly. False for apps
/// in native-gamepad.list and for snaps with the joystick connected - see
/// `native_gamepad::wants_emulation()`.
fn app_wants_keyboard_passthrough(state: &Rc<ShellState>, toplevel: &toplevels::Toplevel) -> bool {
    let Some(info) = toplevels::resolve_app_info(toplevel.app_id.as_deref()) else {
        return true;
    };
    let Some(id) = info.id() else { return true };
    let snap = info
        .downcast_ref::<gio_unix::DesktopAppInfo>()
        .and_then(|info| info.string("X-SnapInstanceName"));
    native_gamepad::wants_emulation(
        &state.native_gamepad_ids,
        &state.joystick_snaps.borrow(),
        Some(id.as_str()),
        snap.as_deref(),
    )
}

/// Asks gamepadd which snaps have the `joystick` interface connected and
/// keeps the answer in `joystick_snaps`, off the main thread (it is a
/// D-Bus round trip to gamepadd and an HTTP one to snapd). Called at
/// startup and whenever a new window opens, so a game installed and
/// connected since is known by the time its window can take input. A
/// failed call (gamepadd not up yet, no snapd) keeps the list it had.
fn refresh_joystick_snaps(state: &Rc<ShellState>) {
    let (tx, rx) = std::sync::mpsc::sync_channel(1);
    std::thread::spawn(move || {
        let _ = tx.send(snapd_client::list_joystick_snaps());
    });

    let state = state.clone();
    glib::source::timeout_add_local(CHANNEL_POLL, move || match rx.try_recv() {
        Ok(Ok(names)) => {
            let names: HashSet<String> = names.into_iter().collect();
            if *state.joystick_snaps.borrow() != names {
                tracing::info!(?names, "snaps with the joystick connected get no pad emulation");
                *state.joystick_snaps.borrow_mut() = names;
            }
            glib::ControlFlow::Break
        }
        Ok(Err(error)) => {
            tracing::debug!(%error, "could not list snaps with the joystick connected");
            glib::ControlFlow::Break
        }
        Err(std::sync::mpsc::TryRecvError::Empty) => glib::ControlFlow::Continue,
        Err(std::sync::mpsc::TryRecvError::Disconnected) => glib::ControlFlow::Break,
    });
}

/// True wherever the left stick should drive the pointer instead of
/// doing nothing - the shell's own
/// launcher/switcher, or a desktop app that opted into
/// keyboard-passthrough.list.
fn pointer_context_active(state: &Rc<ShellState>) -> bool {
    if state.overlay_visible.get() {
        return true;
    }

    find_active_toplevel(state)
        .is_some_and(|toplevel| app_wants_keyboard_passthrough(state, &toplevel))
}

/// Tucks the pointer into the top-left corner rather than truly hiding
/// it - the compositor's own
/// cursor has no "hide" of its own once real motion has made it visible,
/// so this is the closest thing to making it unobtrusive when a
/// native-gamepad game takes over, or when the stick has just sat still
/// for a while.
fn park_pointer_offscreen(state: &Rc<ShellState>) {
    if let Some(source) = state.pointer_idle_source.borrow_mut().take() {
        source.remove();
    }

    let Some(vpointer) = &state.vpointer else {
        return;
    };
    let (width, height) = output_size(&state.overlay_window);
    state.pointer_parked.set(true);
    vpointer.send_motion_absolute(0.0, 0.0, width, height);
}

fn on_stick_motion(state: &Rc<ShellState>, dx: f64, dy: f64) {
    if state.vpointer.is_none() || state.osk_visible.get() || !pointer_context_active(state) {
        return;
    }

    let (width, height) = output_size(&state.overlay_window);

    let x = (state.pointer_x.get() + dx).clamp(0.0, width as f64);
    let y = (state.pointer_y.get() + dy).clamp(0.0, height as f64);
    state.pointer_x.set(x);
    state.pointer_y.set(y);

    // Every real stick push counts as activity: push the idle deadline
    // back out rather than letting a still-in-progress swipe get cut off
    // mid-way.
    if let Some(source) = state.pointer_idle_source.borrow_mut().take() {
        source.remove();
    }
    let idle_state = state.clone();
    let source = glib::source::timeout_add_local_once(POINTER_IDLE_HIDE, move || {
        idle_state.pointer_idle_source.borrow_mut().take();
        park_pointer_offscreen(&idle_state);
    });
    *state.pointer_idle_source.borrow_mut() = Some(source);

    if let Some(vpointer) = &state.vpointer {
        state.pointer_parked.set(false);
        vpointer.send_motion_absolute(x, y, width, height);
    }
}

fn forward_stick_click(state: &Rc<ShellState>, pressed: bool) {
    if state.osk_visible.get() || !pointer_context_active(state) {
        return;
    }
    let Some(vpointer) = &state.vpointer else {
        return;
    };
    vpointer.send_button(evdev::KeyCode::BTN_LEFT.0 as u32, pressed);
}

/// Forwards D-pad directions as arrow keys and button A as Enter key to
/// the currently active app
/// (unless it has native gamepad support - see
/// gp_shell::native_gamepad). Tracks the one keycode held down so a
/// release is delivered even if the launcher opened while the button was
/// held.
fn forward_pad_as_keyboard_key(state: &Rc<ShellState>, button: PadButton, pressed: bool) {
    let keycode = match button {
        PadButton::Up => evdev::KeyCode::KEY_UP,
        PadButton::Down => evdev::KeyCode::KEY_DOWN,
        PadButton::Left => evdev::KeyCode::KEY_LEFT,
        PadButton::Right => evdev::KeyCode::KEY_RIGHT,
        PadButton::A => evdev::KeyCode::KEY_ENTER,
        _ => return,
    };

    let Some(vkbd) = &state.vkbd else { return };

    if pressed {
        if state.overlay_visible.get() {
            return;
        }

        let Some(active) = find_active_toplevel(state) else {
            return;
        };
        if !app_wants_keyboard_passthrough(state, &active) {
            return;
        }

        state.passthrough_keycode.set(Some(keycode));
        vkbd.send_key_state(keycode, true);
    } else if state.passthrough_keycode.get() == Some(keycode) {
        state.passthrough_keycode.set(None);
        vkbd.send_key_state(keycode, false);
    }
}

// ------------------------------------------------------------------- osk

fn show_osk(state: &Rc<ShellState>) {
    if state.osk_visible.get() || state.overlay_visible.get() || modal_active(state) {
        return;
    }

    state.osk.reset();
    apply_osk_dock(&state.osk_window);
    state.osk_window.present();
    state.osk_visible.set(true);
    sync_gamepad_grab(state);
}

fn hide_osk(state: &Rc<ShellState>) {
    if !state.osk_visible.get() {
        return;
    }

    state.osk_window.set_visible(false);
    state.osk_visible.set(false);
    sync_gamepad_grab(state);
}

fn toggle_osk(state: &Rc<ShellState>) {
    if state.osk_visible.get() {
        hide_osk(state);
    } else {
        show_osk(state);
    }
}

/// Docks the keyboard window to the bottom (default) or top edge, per
/// the osk-position preference - top keeps it clear of a game's own text
/// field when that sits at the bottom of the screen.
fn apply_osk_dock(window: &gtk::Window) {
    let top = osk::prefs::prefs().dock() == osk::prefs::Dock::Top;
    window.set_anchor(Edge::Top, top);
    window.set_anchor(Edge::Bottom, !top);
    if top {
        window.add_css_class("docked-top");
    } else {
        window.remove_css_class("docked-top");
    }
}

/// Guide+Select toggle target - see controller_test_ui.rs's own module
/// doc comment. Exiting falls back to `hide_overlay()`'s own "nothing
/// running, show Home instead of blanking" guard, same as any other
/// overlay dismissal.
fn toggle_controller_test(state: &Rc<ShellState>) {
    if state.view.get() == View::ControllerTest {
        hide_overlay(state);
    } else {
        show_overlay(state, View::ControllerTest);
    }
}

/// Guide+X (and, on quirk devices, plain Guide - see handle_guide_button())
/// toggle target - see app_store_ui.rs's own module doc comment. Opening
/// is guarded to only ever happen while the shell already owns the
/// screen - some other overlay view already up, or nothing running at
/// all (`apps_running` unset) - so a live game is never covered by the
/// Store popping up on top of it. Exiting is unconditional and falls back
/// to `hide_overlay()`'s own "nothing running, show Home instead of
/// blanking" guard, same as toggle_controller_test() just above.
fn toggle_store(state: &Rc<ShellState>) {
    if state.view.get() == View::Store {
        hide_overlay(state);
    } else if state.overlay_visible.get() || !state.apps_running.get() {
        show_overlay(state, View::Store);
    }
}

fn show_overlay(state: &Rc<ShellState>, view: View) {
    if modal_active(state) {
        return;
    }
    let was_visible = state.overlay_visible.get();

    state.view.set(view);
    // Before the window maps below, not after: whether mapping it takes
    // focus from the game is decided by its keyboard mode at that moment
    // (see sync_overlay_focus()).
    state.overlay_window.set_keyboard_mode(overlay_keyboard_mode(view));

    match view {
        View::Switcher => {
            rebuild_switcher(state);
            state.stack.set_visible_child_name("switcher");
        }
        View::Home => {
            state.stack.set_visible_child_name("home");
            // The top bar is now shared across every view (see
            // build_overlay_window()) - restore its subtitle to whatever
            // it should read on Home, since rebuild_app_grid() (the only
            // other thing that sets it) does not necessarily run on this
            // transition.
            update_source_label(state);
        }
        View::Settings => {
            state.stack.set_visible_child_name("settings");
            state.source_label.set_text(&gettext("Settings"));
        }
        View::Qam => {
            state.stack.set_visible_child_name("qam");
            state.source_label.set_text(&gettext("Quick Access"));
            qam_ui::on_show(&state.qam);
        }
        View::ControllerTest => {
            state.stack.set_visible_child_name("controller-test");
            state.source_label.set_text(&gettext("Controller Test"));
            controller_test_ui::on_show(&state.controller_test, &state.gamepad);
        }
        View::Store => {
            state.stack.set_visible_child_name("store");
            state.source_label.set_text(&gettext("Store"));
            app_store_ui::on_show(&state.store);
        }
    }

    if !was_visible {
        state.overlay_window.set_visible(true);
        state.overlay_window.present();
        state.overlay_visible.set(true);
        sync_hud_visibility(state);
        sync_gamepad_grab(state);
        // wake_display()'s own doc comment: pointer motion is the *only*
        // path gamepad input has into Mir at all - D-pad/face buttons are
        // consumed entirely as shell-internal navigation and never reach
        // Mir's own input dispatch. Reported live: d-pad/button
        // navigation (including this same focus_first_app() call just
        // below) had no visible effect at all until the stick was moved
        // at least once, after which it worked reliably from then on -
        // consistent with Mir not granting this surface real input focus
        // until *something* reaches its own dispatch, which only ever
        // happens via a pointer motion. Previously that motion only ever
        // came reactively, from the user's very first button press (see
        // handle_gamepad_event()'s own `wake_display()` call) - too late
        // for GTK's focus_first_app() call below to already be usable.
        // Sending it here, proactively, the moment the window actually
        // becomes visible, closes that gap - except reported live *again*
        // on a real cold boot: this single, synchronous call still races
        // Mir actually finishing mapping the freshly-presented layer-shell
        // surface (present()/set_visible() only *request* the map - Mir
        // acking it is a separate, asynchronous round trip), so it can
        // still fire before there is anything for it to wake. Confirmed by
        // the user working around it live: tapping an unrelated button
        // that happens to send a real hardware key (see
        // DPAD_DEBUG_NOTES.md's "which physical button is Guide" thread)
        // is what actually reached Mir's dispatch and unstuck focus - a
        // second, genuine Mir-routed input event, same class as this one,
        // just later. prime_overlay_focus() below turns this from a single
        // shot into a short retry so the shell no longer depends on the
        // user supplying that second event by accident.
        wake_display(state);
        prime_overlay_focus(state);
    }

    sync_overlay_focus(state);

    if view == View::Home {
        let focus = gtk::prelude::GtkWindowExt::focus(&state.overlay_window);
        let in_grid = focus
            .as_ref()
            .is_some_and(|w| w.is_ancestor(&state.app_grid));
        if !in_grid {
            focus_first_app(state);
        }
    } else if view == View::Settings {
        // Coming back into Settings should land you where you left off,
        // not reset to the first category - only default when focus is
        // not already somewhere inside it (e.g. the very first entry, or
        // after focus moved elsewhere entirely).
        let focus = gtk::prelude::GtkWindowExt::focus(&state.overlay_window);
        let in_settings = focus
            .as_ref()
            .is_some_and(|w| w.is_ancestor(&settings_ui::widget(&state.settings)));
        if !in_settings {
            settings_ui::focus_default(&state.settings);
        }
    } else if view == View::Qam {
        // Always resets, unlike Settings above - the QAM is meant for a
        // quick glance back at the game, not a page worth remembering a
        // scroll position in across opens.
        qam_ui::focus_default(&state.qam);
    } else if view == View::Store {
        // Same "always resets" reasoning as Qam above - see
        // app_store_ui.rs's own on_show()/focus_default() doc comments.
        app_store_ui::focus_default(&state.store);
    }
}

/// The Quick Access Menu is meant to be glanced at mid-game, so it never
/// takes keyboard focus: a layer surface mapped with `KeyboardMode::None`
/// leaves the game focused underneath (checked nested against the real
/// compositor). Every other view is full-screen and does take it - which
/// the game sees as losing focus, the "soft pause" most engines already
/// react to. QAM navigation does not need real keyboard focus: it is
/// driven from the shell's own gamepad grab, and GTK still draws `:focus`
/// on the focused widget of an inactive window (also checked nested).
fn overlay_keyboard_mode(view: View) -> KeyboardMode {
    if view == View::Qam {
        KeyboardMode::None
    } else {
        KeyboardMode::Exclusive
    }
}

/// Tells the compositor what the overlay is showing, so it can take focus
/// from the game while a full-screen view covers it and give it back
/// afterwards - see compositor/window_manager.cpp's set_overlay_state()
/// for why mapping the overlay with the right keyboard mode
/// (overlay_keyboard_mode()) is not enough on its own: a view change
/// while the overlay stays mapped (QAM -> Home and back) does not move
/// focus by itself.
fn sync_overlay_focus(state: &Rc<ShellState>) {
    let overlay_state = if !state.overlay_visible.get() {
        "hidden"
    } else if state.view.get() == View::Qam {
        "qam"
    } else {
        "full"
    };
    state.ipc.send(format!("overlay-state {overlay_state}"));
}

fn hide_overlay(state: &Rc<ShellState>) {
    if !state.apps_running.get() {
        show_overlay(state, View::Home);
        return;
    }
    hide_overlay_unconditional(state);
}

/// Same as `hide_overlay()` but skips its "nothing is running, don't
/// leave the screen blank" guard. `hide_overlay()` uses this itself once
/// `apps_running` is set. Also wired directly to the compositor's
/// "overlay-hide-transient" command (see handle_ipc_command()), sent for
/// a floating dialog - see compositor/window_manager.cpp's
/// advise_new_window() - which must not wait on apps_running the way
/// hide_overlay() does, since a dialog-only launch never sets it.
///
/// Launch call sites (launch_app(), launch_steam_game_in_gamepadui())
/// no longer need to reach for this directly either way: they show the
/// "Starting..." banner instead of hiding (see `show_launch_banner()`)
/// and let this run once the compositor actually reports a window, by
/// which point `apps_running` has already been set for the app-window
/// case (compositor/window_manager.cpp sends apps-present before
/// overlay-hide, in that order, on the same socket) - so `hide_overlay()`'s
/// guard passes on its own without needing to be bypassed.
fn hide_overlay_unconditional(state: &Rc<ShellState>) {
    if !state.overlay_visible.get() {
        return;
    }

    clear_launch_banner(state);

    if let Some((popover, _)) = open_top_bar_popover(state) {
        popover.popdown();
    }

    state.overlay_window.set_keyboard_mode(KeyboardMode::None);
    state.overlay_window.set_visible(false);
    state.overlay_visible.set(false);
    state.view.set(View::Home);
    sync_overlay_focus(state);

    // Leaving the shell view: park the pointer out of the way unless the
    // app taking over wants it too - the compositor's cursor has no
    // "hide" of its own once shown, so a stray one left in the middle of
    // a running game would otherwise just sit there, visibly wrong.
    if !pointer_context_active(state) {
        park_pointer_offscreen(state);
    }

    sync_gamepad_grab(state);
    sync_hud_visibility(state);
}

/// Guide+A's target - see on_pad_button()'s chord handling.
/// Toggles the QAM overlay: if the QAM is already visible, closes it
/// (returning to Home if no game is running, or back to the game);
/// otherwise opens the QAM.
fn toggle_qam(state: &Rc<ShellState>) {
    if state.overlay_visible.get() && state.view.get() == View::Qam {
        hide_overlay(state);
    } else {
        show_overlay(state, View::Qam);
    }
}

/// The touch-gesture twin of toggle_qam() above, the same way "home-show"
/// is home-toggle()'s: repeated right-edge swipes (see
/// compositor/window_manager.cpp's handle_edge_gesture_touch()) should
/// reliably land on "QAM showing", not alternate open/closed the way a
/// second toggle would.
fn show_qam(state: &Rc<ShellState>) {
    if !state.overlay_visible.get() || state.view.get() != View::Qam {
        show_overlay(state, View::Qam);
    }
}

/// Shows the "Starting <name>..." banner and arms its watchdog - see
/// `PendingLaunch`, `watch_pending_launch()`. Called from a launch call
/// site right after a launch is dispatched, in place of the immediate
/// `hide_overlay_unconditional()` call this used to make: the overlay
/// (normally still showing Home, since that's the only place a launch
/// can be triggered from) stays up and visible, with this banner
/// floating over it, until the compositor reports a real window and
/// `hide_overlay_unconditional()` takes over (see its own doc comment).
fn show_launch_banner(state: &Rc<ShellState>, name: &str, pid: Option<nix::unistd::Pid>) {
    show_launch_banner_with_timeout(state, name, pid, LAUNCH_TIMEOUT);
}

fn show_launch_banner_with_timeout(
    state: &Rc<ShellState>,
    name: &str,
    pid: Option<nix::unistd::Pid>,
    timeout: Duration,
) {
    let generation = state.launch_generation.get() + 1;
    state.launch_generation.set(generation);
    *state.pending_launch.borrow_mut() = Some(PendingLaunch {
        generation,
        pid,
        started: Instant::now(),
        timeout,
    });

    state
        .launch_banner_label
        .set_text(&fmt(&gettext("Starting {name}\u{2026}"), &[("name", &name)]));
    state.launch_banner.set_visible(true);
    state.launch_banner_spinner.set_spinning(true);

    watch_pending_launch(state, generation);
}

/// Hides the banner and drops whatever launch it was tracking, if any -
/// a no-op if none is showing. Called both on success
/// (`hide_overlay_unconditional()`, once a real window shows up) and on
/// giving up (`watch_pending_launch()`).
fn clear_launch_banner(state: &Rc<ShellState>) {
    *state.pending_launch.borrow_mut() = None;
    state.launch_banner.set_visible(false);
    state.launch_banner_spinner.set_spinning(false);
}

/// Polls the launch `generation` started, giving up - clearing the
/// banner via `clear_launch_banner()` - if its tracked pid has exited or
/// `LAUNCH_TIMEOUT` has passed with no window to show for it. Compares
/// against `generation` rather than assuming `pending_launch` is still
/// "this" launch, since a newer `show_launch_banner()` call (a second
/// launch, while this one was still pending) replaces it outright rather
/// than queuing behind it - see `PendingLaunch::generation`'s doc comment.
fn watch_pending_launch(state: &Rc<ShellState>, generation: u64) {
    let watch_state = state.clone();
    glib::source::timeout_add_local(LAUNCH_WATCH_INTERVAL, move || {
        let pending = watch_state.pending_launch.borrow().clone();
        let Some(pending) = pending.filter(|pending| pending.generation == generation) else {
            return glib::ControlFlow::Break;
        };

        let crashed = pending.pid.is_some_and(|pid| !process_alive(pid));
        let timed_out = pending.started.elapsed() >= pending.timeout;

        if crashed || timed_out {
            tracing::info!(
                crashed,
                timed_out,
                "launch never showed a window; clearing banner"
            );
            clear_launch_banner(&watch_state);
            return glib::ControlFlow::Break;
        }

        glib::ControlFlow::Continue
    });
}

/// The `kill(pid, 0)` idiom: sends no signal, just checks whether `pid`
/// still exists (and is ours to signal) - the standard way to probe one
/// specific pid's liveness without racing on pid reuse the way scanning
/// `/proc` by name would.
fn process_alive(pid: nix::unistd::Pid) -> bool {
    nix::sys::signal::kill(pid, None).is_ok()
}

/// Keyboard equivalents for every gamepad action, so the shell can be
/// developed and tested on a laptop without a controller plugged in.
/// Returns whether the key was handled.
fn on_overlay_key(state: &Rc<ShellState>, keyval: gtk::gdk::Key) -> glib::Propagation {
    use gtk::gdk::Key;

    match keyval {
        Key::Escape | Key::BackSpace => {
            if let Some((popover, button)) = open_top_bar_popover(state) {
                popover.popdown();
                button.grab_focus();
            } else {
                hide_overlay(state);
            }
            glib::Propagation::Stop
        }
        Key::F5 => {
            toggle_all_apps(state);
            glib::Propagation::Stop
        }
        Key::Delete => {
            close_selection(state);
            glib::Propagation::Stop
        }
        Key::Left if state.view.get() == View::Switcher => {
            step_switcher(state, -1);
            glib::Propagation::Stop
        }
        Key::Right if state.view.get() == View::Switcher => {
            step_switcher(state, 1);
            glib::Propagation::Stop
        }
        // Lets the app grid escape upward into the top bar's settings/power
        // controls, and back down again, the same way the gamepad D-pad
        // already does via navigate() - plain GtkBox layout has no built-in
        // directional keynav, so without this Up/Down do nothing here.
        Key::Up if state.view.get() == View::Home => {
            navigate(state, gtk::DirectionType::Up);
            glib::Propagation::Stop
        }
        Key::Down if state.view.get() == View::Home => {
            navigate(state, gtk::DirectionType::Down);
            glib::Propagation::Stop
        }
        Key::Return | Key::KP_Enter if state.view.get() == View::Switcher => {
            activate_switcher_selection(state);
            glib::Propagation::Stop
        }
        _ => glib::Propagation::Proceed,
    }
}

fn toggle_home(state: &Rc<ShellState>) {
    if state.overlay_visible.get() && state.view.get() == View::Home {
        hide_overlay(state);
    } else {
        show_overlay(state, View::Home);
    }
}

/// `delta` is `1`/`-1` for next/previous.
/// If the switcher is not showing yet, opens it landing on index 1 (or 0
/// if only one app is running) - "the app you were just in" - matching
/// Alt-Tab/guide-hold on a desktop.
fn step_switcher(state: &Rc<ShellState>, delta: i32) {
    if !multi_app::enabled() {
        return;
    }
    if state.view.get() != View::Switcher {
        show_overlay(state, View::Switcher);

        let count = state.switcher_cards.borrow().len();
        if count > 1 {
            select_switcher_index(state, if delta >= 0 { 1 } else { count - 1 });
        } else if count == 1 {
            select_switcher_index(state, 0);
        }
        return;
    }

    let count = state.switcher_cards.borrow().len();
    if count == 0 {
        return;
    }

    let index = state.switcher_index.get() as i32;
    let next = (index + count as i32 + delta).rem_euclid(count as i32) as usize;
    select_switcher_index(state, next);
}

/// Highlights `index` and focuses its card (focusing is what scrolls it
/// into view).
fn select_switcher_index(state: &Rc<ShellState>, index: usize) {
    let cards = state.switcher_cards.borrow();
    if cards.is_empty() {
        return;
    }

    let index = index % cards.len();
    state.switcher_index.set(index);

    for (i, card) in cards.iter().enumerate() {
        if i == index {
            card.add_css_class("selected");
        } else {
            card.remove_css_class("selected");
        }
    }

    cards[index].grab_focus();
}

fn activate_switcher_selection(state: &Rc<ShellState>) {
    let toplevel_id = {
        let borrowed = state.toplevels.borrow();
        let client = borrowed.as_ref();
        let index = state.switcher_index.get();
        client
            .filter(|_| !state.switcher_cards.borrow().is_empty())
            .and_then(|client| client.items().nth(index))
            .map(|toplevel| toplevel.id)
    };

    if let Some(id) = toplevel_id {
        if let Some(client) = state.toplevels.borrow().as_ref() {
            client.activate(id);
        }
    }

    hide_overlay(state);
}

fn find_focused_app_id(state: &Rc<ShellState>, focus: &gtk::Widget) -> Option<String> {
    state
        .app_buttons
        .borrow()
        .iter()
        .find(|(button, _, _)| button.upcast_ref::<gtk::Widget>() == focus)
        .map(|(_, id, _)| id.clone())
}

fn close_selection(state: &Rc<ShellState>) {
    let id = {
        let borrowed = state.toplevels.borrow();
        let Some(client) = borrowed.as_ref() else {
            return;
        };

        if state.view.get() == View::Switcher {
            client
                .items()
                .nth(state.switcher_index.get())
                .map(|toplevel| toplevel.id)
        } else {
            gtk::prelude::GtkWindowExt::focus(&state.overlay_window)
                .and_then(|focus| find_focused_app_id(state, &focus))
                .and_then(|app_id| {
                    client
                        .items()
                        .find(|toplevel| {
                            toplevels::resolve_app_info(toplevel.app_id.as_deref())
                                .is_some_and(|info| info.id().as_deref() == Some(app_id.as_str()))
                        })
                        .map(|toplevel| toplevel.id)
                })
        }
    };

    match id {
        Some(id) => force_close_toplevel(state, id),
        None => tracing::info!(view = ?state.view.get(), "close_selection: no toplevel resolved, nothing to close"),
    }
}

/// `zwlr_foreign_toplevel_handle_v1_close()` only asks nicely; a game that
/// never hooks up a close handler (the common case) would otherwise sit
/// there forever. Backed up after a few seconds if the toplevel is still
/// around: `killpg()` for the rare app this shell holds a real pid for
/// (see `launch_pids`), and stopping its systemd scope for everything
/// else - which today means every snap, since that's how they're all
/// launched. See `on_force_close_timeout()`.
const FORCE_CLOSE_GRACE: Duration = Duration::from_millis(3000);

fn force_close_toplevel(state: &Rc<ShellState>, toplevel_id: u64) {
    let sent = state.toplevels.borrow().as_ref().is_some_and(|client| {
        client.close(toplevel_id);
        true
    });
    tracing::info!(toplevel_id, sent, "requested polite toplevel close");

    let held_state = state.clone();
    glib::source::timeout_add_local_once(FORCE_CLOSE_GRACE, move || {
        on_force_close_timeout(&held_state, toplevel_id);
    });
}

fn on_force_close_timeout(state: &Rc<ShellState>, toplevel_id: u64) {
    let toplevel = state
        .toplevels
        .borrow()
        .as_ref()
        .and_then(|client| client.items().find(|t| t.id == toplevel_id).cloned());
    let Some(toplevel) = toplevel else {
        tracing::info!(toplevel_id, "force-close timeout: toplevel already gone, nothing to do");
        return;
    };
    if toplevel.closed {
        tracing::info!(toplevel_id, "force-close timeout: toplevel already closed politely");
        return;
    }

    let Some(id) = toplevels::resolve_app_info(toplevel.app_id.as_deref())
        .and_then(|info| info.id().map(|s| s.to_string()))
    else {
        tracing::info!(
            toplevel_id,
            app_id = toplevel.app_id.as_deref(),
            "force-close timeout: could not resolve app info for this toplevel, giving up"
        );
        return;
    };

    if let Some(pid) = state.launch_pids.borrow_mut().remove(&id) {
        // pid <= 1 should be impossible (the pid callback only fires with
        // a real child pid) but killpg(0, ...) would take out our own
        // session, so refuse to gamble on that.
        if pid.as_raw() > 1 {
            tracing::info!(
                id,
                pid = pid.as_raw(),
                "app ignored the close request; killing"
            );
            let _ = nix::sys::signal::killpg(pid, nix::sys::signal::Signal::SIGKILL);
        }
        return;
    }

    // No tracked pid - the common case (see `launch_pids`' doc comment).
    // Fall back to stopping the systemd scope snapd launched the app in,
    // if `id` looks like one of its desktop-file ids.
    tracing::info!(id, "app ignored the close request; stopping its systemd scope");
    stop_snap_app_scope(&id);
}

/// Best-effort backup for `on_force_close_timeout()`, for apps
/// `launch_pids` has no pid for - in practice, every snap, since they're
/// all launched via `open_desktop_entry()`'s fire-and-forget D-Bus call
/// (see its doc comment). snapd runs those through `systemd-run --user
/// --collect --`, which puts the app in its own transient scope
/// (`snap.<snap-name>.<app-name>-<uuid>.scope`) but hands nothing back to
/// identify it - not a pid, not the unit name.
///
/// Rather than try to capture that unit name at launch time, this looks
/// it up on demand: snap desktop-file ids are always
/// "<snap-name>_<app-name>" (see /var/lib/snapd/desktop/applications/,
/// e.g. gamepad-ai-chat's own "gamepad-ai-chat_gamepad-ai-chat.desktop"),
/// and snap names can't contain underscores, so splitting `id` on the
/// first `_` reliably recovers both halves of the scope's glob pattern.
/// `ListUnitsByPatterns` resolves that glob to whatever the live uuid
/// actually is, and `StopUnit` on the result - unlike a raw pid kill -
/// lets systemd's own `KillMode=control-group` handling for the scope
/// cascade the kill to every process in the app's cgroup, including any
/// children it spawned. Confirmed live against gamepad-ai-chat: a
/// SIGKILL to just its tracked leader pid orphaned the model-server
/// processes it had spawned; `systemctl --user stop` on its scope did
/// not.
///
/// Silently gives up at any step (not a snap's id, systemd not reachable,
/// no matching unit) - this is a backup for a backup, and `id` not
/// looking like "<snap>_<app>" just means it wasn't a snap launch, not an
/// error.
fn stop_snap_app_scope(id: &str) {
    let Some((snap_name, app_name)) = id.split_once('_') else {
        return;
    };
    let pattern = format!("snap.{snap_name}.{app_name}-*.scope");

    let Ok(connection) = gio::bus_get_sync(gio::BusType::Session, gio::Cancellable::NONE) else {
        return;
    };

    let no_states: Vec<String> = Vec::new();
    let patterns = vec![pattern.clone()];
    let Ok(reply) = connection.call_sync(
        Some("org.freedesktop.systemd1"),
        "/org/freedesktop/systemd1",
        "org.freedesktop.systemd1.Manager",
        "ListUnitsByPatterns",
        Some(&(no_states, patterns).to_variant()),
        None,
        gio::DBusCallFlags::NONE,
        -1,
        gio::Cancellable::NONE,
    ) else {
        return;
    };

    // Reply is `(a(ssssssouso))`: a 1-tuple wrapping an array of unit-info
    // tuples. Only the first field of each (the unit name) is needed.
    let units = reply.child_value(0);
    for i in 0..units.n_children() {
        let Some(unit_name) = units.child_value(i).child_value(0).str().map(str::to_string)
        else {
            continue;
        };
        tracing::info!(id, unit = unit_name, pattern, "stopping app's systemd scope");
        let _ = connection.call_sync(
            Some("org.freedesktop.systemd1"),
            "/org/freedesktop/systemd1",
            "org.freedesktop.systemd1.Manager",
            "StopUnit",
            Some(&(unit_name.as_str(), "replace").to_variant()),
            None,
            gio::DBusCallFlags::NONE,
            -1,
            gio::Cancellable::NONE,
        );
    }
}

/// Drops launch_pids entries for apps that are no longer running, whether
/// they quit on their own, were closed politely, or were force-killed.
/// Without this a PID could eventually be recycled by the kernel and a
/// later force-close would kill an unrelated process.
fn prune_launch_pids(state: &Rc<ShellState>) {
    let running_ids: HashSet<String> = state
        .toplevels
        .borrow()
        .as_ref()
        .map(|client| {
            client
                .items()
                .filter_map(|toplevel| toplevels::resolve_app_info(toplevel.app_id.as_deref()))
                .filter_map(|info| info.id().map(|s| s.to_string()))
                .collect()
        })
        .unwrap_or_default();

    state
        .launch_pids
        .borrow_mut()
        .retain(|id, _| running_ids.contains(id));
}

/// Re-labels every tracked hint glyph in place. Called once at startup
/// (build_hint_bar() defaults to Xbox glyphs before any device is known)
/// and again whenever
/// `GamepadEvent::KindChanged` fires (controller plugged, unplugged, or a
/// different one picked up).
fn refresh_hint_glyphs(state: &Rc<ShellState>) {
    let kind = state.gamepad.kind();

    for (label, button) in state.hint_glyphs.borrow().iter() {
        label.set_text(&button_glyph(&kind, *button));
    }

    let shoulder_glyph = if kind.layout_family() == LayoutFamily::Playstation {
        "L1/R1"
    } else {
        "LB/RB"
    };
    state.shoulder_hint_label.set_text(shoulder_glyph);

    // Every on-screen keyboard badges its keys with the buttons that
    // press them (X on Backspace, LT on Shift...) - see osk::keyboard.
    let osk_buttons = [
        PadButton::A,
        PadButton::B,
        PadButton::X,
        PadButton::Y,
        PadButton::L1,
        PadButton::R1,
        PadButton::L2,
        PadButton::R2,
        PadButton::Select,
        PadButton::StickClickLeft,
        PadButton::StickClickRight,
    ];
    osk::set_pad_glyphs(osk_buttons.into_iter().map(|button| (button, button_glyph(&kind, button))).collect());
}

/// So an OEM/user editing apps.list by hand (or a config-management tool
/// dropping in a new one) shows up without restarting the shell. A
/// no-op, not an error, if there is
/// nothing to watch (show-all-everything fallback) or the watch itself
/// cannot be set up (e.g. an unsupported filesystem).
fn watch_curated_list(state: &Rc<ShellState>) {
    let Some(path) = state.catalog.borrow().watch_path().map(Path::to_owned) else {
        return;
    };
    let file = gio::File::for_path(&path);

    let monitor = match file.monitor_file(gio::FileMonitorFlags::NONE, gio::Cancellable::NONE) {
        Ok(monitor) => monitor,
        Err(error) => {
            tracing::debug!(path = %path.display(), %error, "not watching curated app list");
            return;
        }
    };

    // Editors rewrite files as several events (truncate, write, rename) -
    // coalesce them into one reload.
    {
        let state = state.clone();
        monitor.connect_changed(move |_monitor, _file, _other_file, _event| {
            if state.list_reload_source.borrow().is_some() {
                return;
            }

            let reload_state = state.clone();
            let source_id =
                glib::source::timeout_add_local(Duration::from_millis(250), move || {
                    *reload_state.list_reload_source.borrow_mut() = None;
                    reload_state.catalog.borrow_mut().reload();
                    rebuild_app_grid(&reload_state);
                    glib::ControlFlow::Break
                });
            *state.list_reload_source.borrow_mut() = Some(source_id);
        });
    }

    *state.list_monitor.borrow_mut() = Some(monitor);
}

/// The top bar's subtitle as it should read on the Home view - "Library"
/// vs "All games" depending on catalog state. Shared between
/// rebuild_app_grid() and show_overlay()'s View::Home arm, which needs the
/// same text without necessarily rebuilding the whole grid (e.g. when
/// returning from Settings, where the top bar was showing "Settings"
/// instead - see build_overlay_window()'s doc comment on why the top bar
/// is now shared across every view).
fn update_source_label(state: &Rc<ShellState>) {
    let catalog = state.catalog.borrow();
    let text = if catalog.show_all() || catalog.list_path().is_none() {
        gettext("All games")
    } else {
        gettext("Library")
    };
    state.source_label.set_text(&text);
}

/// Tears down and rebuilds every app card from the current catalog
/// state, since there is no incremental-diff state to maintain (toggling
/// "show all" or a favorite always changes which apps - and how many -
/// are on screen).
fn rebuild_app_grid(state: &Rc<ShellState>) {
    while let Some(child) = state.app_grid.first_child() {
        state.app_grid.remove(&child);
    }

    let mut app_buttons = Vec::new();
    {
        let catalog = state.catalog.borrow();
        let apps = catalog.apps();

        // GtkFlowBox sizes itself for up to max-children-per-line columns
        // regardless of how many children it actually holds, so a
        // library short of a full row got left-packed into half the row
        // instead of centred - capping both to the real count fixes that
        // while still wrapping normally past 4 apps. Same clamp as
        // build_app_grid()'s initial construction, so a catalog reload
        // (toggling "show all", etc.) lays out identically to startup.
        let columns = (apps.len() as i32).clamp(1, 4);
        state
            .app_grid
            .set_min_children_per_line(columns.min(2) as u32);
        state.app_grid.set_max_children_per_line(columns as u32);

        for app in apps {
            let (card, id, running_badge) = build_app_card(&catalog, app, state.tile_metrics);
            state.app_grid.append(&card);
            // GtkFlowBox wraps each child in a focusable GtkFlowBoxChild,
            // which would otherwise take an extra keynav step of its own
            // - see build_app_grid()'s identical comment.
            if let Some(parent) = card.parent() {
                parent.set_focusable(false);
            }
            app_buttons.push((card, id, running_badge));
        }
    }

    for (button, id, _) in &app_buttons {
        let state = state.clone();
        let id = id.clone();
        button.connect_clicked(move |_| launch_app(&state, &id));
    }

    let empty = app_buttons.is_empty();
    state.empty_state.set_visible(empty);
    state.grid_scroller.set_visible(!empty);
    *state.app_buttons.borrow_mut() = app_buttons;

    update_source_label(state);
    let catalog = state.catalog.borrow();
    if catalog.show_all() {
        state.y_hint_label.set_text(&pgettext("hint bar", "Library \u{b7} hold: pin"));
    } else {
        state.y_hint_label.set_text(&pgettext("hint bar", "All apps"));
    }
    drop(catalog);

    update_running_badges(state);
}

/// Marks cards whose application already has a window, so pressing A on
/// them reads as "resume" rather than "launch".
fn update_running_badges(state: &Rc<ShellState>) {
    for (button, id, running_badge) in state.app_buttons.borrow().iter() {
        let running = find_running_toplevel(state, id).is_some();
        running_badge.set_visible(running);
        if running {
            button.add_css_class("running");
        } else {
            button.remove_css_class("running");
        }
    }
}

fn toggle_all_apps(state: &Rc<ShellState>) {
    let show_all = !state.catalog.borrow().show_all();
    state.catalog.borrow_mut().set_show_all(show_all);

    rebuild_app_grid(state);
    focus_first_app(state);
}

/// Re-finds a card by app ID after a catalog reload rebuilds the grid
/// from scratch, so toggling a favorite does not bounce focus back to the
/// first app - falls back to the first app if the id is no longer in the
/// model (e.g. unfavoriting the one app that was only there because it
/// was favorited).
fn focus_app_by_id(state: &Rc<ShellState>, id: &str) {
    let found = state
        .app_buttons
        .borrow()
        .iter()
        .find(|(_, button_id, _)| button_id == id)
        .map(|(button, _, _)| button.clone());

    match found {
        Some(button) => {
            button.grab_focus();
        }
        None => focus_first_app(state),
    }
}

/// Y's secondary action: pinning an app spotted in the "show all" view
/// into the curated library, without touching the curated file itself.
/// Only armed while browsing "show all", since that is the only place
/// pinning (or un-pinning something already pinned) makes sense - the
/// curated file's own entries are not editable this way.
fn toggle_focused_favorite(state: &Rc<ShellState>) {
    if !state.overlay_visible.get()
        || state.view.get() != View::Home
        || !state.catalog.borrow().show_all()
    {
        return;
    }

    let Some(focus) = gtk::prelude::GtkWindowExt::focus(&state.overlay_window) else {
        return;
    };
    let Some(id) = find_focused_app_id(state, &focus) else {
        return;
    };

    let currently_favorite = state.catalog.borrow().is_favorite(&id);
    state
        .catalog
        .borrow_mut()
        .set_favorite(&id, !currently_favorite);

    rebuild_app_grid(state);
    focus_app_by_id(state, &id);
}

/// Keeps a "selected" CSS class on whatever has keyboard focus, for the
/// visible focus ring.
fn wire_focus_highlight(state: &Rc<ShellState>) {
    let overlay_window = state.overlay_window.clone();
    let state = state.clone();
    overlay_window.connect_notify_local(Some("focus-widget"), move |window, _| {
        if let Some(previous) = state.selected.borrow_mut().take() {
            previous.remove_css_class("selected");
        }

        let Some(focus) = gtk::prelude::GtkWindowExt::focus(window) else {
            return;
        };
        let classes = [
            "app-card",
            "settings-button",
            "power-button",
            "power-option-button",
            "volume-button",
            "volume-step-button",
            "settings-tile",
            "settings-choice-tile",
            "settings-option-row",
            "settings-entry",
        ];
        if classes.iter().any(|class| focus.has_css_class(class)) {
            focus.add_css_class("selected");
            *state.selected.borrow_mut() = Some(focus.clone());
            scroll_focused_into_view(&focus);
        }
    });
}

/// Newly-focused button.app-card/.settings-tile/etc grow via a 140ms CSS
/// transition (margin/padding easing - see button.app-card's own doc
/// comment in style.css) once "selected" lands above. GTK's own
/// focus-in autoscroll (the "focusing is what scrolls it into view"
/// behavior select_switcher_index() relies on) only ever sees the
/// pre-grow allocation at the moment focus changes, so a card in the
/// last visible row can finish growing with its bottom edge clipped by
/// the ScrolledWindow's viewport - worse at larger UI scale factors,
/// where the grow delta is bigger. Re-checks and re-clamps once
/// immediately (covers the common case with no visible jump) and once
/// more after the transition settles.
fn scroll_focused_into_view(focus: &gtk::Widget) {
    let mut ancestor = focus.parent();
    let scrolled = loop {
        match ancestor {
            Some(widget) => {
                if let Ok(scrolled) = widget.clone().downcast::<gtk::ScrolledWindow>() {
                    break Some(scrolled);
                }
                ancestor = widget.parent();
            }
            None => break None,
        }
    };
    let Some(scrolled) = scrolled else {
        return;
    };

    for delay_ms in [0, 160] {
        let focus = focus.clone();
        let scrolled = scrolled.clone();
        glib::timeout_add_local_once(Duration::from_millis(delay_ms), move || {
            clamp_widget_into_view(&focus, &scrolled);
        });
    }
}

fn clamp_widget_into_view(focus: &gtk::Widget, scrolled: &gtk::ScrolledWindow) {
    // Guards against a queued 160ms correction firing after focus has
    // already moved on (e.g. rapid d-pad repeats) and yanking the
    // viewport back to a card that's no longer selected. Widget::
    // has_focus() won't do here - it also requires the toplevel's own
    // "is-active" state, which this layer-shell overlay surface (not a
    // normal xdg-toplevel) may never actually get set on by the
    // compositor. is_focus() is the GTK3-style check that only looks at
    // whether this is the root's focus widget, regardless of activeness.
    if !focus.is_focus() {
        return;
    }
    let Some(bounds) = focus.compute_bounds(scrolled) else {
        return;
    };
    let viewport_height = f64::from(scrolled.height());
    let overflow_bottom = f64::from(bounds.y() + bounds.height()) - viewport_height;
    let overflow_top = -f64::from(bounds.y());

    let delta = if overflow_bottom > 0.0 {
        overflow_bottom
    } else if overflow_top > 0.0 {
        -overflow_top
    } else {
        return;
    };

    let adjustment = scrolled.vadjustment();
    let max_value = (adjustment.upper() - adjustment.page_size()).max(adjustment.lower());
    adjustment.set_value((adjustment.value() + delta).clamp(adjustment.lower(), max_value));
}

/// Looks for a toplevel whose resolved app-id identity matches `id`,
/// using the same `resolve_app_info()` normalization as elsewhere.
fn find_running_toplevel(state: &Rc<ShellState>, id: &str) -> Option<u64> {
    let borrowed = state.toplevels.borrow();
    let client = borrowed.as_ref()?;

    let found = client.items().find(|toplevel| {
        toplevels::resolve_app_info(toplevel.app_id.as_deref())
            .is_some_and(|info| info.id().as_deref() == Some(id))
    });

    found.map(|toplevel| toplevel.id)
}

/// Launches the app grid's `id` entry, or switches to it if already
/// running. Under a confined snap (`$SNAP` set - see snap/snapcraft.yaml)
/// this goes through open_desktop_entry() (see its own doc comment for
/// why), except for the Steam-gamepadui special case below, which goes
/// through open_url() instead (see launch_steam_game_in_gamepadui()'s own
/// doc comment for why). On classic, gamepad-shell itself is the
/// unconfined `.deb` build (see Phase 2 of PLAN.md) with no nested-snap-
/// confine restriction to work around, so it keeps exec'ing directly
/// there - that also matters because open_desktop_entry() can only
/// resolve entries snapd itself manages under /var/lib/snapd/desktop/
/// applications/, and classic's catalog can include plain native
/// (non-snap) apps that have no such entry at all. Every path shows the
/// "Starting..." banner on success (see `show_launch_banner()`) rather
/// than trying to know exactly when the launched app's own window maps -
/// the toplevel protocol only tells us *some* toplevel appeared, not this
/// one specifically, so the banner instead waits on the same
/// overlay-hide signal a real window always triggers anyway (or times
/// out - see `LAUNCH_TIMEOUT`).
fn launch_app(state: &Rc<ShellState>, id: &str) {
    // Selecting something already open should switch to it, not start a
    // second copy: on a handheld there is no visible window list to notice.
    if let Some(toplevel_id) = find_running_toplevel(state, id) {
        if let Some(client) = state.toplevels.borrow().as_ref() {
            client.activate(toplevel_id);
        }
        hide_overlay(state);
        return;
    }

    let app = {
        state
            .catalog
            .borrow()
            .apps()
            .iter()
            .find(|app| app.id() == id)
            .cloned()
    };
    let Some(app) = app else { return };
    let name = app.name().to_string();

    if let Some(starting) = steam_launch_pending(state) {
        tracing::info!(id, "launch ignored: a Steam game is still starting");
        if !state.launch_banner.is_visible() {
            show_launch_banner_with_timeout(state, &starting, None, STEAM_LAUNCH_TIMEOUT);
        }
        return;
    }

    // Computed up here (used further down too) so single-app mode can
    // tell "Steam is running and will handle this game itself" apart
    // from "a different app is running".
    let steam_uri = app.exec().as_deref().and_then(native_gamepad::steam_uri_from_exec);

    if !multi_app::enabled() {
        // A launch that hasn't mapped a window yet (or a replacement still
        // closing the old app) isn't in running_toplevels(), so without
        // this a second pick from Home would start alongside it.
        if state.replace_in_progress.get() {
            tracing::info!(id, "launch ignored: a replacement is in progress");
            return;
        }
        if launch_reserved(state) {
            tracing::info!(id, "launch ignored: another app is still starting");
            let starting = state.launch_reservation.borrow().as_ref().map(|(name, _)| name.clone());
            if let (Some(starting), false) = (starting, state.launch_banner.is_visible()) {
                show_launch_banner(state, &starting, None);
            }
            return;
        }
        let steam_handles_it =
            steam_uri.is_some() && find_running_toplevel(state, STEAM_DESKTOP_ID).is_some();
        if !steam_handles_it && !running_toplevels(state).is_empty() {
            confirm_replace_running_app(state, id, &name);
            return;
        }
    }

    // Steam writes a plain `steam steam://rungameid/<id>` Exec for every
    // game it installs, whether that's the curated Steam launcher entry
    // itself or one of its own per-game shortcuts (see
    // app_catalog.rs's is_steam_game()/append_store_shortcuts()); launching
    // that as-is cold-starts Steam in its normal desktop client rather
    // than the SteamDeck-style gamepadui interface the rest of this shell
    // assumes - unlike Steam's own launcher icon, which the emulator's
    // provisioning already overrides to add `-gamepadui`/`SteamDeck=1`
    // (see PLAN.md/emulator). Route through the same override here
    // instead, without touching the Steam snap. app.exec() (rather than
    // app.gio_info() below) is what makes this work uniformly for a
    // per-game shortcut too - those have no GIO-backed info at all (see
    // app_catalog.rs's store_shortcuts_dir() doc comment), only a raw
    // Exec= string parsed by hand.
    if let Some(uri) = steam_uri {
        // find_running_toplevel() at the top of this function only ever
        // matches by *this* game shortcut's own id, never Steam's, so a
        // Steam already running (e.g. showing a different game) never
        // takes that early return - confirmed live, the game silently
        // never launched. Steam is single-instance: telling it to open
        // another game's URI (below) makes it navigate there internally
        // but does not raise its own window on its own, so do that
        // explicitly too, keyed by Steam's own desktop id.
        if let Some(toplevel_id) = find_running_toplevel(state, STEAM_DESKTOP_ID) {
            if let Some(client) = state.toplevels.borrow().as_ref() {
                client.activate(toplevel_id);
            }
        }
        launch_steam_game_in_gamepadui(state, id, &name, &uri);
        return;
    }

    // Everything past this point only ever runs for a GIO-backed entry in
    // practice - every store shortcut currently recognized at all (Steam's)
    // is Steam, which the branch above always returns from first. Handled
    // defensively rather than assumed, though, since a future store whose
    // Exec= pattern isn't recognized yet (see append_store_shortcuts()'s
    // doc comment) would otherwise have no gio_info() to launch with here.
    let Some(info) = app.gio_info() else {
        tracing::warn!(id, "cannot launch: no launch path for this entry");
        return;
    };

    if std::env::var_os("SNAP").is_some() {
        if let Err(error) = open_desktop_entry(id) {
            tracing::warn!(%error, id, "cannot launch app");
            return;
        }
    } else if let Err(error) = launch_app_direct(info) {
        tracing::warn!(%error, id, "cannot launch app");
        return;
    }

    state.catalog.borrow_mut().note_launch(id);
    reserve_single_app_launch(state, &name);
    // No pid: open_desktop_entry()'s D-Bus launch is fire-and-forget, and
    // launch_app_direct() (classic only) doesn't hand one back either -
    // both fall back to LAUNCH_TIMEOUT alone in watch_pending_launch().
    show_launch_banner(state, &name, None);
}

/// How long `replace_running_app()` waits for the old app's windows to go
/// away - comfortably past `FORCE_CLOSE_GRACE`'s escalation to a kill.
const REPLACE_TIMEOUT: Duration = Duration::from_secs(10);

/// Generous: a cold Steam start can take well past `LAUNCH_TIMEOUT`.
/// Only bounds a launch that never shows a window at all (none of the
/// launch paths hand back a pid to watch instead).
const LAUNCH_RESERVATION_TIMEOUT: Duration = Duration::from_secs(60);

/// Single-app mode: reserves the slot for `name` if nothing is running.
/// (With something running, later launches already hit the replace
/// confirmation, e.g. Steam handling one of its own games.)
fn reserve_single_app_launch(state: &Rc<ShellState>, name: &str) {
    if !multi_app::enabled() && running_toplevels(state).is_empty() {
        *state.launch_reservation.borrow_mut() = Some((name.to_string(), Instant::now()));
    }
}

/// True while a reserved launch is still starting. Released by
/// `set_apps_running()` once an app window maps, or lazily here once any
/// toplevel exists (it is then subject to the replace confirmation
/// like any running app) or the reservation times out.
fn launch_reserved(state: &Rc<ShellState>) -> bool {
    let Some(started) = state.launch_reservation.borrow().as_ref().map(|(_, started)| *started) else {
        return false;
    };
    if !running_toplevels(state).is_empty() || started.elapsed() >= LAUNCH_RESERVATION_TIMEOUT {
        state.launch_reservation.borrow_mut().take();
        return false;
    }
    true
}

/// Every toplevel not already on its way out.
fn running_toplevels(state: &Rc<ShellState>) -> Vec<toplevels::Toplevel> {
    state.toplevels.borrow().as_ref().map_or_else(Vec::new, |client| {
        client.items().filter(|toplevel| !toplevel.closed).cloned().collect()
    })
}

/// Single-app mode: asks before `launch_app()` closes whatever is running
/// to make room for `id`. A popover on `id`'s own card, driven by the
/// same D-pad/A/B handling as the top-bar popovers (see
/// `open_top_bar_popover()`).
fn confirm_replace_running_app(state: &Rc<ShellState>, id: &str, name: &str) {
    let anchor = state
        .app_buttons
        .borrow()
        .iter()
        .find(|(_, app_id, _)| app_id == id)
        .map(|(button, _, _)| button.clone());
    let Some(anchor) = anchor else {
        tracing::warn!(id, "no app card to anchor the replace confirmation to");
        return;
    };

    if let Some((popover, _)) = state.launch_confirm.borrow_mut().take() {
        popover.popdown();
    }

    // MRU order, so the first entry is what the user was just in.
    let running_name = running_toplevels(state)
        .first()
        .and_then(|toplevel| {
            toplevels::resolve_app_info(toplevel.app_id.as_deref())
                .map(|info| info.display_name().to_string())
                .or_else(|| toplevel.title.clone())
        })
        .filter(|running| !running.is_empty())
        .unwrap_or_else(|| gettext("the running app"));

    let popover = gtk::Popover::new();
    popover.add_css_class("power-popover");
    popover.set_has_arrow(true);
    popover.set_parent(&anchor);

    let popover_box = gtk::Box::new(gtk::Orientation::Vertical, 8);
    popover_box.add_css_class("power-popover-box");

    let title = gtk::Label::new(Some(&fmt(&gettext("Close {app}?"), &[("app", &running_name)])));
    title.add_css_class("power-popover-title");
    title.set_halign(gtk::Align::Start);
    popover_box.append(&title);

    let body = gtk::Label::new(Some(&fmt(
        &gettext("Only one app can run at a time. {running} will be closed so {app} can start."),
        &[("running", &running_name), ("app", &name)],
    )));
    body.set_wrap(true);
    body.set_max_width_chars(36);
    body.set_xalign(0.0);
    popover_box.append(&body);

    let replace_button = build_power_option_button(
        "media-playback-start-symbolic",
        &fmt(&gettext("Close and start {app}"), &[("app", &name)]),
    );
    popover_box.append(&replace_button);

    let cancel_button = build_power_option_button("window-close-symbolic", &gettext("Cancel"));
    popover_box.append(&cancel_button);

    popover.set_child(Some(&popover_box));

    // Weak: the popover owns these buttons, so a strong capture would be
    // a cycle that keeps every dismissed confirmation alive.
    {
        let state = state.clone();
        let popover = popover.downgrade();
        let id = id.to_string();
        let name = name.to_string();
        replace_button.connect_clicked(move |_| {
            if let Some(popover) = popover.upgrade() {
                popover.popdown();
            }
            replace_running_app(&state, &id, &name);
        });
    }
    {
        let popover = popover.downgrade();
        cancel_button.connect_clicked(move |_| {
            if let Some(popover) = popover.upgrade() {
                popover.popdown();
            }
        });
    }
    {
        let state = state.clone();
        let anchor = anchor.clone();
        popover.connect_closed(move |popover| {
            let mine = state
                .launch_confirm
                .borrow()
                .as_ref()
                .is_some_and(|(current, _)| current == popover);
            if mine {
                state.launch_confirm.borrow_mut().take();
            }
            if state.overlay_visible.get() {
                anchor.grab_focus();
            }
            // Not from inside its own "closed" emission.
            let popover = popover.clone();
            glib::idle_add_local_once(move || popover.unparent());
        });
    }

    *state.launch_confirm.borrow_mut() = Some((popover.clone(), anchor));
    popover.popup();
    // Cancel by default: an accidental double-press of A must not throw
    // away a running game.
    cancel_button.grab_focus();
}

/// Closes every running toplevel, then launches `id` once they are all
/// gone (or gives up after `REPLACE_TIMEOUT`).
fn replace_running_app(state: &Rc<ShellState>, id: &str, name: &str) {
    let generation = state.replace_generation.get() + 1;
    state.replace_generation.set(generation);
    state.replace_in_progress.set(true);

    for toplevel in running_toplevels(state) {
        force_close_toplevel(state, toplevel.id);
    }
    show_launch_banner(state, name, None);

    let state = state.clone();
    let id = id.to_string();
    let started = Instant::now();
    glib::source::timeout_add_local(LAUNCH_WATCH_INTERVAL, move || {
        if state.replace_generation.get() != generation {
            return glib::ControlFlow::Break;
        }
        if running_toplevels(&state).is_empty() {
            // Release the launch gate for this replacement's own launch,
            // which re-arms the banner itself.
            state.replace_in_progress.set(false);
            clear_launch_banner(&state);
            launch_app(&state, &id);
            return glib::ControlFlow::Break;
        }
        if started.elapsed() >= REPLACE_TIMEOUT {
            tracing::warn!(id, "running app never closed; not launching");
            state.replace_in_progress.set(false);
            clear_launch_banner(&state);
            return glib::ControlFlow::Break;
        }
        glib::ControlFlow::Continue
    });
}

/// Classic-only direct exec, restored to how this whole function used to
/// work before open_desktop_entry() - see launch_app()'s doc comment for
/// why confined snaps can't use this path.
fn launch_app_direct(info: &gio_unix::DesktopAppInfo) -> Result<(), glib::Error> {
    info.launch_uris_as_manager_with_fds(
        &[],
        gio::AppLaunchContext::NONE,
        glib::SpawnFlags::SEARCH_PATH,
        Some(Box::new(|| {
            let _ = nix::unistd::setsid();
        }) as Box<dyn FnOnce()>),
        None,
        None::<std::fs::File>,
        None::<std::fs::File>,
        None::<std::fs::File>,
    )
}

/// Launches a snap's desktop entry through snapd's userd rather than
/// exec'ing it directly - a strictly-confined snap cannot fork/exec
/// another snap's binary itself: snap-confine refuses with "snap-confine
/// has elevated permissions and is not confined but should be. Refusing
/// to continue to avoid permission escalation attacks.", confirmed on a
/// real boot trying to launch gnome-2048 that way. `OpenDesktopEntry` is
/// the same D-Bus method the Snap Store and other launcher snaps use to
/// nested-launch other snaps in production: it resolves `desktop_file_id`
/// (exactly the GDesktopAppInfo id string - see app_catalog.rs) under
/// /var/lib/snapd/desktop/applications/ and spawns via `systemd-run
/// --user --collect --`, sidestepping snap-confine's refusal entirely by
/// delegating to the user's own systemd manager instead of forking
/// directly. That also means it's fire-and-forget - no pid comes back,
/// see launch_pids' doc comment on ShellState - and that any environment
/// a launched app needs (WAYLAND_DISPLAY, etc.) must already be in the
/// user manager's own default environment, not just this process's; see
/// data/gamepad-session.in's `systemctl --user set-environment` call.
/// Requires the `desktop-launch` plug (see snap/snapcraft.yaml) connected
/// under strict confinement - gamepad-shell is devmode for now, so this
/// already works unconfined regardless of that connection.
fn open_desktop_entry(desktop_file_id: &str) -> Result<(), glib::Error> {
    let connection = gio::bus_get_sync(gio::BusType::Session, gio::Cancellable::NONE)?;
    connection.call_sync(
        Some("io.snapcraft.Launcher"),
        "/io/snapcraft/PrivilegedDesktopLauncher",
        "io.snapcraft.PrivilegedDesktopLauncher",
        "OpenDesktopEntry",
        Some(&(desktop_file_id,).to_variant()),
        None,
        gio::DBusCallFlags::NONE,
        -1,
        gio::Cancellable::NONE,
    )?;
    Ok(())
}

/// Desktop-file id snapd resolves the Steam client to (see
/// steam_steam.desktop under /var/lib/snapd/desktop/applications) - used
/// to find and raise Steam's own toplevel when it's already running, see
/// launch_app()'s steam_uri handling.
const STEAM_DESKTOP_ID: &str = "steam_steam.desktop";

/// Cold-starts Steam straight into its gamepadui interface for one
/// specific game, in place of the plain `steam <uri>` Exec Steam wrote for
/// that game's own shortcut - see launch_app()'s doc comment on the call
/// site.
///
/// Goes through `io.snapcraft.Launcher`'s `OpenURL` D-Bus method (see
/// `open_url()`) rather than exec'ing `/snap/bin/steam <uri>` directly, the
/// way this function originally worked: confirmed live that strict
/// confinement denies exec of `/snap/snapd/*/usr/lib/snapd/snapd` (what
/// `/snap/bin/<name>` always resolves through, for any snap, not just
/// Steam) to this shell's own AppArmor profile - "Permission denied",
/// every time, for every per-game shortcut, since nothing before this
/// session ever actually exercised this code path under real confinement
/// (the curated Steam entry's own Exec has no literal `steam://` URI to
/// route through it - see `is_steam_game()`). `OpenDesktopEntry`, the
/// mechanism every *other* confined app launch in this file already uses
/// successfully, can't be reused here either: it takes no arguments, so
/// there is no way to tell it *which* game.
///
/// `OpenURL` needed its own snapd-side fix before this worked at all -
/// Ubuntu Core's `OpenURL` used to reject every scheme outright
/// (`checkOnClassic()`), and even with that lifted, its normal
/// implementation shells out to `xdg-open`, which is a snapd-provided
/// shim on Core (`exec snapctl user-open "$@"`) that calls back into this
/// exact same D-Bus method - see gamepad-shell's own kenvandine/snapd
/// fork (usersession/userd/launcher.go) for the Core-specific resolve-
/// and-launch-directly path that avoids that recursion. `steam` also had
/// to be added to `allowedURLSchemes` there.
///
/// This is fire-and-forget, like `open_desktop_entry()` - no pid comes
/// back, so unlike this function's original direct-exec form,
/// `state.launch_pids` gets nothing to track and `show_launch_banner()`
/// gets `None`, falling back to `LAUNCH_TIMEOUT` alone the same way
/// `open_desktop_entry()`'s own call site already does.
fn launch_steam_game_in_gamepadui(state: &Rc<ShellState>, id: &str, name: &str, uri: &str) {
    if let Err(error) = open_url(uri) {
        tracing::warn!(%error, id, uri, "cannot launch steam game in gamepadui mode");
        return;
    }

    state.catalog.borrow_mut().note_launch(id);
    *state.steam_launch.borrow_mut() = Some((name.to_string(), Instant::now(), false));
    reserve_single_app_launch(state, name);
    show_launch_banner_with_timeout(state, name, None, STEAM_LAUNCH_TIMEOUT);
}

/// The name of the Steam game still starting, if any: `Some` from
/// `launch_steam_game_in_gamepadui()` until a window that isn't Steam's own
/// maps (`resolve_steam_launch()`) or `STEAM_LAUNCH_TIMEOUT` passes.
fn steam_launch_pending(state: &Rc<ShellState>) -> Option<String> {
    let mut pending = state.steam_launch.borrow_mut();
    if pending.as_ref().is_some_and(|(_, started, _)| started.elapsed() >= STEAM_LAUNCH_TIMEOUT) {
        *pending = None;
    }
    pending.as_ref().map(|(name, _, _)| name.clone())
}

/// Ends the pending Steam launch once any toplevel other than Steam's own
/// window exists, i.e. the game itself has shown up.
fn resolve_steam_launch(state: &Rc<ShellState>) {
    if state.steam_launch.borrow().is_none() {
        return;
    }
    let game_up = running_toplevels(state).iter().any(|toplevel| {
        toplevels::resolve_app_info(toplevel.app_id.as_deref())
            .is_none_or(|info| info.id().as_deref() != Some(STEAM_DESKTOP_ID))
    });
    if game_up {
        state.steam_launch.borrow_mut().take();
    }
}

/// Opens a URI through its registered scheme handler via snapd's userd,
/// the same "let snapd's own, unconfined-relative-to-us process do the
/// launch" idea `open_desktop_entry()` uses for a desktop file id - see
/// `launch_steam_game_in_gamepadui()`'s doc comment for why a raw exec of
/// the handler can't be done directly under strict confinement, and for
/// the snapd-side (kenvandine/snapd fork) changes this needed.
fn open_url(uri: &str) -> Result<(), glib::Error> {
    let connection = gio::bus_get_sync(gio::BusType::Session, gio::Cancellable::NONE)?;
    connection.call_sync(
        Some("io.snapcraft.Launcher"),
        "/io/snapcraft/Launcher",
        "io.snapcraft.Launcher",
        "OpenURL",
        Some(&(uri,).to_variant()),
        None,
        gio::DBusCallFlags::NONE,
        -1,
        gio::Cancellable::NONE,
    )?;
    Ok(())
}

// ---------------------------------------------------------------- wallpaper

fn schema_exists(schema_id: &str) -> bool {
    gio::SettingsSchemaSource::default()
        .and_then(|source| source.lookup(schema_id, true))
        .is_some()
}

fn resolve_wallpaper_path() -> Option<std::path::PathBuf> {
    if let Some(path) = gp_shell::theme::current().wallpaper.as_ref().filter(|p| p.exists()) {
        return Some(path.clone());
    }

    if let Some(settings) = gp_shell::gamepad_settings::settings() {
        let uri = settings.string("wallpaper-uri");
        if let Some(path) = path_from_uri(&uri) {
            return Some(path);
        }
    }

    if schema_exists("org.gnome.desktop.background") {
        let settings = gio::Settings::new("org.gnome.desktop.background");
        let uri = settings.string("picture-uri-dark");
        if let Some(path) = path_from_uri(&uri) {
            return Some(path);
        }
    }

    // Packaging can't always land the wallpaper at FALLBACK_WALLPAPER's
    // absolute path - e.g. a snap has no /usr/share/backgrounds of its own,
    // Ubuntu Core's base doesn't ship ubuntu-wallpapers, and confinement
    // wouldn't let this process read the host's copy anyway. Same override
    // pattern as GAMEPAD_SHELL_BINARY in compositor/main.cpp.
    let fallback = match std::env::var_os("GAMEPAD_FALLBACK_WALLPAPER") {
        Some(path) => std::path::PathBuf::from(path),
        None => std::path::PathBuf::from(FALLBACK_WALLPAPER),
    };
    fallback.exists().then_some(fallback)
}

fn path_from_uri(uri: &str) -> Option<std::path::PathBuf> {
    if uri.is_empty() {
        return None;
    }
    let path = gio::File::for_uri(uri).path()?;
    path.exists().then_some(path)
}

fn load_wallpaper_texture() -> Option<gtk::gdk::Texture> {
    let path = resolve_wallpaper_path()?;
    match gtk::gdk::Texture::from_filename(&path) {
        Ok(texture) => Some(texture),
        Err(err) => {
            eprintln!("gamepad-shell: failed to load wallpaper {}: {err}", path.display());
            None
        }
    }
}

/// The wallpaper (or its flat fallback gradient) with `.wallpaper-scrim`
/// on top - the background window's whole content, and also reused as
/// an opaque backdrop behind the overlay's Home and Switcher pages (see
/// `with_wallpaper_backdrop()`).
fn build_wallpaper_backdrop(wallpaper: Option<&gtk::gdk::Texture>) -> gtk::Overlay {
    let overlay = gtk::Overlay::new();
    overlay.set_hexpand(true);
    overlay.set_vexpand(true);

    match wallpaper {
        Some(texture) => {
            let picture = gtk::Picture::for_paintable(texture);
            picture.set_content_fit(gtk::ContentFit::Cover);
            picture.set_can_shrink(true);
            picture.set_hexpand(true);
            picture.set_vexpand(true);
            overlay.set_child(Some(&picture));
        }
        None => {
            let flat = gtk::Box::new(gtk::Orientation::Vertical, 0);
            flat.add_css_class("wallpaper-fallback");
            flat.set_hexpand(true);
            flat.set_vexpand(true);
            overlay.set_child(Some(&flat));
        }
    }

    let scrim = gtk::Box::new(gtk::Orientation::Vertical, 0);
    scrim.add_css_class("wallpaper-scrim");
    scrim.set_can_target(false);
    scrim.set_hexpand(true);
    scrim.set_vexpand(true);
    overlay.add_overlay(&scrim);

    overlay
}

/// Stacks `page` over its own copy of the wallpaper so it is fully
/// opaque. The overlay window itself is transparent (window.shell-overlay
/// in style.css) so the Quick Access Menu can sit over a live game - but
/// Home, Switcher, Settings and Store are full-screen views, and letting
/// a running game show through them (reported live: summoning Home or
/// the switcher with an edge swipe mid-game made it hard to tell what
/// was going on) is just confusing. With nothing running, this renders identically to the
/// background window beneath it.
fn with_wallpaper_backdrop(
    page: &impl IsA<gtk::Widget>,
    wallpaper: Option<&gtk::gdk::Texture>,
) -> gtk::Widget {
    let backdrop = build_wallpaper_backdrop(wallpaper);
    backdrop.add_overlay(page);
    // The page's own size request, not the picture's, is what the stack
    // should measure.
    backdrop.set_measure_overlay(page, true);
    backdrop.into()
}

fn build_background_window(app: &adw::Application, wallpaper: Option<&gtk::gdk::Texture>) {
    let window = gtk::Window::new();
    window.init_layer_shell();
    window.set_namespace(Some("gamepad-wallpaper"));
    window.set_layer(Layer::Background);
    window.set_keyboard_mode(KeyboardMode::None);
    for edge in [Edge::Left, Edge::Right, Edge::Top, Edge::Bottom] {
        window.set_anchor(edge, true);
    }
    window.set_exclusive_zone(-1);
    window.add_css_class("wallpaper-window");

    window.set_child(Some(&build_wallpaper_backdrop(wallpaper)));
    app.add_window(&window);
    window.present();
}

// ---------------------------------------------------------------- timezone

/// Runs once at every startup - deferred to the next idle main-loop
/// iteration (see its call site in connect_activate) so its synchronous
/// D-Bus setup never delays the very first frame the compositor has to
/// show - see geoip_manager's module doc comment for the full picture.
/// Never overrides a manual choice: the marker file
/// timedate_manager::timezone_set_manually() checks only ever gets
/// written from settings_time_ui.rs's own picker, never here.
fn maybe_autodetect_timezone() {
    if gp_shell::timedate_manager::timezone_set_manually() {
        return;
    }

    let (timedate, _events_rx) = TimedateManagerClient::new();
    if !timedate.is_available() {
        return;
    }

    gp_shell::geoip_manager::autodetect_timezone(timedate);
}

/// Network Time's counterpart to `maybe_autodetect_timezone()` above, run
/// alongside it. Nothing in this project (image build, gadget, or this
/// shell) has ever explicitly turned NTP on - it has only ever been
/// whatever `systemd-timedated` itself defaults to - so this makes the
/// "on by default" behaviour an explicit, verifiable property of the
/// shell instead of an assumption about the underlying image. Never
/// overrides a manual choice, including a deliberate "turn it off": see
/// timedate_manager::ntp_set_manually()'s doc comment.
fn maybe_enable_ntp() {
    if gp_shell::timedate_manager::ntp_set_manually() {
        return;
    }

    let (timedate, _events_rx) = TimedateManagerClient::new();
    if !timedate.is_available() {
        return;
    }

    if !timedate.ntp_enabled() {
        timedate.set_ntp(true);
    }
}

// ------------------------------------------------------------------ hints

fn button_glyph(kind: &PadKind, button: PadButton) -> String {
    if kind.layout_family() == LayoutFamily::Playstation {
        match button {
            PadButton::A => return "\u{2715}".to_string(),
            PadButton::B => return "\u{25cb}".to_string(),
            PadButton::X => return "\u{25a1}".to_string(),
            PadButton::Y => return "\u{25b3}".to_string(),
            PadButton::L1 => return "L1".to_string(),
            PadButton::R1 => return "R1".to_string(),
            PadButton::L2 => return "L2".to_string(),
            PadButton::R2 => return "R2".to_string(),
            PadButton::Select => return pgettext("controller button", "Create"),
            PadButton::Guide => return "PS".to_string(),
            _ => {}
        }
    }

    // Every profile's Guide-button label matches the physical marking on
    // its device (e.g. "MSI", "Legion", "Armory") - see
    // `DeviceProfile::guide_glyph`. Absent for a plain Xbox-compatible
    // pad, which just says "Guide" below.
    if let PadButton::Guide = button {
        if let Some(glyph) = kind.guide_glyph() {
            return glyph.to_string();
        }
    }

    match button {
        PadButton::A => "A",
        PadButton::B => "B",
        PadButton::X => "X",
        PadButton::Y => "Y",
        PadButton::L1 => "LB",
        PadButton::R1 => "RB",
        PadButton::L2 => "LT",
        PadButton::R2 => "RT",
        PadButton::Select => return pgettext("controller button", "View"),
        PadButton::StickClickLeft => "L3",
        PadButton::StickClickRight => "R3",
        PadButton::Guide => return pgettext("controller button", "Guide"),
        _ => "?",
    }
    .to_string()
}

/// `text` is the hint's *text* label, whose content changes later for
/// reasons unrelated to controller kind - e.g. the home page's Y hint,
/// whose text flips between "All apps" and "Library · hold: pin". Every
/// caller gets both labels back rather than an optional out-param (no
/// Rust equivalent of `capture_label`'s NULL) and just ignores whichever
/// one it does not need.
fn build_hint(
    kind: &PadKind,
    button: PadButton,
    text: &str,
) -> (gtk::Widget, gtk::Label, gtk::Label) {
    let hint_box = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    let key = gtk::Label::new(Some(&button_glyph(kind, button)));
    let label = gtk::Label::new(Some(text));

    key.add_css_class("hint-glyph");
    label.add_css_class("hint-label");
    hint_box.append(&key);
    hint_box.append(&label);

    (hint_box.into(), key, label)
}

struct HintBar {
    widget: gtk::Widget,
    /// Every glyph label built for this bar, for `refresh_hint_glyphs()`.
    glyphs: Vec<(gtk::Label, PadButton)>,
    /// Every text label built for this bar, keyed by which button it
    /// belongs to - for the rare hint (just Y, so far) whose text also
    /// changes later.
    text_labels: Vec<(PadButton, gtk::Label)>,
}

fn build_hint_bar<S: AsRef<str>>(kind: &PadKind, specs: &[(PadButton, S)]) -> HintBar {
    let bar = gtk::Box::new(gtk::Orientation::Horizontal, 28);
    bar.add_css_class("hint-bar");
    bar.set_halign(gtk::Align::Center);

    let mut glyphs = Vec::new();
    let mut text_labels = Vec::new();
    for (button, text) in specs {
        let (hint, key, label) = build_hint(kind, *button, text.as_ref());
        bar.append(&hint);
        glyphs.push((key, *button));
        text_labels.push((*button, label));
    }

    HintBar {
        widget: bar.into(),
        glyphs,
        text_labels,
    }
}

// ---------------------------------------------------------------- app grid

fn build_app_card(
    catalog: &AppCatalog,
    app: &App,
    metrics: TileMetrics,
) -> (gtk::Button, String, gtk::Label) {
    let button = gtk::Button::new();
    let card_box = gtk::Box::new(gtk::Orientation::Vertical, 12);
    let icon_frame = gtk::Box::new(gtk::Orientation::Vertical, 0);

    let icon = match app.icon() {
        Some(gicon) => gtk::Image::from_gicon(&gicon),
        None => gtk::Image::from_icon_name("application-x-executable"),
    };
    icon.set_pixel_size(metrics.icon_size);
    icon.set_halign(gtk::Align::Center);

    icon_frame.add_css_class("app-icon-frame");
    icon_frame.set_halign(gtk::Align::Center);
    icon_frame.set_size_request(metrics.icon_size, metrics.icon_size);
    icon_frame.append(&icon);

    let label = gtk::Label::new(Some(&app.name()));
    label.add_css_class("app-name");
    label.set_ellipsize(gtk::pango::EllipsizeMode::End);
    label.set_max_width_chars(18);
    label.set_justify(gtk::Justification::Center);
    label.set_lines(2);
    label.set_wrap(true);

    let running_badge = gtk::Label::new(Some(&gettext("Running")));
    running_badge.add_css_class("running-badge");
    running_badge.set_halign(gtk::Align::Center);
    running_badge.set_visible(false);

    let pin_badge = gtk::Label::new(Some(&gettext("Pinned")));
    pin_badge.add_css_class("pinned-badge");
    pin_badge.set_halign(gtk::Align::Center);
    pin_badge.set_visible(catalog.is_favorite(app.id()));

    card_box.append(&icon_frame);
    card_box.append(&label);
    card_box.append(&pin_badge);
    card_box.append(&running_badge);

    button.set_child(Some(&card_box));
    button.add_css_class("app-card");
    button.set_size_request(metrics.card_width, -1);

    (button, app.id().to_string(), running_badge)
}

fn build_app_grid(
    catalog: &AppCatalog,
    metrics: TileMetrics,
) -> (
    gtk::Widget,
    gtk::FlowBox,
    Vec<(gtk::Button, String, gtk::Label)>,
) {
    let apps = catalog.apps();
    let columns = (apps.len() as i32).clamp(1, 4);

    let grid = gtk::FlowBox::new();
    grid.set_selection_mode(gtk::SelectionMode::None);
    grid.set_homogeneous(true);
    grid.set_min_children_per_line(columns.min(2) as u32);
    grid.set_max_children_per_line(columns as u32);
    grid.set_row_spacing(28);
    grid.set_column_spacing(28);
    grid.add_css_class("app-grid");
    grid.set_halign(gtk::Align::Center);
    grid.set_valign(gtk::Align::Center);

    let mut buttons = Vec::with_capacity(apps.len());
    for app in apps {
        let (card, id, running_badge) = build_app_card(catalog, app, metrics);
        grid.append(&card);
        if let Some(parent) = card.parent() {
            parent.set_focusable(false);
        }
        buttons.push((card, id, running_badge));
    }

    let scroller = gtk::ScrolledWindow::new();
    scroller.set_policy(gtk::PolicyType::Never, gtk::PolicyType::Automatic);
    scroller.set_child(Some(&grid));
    scroller.set_vexpand(true);
    scroller.add_css_class("grid-scroller");

    (scroller.into(), grid, buttons)
}

// ------------------------------------------------------------------ top bar

struct TopBar {
    widget: gtk::Widget,
    source_label: gtk::Label,
    store_button: gtk::Button,
    settings_button: gtk::Button,
    volume_button: gtk::Button,
    volume_popover: gtk::Popover,
    power_button: gtk::Button,
    power_popover: gtk::Popover,
    lock_button: gtk::Button,
    player_button: gtk::Button,
    reboot_button: gtk::Button,
}

fn build_power_option_button(icon_name: &str, text: &str) -> gtk::Button {
    let button = gtk::Button::new();
    let row = gtk::Box::new(gtk::Orientation::Horizontal, 10);
    let icon = gtk::Image::from_icon_name(icon_name);
    let label = gtk::Label::new(Some(text));

    icon.set_pixel_size(28);
    row.append(&icon);
    row.append(&label);

    button.set_child(Some(&row));
    button.add_css_class("power-option-button");

    button
}

fn build_volume_step_button(icon_name: &str, tooltip: &str) -> gtk::Button {
    let button = gtk::Button::from_icon_name(icon_name);
    button.add_css_class("volume-step-button");
    button.set_tooltip_text(Some(tooltip));
    // Handheld-friendly: from_icon_name()'s default image is sized for a
    // desktop pointer, not a thumb - bump it up to match the larger
    // popover/button chrome below (see volume-step-button in style.css).
    if let Some(image) = button.child().and_downcast::<gtk::Image>() {
        image.set_pixel_size(28);
    }
    button
}

/// Fills the top bar's player button with this account's avatar and
/// name, or hides it on a single-player device.
fn refresh_player_button(button: &gtk::Button) {
    let chip = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    let all = gp_shell::profiles::list();
    let me = all.iter().find(|p| p.is_me());
    let Some(me) = me.filter(|_| all.len() > 1) else {
        button.set_visible(false);
        return;
    };
    chip.append(&gp_shell::profiles::avatar(me, 28));
    let name = gtk::Label::new(Some(&me.name));
    name.add_css_class("top-bar-player-name");
    name.set_max_width_chars(12);
    name.set_ellipsize(gtk::pango::EllipsizeMode::End);
    chip.append(&name);
    button.set_child(Some(&chip));
    button.set_tooltip_text(Some(&gettext("Playing as {name}. Switch player").replace("{name}", &me.name)));
    button.set_visible(true);
}

fn build_top_bar(catalog: &AppCatalog) -> TopBar {
    let top_bar = gtk::CenterBox::new();
    top_bar.add_css_class("top-bar");

    let title_box = gtk::Box::new(gtk::Orientation::Vertical, 0);
    let title = gtk::Label::new(Some(&gp_shell::theme::brand(&gettext("Ubuntu"))));
    title.add_css_class("wordmark");
    title.set_halign(gtk::Align::Start);

    let source_text = if catalog.show_all() || catalog.list_path().is_none() {
        gettext("All games")
    } else {
        gettext("Library")
    };
    let source_label = gtk::Label::new(Some(&source_text));
    source_label.add_css_class("subtitle");
    source_label.set_halign(gtk::Align::Start);

    title_box.append(&title);
    title_box.append(&source_label);
    top_bar.set_start_widget(Some(&title_box));

    // Only present on a --developer-debug build, and only once the
    // matching "Ubuntu Debug" GRUB entry was actually picked at boot -
    // otherwise a device built that way still looks and behaves like an
    // ordinary one.
    if let Some(network_info) = network_info_ui::build_network_info_widget() {
        top_bar.set_center_widget(Some(&network_info));
    }

    let end_box = gtk::Box::new(gtk::Orientation::Horizontal, 16);

    // Who is playing, shown only while there is more than one player.
    // Activating it opens the player switcher (wired up in
    // activate_main_ui(), since that needs ShellState).
    let player_button = gtk::Button::new();
    player_button.add_css_class("top-bar-player");
    player_button.set_valign(gtk::Align::Center);
    refresh_player_button(&player_button);
    {
        let button = player_button.clone();
        gp_shell::profiles::connect_changed(move || refresh_player_button(&button));
    }
    end_box.append(&player_button);

    let status = status_ui::build_status_widget();
    end_box.append(&status.widget);
    // Grabbed before status_ui::start() consumes `status` by value, same
    // as `&status.widget` just above - the popover this button opens is
    // built here rather than in status_ui.rs so every top-bar popover's
    // construction and gamepad routing lives in one place (see main.rs's
    // ShellState/on_pad_button, which already special-case the power
    // popover the same way).
    let volume_button = status.volume_button.clone();
    status_ui::start(status);

    // Gives the Store an on-screen entry point for pads without a
    // dedicated chord-free route to it (any external Xbox/DualShock pad).
    let store_button = gtk::Button::from_icon_name("system-software-install-symbolic");
    store_button.add_css_class("store-button");
    store_button.set_tooltip_text(Some(&gettext("Store")));
    store_button.set_valign(gtk::Align::Center);
    end_box.append(&store_button);

    let settings_button = gtk::Button::from_icon_name("emblem-system-symbolic");
    settings_button.add_css_class("settings-button");
    settings_button.set_tooltip_text(Some(&gettext("Settings")));
    settings_button.set_valign(gtk::Align::Center);
    end_box.append(&settings_button);

    let power_button = gtk::Button::from_icon_name("system-shutdown-symbolic");
    power_button.add_css_class("power-button");
    power_button.set_tooltip_text(Some(&gettext("Power Options")));
    power_button.set_valign(gtk::Align::Center);
    end_box.append(&power_button);

    top_bar.set_end_widget(Some(&end_box));

    let power_popover = gtk::Popover::new();
    power_popover.add_css_class("power-popover");
    power_popover.set_has_arrow(true);
    power_popover.set_parent(&power_button);

    let popover_box = gtk::Box::new(gtk::Orientation::Vertical, 8);
    popover_box.add_css_class("power-popover-box");

    let popover_title = gtk::Label::new(Some(&gettext("Power Options")));
    popover_title.add_css_class("power-popover-title");
    popover_title.set_halign(gtk::Align::Start);
    popover_box.append(&popover_title);

    // Only shown while a device PIN is set (see open_power_popover());
    // wired up in activate_main_ui(), since locking needs ShellState.
    let lock_button = build_power_option_button("system-lock-screen-symbolic", &gettext("Lock Device"));
    lock_button.set_visible(false);
    popover_box.append(&lock_button);

    let reboot_button = build_power_option_button("system-reboot-symbolic", &gettext("Restart"));
    popover_box.append(&reboot_button);

    // Same popover instance the hardware power-key handler pops up (see
    // `handle_gamepad_event()`'s `GamepadEvent::PowerButton` arm) - this
    // one addition covers both the top-bar button and the physical
    // power-key press, since they share this widget rather than each
    // building their own.
    // "system-suspend-symbolic" isn't shipped by Yaru or Adwaita (only
    // by breeze), so it renders as a broken-image icon on this shell's
    // actual icon themes - "weather-clear-night-symbolic" (a crescent
    // moon) is present in both and reads clearly as "sleep".
    let suspend_button = build_power_option_button("weather-clear-night-symbolic", &gettext("Suspend"));
    popover_box.append(&suspend_button);

    let poweroff_button = build_power_option_button("system-shutdown-symbolic", &gettext("Power Off"));
    popover_box.append(&poweroff_button);

    power_popover.set_child(Some(&popover_box));

    {
        let power_popover = power_popover.clone();
        reboot_button.connect_clicked(move |_| {
            power_popover.popdown();
            power::reboot();
        });
    }
    {
        let power_popover = power_popover.clone();
        suspend_button.connect_clicked(move |_| {
            power_popover.popdown();
            power::suspend();
        });
    }
    {
        let power_popover = power_popover.clone();
        poweroff_button.connect_clicked(move |_| {
            power_popover.popdown();
            power::poweroff();
        });
    }

    let volume_popover = gtk::Popover::new();
    volume_popover.add_css_class("volume-popover");
    volume_popover.set_has_arrow(true);
    volume_popover.set_parent(&volume_button);

    let volume_popover_box = gtk::Box::new(gtk::Orientation::Vertical, 8);
    volume_popover_box.add_css_class("power-popover-box");

    let volume_popover_title = gtk::Label::new(Some(&gettext("Volume")));
    volume_popover_title.add_css_class("power-popover-title");
    volume_popover_title.set_halign(gtk::Align::Start);
    volume_popover_box.append(&volume_popover_title);

    let volume_label = gtk::Label::new(Some(""));
    volume_label.add_css_class("volume-popover-level");
    volume_label.set_halign(gtk::Align::Center);
    volume_popover_box.append(&volume_label);

    let volume_steps_row = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    volume_steps_row.set_halign(gtk::Align::Center);
    let volume_down_button = build_volume_step_button("value-decrease-symbolic", &gettext("Volume Down"));
    let volume_mute_button = build_volume_step_button("audio-volume-muted-symbolic", &pgettext("volume action", "Mute"));
    let volume_up_button = build_volume_step_button("value-increase-symbolic", &gettext("Volume Up"));
    volume_steps_row.append(&volume_down_button);
    volume_steps_row.append(&volume_mute_button);
    volume_steps_row.append(&volume_up_button);
    volume_popover_box.append(&volume_steps_row);

    volume_popover.set_child(Some(&volume_popover_box));

    // Refreshes both the popover's own label and the status bar icon
    // together - the same current() read backs both, and every action
    // below (adjust/toggle_mute) already returns the state it produced,
    // so this is the one place that turns a VolumeState into what's on
    // screen.
    fn show_volume_state(
        volume_label: &gtk::Label,
        volume_button: &gtk::Button,
        state: Option<gp_shell::volume_manager::VolumeState>,
    ) {
        let Some(state) = state else {
            volume_label.set_text(&gettext("Unavailable"));
            volume_button.set_visible(false);
            return;
        };
        volume_button.set_visible(true);
        volume_button.set_icon_name(gp_shell::volume_manager::icon_name(&state));
        volume_label.set_text(&if state.muted {
            pgettext("volume state", "Muted")
        } else {
            format!("{}%", state.percent)
        });
    }

    {
        let volume_popover = volume_popover.clone();
        let volume_button_inner = volume_button.clone();
        let volume_label = volume_label.clone();
        let volume_down_button = volume_down_button.clone();
        volume_button.connect_clicked(move |_| {
            if volume_popover.is_visible() {
                volume_popover.popdown();
            } else {
                show_volume_state(
                    &volume_label,
                    &volume_button_inner,
                    gp_shell::volume_manager::current(),
                );
                volume_popover.popup();
                volume_down_button.grab_focus();
            }
        });
    }
    {
        let volume_label = volume_label.clone();
        let volume_button = volume_button.clone();
        volume_down_button.connect_clicked(move |_| {
            show_volume_state(
                &volume_label,
                &volume_button,
                gp_shell::volume_manager::adjust(-5),
            );
        });
    }
    {
        let volume_label = volume_label.clone();
        let volume_button = volume_button.clone();
        volume_up_button.connect_clicked(move |_| {
            show_volume_state(
                &volume_label,
                &volume_button,
                gp_shell::volume_manager::adjust(5),
            );
        });
    }
    {
        let volume_label = volume_label.clone();
        let volume_button = volume_button.clone();
        volume_mute_button.connect_clicked(move |_| {
            show_volume_state(
                &volume_label,
                &volume_button,
                gp_shell::volume_manager::toggle_mute(),
            );
        });
    }

    TopBar {
        widget: top_bar.into(),
        source_label,
        store_button,
        settings_button,
        volume_button,
        volume_popover,
        power_button,
        power_popover,
        lock_button,
        player_button,
        reboot_button,
    }
}

// -------------------------------------------------------------- home page

struct HomePage {
    widget: gtk::Widget,
    grid: gtk::FlowBox,
    empty_state: gtk::Widget,
    grid_scroller: gtk::Widget,
    y_hint_label: gtk::Label,
    app_buttons: Vec<(gtk::Button, String, gtk::Label)>,
    hint_glyphs: Vec<(gtk::Label, PadButton)>,
}

fn build_empty_state() -> gtk::Widget {
    let empty_state = adw::StatusPage::new();
    empty_state.set_icon_name(Some("application-x-executable-symbolic"));
    empty_state.set_title(&gettext("No applications"));
    empty_state.set_description(Some(
        &gettext(
            "Add desktop file IDs to ~/.config/gamepad-shell/apps.list, \
             or press Y to show everything that is installed.",
        ),
    ));
    empty_state.set_vexpand(true);
    empty_state.into()
}

fn build_home_page(catalog: &AppCatalog, metrics: TileMetrics) -> HomePage {
    let page = gtk::Box::new(gtk::Orientation::Vertical, 0);
    page.add_css_class("home-page");

    // The top bar itself is built once in build_overlay_window() and sits
    // above the home/switcher/settings Stack rather than inside this page,
    // so its status icons (and, via source_label, its subtitle) stay
    // visible and consistent across every view instead of only Home's.
    let content = gtk::Box::new(gtk::Orientation::Vertical, 0);
    content.set_vexpand(true);

    let (grid_scroller, grid, app_buttons) = build_app_grid(catalog, metrics);
    let empty_state = build_empty_state();

    // Both always built, so a later rebuild (toggling "show all", etc.)
    // can just flip visibility rather than needing to know whether either
    // widget currently exists.
    content.append(&empty_state);
    content.append(&grid_scroller);
    empty_state.set_visible(catalog.apps().is_empty());
    grid_scroller.set_visible(!catalog.apps().is_empty());

    page.append(&content);

    let kind = PadKind::fallback(); // relabeled once the real kind is known - see refresh_hint_glyphs()
    let mut hints = vec![
        (PadButton::A, pgettext("hint bar", "Play")),
        (PadButton::Y, pgettext("hint bar", "All apps")),
        (PadButton::X, pgettext("hint bar", "Close")),
    ];
    if multi_app::enabled() {
        hints.push((PadButton::Guide, pgettext("hint bar", "Switch")));
    }
    let hint_bar = build_hint_bar(&kind, &hints);
    page.append(&hint_bar.widget);
    let y_hint_label = hint_bar
        .text_labels
        .into_iter()
        .find_map(|(button, label)| (button == PadButton::Y).then_some(label))
        .expect("home hints always include Y");

    HomePage {
        widget: page.into(),
        grid,
        empty_state,
        grid_scroller,
        y_hint_label,
        app_buttons,
        hint_glyphs: hint_bar.glyphs,
    }
}

struct OverlayWindow {
    window: gtk::Window,
    stack: gtk::Stack,
    app_grid: gtk::FlowBox,
    empty_state: gtk::Widget,
    grid_scroller: gtk::Widget,
    source_label: gtk::Label,
    y_hint_label: gtk::Label,
    store_button: gtk::Button,
    settings_button: gtk::Button,
    settings: Rc<settings_ui::SettingsPageState>,
    volume_button: gtk::Button,
    volume_popover: gtk::Popover,
    power_button: gtk::Button,
    power_popover: gtk::Popover,
    lock_button: gtk::Button,
    player_button: gtk::Button,
    reboot_button: gtk::Button,
    app_buttons: Vec<(gtk::Button, String, gtk::Label)>,
    switcher_strip: gtk::Box,
    switcher_scroller: gtk::Widget,
    switcher_empty: gtk::Widget,
    hint_glyphs: Vec<(gtk::Label, PadButton)>,
    shoulder_hint_label: gtk::Label,
    launch_banner: gtk::Widget,
    launch_banner_label: gtk::Label,
    launch_banner_spinner: gtk::Spinner,
}

/// The floating "Starting <App>..." pill - see `ShellState::launch_banner`'s
/// doc comment and `show_launch_banner()`. Not a Stack page: it is meant to
/// float over whichever view is already showing, so it is added to the
/// window as a `GtkOverlay` sibling of the Stack instead (see
/// `build_overlay_window()`).
struct LaunchBanner {
    widget: gtk::Widget,
    label: gtk::Label,
    spinner: gtk::Spinner,
}

fn build_launch_banner() -> LaunchBanner {
    let banner = gtk::Box::new(gtk::Orientation::Horizontal, 14);
    banner.add_css_class("launch-banner");
    banner.set_halign(gtk::Align::Center);
    banner.set_valign(gtk::Align::Start);
    banner.set_visible(false);

    let spinner = gtk::Spinner::new();
    let label = gtk::Label::new(None);

    banner.append(&spinner);
    banner.append(&label);

    LaunchBanner {
        widget: banner.into(),
        label,
        spinner,
    }
}

fn build_overlay_window(
    app: &adw::Application,
    catalog: &AppCatalog,
    ipc: IpcHandle,
    wallpaper: Option<&gtk::gdk::Texture>,
) -> OverlayWindow {
    let window = gtk::Window::new();
    window.init_layer_shell();
    window.set_namespace(Some("gamepad-overlay"));
    window.set_layer(Layer::Overlay);
    window.set_keyboard_mode(KeyboardMode::OnDemand);
    for edge in [Edge::Left, Edge::Right, Edge::Top, Edge::Bottom] {
        window.set_anchor(edge, true);
    }
    window.add_css_class("shell-overlay");

    let (display_width, display_height) = output_size(&window);
    let metrics = compute_tile_metrics(display_height);

    // Built once here, above the Stack, rather than inside build_home_page()
    // - a single shared status_ui::StatusClient (avoids a second, redundant
    // D-Bus polling instance) whose icons and title stay visible across
    // Home, Switcher, and Settings alike instead of disappearing outside
    // Home. show_overlay() swaps source_label's text ("Library"/"All
    // applications" vs "Settings") to match whichever view is current.
    let top_bar = build_top_bar(catalog);

    let home = build_home_page(catalog, metrics);
    let switcher = build_switcher_page();
    let settings = settings_ui::build_settings_page(ipc);

    let stack = gtk::Stack::new();
    stack.add_named(&with_wallpaper_backdrop(&home.widget, wallpaper), Some("home"));
    stack.add_named(&with_wallpaper_backdrop(&switcher.widget, wallpaper), Some("switcher"));
    stack.add_named(&with_wallpaper_backdrop(&settings_ui::widget(&settings), wallpaper), Some("settings"));
    stack.set_vexpand(true);
    // GtkStack's default homogeneous sizing (both axes) makes the whole
    // stack request whichever page's natural size is largest, not just
    // the currently-visible one - confirmed live as the cause of the
    // Home page's hint bar clipping at the bottom of the panel once the
    // Quick Access Menu page (denser vertical content in a narrow
    // 360px-wide panel - see qam_ui.rs) was added as a 4th page here:
    // its own natural height, though never actually shown while Home
    // is, was still inflating the shared minimum every page had to fit
    // in. Each page manages its own layout/scrolling already (or
    // should - see settings_ui.rs's own content Clamp), so nothing here
    // actually needs or wants cross-page homogeneous sizing. No visible
    // transition to preserve either way - this stack has no
    // set_transition_type() call, so page switches are already an
    // instant cut, not an animated crossfade.
    stack.set_hhomogeneous(false);
    stack.set_vhomogeneous(false);

    // The banner floats over just the Stack's area, not the top bar - as
    // a sibling of the whole root Box instead, valign(Start) would sit it
    // flush against the window's top edge, overlapping the top bar's own
    // clock/status icons.
    let launch_banner = build_launch_banner();
    let stack_overlay = gtk::Overlay::new();
    stack_overlay.set_child(Some(&stack));
    stack_overlay.add_overlay(&launch_banner.widget);

    let root = gtk::Box::new(gtk::Orientation::Vertical, 0);
    root.append(&top_bar.widget);
    root.append(&stack_overlay);

    // Anchoring all four edges only sets the window's *position* -
    // nothing about it stops GTK from allocating `root` taller than the
    // real output if some page's content naturally wants more room than
    // that, and gtk4-layer-shell has no direct "set surface size" API of
    // its own to fall back on (checked: only anchor/margin/exclusive-zone/
    // layer/keyboard-mode setters exist). Confirmed live: at 150%+
    // compositor scale, the Settings page's on-screen keyboard popover
    // pushed the window's own top-level allocation to 1114px tall against
    // a real (GDK-monitor-reported, scale-correct) 720px-tall output,
    // with the extra simply rendered past the bottom edge of the
    // physical screen - invisible, not clipped by GTK at all. Plain
    // GtkWindow sizing properties (set_default_size/set_resizable(false))
    // do not fix this either - tried and confirmed live to have zero
    // effect, presumably because a layer-shell surface's content-driven
    // measurement overrides them regardless.
    //
    // The fix that actually constrains it: a ScrolledWindow whose
    // `propagate-natural-height`/`-width` are left at their GTK default
    // (false - see settings_ui.rs's OSK popover fix for the flip side of
    // this exact mechanism, where propagating was the thing needed
    // instead). Left unpropagated, this scroller's own natural size
    // request ignores `root` entirely and would fall back to some
    // near-zero built-in default - clamped back up to exactly
    // `display_width`x`display_height` by giving it that as an explicit
    // *minimum* via set_size_request(), which GTK never reports a
    // natural size smaller than. The window then sizes itself to this
    // scroller's (correctly capped) natural size instead of root's
    // (uncapped) one, and the scroller in turn allocates `root` no more
    // than that - forcing every page nested inside it to actually
    // shrink/scroll internally to fit, the same as any child widget
    // given less room than it asked for.
    let window_clamp = gtk::ScrolledWindow::new();
    window_clamp.set_policy(gtk::PolicyType::Never, gtk::PolicyType::Automatic);
    window_clamp.set_child(Some(&root));
    window_clamp.set_size_request(display_width, display_height);
    window.set_child(Some(&window_clamp));

    app.add_window(&window);

    let mut hint_glyphs = home.hint_glyphs;
    hint_glyphs.extend(switcher.hint_glyphs);
    hint_glyphs.extend(settings_ui::hint_glyphs(&settings));

    OverlayWindow {
        window,
        stack,
        app_grid: home.grid,
        empty_state: home.empty_state,
        grid_scroller: home.grid_scroller,
        source_label: top_bar.source_label,
        y_hint_label: home.y_hint_label,
        store_button: top_bar.store_button,
        settings_button: top_bar.settings_button,
        settings,
        volume_button: top_bar.volume_button,
        volume_popover: top_bar.volume_popover,
        power_button: top_bar.power_button,
        power_popover: top_bar.power_popover,
        lock_button: top_bar.lock_button,
        player_button: top_bar.player_button,
        reboot_button: top_bar.reboot_button,
        app_buttons: home.app_buttons,
        switcher_strip: switcher.strip,
        switcher_scroller: switcher.scroller,
        switcher_empty: switcher.empty,
        hint_glyphs,
        shoulder_hint_label: switcher.shoulder_hint_label,
        launch_banner: launch_banner.widget,
        launch_banner_label: launch_banner.label,
        launch_banner_spinner: launch_banner.spinner,
    }
}

// ----------------------------------------------------------- switcher page

/// The switcher's one hint that names both shoulder buttons together,
/// since "Move" applies to either direction - matches build_shoulder_hint().
fn build_shoulder_hint(kind: &PadKind, text: &str) -> (gtk::Widget, gtk::Label) {
    let hint_box = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    let glyph = if kind.layout_family() == LayoutFamily::Playstation {
        "L1/R1"
    } else {
        "LB/RB"
    };
    let key = gtk::Label::new(Some(glyph));
    let label = gtk::Label::new(Some(text));

    key.add_css_class("hint-glyph");
    label.add_css_class("hint-label");
    hint_box.append(&key);
    hint_box.append(&label);

    (hint_box.into(), key)
}

struct SwitcherPage {
    widget: gtk::Widget,
    strip: gtk::Box,
    scroller: gtk::Widget,
    empty: gtk::Widget,
    hint_glyphs: Vec<(gtk::Label, PadButton)>,
    shoulder_hint_label: gtk::Label,
}

fn build_switcher_page() -> SwitcherPage {
    let page = gtk::Box::new(gtk::Orientation::Vertical, 0);
    page.add_css_class("switcher-page");

    let heading = gtk::Label::new(Some(&gettext("Switch app")));
    heading.add_css_class("switcher-heading");
    heading.set_halign(gtk::Align::Center);
    page.append(&heading);

    let switcher_strip = gtk::Box::new(gtk::Orientation::Horizontal, 22);
    switcher_strip.set_halign(gtk::Align::Center);
    switcher_strip.set_valign(gtk::Align::Center);
    switcher_strip.add_css_class("switcher-strip");

    let switcher_scroller = gtk::ScrolledWindow::new();
    switcher_scroller.set_policy(gtk::PolicyType::External, gtk::PolicyType::Never);
    switcher_scroller.set_child(Some(&switcher_strip));
    switcher_scroller.set_vexpand(true);

    let switcher_empty = adw::StatusPage::new();
    switcher_empty.set_icon_name(Some("view-grid-symbolic"));
    switcher_empty.set_title(&gettext("Nothing is running"));
    switcher_empty.set_description(Some(&gettext("Press B to go back to your library.")));
    switcher_empty.set_vexpand(true);
    switcher_empty.set_visible(false);

    page.append(&switcher_scroller);
    page.append(&switcher_empty);

    let kind = PadKind::fallback(); // relabeled once the real kind is known - see refresh_hint_glyphs()
    let hints = [
        (PadButton::A, pgettext("hint bar", "Switch to")),
        (PadButton::B, pgettext("hint bar", "Cancel")),
        (PadButton::X, pgettext("hint bar", "Quit app")),
    ];
    let hint_bar = build_hint_bar(&kind, &hints);
    let move_hint = pgettext("hint bar", "Move");
    let (shoulder_widget, shoulder_hint_label) = build_shoulder_hint(&kind, &move_hint);
    hint_bar
        .widget
        .downcast_ref::<gtk::Box>()
        .expect("hint bar is a Box")
        .append(&shoulder_widget);
    page.append(&hint_bar.widget);

    SwitcherPage {
        widget: page.into(),
        strip: switcher_strip,
        scroller: switcher_scroller.into(),
        empty: switcher_empty.into(),
        hint_glyphs: hint_bar.glyphs,
        shoulder_hint_label,
    }
}

fn build_switcher_card(toplevel: &toplevels::Toplevel) -> (gtk::Widget, gtk::Button, gtk::Button) {
    let icon_info = toplevels::resolve_app_info(toplevel.app_id.as_deref());

    let icon = match icon_info.as_ref().and_then(|info| info.icon()) {
        Some(gicon) => gtk::Image::from_gicon(&gicon),
        None => gtk::Image::from_icon_name("application-x-executable"),
    };
    icon.set_pixel_size(SWITCH_ICON_SIZE);
    icon.set_halign(gtk::Align::Center);

    let name = icon_info
        .as_ref()
        .map(|info| info.display_name().to_string())
        .or_else(|| toplevel.app_id.clone())
        .unwrap_or_else(|| gettext("Application"));
    let name_label = gtk::Label::new(Some(&name));
    name_label.add_css_class("switcher-name");
    name_label.set_ellipsize(gtk::pango::EllipsizeMode::End);
    name_label.set_max_width_chars(18);

    let title = toplevel.title.clone().unwrap_or_default();
    let title_label = gtk::Label::new(Some(&title));
    title_label.add_css_class("switcher-title");
    title_label.set_ellipsize(gtk::pango::EllipsizeMode::End);
    title_label.set_max_width_chars(22);
    title_label.set_visible(!title.is_empty());

    let box_ = gtk::Box::new(gtk::Orientation::Vertical, 14);
    box_.append(&icon);
    box_.append(&name_label);
    box_.append(&title_label);

    let button = gtk::Button::new();
    button.set_child(Some(&box_));
    button.add_css_class("switcher-card");

    // A sibling of the card, not a child of it - two independently
    // clickable buttons stacked via GtkOverlay pick cleanly by z-order,
    // unlike a button nested inside another button.
    let close_button = gtk::Button::from_icon_name("window-close-symbolic");
    close_button.add_css_class("switcher-close");
    close_button.set_halign(gtk::Align::End);
    close_button.set_valign(gtk::Align::Start);
    close_button.set_visible(false);
    close_button.set_tooltip_text(Some(&gettext("Quit app")));

    let overlay = gtk::Overlay::new();
    overlay.set_child(Some(&button));
    overlay.add_overlay(&close_button);

    // Shown only on hover so it never competes with the icon/name for
    // attention; the gamepad's X hint below is the primary way to close.
    let motion = gtk::EventControllerMotion::new();
    let hover_target = close_button.clone();
    motion.connect_enter(move |_, _, _| hover_target.set_visible(true));
    let hover_target = close_button.clone();
    motion.connect_leave(move |_| hover_target.set_visible(false));
    overlay.add_controller(motion);

    (overlay.into(), button, close_button)
}

/// Tears down and rebuilds every switcher card from the live toplevel
/// list. Called each time the
/// switcher is opened (see show_overlay()); wiring click handlers here
/// each time (rather than once at startup, like the Home grid's) is
/// unavoidable since the cards themselves are rebuilt each time.
fn rebuild_switcher(state: &Rc<ShellState>) {
    while let Some(child) = state.switcher_strip.first_child() {
        state.switcher_strip.remove(&child);
    }
    state.switcher_cards.borrow_mut().clear();

    let borrowed = state.toplevels.borrow();
    let items: Vec<toplevels::Toplevel> = borrowed
        .as_ref()
        .map(|client| client.items().cloned().collect())
        .unwrap_or_default();
    drop(borrowed);

    for (index, toplevel) in items.iter().enumerate() {
        let (card, inner, close_button) = build_switcher_card(toplevel);

        let click_state = state.clone();
        inner.connect_clicked(move |_| {
            select_switcher_index(&click_state, index);
            activate_switcher_selection(&click_state);
        });

        let close_state = state.clone();
        let id = toplevel.id;
        close_button.connect_clicked(move |_| {
            if let Some(client) = close_state.toplevels.borrow().as_ref() {
                client.close(id);
            }
        });

        state.switcher_strip.append(&card);
        state.switcher_cards.borrow_mut().push(inner);
    }

    let empty = items.is_empty();
    state.switcher_empty.set_visible(empty);
    state.switcher_scroller.set_visible(!empty);
}

// ----------------------------------------------------------------- osk ui

struct OskWindow {
    window: gtk::Window,
    keyboard: Rc<osk::Keyboard>,
    /// Filled in once the display exists - see activate_main_ui().
    target: Rc<osk::VkbdTarget>,
}

/// This window never takes Wayland keyboard focus: the whole point of
/// the panel is that the game or app underneath keeps it, and keys typed
/// here go out through VkbdClient instead - see osk::VkbdTarget. No hint
/// bar either: the controller buttons are badged on the keys themselves
/// (see osk::keyboard's module comment), which keeps the panel a row
/// shorter over the game.
fn build_osk_window(app: &adw::Application) -> OskWindow {
    let window = gtk::Window::new();
    window.init_layer_shell();
    window.set_namespace(Some("gamepad-shell-osk"));
    window.set_layer(Layer::Overlay);
    window.set_keyboard_mode(KeyboardMode::None);
    window.set_anchor(Edge::Bottom, true);
    window.set_anchor(Edge::Left, true);
    window.set_anchor(Edge::Right, true);
    window.add_css_class("osk-window");

    let target = osk::VkbdTarget::new();
    let keyboard = osk::Keyboard::new(target.clone(), osk::Options { dockable: true });
    window.set_child(Some(&keyboard.widget()));
    app.add_window(&window);

    OskWindow { window, keyboard, target }
}
