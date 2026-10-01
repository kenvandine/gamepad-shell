// Gamepad Shell - Settings: Network page (GTK widget)
//
// Wi-Fi scan/connect/forget and Ethernet DHCP/static IPv4, backed by
// gp_shell::network_manager. Degrades to an "unavailable" state if
// NetworkManager is not running.
//
// Owns its own on-screen keyboard (an `osk::EmbeddedOsk`), hidden until a
// text field (Wi-Fi password, static IP fields) is tapped or activated -
// returned alongside the page widget so the shared gamepad router
// (settings_ui.rs) can float it over the whole Settings page and feed it
// controller input.
//
// Copyright (C) 2026 Canonical Ltd.
// SPDX-License-Identifier: GPL-3.0-or-later

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use gio::prelude::*;
use gtk4 as gtk;
use gtk::prelude::*;

use gp_shell::i18n::{fmt, gettext};
use gp_shell::network_manager::{AccessPointInfo, ApSecurity, DeviceState, NetworkManagerClient, NetworkSnapshot};
use gp_shell::osk::EmbeddedOsk;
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
    wifi_connect_page: gtk::Widget,
    wifi_connect_status: gtk::Label,
    /// A plain `Entry` rather than `PasswordEntry`: the latter's built-in
    /// peek icon lives inside its `GtkText`, not the app's own focus
    /// chain, so a gamepad has no way to reach it (see
    /// `wifi_password_toggle`, which stands in for it as an ordinary
    /// button `handle_button()`'s `PadButton::A` already knows how to
    /// activate).
    wifi_password_entry: gtk::Entry,
    wifi_password_toggle: gtk::Button,
    wifi_password_visible: Cell<bool>,
    /// Which AP `wifi_stack`'s "connect" page targets - path, raw SSID
    /// bytes, and security type, since `connect_wifi()` needs all three
    /// (the security type is what picks the right `key-mgmt`, see
    /// `ApSecurity`'s own doc comment).
    pending_ap: RefCell<Option<(String, Vec<u8>, ApSecurity)>>,

    eth_status_label: gtk::Label,
    eth_dhcp_button: gtk::Button,
    eth_static_button: gtk::Button,
    eth_static_box: gtk::Widget,
    eth_address_entry: gtk::Entry,
    eth_prefix_entry: gtk::Entry,
    eth_gateway_entry: gtk::Entry,
    eth_dns_entry: gtk::Entry,

    osk: EmbeddedOsk,
}

// --------------------------------------------------------------- Wi-Fi

fn show_wifi_list(state: &Rc<NetworkPageState>) {
    *state.pending_ap.borrow_mut() = None;
    state.osk.hide();
    state.wifi_stack.set_visible_child_name("list");

    // GtkStack does not reliably hand focus to the newly-visible child on
    // its own (confirmed on a real gamepad-driven session: focus can be
    // left on a widget that just got unmapped, at which point PadButton::A
    // does nothing since gtk_widget_activate() on an unmapped widget is a
    // no-op) - grabbing it explicitly gives the gamepad a known-good
    // landing spot every time this page becomes visible.
    state.wifi_filter_entry.grab_focus();
}

fn show_wifi_connect(state: &Rc<NetworkPageState>, ap: &AccessPointInfo) {
    *state.pending_ap.borrow_mut() = Some((ap.path.clone(), ap.ssid_bytes.clone(), ap.security));

    let ssid_text = if ap.ssid.is_empty() { gettext("this network") } else { ap.ssid.clone() };
    state.wifi_connect_title.set_text(&fmt(&gettext("Password for \u{201c}{ssid}\u{201d}"), &[("ssid", &ssid_text)]));
    state.wifi_password_entry.set_text("");
    state.wifi_password_entry.set_visibility(false);
    state.wifi_password_visible.set(false);
    state.wifi_password_toggle.set_icon_name("view-reveal-symbolic");
    state.wifi_password_toggle.set_tooltip_text(Some(&gettext("Show password")));
    state.wifi_connect_status.set_text("");
    state.wifi_connect_page.set_sensitive(true);

    state.wifi_stack.set_visible_child_name("connect");

    // Same reasoning as show_wifi_list()'s grab_focus() - land the gamepad
    // somewhere real rather than trusting the stack switch to do it.
    state.wifi_password_entry.grab_focus();
}

