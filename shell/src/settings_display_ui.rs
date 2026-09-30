// Gamepad Shell - Settings: Display page (GTK widget)
//
// Two independent pickers, built on gp_shell::settings_display:
//
// - Display Scale: a fixed 100/150/175/200% picker that persists the
//   shell's own client-side CSS scale (persist_ui_scale()) and applies
//   it immediately, no restart. It never touches the compositor's own
//   output scale or goes through "display-select"/select_layout() - see
//   settings_display::SCALE_PRESETS' doc comment for why: the compositor
//   scale is pinned to native/1 so fullscreen games stay eligible for
//   Mir's compositor bypass optimization.
//
// - Resolution & Layout: lists the named display layouts the compositor's
//   own display-config file offers and applies a choice via a
//   "display-select" control-socket message plus a reboot - see the
//   display-layout-decision memory for why a reboot, not just a restart,
//   is required for a layout change to actually take effect on real
//   hardware.
//
// Unlike every other settings page, this one's data does not come from a
// D-Bus client of its own - it comes from the compositor, over the same
// `gp_shell::ipc` control-socket connection everything else in this
// process already shares. `ipc::spawn()` hands back exactly one
// `mpsc::Receiver<String>`, already fully consumed by main.rs's
// `wire_channels`/`handle_ipc_command`, so this module cannot subscribe
// a second time. Instead, `build_display_settings_page()` returns its
// `Rc<DisplayPageState>` alongside the widget; main.rs stores it and
// forwards any "display-layouts "/"display-current "-prefixed command it
// sees to `handle_ipc_command()` below, replicating "every listener sees
// every command" through explicit fan-out rather than a broadcast
// channel.
//
// Copyright (C) 2026 Canonical Ltd.
// SPDX-License-Identifier: GPL-3.0-or-later

use std::cell::RefCell;
use std::rc::Rc;

use gtk4 as gtk;
use gtk::prelude::*;

use gp_shell::i18n::gettext;
use gp_shell::ipc::IpcHandle;
use gp_shell::settings_display::{current_ui_scale, layout_description, layout_label, persist_choice, persist_ui_scale, SCALE_PRESETS};
use gp_shell::style::reload_style;

pub struct DisplayPageState {
    ipc: IpcHandle,

    status_label: gtk::Label,
    hint_label: gtk::Widget,
    option_list: gtk::FlowBox,
    apply_button: gtk::Button,
    scale_list: gtk::FlowBox,

    option_rows: RefCell<Vec<(String, gtk::Widget)>>,
    current_layout: RefCell<Option<String>>,
    selected_layout: RefCell<Option<String>>,
    scale_rows: RefCell<Vec<(String, gtk::Widget)>>,
    current_scale: RefCell<Option<String>>,
}

/// The selected choice if one is pending, otherwise whatever the
/// compositor last reported as current.
fn update_selection_marker(state: &Rc<DisplayPageState>) {
    let marker = state.selected_layout.borrow().clone().or_else(|| state.current_layout.borrow().clone());

    for (name, row) in state.option_rows.borrow().iter() {
        if Some(name.as_str()) == marker.as_deref() {
            row.add_css_class("current");
        } else {
            row.remove_css_class("current");
        }
    }
}

/// Only visible once a choice differs from what is actually running.
fn update_apply_button(state: &Rc<DisplayPageState>) {
    let selected = state.selected_layout.borrow().clone();
    let current = state.current_layout.borrow().clone();
    state.apply_button.set_visible(selected.is_some() && selected != current);
}

/// Sends the choice to the compositor, persists it for next boot, and
/// updates the UI optimistically rather than waiting on a
/// "display-current" round trip.
fn on_option_clicked(state: &Rc<DisplayPageState>, name: &str) {
    state.ipc.send(format!("display-select {name}"));
    if let Err(error) = persist_choice(name) {
        tracing::warn!(%error, name, "could not persist display layout choice");
    }
    *state.selected_layout.borrow_mut() = Some(name.to_string());
    update_selection_marker(state);
    update_apply_button(state);
}

/// The selected scale tile - always exactly what the live config file
/// reports, since a scale change applies immediately (see
/// on_scale_clicked()) rather than going through a pending/current split
/// like the layout picker above.
fn update_scale_marker(state: &Rc<DisplayPageState>) {
    let current = state.current_scale.borrow().clone();
    for (value, row) in state.scale_rows.borrow().iter() {
        if Some(value.as_str()) == current.as_deref() {
            row.add_css_class("current");
        } else {
            row.remove_css_class("current");
        }
    }
}

/// Persists the shell's own CSS scale and re-applies style.css
/// immediately - no control-socket message, no restart, and no effect on
/// the compositor's own output scale (which stays pinned to native/1 for
/// MIR_SERVER_BYPASS - see settings_display::SCALE_PRESETS' doc comment).
fn on_scale_clicked(state: &Rc<DisplayPageState>, value: &str) {
    match persist_ui_scale(value) {
        Ok(()) => {
            reload_style();
            *state.current_scale.borrow_mut() = Some(value.to_string());
            update_scale_marker(state);
        }
        Err(error) => {
            tracing::warn!(%error, value, "could not persist display scale");
        }
    }
}

