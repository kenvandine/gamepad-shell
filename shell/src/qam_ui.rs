// Gamepad Shell - Quick Access Menu (QAM) overlay
//
// UI_UX_POLISH_PLAN.md §3's "quick access" panel: a narrow slide-in-style
// panel over a dimmed but still-visible running game, for the handful of
// things worth adjusting without leaving play - brightness, volume,
// output sink, Wi-Fi/Bluetooth radios and Airplane Mode, TDP, and the
// performance HUD's level.
//
// Lives in the same Stack as Home/Switcher/Settings (see
// build_overlay_window()/activate_main_ui() in main.rs) rather than a
// second layer-shell window: reusing that window's existing exclusive
// keyboard/gamepad grab (sync_gamepad_grab()) means opening the QAM
// pauses game input the same way opening Home already does, with no new
// grab logic needed. The "still visible, dimmed" game frame comes from
// this page's own content being mostly transparent (see the
// ".qam-scrim" / ".qam-panel" split in style.css and build_qam_page()
// below) rather than the window itself - hud.rs's corner HUD already
// proves this compositor alpha-blends a translucent layer-shell surface
// over a live game, the same mechanism this relies on.
//
// Reached via a Guide+A chord (see on_pad_button()'s Guide+A handling in
// main.rs), mirroring Guide+Y's existing HUD toggle - both are handled
// ahead of Guide's own tap/hold meaning for the same reason.
//
// Bin-private (`mod qam_ui;` in main.rs), not part of the gp_shell lib
// crate: unlike settings_*_ui.rs, this page has no standalone
// visual-regression harness need, and it reaches into main.rs's own
// hud/hint-bar helpers (crate::hud, crate::build_hint_bar,
// crate::build_volume_step_button) as a sibling bin module rather than
// pulling them into the library.
//
// Copyright (C) 2026 Canonical Ltd.
// SPDX-License-Identifier: GPL-3.0-or-later

use std::cell::Cell;
use std::rc::Rc;

use gio::prelude::*;
use gtk4 as gtk;
use gtk::prelude::*;

use gp_shell::bluetooth_manager::BluetoothManagerClient;
use gp_shell::gamepad::{PadButton, PadKind};
use gp_shell::i18n::{fmt, gettext, pgettext, N_};
use gp_shell::network_manager::NetworkManagerClient;
use gp_shell::settings_perf_ui::Corner;
use gp_shell::status_client;
use gp_shell::system_info::{self, ThermalStatus};
use gp_shell::tdp_manager::TdpManagerClient;
use gp_shell::{backlight_manager, volume_manager};

use crate::hud::{self, Hud};
use crate::{build_hint_bar, build_volume_step_button};

const TABS: &[&str] = &[N_("Quick Settings"), N_("Performance"), N_("System")];
const PANEL_WIDTH: i32 = 360;
/// Same step size as settings_perf_ui.rs's own TDP stepper.
const TDP_STEP_WATTS: u32 = 1;

pub struct QamPageState {
    root: gtk::Widget,
    content: gtk::Stack,
    tab_buttons: Vec<gtk::Button>,
    hint_glyphs: Vec<(gtk::Label, PadButton)>,

    hud: Rc<Hud>,
    hud_settings: Option<gio::Settings>,
    hud_quick_button: gtk::Button,
    hud_toggle_button: gtk::Button,
    last_active_hud_level: Cell<hud::HudLevel>,
    tdp: TdpManagerClient,
    tdp_level_label: gtk::Label,
    tdp_down_button: gtk::Button,
    tdp_up_button: gtk::Button,
    gpu_button: gtk::Button,
    platform_profile_button: gtk::Button,
    /// One button per Corner::ALL, same order - a compact copy of
    /// settings_perf_ui.rs's own picker (that page's state is
    /// bin-private to the Settings sidebar and cannot be reused directly
    /// here - see this module's doc comment on why the QAM is a separate
    /// Stack page rather than routing into Settings itself).
    corner_buttons: Vec<gtk::Button>,

    brightness_label: gtk::Label,
    volume_label: gtk::Label,

    nm: NetworkManagerClient,
    wifi_button: gtk::Button,

    bt: BluetoothManagerClient,
    bt_button: gtk::Button,

    output_label: gtk::Label,
    output_button: gtk::Button,

    airplane_button: gtk::Button,

    battery_label: gtk::Label,
    controller_label: gtk::Label,
    thermal_label: gtk::Label,
}

#[derive(PartialEq, Eq)]
pub enum QamAction {
    Handled,
    RequestClose,
}

