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

use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

use gio::prelude::*;
use gtk4 as gtk;
use gtk::prelude::*;
use gtk4_layer_shell::{Edge, KeyboardMode, Layer, LayerShell};
use libadwaita as adw;

use gp_shell::ipc::IpcHandle;
use gp_shell::settings_perf_ui::{self, Corner, Histogram};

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
    poll_source: RefCell<Option<glib::SourceId>>,
    /// `None` when com.ubuntu.Gamepad's schema is not installed -
    /// see build()'s doc comment. Kept alive for the process lifetime so
    /// its "changed::hud-corner" subscription (wired in build()) keeps
    /// firing.
    #[allow(dead_code)]
    settings: Option<gio::Settings>,
}

fn request_refresh(hud: &Rc<Hud>) {
    hud.ipc.send("perf-report");
    hud.ipc.send("perf-histogram");
}

/// Direct fan-out target for main.rs's IPC dispatch, alongside
/// settings_ui::handle_ipc_command() - see settings_perf_ui.rs's module
/// doc comment for why main.rs has to forward explicitly rather than this
/// subscribing on its own.
pub fn handle_ipc_command(hud: &Rc<Hud>, command: &str) {
    if let Some(rest) = command.strip_prefix("perf-report ") {
        if let Some(fields) = settings_perf_ui::parse_report_fields(rest) {
            let text = if fields.count == 0 || fields.mean_ms <= 0.0 {
                "-- FPS".to_string()
            } else {
                format!("{:.0} FPS", 1000.0 / fields.mean_ms)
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

/// Whether the HUD is currently showing - the Quick Access Menu's
/// Performance tab (qam_ui.rs) uses this to render its own "Performance
/// HUD: On/Off" toggle in the right starting state.
pub fn is_visible(hud: &Rc<Hud>) -> bool {
    hud.window.is_visible()
}

/// Shows/hides the HUD and starts/stops its own poll timer to match -
/// nothing needs polling the compositor for data while nobody can see it.
pub fn toggle(hud: &Rc<Hud>) {
    if hud.window.is_visible() {
        hud.window.set_visible(false);
        if let Some(source) = hud.poll_source.borrow_mut().take() {
            source.remove();
        }
        return;
    }

    hud.window.set_visible(true);
    request_refresh(hud);

    let poll_hud = hud.clone();
    let source = glib::source::timeout_add_local(HUD_POLL, move || {
        request_refresh(&poll_hud);
        glib::ControlFlow::Continue
    });
    *hud.poll_source.borrow_mut() = Some(source);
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
    let settings = gio::SettingsSchemaSource::default()
        .and_then(|source| source.lookup("com.ubuntu.Gamepad", true))
        .map(|_| gio::Settings::new("com.ubuntu.Gamepad"));
    let corner = settings.as_ref().map(|s| Corner::from_nick(&s.string("hud-corner"))).unwrap_or(Corner::TopLeft);
    apply_corner(&window, corner);

    let root = gtk::Box::new(gtk::Orientation::Vertical, 6);
    root.add_css_class("perf-hud-panel");

    let fps_label = gtk::Label::new(Some("-- FPS"));
    fps_label.add_css_class("perf-hud-fps");
    fps_label.set_halign(gtk::Align::Start);
    root.append(&fps_label);

    let histogram_area = gtk::DrawingArea::new();
    histogram_area.set_content_width(220);
    histogram_area.set_content_height(48);
    root.append(&histogram_area);

    window.set_child(Some(&root));
    window.set_visible(false);
    app.add_window(&window);

    let hud = Rc::new(Hud {
        window,
        ipc,
        fps_label,
        histogram_area,
        histogram: RefCell::new(None),
        poll_source: RefCell::new(None),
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

    hud
}