/// Reboots via logind, falling back to a `systemctl reboot` subprocess
/// only if the system bus itself is unreachable. No confirmation dialog -
/// deliberate: this button is only visible after a choice has already
/// been made, so the confirmation already happened at that click.
fn on_apply_clicked() {
    gp_shell::power::reboot();
}

/// A small fixed-choice tile - same shape, and the same
/// "settings-choice-tile" CSS class, as the Performance page's HUD corner
/// picker (settings_perf_ui.rs's build_performance_settings_page()),
/// since both pages are "pick one of a short, known list" pickers rather
/// than an open-ended scrollable list like Network's Wi-Fi networks or
/// Bluetooth's paired devices - those stay plain row lists because that
/// is genuinely what their data is.
fn build_option_row(state: &Rc<DisplayPageState>, name: &str) -> gtk::Widget {
    let button = gtk::Button::new();
    let tile = gtk::Box::new(gtk::Orientation::Vertical, 6);
    let header = gtk::Box::new(gtk::Orientation::Horizontal, 8);

    let title_text = gettext(layout_label(name));
    let title = gtk::Label::new(Some(&title_text));
    title.set_halign(gtk::Align::Start);
    title.set_hexpand(true);
    title.add_css_class("settings-option-title");
    header.append(&title);
    header.append(&gtk::Image::from_icon_name("object-select-symbolic"));
    tile.append(&header);

    if let Some(description) = layout_description(name) {
        let description_text = gettext(description);
        let subtitle = gtk::Label::new(Some(&description_text));
        subtitle.set_halign(gtk::Align::Start);
        subtitle.set_wrap(true);
        subtitle.add_css_class("settings-option-description");
        tile.append(&subtitle);
    }

    button.set_child(Some(&tile));
    button.add_css_class("settings-choice-tile");

    let click_state = state.clone();
    let click_name = name.to_string();
    button.connect_clicked(move |_| on_option_clicked(&click_state, &click_name));

    button.into()
}

/// Same tile shape as build_option_row() above, minus the description
/// line - SCALE_PRESETS is a plain percentage label, it needs no separate
/// subtitle.
fn build_scale_row(state: &Rc<DisplayPageState>, value: &str, label: &str) -> gtk::Widget {
    let button = gtk::Button::new();
    let tile = gtk::Box::new(gtk::Orientation::Vertical, 6);
    let header = gtk::Box::new(gtk::Orientation::Horizontal, 8);

    let title = gtk::Label::new(Some(label));
    title.set_halign(gtk::Align::Start);
    title.set_hexpand(true);
    title.add_css_class("settings-option-title");
    header.append(&title);
    header.append(&gtk::Image::from_icon_name("object-select-symbolic"));
    tile.append(&header);

    button.set_child(Some(&tile));
    button.add_css_class("settings-choice-tile");

    let click_state = state.clone();
    let click_value = value.to_string();
    button.connect_clicked(move |_| on_scale_clicked(&click_state, &click_value));

    button.into()
}

fn rebuild_options(state: &Rc<DisplayPageState>, names: &[String]) {
    while let Some(child) = state.option_list.first_child() {
        state.option_list.remove(&child);
    }

    let visible_names: Vec<&String> = names.iter().filter(|name| !name.is_empty()).collect();
    // Same reasoning as main.rs's rebuild_app_grid(): cap columns to the
    // real count so a short list centres instead of left-packing into
    // part of a row sized for more.
    let columns = (visible_names.len() as i32).clamp(1, 3);
    state.option_list.set_min_children_per_line(columns as u32);
    state.option_list.set_max_children_per_line(columns as u32);

    let mut rows = Vec::new();
    for name in visible_names {
        let row = build_option_row(state, name);
        state.option_list.append(&row);
        // FlowBox wraps each child in its own focusable FlowBoxChild - the
        // button itself is the intended focus target, so undo that the
        // same way main.rs's build_app_grid() does for its cards.
        if let Some(wrapper) = row.parent() {
            wrapper.set_focusable(false);
        }
        rows.push((name.clone(), row));
    }

    state.status_label.set_visible(rows.is_empty());
    state.hint_label.set_visible(!rows.is_empty());
    *state.option_rows.borrow_mut() = rows;

    update_selection_marker(state);
    update_apply_button(state);
}

/// Dispatches the two message prefixes this page cares about. See the
/// module doc comment for why main.rs calls this explicitly rather than
/// this module subscribing on its own.
pub fn handle_ipc_command(state: &Rc<DisplayPageState>, command: &str) {
    if let Some(rest) = command.strip_prefix("display-layouts ") {
        let names: Vec<String> = rest.split(',').map(str::to_string).collect();
        rebuild_options(state, &names);
    } else if let Some(rest) = command.strip_prefix("display-current ") {
        *state.current_layout.borrow_mut() = Some(rest.to_string());
        update_selection_marker(state);
        update_apply_button(state);
    }
}

