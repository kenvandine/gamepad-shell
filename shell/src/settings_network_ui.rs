// Gamepad Shell - Settings: Network page (GTK widget)
//
// Wi-Fi scan/connect/forget and Ethernet DHCP/static IPv4, backed by
// gp_shell::network_manager. Degrades to an "unavailable" state if
// NetworkManager is not running.
//
// Owns its own on-screen keyboard, embedded inline and hidden until a
// text field (Wi-Fi password, static IP fields) is activated - this page
// never shows or targets it itself; that is the shared gamepad router's
// job (settings_ui.rs), which drives it through the `NetworkOskHandle`
// this module returns alongside the page widget. Unlike main.rs's own
// OSK (which types into another application's surface through
// VkbdClient), this one only ever types into a local GtkEditable, so it
// has no vkbd of its own.
//
// Copyright (C) 2026 Canonical Ltd.
// SPDX-License-Identifier: GPL-3.0-or-later

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use gio::prelude::*;
use gtk4 as gtk;
use gtk::prelude::*;

use gp_shell::network_manager::{AccessPointInfo, DeviceState, NetworkManagerClient, NetworkSnapshot};
use gp_shell::osk::{self, build_osk_grid};
use gp_shell::CHANNEL_POLL;

struct NetworkPageState {
    nm: RefCell<NetworkManagerClient>,

    status_label: gtk::Label,

    wifi_stack: gtk::Stack,
    wifi_filter_entry: gtk::Entry,
    wifi_list: gtk::Box,
    /// The last scan's access points, unfiltered - `wifi_list`'s rows are
    /// rebuilt from this each time `wifi_filter_entry` changes, the same
    /// throwaway-and-rebuild approach as the Time page's timezone filter.
    latest_access_points: RefCell<Vec<AccessPointInfo>>,
    wifi_connect_title: gtk::Label,
    wifi_password_entry: gtk::PasswordEntry,
    /// Which AP `wifi_stack`'s "connect" page targets - path + raw SSID
    /// bytes, since `connect_wifi()` needs both.
    pending_ap: RefCell<Option<(String, Vec<u8>)>>,

    eth_status_label: gtk::Label,
    eth_dhcp_button: gtk::Button,
    eth_static_button: gtk::Button,
    eth_static_box: gtk::Widget,
    eth_address_entry: gtk::Entry,
    eth_prefix_entry: gtk::Entry,
    eth_gateway_entry: gtk::Entry,
    eth_dns_entry: gtk::Entry,

    osk_widget: gtk::Widget,
    osk_first_key: gtk::Widget,
    osk_shift_button: gtk::Button,
    osk_shift_active: Cell<bool>,
    osk_local_entry: RefCell<Option<gtk::Editable>>,
}

/// Handle for the shared settings gamepad router (settings_ui.rs) to
/// drive this page's embedded OSK without needing access to
/// `NetworkPageState`'s private fields.
#[derive(Clone)]
pub struct NetworkOskHandle(Rc<NetworkPageState>);

impl NetworkOskHandle {
    pub fn widget(&self) -> gtk::Widget {
        self.0.osk_widget.clone()
    }

    pub fn is_visible(&self) -> bool {
        self.0.osk_widget.is_visible()
    }

    pub fn reset(&self) {
        set_osk_shift(&self.0, false);
        self.0.osk_first_key.grab_focus();
    }

    pub fn hide(&self) {
        hide_osk(&self.0);
    }

    pub fn backspace(&self) {
        osk_backspace(&self.0);
    }

    pub fn toggle_shift(&self) {
        set_osk_shift(&self.0, !self.0.osk_shift_active.get());
    }

    /// Targets this OSK at `entry`, resets it, and shows it.
    pub fn show_for_editable(&self, entry: gtk::Editable) {
        set_osk_entry(&self.0, Some(entry));
        self.reset();
        self.0.osk_widget.set_visible(true);
    }
}

// --------------------------------------------------------------- osk

/// This page's own OSK hide, not main.rs's.
fn hide_osk(state: &Rc<NetworkPageState>) {
    state.osk_widget.set_visible(false);
    set_osk_entry(state, None);
}

fn set_osk_entry(state: &Rc<NetworkPageState>, entry: Option<gtk::Editable>) {
    *state.osk_local_entry.borrow_mut() = entry;
}

