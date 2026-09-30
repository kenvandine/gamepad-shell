// Gamepad Shell - Settings: Audio page (GTK widget)
//
// Lists PipeWire/PulseAudio sinks (via volume_manager.rs's own
// list_sinks()) so a person can pick which output device is the
// default, plus a "Test Audio Output" button that plays a short bundled
// tone on whichever sink is currently selected. Neither existed
// anywhere in this shell before this page: Settings > Performance/
// Bluetooth/etc. all assume audio already routes to the right place,
// but nothing let a person confirm that, or fix it, without SSH access
// and raw `pactl` calls.
//
// The test tone is a bundled WAV asset (data/test-tone.wav, installed
// to pkgdatadir - see data/meson.build) rather than generated at
// runtime: `pactl` has no built-in tone generator, and adding a
// GStreamer/alsa-utils dependency just for this would be a much bigger
// footprint than a ~50KB static asset played via `paplay` - already
// staged, since it ships in the same `pulseaudio-utils` package
// volume_manager.rs's own `pactl` calls already depend on.
//
// Self-contained, like settings_about_ui.rs: returns a bare
// `gtk::Widget` and manages its own map/unmap-gated refresh timer
// internally - no OSK (no text entry fields) and no IPC fan-out needed,
// so settings_ui.rs does not need to hold onto this page's state the
// way it does for Display/Performance.
//
// Copyright (C) 2026 Canonical Ltd.
// SPDX-License-Identifier: GPL-3.0-or-later

use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::Duration;

use gtk4 as gtk;
use gtk::prelude::*;

use crate::i18n::gettext;
use crate::volume_manager::{self, SinkInfo};

/// A Bluetooth speaker connecting/disconnecting, or a USB headset being
/// plugged in, should show up without needing to leave and re-enter
/// this page - same map/unmap-gated timer idiom as settings_perf_ui.rs's
/// own TDP refresh, at a slower cadence since output devices change far
/// less often than a live wattage reading.
const REFRESH_INTERVAL: Duration = Duration::from_secs(3);

/// Compile-time default; see main.rs's style_css_path()/app_catalog.rs's
/// identical constant for the same packaging-relocation reasoning.
const PKGDATADIR: &str = "/usr/share/gamepad-shell";

/// Installed path first, falling back to the source tree so `cargo run`
/// keeps working without an install step - same pattern as main.rs's
/// style_css_path().
fn test_tone_path() -> PathBuf {
    let pkgdatadir = match std::env::var_os("GAMEPAD_PKGDATADIR") {
        Some(dir) => PathBuf::from(dir),
        None => PathBuf::from(PKGDATADIR),
    };
    let installed = pkgdatadir.join("test-tone.wav");
    if installed.exists() {
        return installed;
    }
    PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/../data/test-tone.wav"))
}

struct AudioPageState {
    device_list: gtk::Box,
    test_status_label: gtk::Label,
    refresh_source: RefCell<Option<glib::SourceId>>,
}

fn build_section_title(text: &str) -> gtk::Widget {
    let label = gtk::Label::new(Some(text));
    label.add_css_class("settings-section-title");
    label.set_halign(gtk::Align::Start);
    label.into()
}

/// Same "settings-option-row" tap-to-select shape as
/// settings_bluetooth_ui.rs's `build_device_row()`, minus the
/// pair/forget affordances Bluetooth needs and this does not - every
/// sink here is already usable, there is no separate "discovered but
/// not yet paired" state for an audio output device.
fn build_sink_row(state: &Rc<AudioPageState>, sink: &SinkInfo, is_default: bool) -> gtk::Widget {
    let name = sink.name.clone();

    let button = gtk::Button::new();
    let row = gtk::Box::new(gtk::Orientation::Horizontal, 14);

    let icon = gtk::Image::from_icon_name("audio-speakers-symbolic");
    icon.set_pixel_size(20);
    row.append(&icon);

    let label = gtk::Label::new(Some(&sink.description));
    label.set_halign(gtk::Align::Start);
    label.set_hexpand(true);
    row.append(&label);

    if is_default {
        row.append(&gtk::Image::from_icon_name("object-select-symbolic"));
    }

    button.set_child(Some(&row));
    button.add_css_class("settings-option-row");
    button.set_hexpand(true);
    if is_default {
        button.add_css_class("current");
        button.set_tooltip_text(Some(&gettext("Current output device")));
    } else {
        button.set_tooltip_text(Some(&gettext("Set as output device")));
    }

    let click_state = state.clone();
    button.connect_clicked(move |_| {
        volume_manager::set_default_sink(&name);
        refresh_devices(&click_state);
    });

    button.into()
}