pub fn build_display_settings_page(ipc: IpcHandle) -> (gtk::Widget, Rc<DisplayPageState>) {
    let root = gtk::Box::new(gtk::Orientation::Vertical, 0);
    root.add_css_class("display-page");

    let status_label = gtk::Label::new(Some(&gettext("Waiting for the compositor\u{2026}")));
    status_label.add_css_class("settings-status-label");
    root.append(&status_label);

    let content = gtk::Box::new(gtk::Orientation::Vertical, 14);

    let scale_title = gtk::Label::new(Some(&gettext("Display Scale")));
    scale_title.add_css_class("settings-section-title");
    scale_title.set_halign(gtk::Align::Start);
    content.append(&scale_title);

    let scale_hint = gtk::Label::new(Some(&gettext("Applies immediately.")));
    scale_hint.add_css_class("settings-option-description");
    scale_hint.set_halign(gtk::Align::Start);
    content.append(&scale_hint);

    let scale_list = gtk::FlowBox::new();
    scale_list.set_selection_mode(gtk::SelectionMode::None);
    scale_list.set_homogeneous(true);
    scale_list.set_row_spacing(14);
    scale_list.set_column_spacing(14);
    scale_list.set_halign(gtk::Align::Center);
    // No set_min_children_per_line() - pinning it would force an overflow
    // past the window edge at higher scale instead of wrapping to a
    // second row (the same reasoning that used to apply to the settings
    // page's own top tile row, before settings_ui.rs moved that to a
    // scrollable side rail).
    scale_list.set_max_children_per_line(SCALE_PRESETS.len() as u32);
    scale_list.add_css_class("settings-choice-grid");
    content.append(&scale_list);

    let layout_title = gtk::Label::new(Some(&gettext("Resolution & Layout")));
    layout_title.add_css_class("settings-section-title");
    layout_title.set_halign(gtk::Align::Start);
    content.append(&layout_title);

    // There is no live per-output resolution API this shell can reach
    // (see the display-layout-decision memory) - a layout picked here
    // only takes effect after a reboot. Said up front rather than left
    // for someone to discover by picking "Compact" and wondering why
    // nothing changed - the Apply Settings button below does that reboot
    // for you, so there is no need to separately go find Settings > Power.
    let hint_label = gtk::Label::new(Some(&gettext("Changes apply after a restart. \u{201c}Apply Settings\u{201d} below reboots for you.")));
    hint_label.add_css_class("settings-option-description");
    hint_label.set_visible(false);
    content.append(&hint_label);

    let option_list = gtk::FlowBox::new();
    option_list.set_selection_mode(gtk::SelectionMode::None);
    option_list.set_homogeneous(true);
    option_list.set_row_spacing(14);
    option_list.set_column_spacing(14);
    option_list.set_halign(gtk::Align::Center);
    option_list.add_css_class("settings-choice-grid");
    content.append(&option_list);

    // Hidden until the selection actually differs from what is running -
    // see update_apply_button().
    let apply_button = gtk::Button::with_label(&gettext("Apply Settings"));
    apply_button.add_css_class("settings-apply-button");
    apply_button.set_tooltip_text(Some(&gettext("Reboots now so the new display setting takes effect")));
    apply_button.set_visible(false);
    content.append(&apply_button);

    let scroller = gtk::ScrolledWindow::new();
    scroller.set_policy(gtk::PolicyType::Never, gtk::PolicyType::Automatic);
    scroller.set_child(Some(&content));
    scroller.set_vexpand(true);
    root.append(&scroller);

    let state = Rc::new(DisplayPageState {
        ipc,
        status_label,
        hint_label: hint_label.into(),
        option_list,
        apply_button,
        scale_list,
        option_rows: RefCell::new(Vec::new()),
        current_layout: RefCell::new(None),
        selected_layout: RefCell::new(None),
        scale_rows: RefCell::new(Vec::new()),
        // Unlike the layout picker's current_layout (only known once the
        // compositor reports it over IPC), the shell's own CSS scale is
        // never in doubt - it is just whatever is on disk.
        current_scale: RefCell::new(Some(current_ui_scale())),
    });

    // Fixed, compile-time list - unlike the layout picker above, this
    // never needs rebuilding from an IPC response.
    let mut scale_rows = Vec::new();
    for (value, label) in SCALE_PRESETS {
        let row = build_scale_row(&state, value, label);
        state.scale_list.append(&row);
        if let Some(wrapper) = row.parent() {
            wrapper.set_focusable(false);
        }
        scale_rows.push((value.to_string(), row));
    }
    *state.scale_rows.borrow_mut() = scale_rows;
    update_scale_marker(&state);

    state.apply_button.connect_clicked(|_| on_apply_clicked());

    // Re-queries every time the page is shown, same reasoning as the
    // Network/Bluetooth pages' own re-query-on-map.
    {
        let state = state.clone();
        root.connect_map(move |_| state.ipc.send("display-list"));
    }

    (root.into(), state)
}
