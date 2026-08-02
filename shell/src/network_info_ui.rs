// Ubuntu Handheld Shell - IP address display widget (GTK)
//
// Direct port of shell/hh-network-info.c's GTK4 widget, backed by
// hh_shell::network_info. Only built at all when the kernel command line
// carries the debug token - see that module's doc comment.
//
// Copyright (C) 2026 Canonical Ltd.
// SPDX-License-Identifier: GPL-3.0-or-later

use gtk4 as gtk;
use gtk::prelude::*;

use hh_shell::network_info;

const REFRESH: std::time::Duration = std::time::Duration::from_secs(10);

/// Direct port of hh_network_info_new(): `None` unless the debug token is
/// present on the kernel command line.
pub fn build_network_info_widget() -> Option<gtk::Widget> {
    if !network_info::debug_mode_requested() {
        return None;
    }

    let root = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    root.add_css_class("network-info");

    let label = gtk::Label::new(Some(""));
    root.append(&label);

    update_addresses(&label);

    let label_clone = label.clone();
    glib::source::timeout_add_seconds_local(REFRESH.as_secs() as u32, move || {
        update_addresses(&label_clone);
        glib::ControlFlow::Continue
    });

    Some(root.into())
}

/// Direct port of update_addresses().
fn update_addresses(label: &gtk::Label) {
    let text = network_info::find_ip_addresses().unwrap_or_else(|| "no network".to_string());
    label.set_text(&text);
}