pub fn widget(state: &Rc<QamPageState>) -> gtk::Widget {
    state.root.clone()
}

pub fn hint_glyphs(state: &QamPageState) -> Vec<(gtk::Label, PadButton)> {
    state.hint_glyphs.clone()
}

fn tab_name(index: usize) -> &'static str {
    match index {
        0 => "quick",
        1 => "performance",
        _ => "system",
    }
}

fn tab_index(name: &str) -> usize {
    match name {
        "quick" => 0,
        "performance" => 1,
        _ => 2,
    }
}

fn select_tab(state: &Rc<QamPageState>, index: usize) {
    state.content.set_visible_child_name(tab_name(index));
    for (i, button) in state.tab_buttons.iter().enumerate() {
        if i == index {
            button.add_css_class("current");
        } else {
            button.remove_css_class("current");
        }
    }
}

/// LB/RB one-touch tab switching - same "works from anywhere in the
/// view" idiom as settings_ui.rs's step_category().
fn step_tab(state: &Rc<QamPageState>, delta: i32) {
    let current = tab_index(state.content.visible_child_name().as_deref().unwrap_or("quick")) as i32;
    let next = (current + delta).rem_euclid(TABS.len() as i32) as usize;
    select_tab(state, next);
    state.tab_buttons[next].grab_focus();
}

/// Re-reads every live value this page shows - called once at
/// construction and again every time the page is shown (see main.rs's
/// show_overlay()), the same "refresh on open, not on a poll timer"
/// idiom the top bar's own volume/power popovers already use (nothing
/// else on this single-purpose appliance changes these out from under
/// the shell between one open and the next).
pub fn on_show(state: &Rc<QamPageState>) {
    refresh_brightness(state);
    refresh_volume(state);
    refresh_output(state);
    refresh_wifi(state);
    refresh_bluetooth(state);
    refresh_airplane(state);
    refresh_hud(state);
    refresh_tdp(state);
    refresh_gpu(state);
    refresh_platform_profile(state);
    refresh_system(state);
}

fn refresh_brightness(state: &Rc<QamPageState>) {
    state.brightness_label.set_text(&match backlight_manager::current_percent() {
        Some(percent) => format!("{percent}%"),
        None => gettext("Unavailable"),
    });
}

fn refresh_volume(state: &Rc<QamPageState>) {
    state.volume_label.set_text(&match volume_manager::current() {
        Some(volume) if volume.muted => pgettext("volume state", "Muted"),
        Some(volume) => format!("{}%", volume.percent),
        None => gettext("Unavailable"),
    });
}

/// Shows the *currently selected* output's description (e.g. "Meteor
/// Lake-P HD Audio Controller" or a paired headset's own name) - see
/// volume_manager.rs's list_sinks()/set_default_sink() doc comments for
/// why a Bluetooth device just appears in this same list once paired,
/// with no separate Bluetooth-audio-specific code needed here.
fn refresh_output(state: &Rc<QamPageState>) {
    let sinks = volume_manager::list_sinks();
    let default_name = volume_manager::default_sink_name();
    let current = default_name.as_deref().and_then(|name| sinks.iter().find(|sink| sink.name == name));

    match current {
        Some(sink) => {
            state.output_label.set_text(&sink.description);
            state.output_button.set_sensitive(sinks.len() > 1);
        }
        None if sinks.is_empty() => {
            state.output_label.set_text(&gettext("Unavailable"));
            state.output_button.set_sensitive(false);
        }
        None => {
            // A default is set but didn't match anything list_sinks()
            // just returned (e.g. a Bluetooth device that disconnected
            // between the two calls) - name only, better than nothing.
            state.output_label.set_text(&default_name.as_deref().map(str::to_string).unwrap_or_else(|| gettext("Unknown")));
            state.output_button.set_sensitive(sinks.len() > 1);
        }
    }
}

/// Cycles to the next sink in `list_sinks()`'s own order, wrapping - the
/// same "tap to advance" idiom as the Performance tab's corner picker,
/// chosen for the same reason: a gamepad has no pointer to drive an
/// open-ended dropdown with, and there are rarely more than 2-3 real
/// outputs (speakers, headphone jack, one paired Bluetooth device) to
/// cycle through.
fn cycle_output(state: &Rc<QamPageState>) {
    let sinks = volume_manager::list_sinks();
    if sinks.len() < 2 {
        return;
    }
    let current_index = volume_manager::default_sink_name().and_then(|name| sinks.iter().position(|sink| sink.name == name));
    let next_index = current_index.map(|index| (index + 1) % sinks.len()).unwrap_or(0);
    volume_manager::set_default_sink(&sinks[next_index].name);
    refresh_output(state);
}

