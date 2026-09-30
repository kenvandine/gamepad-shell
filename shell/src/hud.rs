// Gamepad Shell - performance HUD (layer-shell overlay)
//
// A small, always-available corner overlay showing live FPS and a compact
// frame-time histogram, drawn over whatever is running - the same idea as
// Steam's own overlay or MangoHud's, at a scope that fits a handheld
// screen. Toggled by a reserved Guide+Y controller chord (see
// handle_guide_button()/handle_gamepad_event() in main.rs) - Guide is
// chosen because real handheld platforms already treat it as
// system-reserved and never route it to games, so a chord built on it
// cannot collide with anything a game itself binds.
//
// Data comes from the same compositor-side frame-time capture the
// Settings > Performance page uses (see settings_perf_ui.rs's module doc
// comment for why this is compositor-side, not a client-side hook),
// shares that module's wire-format parsers and histogram renderer, and is
// polled only while the HUD is actually visible - faster than the
// Settings page's own poll, since this is meant to feel live during
// actual play, not just glanced at occasionally.
//
// Copyright (C) 2026 Canonical Ltd.
// SPDX-License-Identifier: GPL-3.0-or-later

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Duration;

use gio::prelude::*;
use gtk4 as gtk;
use gtk::prelude::*;
use gtk4_layer_shell::{Edge, KeyboardMode, Layer, LayerShell};
use libadwaita as adw;

use gp_shell::ipc::IpcHandle;
use gp_shell::i18n::{fmt, gettext};
use gp_shell::settings_perf_ui::{self, Corner, Histogram};
use gp_shell::system_info::{self, CpuTicks};
use gp_shell::status_client;
pub use gp_shell::settings_perf_ui::HudLevel;

const HUD_POLL: Duration = Duration::from_millis(500);
const HUD_MARGIN: i32 = 24;

/// Applies a Corner (see settings_perf_ui.rs, which owns that type - both
/// this window and the Settings page's corner picker need it, and lib
/// modules cannot reach back into a bin-private one) via gtk4-layer-shell
/// anchors/margins. Layer-shell surfaces support re-anchoring after being
/// mapped, so this is also what build()'s "changed::hud-corner" handler
/// calls to move the HUD live.
fn apply_corner(window: &gtk::Window, corner: Corner) {
    let (top, right, bottom, left) = match corner {
        Corner::TopLeft => (true, false, false, true),
        Corner::TopRight => (true, true, false, false),
        Corner::BottomLeft => (false, false, true, true),
        Corner::BottomRight => (false, true, true, false),
    };
    window.set_anchor(Edge::Top, top);
    window.set_anchor(Edge::Right, right);
    window.set_anchor(Edge::Bottom, bottom);
    window.set_anchor(Edge::Left, left);
    window.set_margin(Edge::Top, HUD_MARGIN);
    window.set_margin(Edge::Right, HUD_MARGIN);
    window.set_margin(Edge::Bottom, HUD_MARGIN);
    window.set_margin(Edge::Left, HUD_MARGIN);
}

pub struct Hud {
    window: gtk::Window,
    ipc: IpcHandle,
    fps_label: gtk::Label,
    histogram_area: gtk::DrawingArea,
    histogram: RefCell<Option<Histogram>>,
    /// Detailed tier only - CPU/GPU load and battery discharge rate.
    /// Hidden (not just empty) at Simple/Off, so the panel shrinks back
    /// down to just the FPS line rather than showing stale "--" text.
    detail_box: gtk::Box,
    cpu_gpu_label: gtk::Label,
    battery_label: gtk::Label,
    /// Previous `/proc/stat` snapshot for `cpu_usage_percent()`'s delta
    /// calculation - `None` right after entering Detailed (nothing to
    /// diff against yet), which `refresh_detail_metrics()` shows as "--%"
    /// rather than a misleading 0%/100% first reading.
    prev_cpu_ticks: Cell<Option<CpuTicks>>,
    level: Cell<HudLevel>,
    game_active: Cell<bool>,
    poll_source: RefCell<Option<glib::SourceId>>,
    /// Pending deferred map - see update_visibility().
    map_source: RefCell<Option<glib::SourceId>>,
    /// `None` when com.ubuntu.Gamepad's schema is not installed - see
    /// build()'s doc comment. Level cycling still works in that case
    /// (the `level` Cell above is the real source of truth), it just
    /// does not survive a restart. Kept alive for the process lifetime so
    /// its "changed::hud-corner" subscription (wired in build()) keeps
    /// firing.
    settings: Option<gio::Settings>,
}

