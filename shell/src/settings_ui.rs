// Gamepad Shell - integrated Settings page (GTK widget)
//
// A sidebar of categories plus a content pane, laid out and navigated the
// same way as the rest of the shell - focus is GTK focus, moved with
// `child_focus()` so the horizontal sidebar/content split gives
// left/right for free, and the sidebar buttons are picked up by main.rs's
// existing focus-highlight mechanism (the "settings-row" CSS class).
//
// Wires together the five settings pages built by the sibling
// settings_*_ui modules and routes gamepad input to whichever one is
// showing - including forwarding to that page's own embedded OSK, via the
// small `NetworkOskHandle`/`TimeOskHandle` types those two pages return
// (see their module doc comments for why a page-owned OSK cannot just be
// looked up generically).
//
// Copyright (C) 2026 Canonical Ltd.
// SPDX-License-Identifier: GPL-3.0-or-later

use std::rc::Rc;

use gtk4 as gtk;
use gtk::prelude::*;

use gp_shell::gamepad::PadButton;
use gp_shell::ipc::IpcHandle;

use gp_shell::settings_bluetooth_ui::BluetoothOskHandle;
use gp_shell::settings_display_ui::DisplayPageState;
use gp_shell::settings_network_ui::NetworkOskHandle;
use gp_shell::settings_perf_ui::PerfPageState;
use gp_shell::settings_time_ui::TimeOskHandle;
use gp_shell::{
    settings_about_ui, settings_bluetooth_ui, settings_display_ui, settings_network_ui, settings_perf_ui, settings_time_ui,
};

struct Category {
    name: &'static str,
    label: &'static str,
    icon: &'static str,
}

const CATEGORIES: &[Category] = &[
    Category { name: "about", label: "About", icon: "dialog-information-symbolic" },
    Category { name: "network", label: "Network", icon: "network-wireless-symbolic" },
    Category { name: "bluetooth", label: "Bluetooth", icon: "bluetooth-active-symbolic" },
    Category { name: "display", label: "Display", icon: "video-display-symbolic" },
    Category { name: "time", label: "Time", icon: "preferences-system-time-symbolic" },
    Category { name: "performance", label: "Performance", icon: "speedometer-symbolic" },
];

/// A page's embedded OSK, if it has one - see the module doc comment.
/// `None` covers About/Display, which have no text fields.
#[derive(Clone)]
enum PageOsk {
    None,
    Network(NetworkOskHandle),
    Bluetooth(BluetoothOskHandle),
    Time(TimeOskHandle),
}

impl PageOsk {
    fn widget(&self) -> Option<gtk::Widget> {
        match self {
            PageOsk::None => None,
            PageOsk::Network(handle) => Some(handle.widget()),
            PageOsk::Bluetooth(handle) => Some(handle.widget()),
            PageOsk::Time(handle) => Some(handle.widget()),
        }
    }

    fn is_visible(&self) -> bool {
        match self {
            PageOsk::None => false,
            PageOsk::Network(handle) => handle.is_visible(),
            PageOsk::Bluetooth(handle) => handle.is_visible(),
            PageOsk::Time(handle) => handle.is_visible(),
        }
    }

    fn hide(&self) {
        match self {
            PageOsk::None => {}
            PageOsk::Network(handle) => handle.hide(),
            PageOsk::Bluetooth(handle) => handle.hide(),
            PageOsk::Time(handle) => handle.hide(),
        }
    }

    fn backspace(&self) {
        match self {
            PageOsk::None => {}
            PageOsk::Network(handle) => handle.backspace(),
            PageOsk::Bluetooth(handle) => handle.backspace(),
            PageOsk::Time(handle) => handle.backspace(),
        }
    }

    fn toggle_shift(&self) {
        match self {
            PageOsk::None => {}
            PageOsk::Network(handle) => handle.toggle_shift(),
            PageOsk::Bluetooth(handle) => handle.toggle_shift(),
            PageOsk::Time(handle) => handle.toggle_shift(),
        }
    }

    fn show_for_editable(&self, entry: gtk::Editable) {
        match self {
            PageOsk::None => {}
            PageOsk::Network(handle) => handle.show_for_editable(entry),
            PageOsk::Bluetooth(handle) => handle.show_for_editable(entry),
            PageOsk::Time(handle) => handle.show_for_editable(entry),
        }
    }
}

pub struct SettingsPageState {
    root: gtk::Widget,
    content: gtk::Stack,
    category_buttons: Vec<gtk::Button>,
    /// Same order as `CATEGORIES`.
    page_osks: Vec<PageOsk>,
    display: Rc<DisplayPageState>,
    perf: Rc<PerfPageState>,
}

/// What the caller (main.rs) should do after routing a button through
/// this page - `RequestClose` tells main.rs to hide the overlay.
#[derive(PartialEq, Eq)]
pub enum SettingsAction {
    Handled,
    RequestClose,
}

pub fn widget(state: &Rc<SettingsPageState>) -> gtk::Widget {
    state.root.clone()
}

/// Explicit fan-out to the Display and Performance pages' IPC handling -
/// see settings_display_ui.rs's module doc comment for why this cannot
/// just be an independent signal subscription.
pub fn handle_ipc_command(state: &Rc<SettingsPageState>, command: &str) {
    settings_display_ui::handle_ipc_command(&state.display, command);
    settings_perf_ui::handle_ipc_command(&state.perf, command);
}