/// "On" means both radios are off - there is no separate persisted
/// airplane-mode flag, this just reads the two radios' own current
/// state, the same way settings_bluetooth_ui.rs/settings_network_ui.rs
/// already do for their own toggles.
fn airplane_mode_enabled(state: &Rc<QamPageState>) -> bool {
    let wifi_off = !state.nm.is_available() || !state.nm.wireless_enabled();
    let bt_off = !state.bt.is_available() || !state.bt.powered();
    wifi_off && bt_off
}

fn refresh_airplane(state: &Rc<QamPageState>) {
    let enabled = airplane_mode_enabled(state);
    let state_text = if enabled { pgettext("switch state", "On") } else { pgettext("switch state", "Off") };
    state
        .airplane_button
        .set_label(&fmt(&gettext("Airplane Mode: {state}"), &[("state", &state_text)]));
    if enabled {
        state.airplane_button.add_css_class("current");
    } else {
        state.airplane_button.remove_css_class("current");
    }
}

/// Toggling engages both radios off, or restores both on - a real
/// per-radio "was it on before airplane mode" memory would need
/// persisted state for a control meant to be a quick, reversible
/// all-off switch; every phone/desktop airplane-mode toggle already
/// works this simpler bidirectional way (off/off <-> on/on), not a
/// snapshot-and-restore.
fn toggle_airplane_mode(state: &Rc<QamPageState>) {
    let turning_on = !airplane_mode_enabled(state);
    if state.nm.is_available() {
        state.nm.set_wireless_enabled(!turning_on);
    }
    if state.bt.is_available() {
        state.bt.set_powered(!turning_on);
    }
    refresh_wifi(state);
    refresh_bluetooth(state);
    refresh_airplane(state);
}

fn refresh_wifi(state: &Rc<QamPageState>) {
    let available = state.nm.is_available();
    state.wifi_button.set_sensitive(available);
    let enabled = available && state.nm.wireless_enabled();
    let state_text = if enabled { pgettext("switch state", "On") } else { pgettext("switch state", "Off") };
    state
        .wifi_button
        .set_label(&fmt(&gettext("Wi-Fi: {state}"), &[("state", &state_text)]));
    if enabled {
        state.wifi_button.add_css_class("current");
    } else {
        state.wifi_button.remove_css_class("current");
    }
}

fn refresh_bluetooth(state: &Rc<QamPageState>) {
    let available = state.bt.is_available();
    state.bt_button.set_sensitive(available);
    let powered = available && state.bt.powered();
    let state_text = if powered { pgettext("switch state", "On") } else { pgettext("switch state", "Off") };
    state
        .bt_button
        .set_label(&fmt(&gettext("Bluetooth: {state}"), &[("state", &state_text)]));
    if powered {
        state.bt_button.add_css_class("current");
    } else {
        state.bt_button.remove_css_class("current");
    }
}

fn refresh_hud(state: &Rc<QamPageState>) {
    let level = hud::current_level(&state.hud);
    let quick_label = match level {
        hud::HudLevel::Off => gettext("Performance HUD: Off"),
        hud::HudLevel::Simple => gettext("Performance HUD: On (Simple)"),
        hud::HudLevel::Detailed => gettext("Performance HUD: On (Detailed)"),
    };
    state.hud_quick_button.set_label(&quick_label);
    if level == hud::HudLevel::Off {
        state.hud_quick_button.remove_css_class("current");
    } else {
        state.hud_quick_button.add_css_class("current");
    }

    let level_label = translated_hud_level(level);
    state
        .hud_toggle_button
        .set_label(&fmt(&gettext("HUD Level: {level}"), &[("level", &level_label)]));
    if level == hud::HudLevel::Off {
        state.hud_toggle_button.remove_css_class("current");
    } else {
        state.hud_toggle_button.add_css_class("current");
    }

    let selected = state.hud_settings.as_ref().map(|s| Corner::from_nick(&s.string("hud-corner"))).unwrap_or(Corner::TopLeft);
    for (corner, button) in Corner::ALL.into_iter().zip(state.corner_buttons.iter()) {
        if corner == selected {
            button.add_css_class("current");
        } else {
            button.remove_css_class("current");
        }
    }
}

fn translated_hud_level(level: hud::HudLevel) -> String {
    match level {
        hud::HudLevel::Off => pgettext("hud level", "Off"),
        hud::HudLevel::Simple => pgettext("hud level", "Simple"),
        hud::HudLevel::Detailed => pgettext("hud level", "Detailed"),
    }
}