fn set_osk_shift(state: &Rc<NetworkPageState>, active: bool) {
    state.osk_shift_active.set(active);
    if active {
        state.osk_shift_button.add_css_class("active");
    } else {
        state.osk_shift_button.remove_css_class("active");
    }
}

fn osk_backspace(state: &Rc<NetworkPageState>) {
    let borrowed = state.osk_local_entry.borrow();
    let Some(entry) = borrowed.as_ref() else { return };
    let pos = entry.position();
    if pos > 0 {
        entry.delete_text(pos - 1, pos);
    }
}

fn osk_insert(state: &Rc<NetworkPageState>, text: &str) {
    let borrowed = state.osk_local_entry.borrow();
    let Some(entry) = borrowed.as_ref() else { return };
    let mut pos = entry.position();
    entry.insert_text(text, &mut pos);
    entry.set_position(pos);
}

/// This page's OSK never has a vkbd of its own (see the module doc
/// comment).
fn press_osk_key(state: &Rc<NetworkPageState>, kind: osk::KeyKind, ch: char) {
    match kind {
        osk::KeyKind::Shift => set_osk_shift(state, !state.osk_shift_active.get()),
        osk::KeyKind::Backspace => osk_backspace(state),
        osk::KeyKind::Enter => {
            if let Some(entry) = state.osk_local_entry.borrow().as_ref() {
                entry.activate();
            }
        }
        osk::KeyKind::Space => osk_insert(state, " "),
        osk::KeyKind::Close => hide_osk(state),
        osk::KeyKind::Char => {
            let typed = if state.osk_shift_active.get() { ch.to_ascii_uppercase() } else { ch };
            osk_insert(state, &typed.to_string());

            if state.osk_shift_active.get() {
                set_osk_shift(state, false);
            }
        }
    }
}

// --------------------------------------------------------------- Wi-Fi

fn show_wifi_list(state: &Rc<NetworkPageState>) {
    *state.pending_ap.borrow_mut() = None;
    hide_osk(state);
    state.wifi_stack.set_visible_child_name("list");
}

fn show_wifi_connect(state: &Rc<NetworkPageState>, ap: &AccessPointInfo) {
    *state.pending_ap.borrow_mut() = Some((ap.path.clone(), ap.ssid_bytes.clone()));

    let ssid_text = if ap.ssid.is_empty() { "this network" } else { &ap.ssid };
    state.wifi_connect_title.set_text(&format!("Password for \u{201c}{ssid_text}\u{201d}"));
    state.wifi_password_entry.set_text("");

    state.wifi_stack.set_visible_child_name("connect");
}

fn build_ap_row(state: &Rc<NetworkPageState>, ap: &AccessPointInfo) -> gtk::Button {
    let button = gtk::Button::new();
    let row = gtk::Box::new(gtk::Orientation::Horizontal, 14);

    let label_text = if ap.ssid.is_empty() { "(hidden network)" } else { &ap.ssid };
    let label = gtk::Label::new(Some(label_text));
    label.set_halign(gtk::Align::Start);
    label.set_hexpand(true);
    row.append(&label);

    if ap.active {
        let connected = gtk::Label::new(Some("Connected"));
        connected.add_css_class("settings-option-description");
        row.append(&connected);
    }

    if ap.secured {
        row.append(&gtk::Image::from_icon_name("network-wireless-encrypted-symbolic"));
    }

    row.append(&gtk::Image::from_icon_name(gp_shell::network_manager::strength_icon_name(ap.strength)));

    button.set_child(Some(&row));
    button.add_css_class("settings-option-row");
    if ap.active {
        button.add_css_class("current");
        button.set_tooltip_text(Some("Forget this network"));
    }

    let click_state = state.clone();
    let ap = ap.clone();
    button.connect_clicked(move |_| {
        if ap.active {
            // Nothing else useful to do with an already-connected network
            // from here - forget it, same as the tooltip on this row says.
            click_state.nm.borrow().forget_wifi(&ap.ssid_bytes);
            return;
        }

        if ap.secured {
            show_wifi_connect(&click_state, &ap);
        } else {
            click_state.nm.borrow().connect_wifi(&ap.path, &ap.ssid_bytes, None);
        }
    });

    button
}