fn request_refresh(hud: &Rc<Hud>) {
    hud.ipc.send("perf-report");
    hud.ipc.send("perf-histogram");
    if hud.level.get() == HudLevel::Detailed {
        refresh_detail_metrics(hud);
    }
}

/// CPU/GPU load and battery discharge rate - all local sysfs reads
/// (system_info.rs/status_client.rs), unlike FPS/frame-time which comes
/// from the compositor over IPC (see this module's doc comment for why).
fn refresh_detail_metrics(hud: &Rc<Hud>) {
    let current_ticks = system_info::cpu_ticks_snapshot();
    let cpu_text = match (hud.prev_cpu_ticks.get(), current_ticks) {
        (Some(previous), Some(current)) => format!("{:.0}%", system_info::cpu_usage_percent(previous, current)),
        _ => "--%".to_string(),
    };
    if current_ticks.is_some() {
        hud.prev_cpu_ticks.set(current_ticks);
    }

    // amdgpu only - see gpu_usage_percent()'s own doc comment. "--%" on
    // this Claw's own i915/xe hardware is the honest answer, not a bug.
    let gpu_text = system_info::gpu_usage_percent().map(|percent| format!("{percent:.0}%")).unwrap_or_else(|| "--%".to_string());
    hud.cpu_gpu_label
        .set_text(&fmt(&gettext("CPU {cpu}  \u{b7}  GPU {gpu}"), &[("cpu", &cpu_text), ("gpu", &gpu_text)]));

    let battery_text =
        status_client::battery_discharge_watts().map(|watts| format!("{watts:.1} W")).unwrap_or_else(|| "--".to_string());
    hud.battery_label
        .set_text(&fmt(&gettext("Battery: {watts}"), &[("watts", &battery_text)]));
}

/// Direct fan-out target for main.rs's IPC dispatch, alongside
/// settings_ui::handle_ipc_command() - see settings_perf_ui.rs's module
/// doc comment for why main.rs has to forward explicitly rather than this
/// subscribing on its own.
pub fn handle_ipc_command(hud: &Rc<Hud>, command: &str) {
    if let Some(rest) = command.strip_prefix("perf-report ") {
        if let Some(fields) = settings_perf_ui::parse_report_fields(rest) {
            let text = if fields.count == 0 || fields.mean_ms <= 0.0 {
                gettext("-- FPS")
            } else {
                let fps = format!("{:.0}", 1000.0 / fields.mean_ms);
                fmt(&gettext("{fps} FPS"), &[("fps", &fps)])
            };
            hud.fps_label.set_text(&text);
        }
    } else if let Some(rest) = command.strip_prefix("perf-histogram ") {
        if let Some(histogram) = settings_perf_ui::parse_histogram(rest) {
            *hud.histogram.borrow_mut() = Some(histogram);
            hud.histogram_area.queue_draw();
        }
    }
}

/// Current HUD tier - the Quick Access Menu's Performance tab (qam_ui.rs)
/// uses this to render its own tap-to-cycle "HUD Level" row in the right
/// starting state.
pub fn current_level(hud: &Rc<Hud>) -> HudLevel {
    hud.level.get()
}

/// Off -> Simple -> Detailed -> Off. What Guide+Y (main.rs) and the QAM's
/// "HUD Level" row both call - one shared cycle order so either control
/// always lands on the state the other would show next.
pub fn cycle_level(hud: &Rc<Hud>) {
    set_level(hud, hud.level.get().next());
}

/// How long after a game takes the screen before the HUD surface is
/// mapped - see update_visibility().
const HUD_MAP_DELAY: Duration = Duration::from_millis(750);