fn translated_corner_label(corner: Corner) -> String {
    match corner {
        Corner::TopLeft => pgettext("screen corner", "Top Left"),
        Corner::TopRight => pgettext("screen corner", "Top Right"),
        Corner::BottomLeft => pgettext("screen corner", "Bottom Left"),
        Corner::BottomRight => pgettext("screen corner", "Bottom Right"),
    }
}

/// See settings_perf_ui.rs's identical refresh_tdp() - same
/// gamepadd-backed control, duplicated here rather than shared
/// since that page's own state is bin-private to the Settings sidebar
/// (see this module's doc comment on why the QAM is a separate Stack
/// page rather than routing into Settings itself).
fn refresh_tdp(state: &Rc<QamPageState>) {
    state.tdp.try_reconnect();
    match state.tdp.state() {
        Some(tdp) => {
            state
                .tdp_level_label
                .set_text(&fmt(&gettext("{watts}W"), &[("watts", &tdp.watts)]));
            state.tdp_down_button.set_sensitive(tdp.watts > tdp.min_watts);
            state.tdp_up_button.set_sensitive(tdp.watts < tdp.max_watts);
        }
        None => {
            state.tdp_level_label.set_text("\u{2014}");
            state.tdp_down_button.set_sensitive(false);
            state.tdp_up_button.set_sensitive(false);
        }
    }
}

/// Battery/controller/thermal state for the System tab - see that tab's
/// own construction comment in build_qam_page() for why this is a
/// refresh-on-open read, not a live notification feed.
fn refresh_system(state: &Rc<QamPageState>) {
    let battery = status_client::battery_snapshot();
    state.battery_label.set_text(&if battery.visible {
        let percent = format!("{:.0}%", battery.level);
        if battery.charging {
            fmt(&gettext("{percent} (charging)"), &[("percent", &percent)])
        } else {
            percent
        }
    } else {
        gettext("Unavailable")
    });
    if battery.critical {
        state.battery_label.add_css_class("critical");
    } else {
        state.battery_label.remove_css_class("critical");
    }

    // Controllers connected over Bluetooth only - the built-in pad (and
    // any wired USB one) is read directly via evdev (see gamepad.rs), not
    // through BlueZ, so it has no place in this list.
    let devices = state.bt.list_devices();
    let connected = devices.iter().find(|device| device.icon == "input-gaming" && device.connected);
    let reconnectable = devices.iter().find(|device| device.icon == "input-gaming" && device.paired && !device.connected);
    state.controller_label.set_text(&match (connected, reconnectable) {
        (Some(device), _) => fmt(&gettext("{name} connected"), &[("name", &device.alias)]),
        (None, Some(device)) => fmt(&gettext("{name} paired, not connected"), &[("name", &device.alias)]),
        (None, None) => gettext("No Bluetooth controller paired"),
    });

    match system_info::thermal_status() {
        Some(reading) => {
            let label = match reading.status {
                ThermalStatus::Normal => pgettext("thermal status", "Normal"),
                ThermalStatus::Warm => pgettext("thermal status", "Warm"),
                ThermalStatus::Throttling => pgettext("thermal status", "Throttling"),
            };
            let degrees = format!("{:.0}\u{b0}C", reading.celsius);
            state
                .thermal_label
                .set_text(&fmt(&gettext("{status} ({degrees})"), &[("status", &label), ("degrees", &degrees)]));
            if reading.status == ThermalStatus::Throttling {
                state.thermal_label.add_css_class("critical");
            } else {
                state.thermal_label.remove_css_class("critical");
            }
        }
        None => {
            state.thermal_label.set_text(&gettext("Unavailable"));
            state.thermal_label.remove_css_class("critical");
        }
    }
}

/// `(nick, display label)` pairs, tap-to-cycle order - see
/// gamepadd/src/gpu.rs's GpuProfile for what each nick actually pins the
/// GT frequency range to.
const GPU_PROFILES: &[(&str, &str)] = &[("battery-saver", N_("Battery Saver")), ("balanced", N_("Balanced")), ("performance", N_("Performance"))];

fn gpu_profile_label(nick: &str) -> String {
    GPU_PROFILES.iter().find(|&&(n, _)| n == nick).map(|&(_, label)| gettext(label)).unwrap_or_else(|| gettext("Unknown"))
}

fn refresh_gpu(state: &Rc<QamPageState>) {
    if !state.tdp.gpu_available() {
        state.gpu_button.set_label(&gettext("GPU Clock: Unavailable"));
        state.gpu_button.set_sensitive(false);
        return;
    }
    state.gpu_button.set_sensitive(true);
    let profile = gpu_profile_label(&state.tdp.gpu_profile());
    state
        .gpu_button
        .set_label(&fmt(&gettext("GPU Clock: {profile}"), &[("profile", &profile)]));
}