/// Fires the actual `AddAndActivateConnection` call for whatever AP
/// `show_wifi_connect()` last targeted - shared by the Connect button and
/// by pressing Enter (OSK or physical keyboard) in the password field, so
/// both paths get the same "Connecting…"/error feedback rather than the
/// silent fire-and-forget the Connect button used to do.
fn attempt_connect(state: &Rc<NetworkPageState>) {
    let Some((path, ssid_bytes, security)) = state.pending_ap.borrow().clone() else { return };
    let psk = state.wifi_password_entry.text();

    state.wifi_connect_page.set_sensitive(false);
    state.wifi_connect_status.set_text(&gettext("Connecting\u{2026}"));

    let result_state = state.clone();
    state.nm.borrow().connect_wifi(&path, &ssid_bytes, security, Some(psk.as_str()), move |result| {
        match result {
            Ok(()) => show_wifi_list(&result_state),
            Err(message) => {
                result_state.wifi_connect_page.set_sensitive(true);
                result_state.wifi_connect_status.set_text(&fmt(&gettext("Could not connect: {message}"), &[("message", &message)]));
            }
        }
    });
}

fn build_ap_row(state: &Rc<NetworkPageState>, ap: &AccessPointInfo) -> gtk::Button {
    let button = gtk::Button::new();
    let row = gtk::Box::new(gtk::Orientation::Horizontal, 14);

    let label_text = if ap.ssid.is_empty() { gettext("(hidden network)") } else { ap.ssid.clone() };
    let label = gtk::Label::new(Some(&label_text));
    label.add_css_class("settings-list-row-title");
    label.set_halign(gtk::Align::Start);
    label.set_hexpand(true);
    row.append(&label);

    if ap.active {
        let connected = gtk::Label::new(Some(&gettext("Connected")));
        connected.add_css_class("settings-option-description");
        row.append(&connected);
    }

    if ap.security != ApSecurity::Open {
        let lock = gtk::Image::from_icon_name("network-wireless-encrypted-symbolic");
        lock.add_css_class("settings-list-row-icon");
        row.append(&lock);
    }

    let strength = gtk::Image::from_icon_name(gp_shell::network_manager::strength_icon_name(ap.strength));
    strength.add_css_class("settings-list-row-icon");
    row.append(&strength);

    button.set_child(Some(&row));
    button.add_css_class("settings-option-row");
    button.add_css_class("settings-list-row");
    if ap.active {
        button.add_css_class("current");
        button.set_tooltip_text(Some(&gettext("Forget this network")));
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

        if ap.security != ApSecurity::Open {
            show_wifi_connect(&click_state, &ap);
        } else {
            click_state.nm.borrow().connect_wifi(&ap.path, &ap.ssid_bytes, ap.security, None, |_| {});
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
        let label = gtk::Label::new(Some(&gettext("No networks found nearby.")));
        label.add_css_class("settings-status-label");
        state.wifi_list.append(&label);
        return;
    }

    let filter = state.wifi_filter_entry.text().to_lowercase();
    let matches: Vec<&AccessPointInfo> = access_points.iter().filter(|ap| filter.is_empty() || ap.ssid.to_lowercase().contains(&filter)).collect();

    if matches.is_empty() {
        let label = gtk::Label::new(Some(&gettext("No networks match.")));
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
        let label = gtk::Label::new(Some(&gettext("No Wi-Fi adapter found.")));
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
        state.eth_status_label.set_text(&gettext("No wired adapter found."));
        state.eth_dhcp_button.set_sensitive(false);
        state.eth_static_button.set_sensitive(false);
        return;
    }

    state.eth_dhcp_button.set_sensitive(true);
    state.eth_static_button.set_sensitive(true);

    let text = match snapshot.ethernet_state {
        Some(DeviceState::Activated) => gettext("Connected"),
        Some(DeviceState::Unavailable) | None => gettext("Cable unplugged"),
        Some(DeviceState::Connecting) => gettext("Connecting\u{2026}"),
    };
    state.eth_status_label.set_text(&text);
}

// --------------------------------------------------------- NM plumbing

fn refresh(state: &Rc<NetworkPageState>) {
    let snapshot = state.nm.borrow_mut().refresh();

    let available = state.nm.borrow().is_available();
    state.status_label.set_visible(!available);
    if !available {
        state.status_label.set_text(&gettext("NetworkManager is not available."));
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

struct WifiSection {
    stack: gtk::Widget,
    filter_entry: gtk::Entry,
    list: gtk::Box,
    connect_title: gtk::Label,
    connect_page: gtk::Widget,
    connect_status: gtk::Label,
    password_entry: gtk::Entry,
    password_toggle: gtk::Button,
}

// `state_slot`'s type here matters more than it looks: this must stay
// `&Rc<RefCell<...>>`, not the seemingly-equivalent `&RefCell<...>` a
// `&Rc<RefCell<...>>` argument coerces to just as readily. With the
// coerced type, every `state_slot.clone()` below resolves to
// `RefCell::clone` (autoderef finds `RefCell<T>: Clone` before ever
// trying the reference itself), which deep-clones the `Option<Rc<..>>`
// *value* into a brand new, independent `RefCell` - frozen at `None`
// forever, since these closures are built before `build_network_settings_
// page()` ever writes the real `state` into the original slot. Every
// button built here silently no-opped as a result (confirmed live: the
// gamepad correctly focuses and "clicks" Connect/Cancel/the password
// toggle - and Ethernet's DHCP/Static/Apply, same bug - but their
// `if let Some(state) = state_slot_clone.borrow().as_ref()` guard never
// once matched). With the type pinned to `&Rc<RefCell<...>>`, `Rc<T>`'s
// own `Clone` impl is the first match instead, correctly sharing the one
// real `RefCell` - the same reasoning `build_ap_row()`'s `state.clone()`
// (already `&Rc<NetworkPageState>` there, never `&RefCell<...>`) always
// relied on without knowing it mattered.
fn build_wifi_page(state_slot: &Rc<RefCell<Option<Rc<NetworkPageState>>>>) -> WifiSection {
    let page = gtk::Box::new(gtk::Orientation::Vertical, 10);
    let connect_page = gtk::Box::new(gtk::Orientation::Vertical, 14);
    let connect_buttons = gtk::Box::new(gtk::Orientation::Horizontal, 10);

    let wifi_filter_entry = gtk::Entry::new();
    wifi_filter_entry.set_placeholder_text(Some(&gettext("Type to filter networks\u{2026}")));
    wifi_filter_entry.add_css_class("settings-entry");
    page.append(&wifi_filter_entry);

    let wifi_list = gtk::Box::new(gtk::Orientation::Vertical, 0);
    wifi_list.add_css_class("settings-boxed-list");
    page.append(&wifi_list);

    let wifi_connect_title = gtk::Label::new(Some(""));
    wifi_connect_title.add_css_class("settings-option-title");
    wifi_connect_title.set_halign(gtk::Align::Start);
    connect_page.append(&wifi_connect_title);

    // A plain `Entry`, not `PasswordEntry` - see the field doc on
    // `NetworkPageState::wifi_password_entry` for why: its peek icon is
    // unreachable by gamepad, so `wifi_password_toggle` below is a real,
    // focusable button standing in for it instead. Narrow rather than
    // hexpand: a Wi-Fi password is never more than a couple dozen
    // characters, so filling the page's full width just wastes space and
    // stretches wifi_password_row unnecessarily.
    let wifi_password_row = gtk::Box::new(gtk::Orientation::Horizontal, 10);

    let wifi_password_entry = gtk::Entry::new();
    wifi_password_entry.set_visibility(false);
    wifi_password_entry.add_css_class("settings-entry");
    wifi_password_entry.set_hexpand(false);
    wifi_password_entry.set_width_chars(18);
    wifi_password_row.append(&wifi_password_entry);

    let wifi_password_toggle = gtk::Button::from_icon_name("view-reveal-symbolic");
    wifi_password_toggle.add_css_class("icon-toggle-button");
    wifi_password_toggle.set_valign(gtk::Align::Center);
    wifi_password_toggle.set_tooltip_text(Some(&gettext("Show password")));
    let state_slot_clone = state_slot.clone();
    wifi_password_toggle.connect_clicked(move |_| {
        if let Some(state) = state_slot_clone.borrow().as_ref() {
            let now_visible = !state.wifi_password_visible.get();
            state.wifi_password_visible.set(now_visible);
            state.wifi_password_entry.set_visibility(now_visible);
            state.wifi_password_toggle.set_icon_name(if now_visible { "view-conceal-symbolic" } else { "view-reveal-symbolic" });
            state.wifi_password_toggle.set_tooltip_text(Some(&if now_visible { gettext("Hide password") } else { gettext("Show password") }));
        }
    });
    wifi_password_row.append(&wifi_password_toggle);
    connect_page.append(&wifi_password_row);

    let wifi_connect_status = gtk::Label::new(Some(""));
    wifi_connect_status.add_css_class("settings-status-label");
    wifi_connect_status.set_halign(gtk::Align::Start);
    connect_page.append(&wifi_connect_status);

    let connect_button = gtk::Button::with_label(&gettext("Connect"));
    connect_button.add_css_class("settings-option-row");
    let state_slot_clone = state_slot.clone();
    connect_button.connect_clicked(move |_| {
        if let Some(state) = state_slot_clone.borrow().as_ref() {
            attempt_connect(state);
        }
    });

    let cancel_button = gtk::Button::with_label(&gettext("Cancel"));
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
    // Not homogeneous: with the default (homogeneous) sizing, the short
    // "connect" page (title, one password row, one status line, two
    // buttons) is forced to claim as much height as "list" ever does -
    // which grows with however many APs the last scan found, easily
    // taller than the whole password prompt needs. That reserved-but-
    // unused height was exactly the "empty space above the OSK" this page
    // showed while typing a Wi-Fi password: it pushed everything below
    // (the Ethernet section, then the embedded OSK) down by the same
    // amount, which is what shoved the OSK's bottom row off the bottom of
    // the screen (see also this page's scroller's `set_min_content_height`
    // below, which addresses the same overflow from the other side).
    wifi_stack.set_vhomogeneous(false);
    wifi_stack.add_named(&page, Some("list"));
    wifi_stack.add_named(&connect_page, Some("connect"));

    WifiSection {
        stack: wifi_stack.into(),
        filter_entry: wifi_filter_entry,
        list: wifi_list,
        connect_title: wifi_connect_title,
        connect_page: connect_page.into(),
        connect_status: wifi_connect_status,
        password_entry: wifi_password_entry,
        password_toggle: wifi_password_toggle,
    }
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

// Same `&Rc<RefCell<...>>`-not-`&RefCell<...>` reasoning as
// build_wifi_page()'s doc comment - this page's DHCP/Static/Apply buttons
// had the identical silent-no-op bug.
fn build_ethernet_section(state_slot: &Rc<RefCell<Option<Rc<NetworkPageState>>>>) -> EthernetSection {
    let section = gtk::Box::new(gtk::Orientation::Vertical, 10);
    let mode_row = gtk::Box::new(gtk::Orientation::Horizontal, 10);

    let status_label = gtk::Label::new(Some(""));
    status_label.add_css_class("settings-status-label");
    status_label.set_halign(gtk::Align::Start);
    section.append(&status_label);

    let dhcp_button = gtk::Button::with_label(&gettext("Automatic (DHCP)"));
    dhcp_button.add_css_class("settings-option-row");
    let state_slot_clone = state_slot.clone();
    dhcp_button.connect_clicked(move |_| {
        if let Some(state) = state_slot_clone.borrow().as_ref() {
            state.eth_static_box.set_visible(false);
            state.nm.borrow().set_ethernet_dhcp();
        }
    });

    let static_button = gtk::Button::with_label(&gettext("Static IP"));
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
    address_entry.set_placeholder_text(Some(&gettext("IP address, e.g. 192.168.1.50")));
    let prefix_entry = gtk::Entry::new();
    prefix_entry.set_placeholder_text(Some(&gettext("Prefix length, e.g. 24")));
    let gateway_entry = gtk::Entry::new();
    gateway_entry.set_placeholder_text(Some(&gettext("Gateway, e.g. 192.168.1.1")));
    let dns_entry = gtk::Entry::new();
    dns_entry.set_placeholder_text(Some(&gettext("DNS servers, comma separated")));

    for entry in [&address_entry, &prefix_entry, &gateway_entry, &dns_entry] {
        entry.add_css_class("settings-entry");
        static_box.append(entry);
    }

    let apply_button = gtk::Button::with_label(&gettext("Apply"));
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

pub fn build_network_settings_page() -> (gtk::Widget, EmbeddedOsk) {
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
    content.append(&build_section_label(&gettext("Wi-Fi")));
    let wifi = build_wifi_page(&state_slot);
    content.append(&wifi.stack);
    content.append(&build_section_label(&gettext("Ethernet")));
    let ethernet = build_ethernet_section(&state_slot);
    content.append(&ethernet.section);

    let osk = EmbeddedOsk::new(false);
    osk.set_content(&content);

    let scroller = gtk::ScrolledWindow::new();
    scroller.set_policy(gtk::PolicyType::Never, gtk::PolicyType::Automatic);
    scroller.set_child(Some(&content));
    scroller.set_vexpand(true);
    // Without this, GtkScrolledWindow reports its own minimum height as
    // its child's minimum height (a scrollbar only ever covers the gap
    // between available space and *natural* size, never below the
    // child's minimum) - so on a short screen the Wi-Fi/Ethernet content
    // could refuse to shrink at all, leaving no slack for
    // osk::set_overlay_visible() to work with either.
    scroller.set_min_content_height(0);
    root.append(&scroller);

    // The OSK's widget is deliberately left unparented here - settings_ui.rs's
    // `build_settings_page()` collects it (via `EmbeddedOsk::widget()`)
    // and adds it as an overlay child of the *whole* settings page, not
    // just this page's own content, so it has more than this page's own
    // (tab-row-shortened) height to float above. See that function's
    // comment for why a per-page overlay was not enough room at higher
    // compositor scale, and osk::set_overlay_visible()'s doc comment for
    // how the focused entry still avoids ending up hidden underneath it.
    let (nm, changed_rx) = NetworkManagerClient::new();

    let state = Rc::new(NetworkPageState {
        nm: RefCell::new(nm),
        status_label,
        wifi_stack: wifi.stack.downcast::<gtk::Stack>().expect("wifi_stack is a Stack"),
        wifi_filter_entry: wifi.filter_entry,
        wifi_list: wifi.list,
        latest_access_points: RefCell::new(Vec::new()),
        wifi_connect_title: wifi.connect_title,
        wifi_connect_page: wifi.connect_page,
        wifi_connect_status: wifi.connect_status,
        wifi_password_entry: wifi.password_entry,
        wifi_password_toggle: wifi.password_toggle,
        wifi_password_visible: Cell::new(false),
        pending_ap: RefCell::new(None),
        eth_status_label: ethernet.status_label,
        eth_dhcp_button: ethernet.dhcp_button,
        eth_static_button: ethernet.static_button,
        eth_static_box: ethernet.static_box,
        eth_address_entry: ethernet.address_entry,
        eth_prefix_entry: ethernet.prefix_entry,
        eth_gateway_entry: ethernet.gateway_entry,
        eth_dns_entry: ethernet.dns_entry,
        osk,
    });
    *state_slot.borrow_mut() = Some(state.clone());

    // Numeric fields open straight onto the numpad layer; the filter box
    // is a live filter, where dictionary suggestions would only get in
    // the way.
    state.wifi_filter_entry.set_input_hints(gtk::InputHints::NO_SPELLCHECK);
    for entry in [&state.eth_address_entry, &state.eth_gateway_entry, &state.eth_dns_entry] {
        entry.set_input_purpose(gtk::InputPurpose::Number);
    }
    state.eth_prefix_entry.set_input_purpose(gtk::InputPurpose::Digits);
    for entry in [
        &state.wifi_filter_entry,
        &state.wifi_password_entry,
        &state.eth_address_entry,
        &state.eth_prefix_entry,
        &state.eth_gateway_entry,
        &state.eth_dns_entry,
    ] {
        state.osk.attach(entry);
    }

    {
        let wifi_filter_entry = state.wifi_filter_entry.clone();
        let state = state.clone();
        wifi_filter_entry.connect_changed(move |_| apply_wifi_filter(&state));
    }

    // Enter in the password field - whether typed on a physical keyboard
    // or sent by the embedded OSK's Enter key (which emits "activate" -
    // see osk::embedded) - submits the connect attempt, same as pressing the
    // Connect button.
    {
        let wifi_password_entry = state.wifi_password_entry.clone();
        let state = state.clone();
        wifi_password_entry.connect_activate(move |_| attempt_connect(&state));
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

    let osk = state.osk.clone();
    (root.into(), osk)
}
