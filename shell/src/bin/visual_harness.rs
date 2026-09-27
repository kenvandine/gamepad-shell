// Gamepad Shell - single-widget harness for visual regression tests
//
// Builds exactly one Settings sub-page (or the OSK) via its real
// constructor, loads the shell's real style.css the same way main.rs's
// load_style() does, and presents it in a plain top-level window. Meant
// to run as a client of the nested compositor started by
// tests/visual/capture.py (see run-nested.sh) - the compositor's
// gp::WindowManager forces every app window fullscreen, so this fills
// the captured frame exactly like a real app would, with no cropping
// logic needed on the capture side.
//
// Not the shell binary itself, so the compositor does not grant it
// layer-shell/foreign-toplevel/etc (those are gated to
// $GAMEPAD_SHELL_BINARY only) - a plain xdg_toplevel is exactly
// what is wanted here anyway.
//
// Usage: gp-visual-harness --page=about|network|display|bluetooth|time|keyboard|performance|osk
//
// Copyright (C) 2026 Canonical Ltd.
// SPDX-License-Identifier: GPL-3.0-or-later

use std::rc::Rc;
use std::time::Duration;

use gtk4 as gtk;
use gtk::prelude::*;
use libadwaita as adw;

use gp_shell::{
    ipc, osk, settings_about_ui, settings_bluetooth_ui, settings_display_ui, settings_keyboard_ui, settings_network_ui, settings_perf_ui,
    settings_time_ui, CHANNEL_POLL,
};

fn load_style() {
    let provider = gtk::CssProvider::new();
    provider.load_from_path(concat!(env!("CARGO_MANIFEST_DIR"), "/style.css"));

    gtk::style_context_add_provider_for_display(
        &gtk::gdk::Display::default().expect("no default display"),
        &provider,
        gtk::STYLE_PROVIDER_PRIORITY_APPLICATION,
    );
}

fn main() {
    let page = std::env::args().find_map(|arg| arg.strip_prefix("--page=").map(str::to_string));
    let Some(page) = page else {
        eprintln!("usage: gp-visual-harness --page=about|network|display|bluetooth|time|keyboard|performance|osk");
        std::process::exit(2);
    };

    gtk::init().expect("gtk_init failed - no display available for this harness");
    adw::StyleManager::default().set_color_scheme(adw::ColorScheme::ForceDark);
    load_style();

    // Keeps the display page's IpcHandle alive for the process lifetime,
    // and drives the same "forward display-layouts/display-current to
    // the page" fan-out main.rs's handle_ipc_command() does - see
    // settings_display_ui.rs's module doc comment for why that page
    // cannot just subscribe to the ipc events receiver itself.
    let mut ipc_wait: Option<ipc::IpcHandle> = None;

    let content: gtk::Widget = match page.as_str() {
        "about" => settings_about_ui::build_about_settings_page().0,
        "network" => settings_network_ui::build_network_settings_page().0,
        "display" => {
            let (ipc, events) = ipc::spawn();
            ipc_wait = Some(ipc.clone());
            let (widget, state) = settings_display_ui::build_display_settings_page(ipc);
            glib::source::timeout_add_local(CHANNEL_POLL, move || {
                while let Ok(command) = events.try_recv() {
                    settings_display_ui::handle_ipc_command(&state, &command);
                }
                glib::ControlFlow::Continue
            });
            widget
        }
        "bluetooth" => settings_bluetooth_ui::build_bluetooth_settings_page().0,
        "time" => settings_time_ui::build_time_settings_page().0,
        "keyboard" => settings_keyboard_ui::build_keyboard_settings_page().0,
        "performance" => {
            let (ipc, events) = ipc::spawn();
            ipc_wait = Some(ipc.clone());
            let (widget, state) = settings_perf_ui::build_performance_settings_page(ipc);
            glib::source::timeout_add_local(CHANNEL_POLL, move || {
                while let Ok(command) = events.try_recv() {
                    settings_perf_ui::handle_ipc_command(&state, &command);
                }
                glib::ControlFlow::Continue
            });
            widget
        }
        "osk" => {
            let keyboard = osk::Keyboard::new(osk::VkbdTarget::new(), osk::Options { dockable: true });
            let widget = keyboard.widget();
            widget.set_valign(gtk::Align::End);
            // Kept alive for the process lifetime - the widget holds only
            // weak references back to it.
            std::mem::forget(keyboard);
            widget
        }
        other => {
            eprintln!("unknown page '{other}'");
            std::process::exit(2);
        }
    };

    // The real display settings page requests "display-list" on its
    // content box's "map" signal, and IpcHandle::send() silently drops
    // anything sent
    // before the control socket connects - fine in real use, where the
    // connection has already had plenty of time by the time a user
    // navigates to this page, but this harness maps the window right
    // away, so wait for the connection first to avoid a race that would
    // otherwise capture a permanent "Waiting for the compositor..."
    // placeholder.
    if let Some(ipc) = &ipc_wait {
        let context = glib::MainContext::default();
        let deadline = std::time::Instant::now() + Duration::from_secs(3);
        while !ipc.is_connected() && std::time::Instant::now() < deadline {
            context.iteration(true);
        }
    }

    let window = gtk::Window::new();
    window.set_title(Some("Preview"));
    window.set_default_size(1920, 1200);
    window.set_child(Some(&content));
    window.present();

    let main_loop = glib::MainLoop::new(None, false);
    main_loop.run();

    // Unreachable in normal use (the process is killed by the capture
    // script once the shot is taken), but keeps `content`/window alive
    // for the lint's sake and gives Rc<DisplayPageState> somewhere to
    // still be referenced from until then.
    let _ = Rc::new(());
}