fn select_category(state: &Rc<SettingsPageState>, index: usize) {
    state.content.set_visible_child_name(CATEGORIES[index].name);
}

fn current_category_index(state: &Rc<SettingsPageState>) -> usize {
    let visible = state.content.visible_child_name();
    CATEGORIES.iter().position(|category| Some(category.name) == visible.as_deref()).unwrap_or(0)
}

pub fn focus_default(state: &Rc<SettingsPageState>) {
    select_category(state, 0);
    state.category_buttons[0].grab_focus();
}

pub fn handle_button(state: &Rc<SettingsPageState>, root_window: &gtk::Window, button: PadButton) -> SettingsAction {
    let osk = state.page_osks[current_category_index(state)].clone();

    if osk.is_visible() {
        match button {
            PadButton::Up => {
                if let Some(widget) = osk.widget() {
                    widget.child_focus(gtk::DirectionType::Up);
                }
            }
            PadButton::Down => {
                if let Some(widget) = osk.widget() {
                    widget.child_focus(gtk::DirectionType::Down);
                }
            }
            PadButton::Left => {
                if let Some(widget) = osk.widget() {
                    widget.child_focus(gtk::DirectionType::Left);
                }
            }
            PadButton::Right => {
                if let Some(widget) = osk.widget() {
                    widget.child_focus(gtk::DirectionType::Right);
                }
            }
            PadButton::A => {
                if let Some(focus) = gtk::prelude::GtkWindowExt::focus(root_window) {
                    focus.activate();
                }
            }
            PadButton::B => osk.hide(),
            PadButton::X => osk.backspace(),
            PadButton::Y => osk.toggle_shift(),
            _ => {}
        }
        return SettingsAction::Handled;
    }

    let focus = gtk::prelude::GtkWindowExt::focus(root_window);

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
        PadButton::A => {
            if let Some(focus) = focus {
                if let Ok(editable) = focus.clone().downcast::<gtk::Editable>() {
                    osk.show_for_editable(editable);
                } else if focus.is::<gtk::Button>() {
                    focus.activate();
                }
            }
        }
        PadButton::B => {
            let in_content = focus.as_ref().is_some_and(|focus| focus.is_ancestor(&state.content));
            if in_content {
                let index = current_category_index(state);
                state.category_buttons[index].grab_focus();
            } else {
                return SettingsAction::RequestClose;
            }
        }
        _ => {}
    }

    SettingsAction::Handled
}

fn build_sidebar(category_buttons: &mut Vec<gtk::Button>) -> gtk::Widget {
    let sidebar = gtk::Box::new(gtk::Orientation::Vertical, 4);
    sidebar.add_css_class("settings-sidebar");

    for category in CATEGORIES {
        let button = gtk::Button::new();
        let row = gtk::Box::new(gtk::Orientation::Horizontal, 14);
        let icon = gtk::Image::from_icon_name(category.icon);
        let label = gtk::Label::new(Some(category.label));

        icon.set_pixel_size(20);
        label.set_halign(gtk::Align::Start);
        row.append(&icon);
        row.append(&label);

        button.set_child(Some(&row));
        button.add_css_class("settings-row");
        button.set_halign(gtk::Align::Fill);

        sidebar.append(&button);
        category_buttons.push(button);
    }

    sidebar.into()
}

pub fn build_settings_page(ipc: IpcHandle) -> Rc<SettingsPageState> {
    let root = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    root.add_css_class("settings-page");

    let mut category_buttons = Vec::new();
    let sidebar = build_sidebar(&mut category_buttons);
    root.append(&sidebar);

    let content = gtk::Stack::new();
    content.add_css_class("settings-content");
    content.set_hexpand(true);
    content.set_transition_type(gtk::StackTransitionType::Crossfade);
    root.append(&content);

    let about_page = settings_about_ui::build_about_settings_page();
    content.add_named(&about_page, Some("about"));

    let (network_page, network_osk) = settings_network_ui::build_network_settings_page();
    content.add_named(&network_page, Some("network"));

    let (bluetooth_page, bluetooth_osk) = settings_bluetooth_ui::build_bluetooth_settings_page();
    content.add_named(&bluetooth_page, Some("bluetooth"));

    let (display_page, display_state) = settings_display_ui::build_display_settings_page(ipc.clone());
    content.add_named(&display_page, Some("display"));

    let (time_page, time_osk) = settings_time_ui::build_time_settings_page();
    content.add_named(&time_page, Some("time"));

    let (perf_page, perf_state) = settings_perf_ui::build_performance_settings_page(ipc);
    content.add_named(&perf_page, Some("performance"));

    let page_osks = vec![
        PageOsk::None, // about
        PageOsk::Network(network_osk),
        PageOsk::Bluetooth(bluetooth_osk),
        PageOsk::None, // display
        PageOsk::Time(time_osk),
        PageOsk::None, // performance
    ];

    for (index, button) in category_buttons.iter().enumerate() {
        let content = content.clone();
        button.connect_clicked(move |_| content.set_visible_child_name(CATEGORIES[index].name));
    }

    Rc::new(SettingsPageState { root: root.into(), content, category_buttons, page_osks, display: display_state, perf: perf_state })
}
