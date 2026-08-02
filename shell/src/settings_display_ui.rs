// Ubuntu Handheld Shell - Settings: Display page (GTK widget)
//
// Direct port of shell/hh-settings-display.c: lists the named display
// layouts the compositor's own display-config file offers (see
// hh_shell::settings_display for the label/description/persisted-choice
// logic) and applies a choice via a "display-select" control-socket
// message plus a reboot - see the display-layout-decision memory for why a
// reboot, not just a restart, is required for a layout change to actually
// take effect on real hardware.
//
// Unlike every other settings page, this one's data does not come from a
// D-Bus client of its own - it comes from the compositor, over the same
// `hh_shell::ipc` control-socket connection everything else in this
// process already shares. In the C version, hh-settings-display.c
// subscribes directly to `HhIpc`'s "command" GObject signal, which
// supports any number of independent listeners. The Rust `ipc::spawn()`
// hands back exactly one `mpsc::Receiver<String>`, already fully consumed
// by main.rs's `wire_channels`/`handle_ipc_command` - so this module
// cannot subscribe a second time the way the C version does. Instead,
// `build_display_settings_page()` returns its `Rc<DisplayPageState>`
// alongside the widget; main.rs stores it and forwards any
// "display-layouts "/"display-current "-prefixed command it sees to
// `handle_ipc_command()` below, replicating "every listener sees every
// command" through explicit fan-out rather than a broadcast channel.
//
// Copyright (C) 2026 Canonical Ltd.
// SPDX-License-Identifier: GPL-3.0-or-later

use std::cell::RefCell;
use std::rc::Rc;

use gio::prelude::*;
use gtk4 as gtk;
use gtk::prelude::*;

use hh_shell::ipc::IpcHandle;
use hh_shell::settings_display::{layout_description, layout_label, persist_choice};

pub struct DisplayPageState {
    ipc: IpcHandle,

    status_label: gtk::Label,
    hint_label: gtk::Widget,
    option_list: gtk::Box,
    apply_button: gtk::Button,

    option_rows: RefCell<Vec<(String, gtk::Widget)>>,
    current_layout: RefCell<Option<String>>,
    selected_layout: RefCell<Option<String>>,
}

/// Direct port of update_selection_marker(): the selected choice if one is
/// pending, otherwise whatever the compositor last reported as current.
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

/// Direct port of update_apply_button(): only visible once a choice
/// differs from what is actually running.
fn update_apply_button(state: &Rc<DisplayPageState>) {
    let selected = state.selected_layout.borrow().clone();
    let current = state.current_layout.borrow().clone();
    state.apply_button.set_visible(selected.is_some() && selected != current);
}

/// Direct port of on_option_clicked(): sends the choice to the compositor,
/// persists it for next boot, and updates the UI optimistically rather
/// than waiting on a "display-current" round trip.
fn on_option_clicked(state: &Rc<DisplayPageState>, name: &str) {
    state.ipc.send(format!("display-select {name}"));
    if let Err(error) = persist_choice(name) {
        tracing::warn!(%error, name, "could not persist display layout choice");
    }
    *state.selected_layout.borrow_mut() = Some(name.to_string());
    update_selection_marker(state);
    update_apply_button(state);
}

/// Direct port of on_apply_clicked(): reboots via logind, falling back to
/// a `systemctl reboot` subprocess only if the system bus itself is
/// unreachable. No confirmation dialog - deliberate, matching the C
/// version's comment: this button is only visible after a choice has
/// already been made, so the confirmation already happened at that click.
fn on_apply_clicked() {
    match gio::bus_get_sync(gio::BusType::System, gio::Cancellable::NONE) {
        Ok(connection) => {
            connection.call(
                Some("org.freedesktop.login1"),
                "/org/freedesktop/login1",
                "org.freedesktop.login1.Manager",
                "Reboot",
                Some(&(true,).to_variant()),
                None,
                gio::DBusCallFlags::NONE,
                -1,
                gio::Cancellable::NONE,
                |result| {
                    if let Err(error) = result {
                        tracing::warn!(%error, "logind reboot request failed");
                    }
                },
            );
        }
        Err(error) => {
            tracing::debug!(%error, "system bus unreachable, falling back to systemctl reboot");
            if let Err(error) = std::process::Command::new("systemctl").arg("reboot").spawn() {
                tracing::warn!(%error, "systemctl reboot fallback failed");
            }
        }
    }
}