fn apply_wifi_filter(state: &Rc<NetworkPageState>) {
    while let Some(child) = state.wifi_list.first_child() {
        state.wifi_list.remove(&child);
    }

    let access_points = state.latest_access_points.borrow();
    if access_points.is_empty() {
        let label = gtk::Label::new(Some("No networks found nearby."));
        label.add_css_class("settings-status-label");
        state.wifi_list.append(&label);
        return;
    }

    let filter = state.wifi_filter_entry.text().to_lowercase();
    let matches: Vec<&AccessPointInfo> = access_points.iter().filter(|ap| filter.is_empty() || ap.ssid.to_lowercase().contains(&filter)).collect();

    if matches.is_empty() {
        let label = gtk::Label::new(Some("No networks match."));
        label.add_css_class("settings-status-label");
        state.wifi_list.append(&label);
        return;
    }

    for ap in matches {
        state.wifi_list.append(&build_ap_row(state, ap));
    }
}

fn rebuild_wifi_list(state: &Rc<NetworkPageState>, snapshot: &NetworkSnapshot) {
    state.wifi_filter_entry.set_sensitive(snapshot.wifi_available);

    if !snapshot.wifi_available {
        while let Some(child) = state.wifi_list.first_child() {
            state.wifi_list.remove(&child);
        }
        let label = gtk::Label::new(Some("No Wi-Fi adapter found."));
        label.add_css_class("settings-status-label");
        state.wifi_list.append(&label);
        return;
    }

    *state.latest_access_points.borrow_mut() = snapshot.access_points.clone();
    apply_wifi_filter(state);
}

// --------------------------------------------------------------- Ethernet

fn rebuild_ethernet(state: &Rc<NetworkPageState>, snapshot: &NetworkSnapshot) {
    if !snapshot.ethernet_available {
        state.eth_status_label.set_text("No wired adapter found.");
        state.eth_dhcp_button.set_sensitive(false);
        state.eth_static_button.set_sensitive(false);
        return;
    }

    state.eth_dhcp_button.set_sensitive(true);
    state.eth_static_button.set_sensitive(true);

    let text = match snapshot.ethernet_state {
        Some(DeviceState::Activated) => "Connected",
        Some(DeviceState::Unavailable) | None => "Cable unplugged",
        Some(DeviceState::Connecting) => "Connecting\u{2026}",
    };
    state.eth_status_label.set_text(text);
}

// --------------------------------------------------------- NM plumbing

fn refresh(state: &Rc<NetworkPageState>) {
    let snapshot = state.nm.borrow_mut().refresh();

    let available = state.nm.borrow().is_available();
    state.status_label.set_visible(!available);
    if !available {
        state.status_label.set_text("NetworkManager is not available.");
    }

    rebuild_wifi_list(state, &snapshot);
    rebuild_ethernet(state, &snapshot);
}

// ------------------------------------------------------------- building

fn build_section_label(text: &str) -> gtk::Widget {
    let label = gtk::Label::new(Some(text));
    label.add_css_class("settings-section-title");
    label.set_halign(gtk::Align::Start);
    label.into()
}

fn build_wifi_page(state_slot: &RefCell<Option<Rc<NetworkPageState>>>) -> (gtk::Widget, gtk::Entry, gtk::Box, gtk::Label, gtk::PasswordEntry) {
    let page = gtk::Box::new(gtk::Orientation::Vertical, 10);
    let connect_page = gtk::Box::new(gtk::Orientation::Vertical, 14);
    let connect_buttons = gtk::Box::new(gtk::Orientation::Horizontal, 10);

    let wifi_filter_entry = gtk::Entry::new();
    wifi_filter_entry.set_placeholder_text(Some("Type to filter networks\u{2026}"));
    wifi_filter_entry.add_css_class("settings-entry");
    page.append(&wifi_filter_entry);

    let wifi_list = gtk::Box::new(gtk::Orientation::Vertical, 8);
    page.append(&wifi_list);

    let wifi_connect_title = gtk::Label::new(Some(""));
    wifi_connect_title.add_css_class("settings-option-title");
    wifi_connect_title.set_halign(gtk::Align::Start);
    connect_page.append(&wifi_connect_title);

    let wifi_password_entry = gtk::PasswordEntry::new();
    wifi_password_entry.set_show_peek_icon(true);
    wifi_password_entry.add_css_class("settings-entry");
    connect_page.append(&wifi_password_entry);

    let connect_button = gtk::Button::with_label("Connect");
    connect_button.add_css_class("settings-option-row");
    let state_slot_clone = state_slot.clone();
    connect_button.connect_clicked(move |_| {
        if let Some(state) = state_slot_clone.borrow().as_ref() {
            let psk = state.wifi_password_entry.text();
            if let Some((path, ssid_bytes)) = state.pending_ap.borrow().clone() {
                state.nm.borrow().connect_wifi(&path, &ssid_bytes, Some(psk.as_str()));
            }
            show_wifi_list(state);
        }
    });

    let cancel_button = gtk::Button::with_label("Cancel");
    cancel_button.add_css_class("settings-option-row");
    let state_slot_clone = state_slot.clone();
    cancel_button.connect_clicked(move |_| {
        if let Some(state) = state_slot_clone.borrow().as_ref() {
            show_wifi_list(state);
        }
    });

    connect_buttons.append(&connect_button);
    connect_buttons.append(&cancel_button);
    connect_page.append(&connect_buttons);

    let wifi_stack = gtk::Stack::new();
    wifi_stack.add_named(&page, Some("list"));
    wifi_stack.add_named(&connect_page, Some("connect"));

    (wifi_stack.into(), wifi_filter_entry, wifi_list, wifi_connect_title, wifi_password_entry)
}