/// Hidden means unmapped, and shown means mapped - but the map is
/// deferred by HUD_MAP_DELAY rather than done in the same instant the
/// game takes the screen. Mapping creates a brand-new layer surface, and
/// the moment a game takes over is exactly when the shell also pushes a
/// synthetic pointer motion (main.rs's hide_overlay_unconditional() ->
/// park_pointer_offscreen()). That pairing deadlocked Mir on a real
/// device: the Wayland thread held the window-manager lock inside
/// create_surface() -> BasicSurface::resize() while a workqueue thread
/// delivering the virtual-pointer event held the input lock and waited on
/// the window-manager one. By the time the delay fires that motion has
/// long been dispatched, and nothing else sends synthetic pointer events
/// during native-gamepad gameplay.
///
/// (Keeping the surface permanently mapped and fading it to 0 opacity
/// instead - tried first - avoided the map entirely, but left the HUD's
/// last opaque frame stuck on screen under the re-mapped shell overlay:
/// the transparent repaint never landed there. Unmapping on hide is
/// immediate and never creates a surface, so it has neither problem.)
fn update_visibility(hud: &Rc<Hud>) {
    let level = hud.level.get();
    let should_show = level != HudLevel::Off && hud.game_active.get();

    hud.detail_box.set_visible(level == HudLevel::Detailed);
    hud.histogram_area.set_visible(level == HudLevel::Detailed);

    if !should_show {
        if let Some(source) = hud.map_source.borrow_mut().take() {
            source.remove();
        }
        if let Some(source) = hud.poll_source.borrow_mut().take() {
            source.remove();
        }
        hud.window.set_visible(false);
        return;
    }

    if hud.window.is_visible() || hud.map_source.borrow().is_some() {
        return;
    }
    let map_hud = hud.clone();
    let source = glib::source::timeout_add_local_once(HUD_MAP_DELAY, move || {
        map_hud.map_source.borrow_mut().take();
        show_now(&map_hud);
    });
    *hud.map_source.borrow_mut() = Some(source);
}

fn show_now(hud: &Rc<Hud>) {
    hud.window.set_visible(true);
    if hud.poll_source.borrow().is_none() {
        request_refresh(hud);
        let poll_hud = hud.clone();
        let source = glib::source::timeout_add_local(HUD_POLL, move || {
            request_refresh(&poll_hud);
            glib::ControlFlow::Continue
        });
        *hud.poll_source.borrow_mut() = Some(source);
    }
}

/// Applies a level: persists it (when the schema is installed) and updates
/// window visibility and poll timers to match. The HUD is only ever rendered
/// while a game is actively playing, never over the shell itself.
pub fn set_level(hud: &Rc<Hud>, level: HudLevel) {
    hud.level.set(level);
    if let Some(settings) = &hud.settings {
        gp_shell::gamepad_settings::logged(settings.set_string("hud-level", level.nick()));
    }
    update_visibility(hud);
}

/// Shows or hides the HUD depending on whether a game is actively owning the screen.
/// The HUD is only ever rendered during gameplay, never over the shell itself.
pub fn set_game_active(hud: &Rc<Hud>, active: bool) {
    if hud.game_active.get() != active {
        hud.game_active.set(active);
        update_visibility(hud);
    }
}

