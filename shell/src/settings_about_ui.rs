// Ubuntu Handheld Shell - Settings: About page (GTK widget)
//
// Direct port of shell/hh-settings-about.c. Static, read-once page - no
// D-Bus client, no polling, no gamepad-specific wiring beyond what the
// shared settings router (hh-settings.c's Rust port) provides for free
// via plain widget focus.
//
// Copyright (C) 2026 Canonical Ltd.
// SPDX-License-Identifier: GPL-3.0-or-later

use gtk4 as gtk;
use gtk::prelude::*;

use hh_shell::system_info;

const SHELL_VERSION: &str = env!("CARGO_PKG_VERSION");

/// Direct port of build_row().
fn build_row(label_text: &str, value_text: &str) -> gtk::Box {
    let row = gtk::Box::new(gtk::Orientation::Horizontal, 24);
    let label = gtk::Label::new(Some(label_text));
    let value = gtk::Label::new(Some(value_text));

    row.add_css_class("about-row");
    label.add_css_class("about-row-label");
    value.add_css_class("about-row-value");

    label.set_halign(gtk::Align::Start);
    value.set_halign(gtk::Align::End);
    label.set_hexpand(true);
    value.set_selectable(false);
    value.set_ellipsize(gtk::pango::EllipsizeMode::End);

    row.append(&label);
    row.append(&value);

    row
}

/// Direct port of hh_settings_about_new().
pub fn build_about_settings_page() -> gtk::Widget {
    let page = gtk::Box::new(gtk::Orientation::Vertical, 4);
    page.add_css_class("about-page");

    page.append(&build_row("Device", &system_info::device_model()));
    page.append(&build_row("Operating System", &system_info::os_pretty_name()));
    page.append(&build_row("Kernel", &system_info::kernel_version()));
    page.append(&build_row("Processor", &system_info::cpu_model()));
    page.append(&build_row("Memory", &system_info::memory_summary()));
    page.append(&build_row("Storage", &system_info::storage_summary()));
    page.append(&build_row("Graphics", &system_info::gpu_driver()));
    page.append(&build_row("Shell Version", SHELL_VERSION));

    page.into()
}