fn cycle_gpu_profile(state: &Rc<QamPageState>) {
    let current = state.tdp.gpu_profile();
    let index = GPU_PROFILES.iter().position(|&(nick, _)| nick == current).unwrap_or(0);
    let (next_nick, _) = GPU_PROFILES[(index + 1) % GPU_PROFILES.len()];
    state.tdp.set_gpu_profile(next_nick);
    refresh_gpu(state);
}

/// Unlike `GPU_PROFILES`, `platform_profile`'s vocabulary is not fixed -
/// see gamepadd/src/platform_profile.rs's own doc comment for why. This
/// just title-cases the kernel's own hyphenated nick ("low-power" ->
/// "Low Power") rather than assuming a lookup table covers every value
/// a real device might report.
fn platform_profile_label(nick: &str) -> String {
    nick.split('-')
        .map(|word| {
            let mut chars = word.chars();
            match chars.next() {
                Some(first) => first.to_uppercase().collect::<String>() + chars.as_str(),
                None => String::new(),
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

fn refresh_platform_profile(state: &Rc<QamPageState>) {
    if !state.tdp.platform_profile_available() {
        state.platform_profile_button.set_label(&gettext("Power Profile: Unavailable"));
        state.platform_profile_button.set_sensitive(false);
        return;
    }
    state.platform_profile_button.set_sensitive(true);
    let profile = platform_profile_label(&state.tdp.platform_profile());
    state
        .platform_profile_button
        .set_label(&fmt(&gettext("Power Profile: {profile}"), &[("profile", &profile)]));
}

fn cycle_platform_profile(state: &Rc<QamPageState>) {
    let choices = state.tdp.platform_profile_choices();
    if choices.is_empty() {
        return;
    }
    let current = state.tdp.platform_profile();
    let index = choices.iter().position(|choice| choice == &current).unwrap_or(0);
    let next = &choices[(index + 1) % choices.len()];
    state.tdp.set_platform_profile(next);
    refresh_platform_profile(state);
}

fn adjust_tdp(state: &Rc<QamPageState>, delta: i32) {
    let Some(tdp) = state.tdp.state() else { return };
    let requested = (tdp.watts as i32 + delta).clamp(tdp.min_watts as i32, tdp.max_watts as i32) as u32;
    state.tdp.set_watts(requested);
    state
        .tdp_level_label
        .set_text(&fmt(&gettext("{watts}W"), &[("watts", &requested)]));
    state.tdp_down_button.set_sensitive(requested > tdp.min_watts);
    state.tdp_up_button.set_sensitive(requested < tdp.max_watts);
}

pub fn focus_default(state: &Rc<QamPageState>) {
    select_tab(state, 0);
    state.tab_buttons[0].grab_focus();
}

pub fn handle_button(state: &Rc<QamPageState>, root_window: &gtk::Window, button: PadButton) -> QamAction {
    match button {
        PadButton::Up => {
            state.root.child_focus(gtk::DirectionType::Up);
        }
        PadButton::Down => {
            state.root.child_focus(gtk::DirectionType::Down);
        }
        PadButton::Left => {
            state.root.child_focus(gtk::DirectionType::Left);
        }
        PadButton::Right => {
            state.root.child_focus(gtk::DirectionType::Right);
        }
        PadButton::L1 => step_tab(state, -1),
        PadButton::R1 => step_tab(state, 1),
        PadButton::A => {
            if let Some(focus) = gtk::prelude::GtkWindowExt::focus(root_window) {
                // Not focus.activate() - see settings_ui.rs's identical
                // PadButton::A handling for why gtk_widget_activate() is
                // a no-op for buttons on this GTK version.
                if let Some(button) = focus.downcast_ref::<gtk::Button>() {
                    button.emit_clicked();
                }
            }
        }
        // A single press always closes - no tile-row-vs-content distinction
        // to back out of first the way Settings has, since this page is
        // meant for a quick glance back at the game, not a page you linger
        // in the way Settings's own multi-level B handling assumes.
        PadButton::B => return QamAction::RequestClose,
        _ => {}
    }

    QamAction::Handled
}

fn build_toggle_row(label: &str) -> gtk::Button {
    let button = gtk::Button::with_label(label);
    button.add_css_class("settings-option-row");
    button
}

fn build_stepped_row(title: &str, down_tooltip: &str, up_tooltip: &str) -> (gtk::Widget, gtk::Label, gtk::Button, gtk::Button) {
    let row = gtk::Box::new(gtk::Orientation::Vertical, 6);

    let title_label = gtk::Label::new(Some(title));
    title_label.add_css_class("settings-option-description");
    title_label.set_halign(gtk::Align::Start);
    row.append(&title_label);

    let controls = gtk::Box::new(gtk::Orientation::Horizontal, 10);
    let down_button = build_volume_step_button("value-decrease-symbolic", down_tooltip);
    let level_label = gtk::Label::new(Some(""));
    level_label.add_css_class("qam-level-label");
    level_label.set_hexpand(true);
    level_label.set_halign(gtk::Align::Center);
    let up_button = build_volume_step_button("value-increase-symbolic", up_tooltip);
    controls.append(&down_button);
    controls.append(&level_label);
    controls.append(&up_button);
    row.append(&controls);

    (row.into(), level_label, down_button, up_button)
}

pub fn build_qam_page(hud: Rc<Hud>) -> Rc<QamPageState> {
    let root = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    root.add_css_class("qam-root");

    // The dimmed spacer that lets the running game show through on the
    // left - see this module's doc comment.
    let scrim = gtk::Box::new(gtk::Orientation::Vertical, 0);
    scrim.add_css_class("qam-scrim");
    scrim.set_hexpand(true);
    scrim.set_vexpand(true);
    scrim.set_can_focus(false);
    root.append(&scrim);

    let panel = gtk::Box::new(gtk::Orientation::Vertical, 0);
    panel.add_css_class("qam-panel");
    panel.set_vexpand(true);
    panel.set_size_request(PANEL_WIDTH, -1);

    let tab_row = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    tab_row.add_css_class("qam-tab-row");
    let mut tab_buttons = Vec::new();
    for name in TABS {
        let button = gtk::Button::with_label(&gettext(name));
        button.add_css_class("qam-tab-button");
        button.set_hexpand(true);
        tab_row.append(&button);
        tab_buttons.push(button);
    }
    panel.append(&tab_row);

    let content = gtk::Stack::new();
    content.set_vexpand(true);
    content.set_transition_type(gtk::StackTransitionType::Crossfade);

    // ---- Quick Settings tab ----
    let quick_page = gtk::Box::new(gtk::Orientation::Vertical, 18);
    quick_page.add_css_class("qam-tab-page");

    let (brightness_row, brightness_label, brightness_down, brightness_up) =
        build_stepped_row(&gettext("Brightness"), &gettext("Brightness Down"), &gettext("Brightness Up"));
    quick_page.append(&brightness_row);

    let (volume_row, volume_label, volume_down, volume_up) =
        build_stepped_row(&gettext("Volume"), &gettext("Volume Down"), &gettext("Volume Up"));
    quick_page.append(&volume_row);

    let output_title = gtk::Label::new(Some(&gettext("Output")));
    output_title.add_css_class("settings-option-description");
    output_title.set_halign(gtk::Align::Start);
    quick_page.append(&output_title);
    let output_button = gtk::Button::new();
    let output_label = gtk::Label::new(Some(""));
    output_button.set_child(Some(&output_label));
    output_button.add_css_class("settings-option-row");
    quick_page.append(&output_button);

    let hud_quick_button = build_toggle_row(&gettext("Performance HUD"));
    quick_page.append(&hud_quick_button);

    let wifi_button = build_toggle_row(&gettext("Wi-Fi"));
    quick_page.append(&wifi_button);

    let bt_button = build_toggle_row(&gettext("Bluetooth"));
    quick_page.append(&bt_button);

    let airplane_button = build_toggle_row(&gettext("Airplane Mode"));
    quick_page.append(&airplane_button);

    content.add_named(&quick_page, Some("quick"));

    // ---- Performance tab ----
    let perf_page = gtk::Box::new(gtk::Orientation::Vertical, 18);
    perf_page.add_css_class("qam-tab-page");

    let (tdp_row, tdp_level_label, tdp_down, tdp_up) =
        build_stepped_row(&gettext("TDP Limit"), &gettext("TDP Down"), &gettext("TDP Up"));
    perf_page.append(&tdp_row);

    let gpu_button = build_toggle_row(&gettext("GPU Clock"));
    perf_page.append(&gpu_button);

    let platform_profile_button = build_toggle_row(&gettext("Power Profile"));
    perf_page.append(&platform_profile_button);

    let hud_toggle_button = build_toggle_row(&gettext("HUD Level"));
    perf_page.append(&hud_toggle_button);

    let corner_title = gtk::Label::new(Some(&gettext("HUD Position")));
    corner_title.add_css_class("settings-option-description");
    corner_title.set_halign(gtk::Align::Start);
    perf_page.append(&corner_title);

    let corner_grid = gtk::Box::new(gtk::Orientation::Vertical, 6);
    let mut corner_buttons = Vec::new();
    for corner in Corner::ALL {
        let button = gtk::Button::with_label(&translated_corner_label(corner));
        button.add_css_class("settings-option-row");
        corner_grid.append(&button);
        corner_buttons.push(button);
    }
    perf_page.append(&corner_grid);

    content.add_named(&perf_page, Some("performance"));

    // ---- System tab ----
    // UI_UX_POLISH_PLAN.md §3's "Notifications & System State" - the
    // status-line subset of that: current battery/controller/thermal
    // state, read fresh each time the QAM opens (see on_show()'s own
    // "refresh on open, not on a poll timer" doc comment). Live toast-
    // style notifications (a download finishing, a controller pairing
    // mid-session) would need a queue/timer architecture this page does
    // not have yet - out of scope here, this is the "state" half only.
    let system_page = gtk::Box::new(gtk::Orientation::Vertical, 18);
    system_page.add_css_class("qam-tab-page");

    let battery_title = gtk::Label::new(Some(&gettext("Battery")));
    battery_title.add_css_class("settings-option-description");
    battery_title.set_halign(gtk::Align::Start);
    system_page.append(&battery_title);
    let battery_label = gtk::Label::new(Some(""));
    battery_label.set_halign(gtk::Align::Start);
    battery_label.add_css_class("qam-level-label");
    system_page.append(&battery_label);

    let controller_title = gtk::Label::new(Some(&gettext("Controller")));
    controller_title.add_css_class("settings-option-description");
    controller_title.set_halign(gtk::Align::Start);
    system_page.append(&controller_title);
    let controller_label = gtk::Label::new(Some(""));
    controller_label.set_halign(gtk::Align::Start);
    controller_label.add_css_class("qam-level-label");
    system_page.append(&controller_label);

    let thermal_title = gtk::Label::new(Some(&gettext("Thermal")));
    thermal_title.add_css_class("settings-option-description");
    thermal_title.set_halign(gtk::Align::Start);
    system_page.append(&thermal_title);
    let thermal_label = gtk::Label::new(Some(""));
    thermal_label.set_halign(gtk::Align::Start);
    thermal_label.add_css_class("qam-level-label");
    system_page.append(&thermal_label);

    content.add_named(&system_page, Some("system"));

    panel.append(&content);

    let kind = PadKind::fallback(); // relabeled by main.rs's refresh_hint_glyphs() once a real controller is known
    let hints = [
        (PadButton::L1, pgettext("hint bar", "Prev tab")),
        (PadButton::R1, pgettext("hint bar", "Next tab")),
        (PadButton::A, pgettext("hint bar", "Select")),
        (PadButton::B, pgettext("hint bar", "Close")),
    ];
    let hint_bar = build_hint_bar(&kind, &hints);
    // build_hint_bar()'s 28px inter-hint spacing is tuned for the
    // full-width Home/Switcher/Settings bar it was designed for - too
    // wide for four hints in this panel's 360px width (see PANEL_WIDTH),
    // and not reachable from CSS (GtkBox spacing is a widget property,
    // not a style one).
    if let Some(bar_box) = hint_bar.widget.downcast_ref::<gtk::Box>() {
        bar_box.set_spacing(10);
    }
    panel.append(&hint_bar.widget);

    root.append(&panel);

    let (nm, _nm_events) = NetworkManagerClient::new();
    let (bt, _bt_events) = BluetoothManagerClient::new();

    let hud_settings = gp_shell::gamepad_settings::settings();
    let initial_level = hud::current_level(&hud);
    let last_active_hud_level = Cell::new(if initial_level != hud::HudLevel::Off {
        initial_level
    } else {
        hud::HudLevel::Simple
    });

    let state = Rc::new(QamPageState {
        root: root.into(),
        content,
        tab_buttons,
        hint_glyphs: hint_bar.glyphs,
        hud,
        hud_settings,
        hud_quick_button,
        hud_toggle_button,
        last_active_hud_level,
        tdp: TdpManagerClient::new(),
        tdp_level_label,
        tdp_down_button: tdp_down,
        tdp_up_button: tdp_up,
        gpu_button,
        platform_profile_button,
        corner_buttons,
        brightness_label,
        volume_label,
        nm,
        wifi_button,
        bt,
        bt_button,
        output_label,
        output_button,
        airplane_button,
        battery_label,
        controller_label,
        thermal_label,
    });

    select_tab(&state, 0);

    for (index, button) in state.tab_buttons.iter().enumerate() {
        let state = state.clone();
        button.connect_clicked(move |_| select_tab(&state, index));
    }

    {
        let state = state.clone();
        brightness_down.connect_clicked(move |_| {
            backlight_manager::adjust(-10);
            refresh_brightness(&state);
        });
    }
    {
        let state = state.clone();
        brightness_up.connect_clicked(move |_| {
            backlight_manager::adjust(10);
            refresh_brightness(&state);
        });
    }
    {
        let state = state.clone();
        volume_down.connect_clicked(move |_| {
            volume_manager::adjust(-5);
            refresh_volume(&state);
        });
    }
    {
        let state = state.clone();
        volume_up.connect_clicked(move |_| {
            volume_manager::adjust(5);
            refresh_volume(&state);
        });
    }
    {
        let wifi_button = state.wifi_button.clone();
        let state = state.clone();
        wifi_button.connect_clicked(move |_| {
            state.nm.set_wireless_enabled(!state.nm.wireless_enabled());
            refresh_wifi(&state);
            refresh_airplane(&state);
        });
    }
    {
        let bt_button = state.bt_button.clone();
        let state = state.clone();
        bt_button.connect_clicked(move |_| {
            state.bt.set_powered(!state.bt.powered());
            refresh_bluetooth(&state);
            refresh_airplane(&state);
        });
    }
    {
        let output_button = state.output_button.clone();
        let state = state.clone();
        output_button.connect_clicked(move |_| {
            cycle_output(&state);
        });
    }
    {
        let airplane_button = state.airplane_button.clone();
        let state = state.clone();
        airplane_button.connect_clicked(move |_| {
            toggle_airplane_mode(&state);
        });
    }
    {
        let hud_quick_button = state.hud_quick_button.clone();
        let state = state.clone();
        hud_quick_button.connect_clicked(move |_| {
            let current = hud::current_level(&state.hud);
            let target = if current == hud::HudLevel::Off {
                let last = state.last_active_hud_level.get();
                if last == hud::HudLevel::Off {
                    hud::HudLevel::Simple
                } else {
                    last
                }
            } else {
                state.last_active_hud_level.set(current);
                hud::HudLevel::Off
            };
            hud::set_level(&state.hud, target);
            refresh_hud(&state);
        });
    }
    {
        let hud_toggle_button = state.hud_toggle_button.clone();
        let state = state.clone();
        hud_toggle_button.connect_clicked(move |_| {
            hud::cycle_level(&state.hud);
            let new_level = hud::current_level(&state.hud);
            if new_level != hud::HudLevel::Off {
                state.last_active_hud_level.set(new_level);
            }
            refresh_hud(&state);
        });
    }
    for (corner, button) in Corner::ALL.into_iter().zip(state.corner_buttons.clone()) {
        let state = state.clone();
        button.connect_clicked(move |_| {
            if let Some(settings) = &state.hud_settings {
                gp_shell::gamepad_settings::logged(settings.set_string("hud-corner", corner.nick()));
            }
            refresh_hud(&state);
        });
    }
    if let Some(settings) = &state.hud_settings {
        let state_for_level = state.clone();
        settings.connect_changed(Some("hud-level"), move |settings, _key| {
            let level = hud::HudLevel::from_nick(&settings.string("hud-level"));
            if level != hud::HudLevel::Off {
                state_for_level.last_active_hud_level.set(level);
            }
            refresh_hud(&state_for_level);
        });

        let state_for_corner = state.clone();
        settings.connect_changed(Some("hud-corner"), move |_settings, _key| {
            refresh_hud(&state_for_corner);
        });
    }
    {
        let tdp_down = state.tdp_down_button.clone();
        let state = state.clone();
        tdp_down.connect_clicked(move |_| adjust_tdp(&state, -(TDP_STEP_WATTS as i32)));
    }
    {
        let tdp_up = state.tdp_up_button.clone();
        let state = state.clone();
        tdp_up.connect_clicked(move |_| adjust_tdp(&state, TDP_STEP_WATTS as i32));
    }
    {
        let gpu_button = state.gpu_button.clone();
        let state = state.clone();
        gpu_button.connect_clicked(move |_| cycle_gpu_profile(&state));
    }
    {
        let platform_profile_button = state.platform_profile_button.clone();
        let state = state.clone();
        platform_profile_button.connect_clicked(move |_| cycle_platform_profile(&state));
    }

    on_show(&state);

    state
}