pub fn build(app: &adw::Application, ipc: IpcHandle) -> Rc<Hud> {
    let window = gtk::Window::new();
    window.init_layer_shell();
    window.set_namespace(Some("gamepad-shell-hud"));
    window.set_layer(Layer::Overlay);
    // Never takes keyboard focus - a game keeps typing/input exactly as
    // before while this is showing, the same reasoning as the OSK window
    // (see build_osk_window()) but doubly important here, since this can
    // be raised *during* active play rather than only from the launcher.
    window.set_keyboard_mode(KeyboardMode::None);
    window.add_css_class("perf-hud");

    // Schema lookup guarded the same way status_ui.rs guards
    // org.gnome.desktop.interface and main.rs guards its own wallpaper
    // lookups - gio::Settings::new() aborts the process outright if the
    // schema is not installed, which building the HUD unconditionally at
    // startup cannot risk. None means "always top-left, no live updates",
    // not a crash.
    let settings = gp_shell::gamepad_settings::settings();
    let corner = settings.as_ref().map(|s| Corner::from_nick(&s.string("hud-corner"))).unwrap_or(Corner::TopLeft);
    apply_corner(&window, corner);

    let root = gtk::Box::new(gtk::Orientation::Vertical, 6);
    root.add_css_class("perf-hud-panel");

    let fps_label = gtk::Label::new(Some(&gettext("-- FPS")));
    fps_label.add_css_class("perf-hud-fps");
    fps_label.set_halign(gtk::Align::Start);
    root.append(&fps_label);

    let histogram_area = gtk::DrawingArea::new();
    histogram_area.set_content_width(220);
    histogram_area.set_content_height(48);
    histogram_area.set_visible(false);
    root.append(&histogram_area);

    let detail_box = gtk::Box::new(gtk::Orientation::Vertical, 2);
    let cpu_gpu_label = gtk::Label::new(Some(&gettext("CPU --%  \u{b7}  GPU --%")));
    cpu_gpu_label.add_css_class("perf-hud-detail");
    cpu_gpu_label.set_halign(gtk::Align::Start);
    detail_box.append(&cpu_gpu_label);
    let battery_label = gtk::Label::new(Some(&gettext("Battery: --")));
    battery_label.add_css_class("perf-hud-detail");
    battery_label.set_halign(gtk::Align::Start);
    detail_box.append(&battery_label);
    detail_box.set_visible(false);
    root.append(&detail_box);

    window.set_child(Some(&root));
    window.set_visible(false);

    // Purely informational, never interactive - an empty input region
    // passes every pointer/touch event straight through to the game (or
    // whatever else) sits under its corner.
    window.connect_map(|window| {
        if let Some(surface) = window.surface() {
            surface.set_input_region(Some(&gtk::cairo::Region::create()));
        }
    });
    app.add_window(&window);

    let level = settings.as_ref().map(|s| HudLevel::from_nick(&s.string("hud-level"))).unwrap_or(HudLevel::Off);

    let hud = Rc::new(Hud {
        window,
        ipc,
        fps_label,
        histogram_area,
        histogram: RefCell::new(None),
        detail_box,
        cpu_gpu_label,
        battery_label,
        prev_cpu_ticks: Cell::new(None),
        level: Cell::new(level),
        game_active: Cell::new(false),
        poll_source: RefCell::new(None),
        map_source: RefCell::new(None),
        settings,
    });

    {
        let draw_hud = hud.clone();
        hud.histogram_area.set_draw_func(move |_area, ctx, width, height| {
            if let Some(histogram) = draw_hud.histogram.borrow().as_ref() {
                // Tighter gap than the Settings page's own 600px-wide
                // panel: 50 buckets have far less room to work with at
                // this HUD's compact width.
                settings_perf_ui::draw_histogram(ctx, width, height, histogram, 0.5);
            }
        });
    }

    // Live re-anchor when Settings > Performance (or `dconf write`, or
    // anything else) changes hud-corner - the standard GSettings pattern:
    // every gio::Settings instance for the same schema/path sees every
    // change, including ones made by a different instance in this same
    // process.
    if let Some(settings) = &hud.settings {
        let corner_window = hud.window.clone();
        settings.connect_changed(Some("hud-corner"), move |settings, _key| {
            apply_corner(&corner_window, Corner::from_nick(&settings.string("hud-corner")));
        });
    }

    // Same live-sync for hud-level - lets the QAM's "HUD Level" row (or
    // Settings > Performance, or a raw `dconf write`) change what this
    // window itself is showing without going through cycle_level(), which
    // would double-write the setting it just read.
    if let Some(settings) = &hud.settings {
        let level_hud = hud.clone();
        settings.connect_changed(Some("hud-level"), move |settings, _key| {
            let new_level = HudLevel::from_nick(&settings.string("hud-level"));
            if new_level != level_hud.level.get() {
                set_level(&level_hud, new_level);
            }
        });
    }

    // Initial state: window stays hidden until a game actually takes the
    // screen (see set_game_active()).
    update_visibility(&hud);

    hud
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn level_cycles_off_simple_detailed_off() {
        assert_eq!(HudLevel::Off.next(), HudLevel::Simple);
        assert_eq!(HudLevel::Simple.next(), HudLevel::Detailed);
        assert_eq!(HudLevel::Detailed.next(), HudLevel::Off);
    }

    #[test]
    fn level_nick_round_trips() {
        for level in [HudLevel::Off, HudLevel::Simple, HudLevel::Detailed] {
            assert_eq!(HudLevel::from_nick(level.nick()), level);
        }
    }

    #[test]
    fn unrecognized_nick_falls_back_to_off() {
        assert_eq!(HudLevel::from_nick("bogus"), HudLevel::Off);
    }
}