fn build_option_row(state: &Rc<DisplayPageState>, name: &str) -> gtk::Widget {
    let button = gtk::Button::new();
    let row = gtk::Box::new(gtk::Orientation::Horizontal, 14);
    let labels = gtk::Box::new(gtk::Orientation::Vertical, 2);

    let title = gtk::Label::new(Some(layout_label(name)));
    title.set_halign(gtk::Align::Start);
    title.add_css_class("settings-option-title");
    labels.append(&title);

    if let Some(description) = layout_description(name) {
        let subtitle = gtk::Label::new(Some(description));
        subtitle.set_halign(gtk::Align::Start);
        subtitle.add_css_class("settings-option-description");
        labels.append(&subtitle);
    }

    labels.set_hexpand(true);
    row.append(&labels);
    row.append(&gtk::Image::from_icon_name("object-select-symbolic"));

    button.set_child(Some(&row));
    button.add_css_class("settings-option-row");
    button.set_halign(gtk::Align::Fill);

    let click_state = state.clone();
    let click_name = name.to_string();
    button.connect_clicked(move |_| on_option_clicked(&click_state, &click_name));

    button.into()
}

/// Direct port of rebuild_options().
fn rebuild_options(state: &Rc<DisplayPageState>, names: &[String]) {
    while let Some(child) = state.option_list.first_child() {
        state.option_list.remove(&child);
    }

    let mut rows = Vec::new();
    for name in names {
        if name.is_empty() {
            continue;
        }
        let row = build_option_row(state, name);
        state.option_list.append(&row);
        rows.push((name.clone(), row));
    }

    state.status_label.set_visible(rows.is_empty());
    state.hint_label.set_visible(!rows.is_empty());
    *state.option_rows.borrow_mut() = rows;

    update_selection_marker(state);
    update_apply_button(state);
}

/// Direct port of on_ipc_command(): dispatches the two message prefixes
/// this page cares about. See the module doc comment for why main.rs calls
/// this explicitly rather than this module subscribing on its own.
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

    let status_label = gtk::Label::new(Some("Waiting for the compositor\u{2026}"));
    status_label.add_css_class("settings-status-label");
    root.append(&status_label);

    let content = gtk::Box::new(gtk::Orientation::Vertical, 14);

    // There is no live per-output resolution/scale API this shell can
    // reach (see the display-layout-decision memory) - a layout picked
    // here only takes effect after a reboot. Said up front rather than
    // left for someone to discover by picking "Compact" and wondering why
    // nothing changed - the Apply Settings button below does that reboot
    // for you, so there is no need to separately go find Settings > Power.
    let hint_label = gtk::Label::new(Some("Changes apply after a restart. \u{201c}Apply Settings\u{201d} below reboots for you."));
    hint_label.add_css_class("settings-option-description");
    hint_label.set_visible(false);
    content.append(&hint_label);

    let option_list = gtk::Box::new(gtk::Orientation::Vertical, 10);
    content.append(&option_list);

    // Hidden until the selection actually differs from what is running -
    // see update_apply_button().
    let apply_button = gtk::Button::with_label("Apply Settings");
    apply_button.add_css_class("settings-apply-button");
    apply_button.set_tooltip_text(Some("Reboots now so the new display setting takes effect"));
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
        option_rows: RefCell::new(Vec::new()),
        current_layout: RefCell::new(None),
        selected_layout: RefCell::new(None),
    });

    state.apply_button.connect_clicked(|_| on_apply_clicked());

    // Direct port of on_page_mapped(): re-queries every time the page is
    // shown, same reasoning as the Network/Bluetooth pages' own
    // re-query-on-map.
    {
        let state = state.clone();
        root.connect_map(move |_| state.ipc.send("display-list"));
    }

    (root.into(), state)
}