/// Full rebuild on every refresh, same as
/// settings_bluetooth_ui.rs's `apply_bt_filter()` - the device list is
/// short (this appliance has at most a handful of sinks: built-in,
/// headphone jack, one or two paired Bluetooth devices) and changes
/// rarely, so there is no need for the diffing an actively-scrolling
/// long list would justify.
fn refresh_devices(state: &Rc<AudioPageState>) {
    while let Some(child) = state.device_list.first_child() {
        state.device_list.remove(&child);
    }

    let sinks = volume_manager::list_sinks();
    if sinks.is_empty() {
        let label = gtk::Label::new(Some(&gettext("No audio output devices found.")));
        label.add_css_class("settings-status-label");
        state.device_list.append(&label);
        return;
    }

    let default_name = volume_manager::default_sink_name();
    for sink in &sinks {
        let is_default = default_name.as_deref() == Some(sink.name.as_str());
        state.device_list.append(&build_sink_row(state, sink, is_default));
    }
}

fn test_audio_output(state: &Rc<AudioPageState>) {
    let Some(sink) = volume_manager::default_sink_name() else {
        state.test_status_label.set_text(&gettext("No default output device to test."));
        return;
    };

    // Fire-and-forget (see play_test_tone()'s own doc comment) - this
    // status line reports whether playback *started*, not whether it
    // was actually audible; there is no feedback channel to confirm the
    // latter, which is the whole reason this control exists.
    if volume_manager::play_test_tone(&sink, &test_tone_path()) {
        state.test_status_label.set_text(&gettext("Playing a test tone\u{2026}"));
    } else {
        state.test_status_label.set_text(&gettext("Could not start test tone playback."));
    }
}

pub fn build_audio_settings_page() -> gtk::Widget {
    let content = gtk::Box::new(gtk::Orientation::Vertical, 14);

    content.append(&build_section_title(&gettext("Output Device")));

    let device_list = gtk::Box::new(gtk::Orientation::Vertical, 8);
    content.append(&device_list);

    content.append(&build_section_title(&gettext("Test Audio Output")));

    let test_description = gtk::Label::new(Some(&gettext("Plays a short tone on the current output device.")));
    test_description.add_css_class("settings-option-description");
    test_description.set_halign(gtk::Align::Start);
    content.append(&test_description);

    let test_row = gtk::Box::new(gtk::Orientation::Horizontal, 14);
    let test_button = gtk::Button::with_label(&gettext("Play Test Tone"));
    test_button.add_css_class("settings-option-row");
    let test_status_label = gtk::Label::new(Some(""));
    test_status_label.add_css_class("settings-option-description");
    test_status_label.set_hexpand(true);
    test_status_label.set_halign(gtk::Align::Start);
    test_row.append(&test_button);
    test_row.append(&test_status_label);
    content.append(&test_row);

    let root = gtk::Box::new(gtk::Orientation::Vertical, 0);
    root.add_css_class("audio-page");

    let scroller = gtk::ScrolledWindow::new();
    scroller.set_policy(gtk::PolicyType::Never, gtk::PolicyType::Automatic);
    scroller.set_child(Some(&content));
    scroller.set_vexpand(true);
    // See settings_perf_ui.rs's identical fix for why this needs pinning
    // to 0 - without it this page can refuse to shrink below its content's
    // natural height at higher compositor display scales.
    scroller.set_min_content_height(0);
    root.append(&scroller);

    let state = Rc::new(AudioPageState { device_list, test_status_label, refresh_source: RefCell::new(None) });

    {
        let state = state.clone();
        test_button.connect_clicked(move |_| test_audio_output(&state));
    }

    // Re-query on every map (opening the page, or coming back to it),
    // matching every other Settings page's own re-query-on-map, and
    // start a repeating refresh while it stays visible - stopped on
    // unmap so this page does not keep polling pactl for nobody to see.
    {
        let state = state.clone();
        root.connect_map(move |_| {
            refresh_devices(&state);

            let timer_state = state.clone();
            let source = glib::source::timeout_add_local(REFRESH_INTERVAL, move || {
                refresh_devices(&timer_state);
                glib::ControlFlow::Continue
            });
            *state.refresh_source.borrow_mut() = Some(source);
        });
    }
    {
        let state = state.clone();
        root.connect_unmap(move |_| {
            if let Some(source) = state.refresh_source.borrow_mut().take() {
                source.remove();
            }
        });
    }

    root.into()
}
