// Gamepad Shell - volume on-screen display (OSD)
//
// A brief, auto-dismissing layer-shell overlay that shows the current
// volume level whenever a hardware volume key is pressed (on the MSI
// Claw, Legion Go S, or ROG Ally's dedicated volume rocker, or any other
// keyboard that fires KEY_VOLUMEUP/DOWN/MUTE).
//
// Architecture mirrors hud.rs: `build()` returns an `Rc<VolumeOsd>` that
// is stored in `ShellState`; `show()` is called by main.rs's
// `handle_gamepad_event()` after each volume change.
//
// Copyright (C) 2026 Canonical Ltd.
// SPDX-License-Identifier: GPL-3.0-or-later

use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

use gtk4 as gtk;
use gtk::prelude::*;
use gtk4_layer_shell::{Edge, KeyboardMode, Layer, LayerShell};
use libadwaita as adw;

use gp_shell::i18n::{pgettext};
use gp_shell::volume_manager::VolumeState;

/// How long the OSD stays visible after a volume change before it
/// auto-dismisses.  Matches what most desktop OSDs use (≈2 s).
const OSD_TIMEOUT: Duration = Duration::from_millis(2000);

pub struct VolumeOsd {
    window: gtk::Window,
    icon: gtk::Image,
    level_label: gtk::Label,
    progress: gtk::ProgressBar,
    /// The currently-live auto-dismiss timer, if any.
    dismiss_source: RefCell<Option<glib::SourceId>>,
}

/// Shows the OSD with `state` and (re)starts the auto-dismiss timer.
/// Called by main.rs after every volume adjustment or mute toggle.
pub fn show(osd: &Rc<VolumeOsd>, state: &VolumeState) {
    // Update icon
    osd.icon.set_icon_name(Some(gp_shell::volume_manager::icon_name(state)));

    // Update percentage label and progress bar
    if state.muted {
        osd.level_label.set_text(&pgettext("volume state", "Muted"));
        osd.progress.set_fraction(0.0);
    } else {
        osd.level_label.set_text(&format!("{}%", state.percent));
        osd.progress.set_fraction((state.percent as f64 / 100.0).clamp(0.0, 1.0));
    }

    osd.window.set_visible(true);

    // Cancel any existing dismiss timer and start a fresh one.
    if let Some(source) = osd.dismiss_source.borrow_mut().take() {
        source.remove();
    }
    let dismiss_osd = osd.clone();
    let source = glib::source::timeout_add_local_once(OSD_TIMEOUT, move || {
        dismiss_osd.window.set_visible(false);
        *dismiss_osd.dismiss_source.borrow_mut() = None;
    });
    *osd.dismiss_source.borrow_mut() = Some(source);
}

/// Builds the OSD window (hidden at first) and adds it to `app`.
/// The window is anchored to the bottom-centre of the screen, above
/// the hint bar, and never takes keyboard focus.
pub fn build(app: &adw::Application) -> Rc<VolumeOsd> {
    let window = gtk::Window::new();
    window.init_layer_shell();
    window.set_namespace(Some("gamepad-shell-volume-osd"));
    window.set_layer(Layer::Overlay);
    window.set_keyboard_mode(KeyboardMode::None);
    window.add_css_class("volume-osd");

    // Anchor to bottom-centre: pin bottom and let the two horizontal
    // anchors (left+right=false) centre it horizontally.
    window.set_anchor(Edge::Bottom, true);
    window.set_anchor(Edge::Top, false);
    window.set_anchor(Edge::Left, false);
    window.set_anchor(Edge::Right, false);
    window.set_margin(Edge::Bottom, 80);

    // Panel box
    let panel = gtk::Box::new(gtk::Orientation::Horizontal, 12);
    panel.add_css_class("volume-osd-panel");
    panel.set_valign(gtk::Align::Center);

    // Volume icon
    let icon = gtk::Image::from_icon_name("audio-volume-high-symbolic");
    icon.set_pixel_size(28);
    panel.append(&icon);

    // Vertical column: progress bar + label
    let col = gtk::Box::new(gtk::Orientation::Vertical, 4);
    col.set_valign(gtk::Align::Center);

    let progress = gtk::ProgressBar::new();
    progress.add_css_class("volume-osd-bar");
    progress.set_fraction(1.0);
    progress.set_width_request(200);
    col.append(&progress);

    let level_label = gtk::Label::new(Some("100%"));
    level_label.add_css_class("volume-osd-label");
    level_label.set_halign(gtk::Align::Center);
    col.append(&level_label);

    panel.append(&col);
    window.set_child(Some(&panel));
    window.set_visible(false);
    app.add_window(&window);

    Rc::new(VolumeOsd {
        window,
        icon,
        level_label,
        progress,
        dismiss_source: RefCell::new(None),
    })
}