struct EthernetSection {
    section: gtk::Widget,
    status_label: gtk::Label,
    dhcp_button: gtk::Button,
    static_button: gtk::Button,
    static_box: gtk::Widget,
    address_entry: gtk::Entry,
    prefix_entry: gtk::Entry,
    gateway_entry: gtk::Entry,
    dns_entry: gtk::Entry,
}

fn build_ethernet_section(state_slot: &RefCell<Option<Rc<NetworkPageState>>>) -> EthernetSection {
    let section = gtk::Box::new(gtk::Orientation::Vertical, 10);
    let mode_row = gtk::Box::new(gtk::Orientation::Horizontal, 10);

    let status_label = gtk::Label::new(Some(""));
    status_label.add_css_class("settings-status-label");
    status_label.set_halign(gtk::Align::Start);
    section.append(&status_label);

    let dhcp_button = gtk::Button::with_label("Automatic (DHCP)");
    dhcp_button.add_css_class("settings-option-row");
    let state_slot_clone = state_slot.clone();
    dhcp_button.connect_clicked(move |_| {
        if let Some(state) = state_slot_clone.borrow().as_ref() {
            state.eth_static_box.set_visible(false);
            state.nm.borrow().set_ethernet_dhcp();
        }
    });

    let static_button = gtk::Button::with_label("Static IP");
    static_button.add_css_class("settings-option-row");
    let state_slot_clone = state_slot.clone();
    static_button.connect_clicked(move |_| {
        if let Some(state) = state_slot_clone.borrow().as_ref() {
            state.eth_static_box.set_visible(true);
        }
    });

    mode_row.append(&dhcp_button);
    mode_row.append(&static_button);
    section.append(&mode_row);

    let static_box = gtk::Box::new(gtk::Orientation::Vertical, 8);
    static_box.set_visible(false);

    let address_entry = gtk::Entry::new();
    address_entry.set_placeholder_text(Some("IP address, e.g. 192.168.1.50"));
    let prefix_entry = gtk::Entry::new();
    prefix_entry.set_placeholder_text(Some("Prefix length, e.g. 24"));
    let gateway_entry = gtk::Entry::new();
    gateway_entry.set_placeholder_text(Some("Gateway, e.g. 192.168.1.1"));
    let dns_entry = gtk::Entry::new();
    dns_entry.set_placeholder_text(Some("DNS servers, comma separated"));

    for entry in [&address_entry, &prefix_entry, &gateway_entry, &dns_entry] {
        entry.add_css_class("settings-entry");
        static_box.append(entry);
    }

    let apply_button = gtk::Button::with_label("Apply");
    apply_button.add_css_class("settings-option-row");
    let state_slot_clone = state_slot.clone();
    apply_button.connect_clicked(move |_| {
        let Some(state) = state_slot_clone.borrow().clone() else { return };
        let address = state.eth_address_entry.text();
        let prefix: u32 = state.eth_prefix_entry.text().parse().unwrap_or(0);
        let gateway = state.eth_gateway_entry.text();
        let dns = state.eth_dns_entry.text();

        if address.is_empty() || prefix == 0 || prefix > 32 {
            return;
        }

        state.nm.borrow().set_ethernet_static(
            &address,
            prefix,
            (!gateway.is_empty()).then_some(gateway.as_str()),
            (!dns.is_empty()).then_some(dns.as_str()),
        );
    });
    static_box.append(&apply_button);

    section.append(&static_box);

    EthernetSection {
        section: section.into(),
        status_label,
        dhcp_button,
        static_button,
        static_box: static_box.into(),
        address_entry,
        prefix_entry,
        gateway_entry,
        dns_entry,
    }
}

pub fn build_network_settings_page() -> (gtk::Widget, NetworkOskHandle) {
    let root = gtk::Box::new(gtk::Orientation::Vertical, 0);
    root.add_css_class("network-page");

    let status_label = gtk::Label::new(Some(""));
    status_label.add_css_class("settings-status-label");
    status_label.set_visible(false);
    root.append(&status_label);

    // Tied together below once `state` exists - every click handler built
    // by build_wifi_page()/build_ethernet_section() closes over this same
    // slot rather than `state` directly, since `state` cannot exist until
    // the widgets it holds do.
    let state_slot: Rc<RefCell<Option<Rc<NetworkPageState>>>> = Rc::new(RefCell::new(None));

    let content = gtk::Box::new(gtk::Orientation::Vertical, 24);
    content.append(&build_section_label("Wi-Fi"));
    let (wifi_stack, wifi_filter_entry, wifi_list, wifi_connect_title, wifi_password_entry) = build_wifi_page(&state_slot);
    content.append(&wifi_stack);
    content.append(&build_section_label("Ethernet"));
    let ethernet = build_ethernet_section(&state_slot);
    content.append(&ethernet.section);

    let scroller = gtk::ScrolledWindow::new();
    scroller.set_policy(gtk::PolicyType::Never, gtk::PolicyType::Automatic);
    scroller.set_child(Some(&content));
    scroller.set_vexpand(true);
    root.append(&scroller);

    let (osk_root, osk_first_key, osk_shift_button, osk_key_buttons) = build_osk_grid();
    osk_root.set_visible(false);
    root.append(&osk_root);

    let (nm, changed_rx) = NetworkManagerClient::new();

    let state = Rc::new(NetworkPageState {
        nm: RefCell::new(nm),
        status_label,
        wifi_stack: wifi_stack.downcast::<gtk::Stack>().expect("wifi_stack is a Stack"),
        wifi_filter_entry,
        wifi_list,
        latest_access_points: RefCell::new(Vec::new()),
        wifi_connect_title,
        wifi_password_entry,
        pending_ap: RefCell::new(None),
        eth_status_label: ethernet.status_label,
        eth_dhcp_button: ethernet.dhcp_button,
        eth_static_button: ethernet.static_button,
        eth_static_box: ethernet.static_box,
        eth_address_entry: ethernet.address_entry,
        eth_prefix_entry: ethernet.prefix_entry,
        eth_gateway_entry: ethernet.gateway_entry,
        eth_dns_entry: ethernet.dns_entry,
        osk_widget: osk_root,
        osk_first_key,
        osk_shift_button,
        osk_shift_active: Cell::new(false),
        osk_local_entry: RefCell::new(None),
    });
    *state_slot.borrow_mut() = Some(state.clone());

    for (button, kind, ch) in osk_key_buttons {
        let state = state.clone();
        button.connect_clicked(move |_| press_osk_key(&state, kind, ch));
    }

    {
        let wifi_filter_entry = state.wifi_filter_entry.clone();
        let state = state.clone();
        wifi_filter_entry.connect_changed(move |_| apply_wifi_filter(&state));
    }

    {
        let state = state.clone();
        glib::source::timeout_add_local(CHANNEL_POLL, move || {
            while changed_rx.try_recv().is_ok() {
                refresh(&state);
            }
            glib::ControlFlow::Continue
        });
    }

    // Re-scan every time the page is shown, same reasoning as the Display
    // page's re-query on map: cheap, and it means results are fresh
    // whenever anyone actually looks.
    {
        let state = state.clone();
        root.connect_map(move |_| {
            if state.nm.borrow().is_available() {
                state.nm.borrow().scan_wifi();
            }
        });
    }

    refresh(&state);

    let osk_handle = NetworkOskHandle(state);
    (root.into(), osk_handle)
}
