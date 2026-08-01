// Ubuntu Handheld Shell - entry point (rust, work in progress)
//
// First runnable milestone: renders the Home view (wallpaper, top bar,
// app grid, hint bar) under the real, unmodified C++ compositor, reusing
// the exact same style.css. Not yet interactive (gamepad navigation,
// live status/settings) - see RUST-MIGRATION.md for the full plan and
// tests/visual/ for the baseline screenshots this is being measured
// against.
//
// Copyright (C) 2026 Canonical Ltd.
// SPDX-License-Identifier: GPL-3.0-or-later

use gio::prelude::*;
use gtk4 as gtk;
use gtk::prelude::*;
use gtk4_layer_shell::{Edge, KeyboardMode, Layer, LayerShell};
use libadwaita as adw;

use hh_shell::app_catalog::{App, AppCatalog};
use hh_shell::gamepad::{PadButton, PadKind};

const ICON_SIZE: i32 = 88;
const FALLBACK_WALLPAPER: &str = "/usr/share/backgrounds/ubuntu-wallpaper-d.png";

fn main() -> glib::ExitCode {
    let app = adw::Application::builder().application_id("com.ubuntu.HandheldShell").build();

    app.connect_activate(|app| {
        adw::StyleManager::default().set_color_scheme(adw::ColorScheme::ForceDark);
        load_style();

        let catalog = AppCatalog::new();

        build_background_window(app);
        build_overlay_window(app, &catalog);
    });

    app.run()
}

fn load_style() {
    let provider = gtk::CssProvider::new();
    provider.load_from_path(concat!(env!("CARGO_MANIFEST_DIR"), "/style.css"));

    gtk::style_context_add_provider_for_display(
        &gtk::gdk::Display::default().expect("no default display"),
        &provider,
        gtk::STYLE_PROVIDER_PRIORITY_APPLICATION,
    );
}

// ---------------------------------------------------------------- wallpaper

fn schema_exists(schema_id: &str) -> bool {
    gio::SettingsSchemaSource::default().and_then(|source| source.lookup(schema_id, true)).is_some()
}

fn resolve_wallpaper_path() -> Option<std::path::PathBuf> {
    if schema_exists("com.ubuntu.HandheldShell") {
        let settings = gio::Settings::new("com.ubuntu.HandheldShell");
        let uri = settings.string("wallpaper-uri");
        if let Some(path) = path_from_uri(&uri) {
            return Some(path);
        }
    }

    if schema_exists("org.gnome.desktop.background") {
        let settings = gio::Settings::new("org.gnome.desktop.background");
        let uri = settings.string("picture-uri-dark");
        if let Some(path) = path_from_uri(&uri) {
            return Some(path);
        }
    }

    let fallback = std::path::PathBuf::from(FALLBACK_WALLPAPER);
    fallback.exists().then_some(fallback)
}

fn path_from_uri(uri: &str) -> Option<std::path::PathBuf> {
    if uri.is_empty() {
        return None;
    }
    let path = gio::File::for_uri(uri).path()?;
    path.exists().then_some(path)
}

fn build_background_window(app: &adw::Application) {
    let window = gtk::Window::new();
    window.init_layer_shell();
    window.set_namespace(Some("ubuntu-handheld-wallpaper"));
    window.set_layer(Layer::Background);
    window.set_keyboard_mode(KeyboardMode::None);
    for edge in [Edge::Left, Edge::Right, Edge::Top, Edge::Bottom] {
        window.set_anchor(edge, true);
    }
    window.set_exclusive_zone(-1);
    window.add_css_class("wallpaper-window");

    let overlay = gtk::Overlay::new();
    overlay.set_hexpand(true);
    overlay.set_vexpand(true);

    match resolve_wallpaper_path() {
        Some(path) => {
            let picture = gtk::Picture::for_filename(&path);
            picture.set_content_fit(gtk::ContentFit::Cover);
            picture.set_can_shrink(true);
            picture.set_hexpand(true);
            picture.set_vexpand(true);
            overlay.set_child(Some(&picture));
        }
        None => {
            let flat = gtk::Box::new(gtk::Orientation::Vertical, 0);
            flat.add_css_class("wallpaper-fallback");
            flat.set_hexpand(true);
            flat.set_vexpand(true);
            overlay.set_child(Some(&flat));
        }
    }

    let scrim = gtk::Box::new(gtk::Orientation::Vertical, 0);
    scrim.add_css_class("wallpaper-scrim");
    scrim.set_can_target(false);
    scrim.set_hexpand(true);
    scrim.set_vexpand(true);
    overlay.add_overlay(&scrim);

    window.set_child(Some(&overlay));
    app.add_window(&window);
    window.present();
}

// ------------------------------------------------------------------ hints

fn button_glyph(kind: PadKind, button: PadButton) -> &'static str {
    if kind == PadKind::PlayStation {
        match button {
            PadButton::A => return "\u{2715}",
            PadButton::B => return "\u{25cb}",
            PadButton::X => return "\u{25a1}",
            PadButton::Y => return "\u{25b3}",
            PadButton::L1 => return "L1",
            PadButton::R1 => return "R1",
            PadButton::Guide => return "PS",
            _ => {}
        }
    }

    match button {
        PadButton::A => "A",
        PadButton::B => "B",
        PadButton::X => "X",
        PadButton::Y => "Y",
        PadButton::L1 => "LB",
        PadButton::R1 => "RB",
        PadButton::Guide => "Guide",
        _ => "?",
    }
}

fn build_hint(kind: PadKind, button: PadButton, text: &str) -> gtk::Widget {
    let hint_box = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    let key = gtk::Label::new(Some(button_glyph(kind, button)));
    let label = gtk::Label::new(Some(text));

    key.add_css_class("hint-glyph");
    label.add_css_class("hint-label");
    hint_box.append(&key);
    hint_box.append(&label);

    hint_box.into()
}

fn build_hint_bar(kind: PadKind, specs: &[(PadButton, &str)]) -> gtk::Widget {
    let bar = gtk::Box::new(gtk::Orientation::Horizontal, 28);
    bar.add_css_class("hint-bar");
    bar.set_halign(gtk::Align::Center);

    for &(button, text) in specs {
        bar.append(&build_hint(kind, button, text));
    }

    bar.into()
}

// ---------------------------------------------------------------- app grid

fn build_app_card(catalog: &AppCatalog, app: &App) -> gtk::Widget {
    let button = gtk::Button::new();
    let card_box = gtk::Box::new(gtk::Orientation::Vertical, 12);
    let icon_frame = gtk::Box::new(gtk::Orientation::Vertical, 0);

    let icon = match app.icon() {
        Some(gicon) => gtk::Image::from_gicon(&gicon),
        None => gtk::Image::from_icon_name("application-x-executable"),
    };
    icon.set_pixel_size(ICON_SIZE);
    icon.set_halign(gtk::Align::Center);

    icon_frame.add_css_class("app-icon-frame");
    icon_frame.set_halign(gtk::Align::Center);
    icon_frame.append(&icon);

    let label = gtk::Label::new(Some(&app.name()));
    label.add_css_class("app-name");
    label.set_ellipsize(gtk::pango::EllipsizeMode::End);
    label.set_max_width_chars(14);
    label.set_justify(gtk::Justification::Center);
    label.set_lines(2);
    label.set_wrap(true);

    let running_badge = gtk::Label::new(Some("Running"));
    running_badge.add_css_class("running-badge");
    running_badge.set_halign(gtk::Align::Center);
    running_badge.set_visible(false);

    let pin_badge = gtk::Label::new(Some("Pinned"));
    pin_badge.add_css_class("pinned-badge");
    pin_badge.set_halign(gtk::Align::Center);
    pin_badge.set_visible(catalog.is_favorite(app.id()));

    card_box.append(&icon_frame);
    card_box.append(&label);
    card_box.append(&pin_badge);
    card_box.append(&running_badge);

    button.set_child(Some(&card_box));
    button.add_css_class("app-card");
    button.set_tooltip_text(Some(&app.name()));

    button.into()
}

fn build_app_grid(catalog: &AppCatalog) -> gtk::Widget {
    let apps = catalog.apps();
    let columns = (apps.len() as i32).clamp(1, 6);

    let grid = gtk::FlowBox::new();
    grid.set_selection_mode(gtk::SelectionMode::None);
    grid.set_homogeneous(true);
    grid.set_min_children_per_line(columns.min(3) as u32);
    grid.set_max_children_per_line(columns as u32);
    grid.set_row_spacing(18);
    grid.set_column_spacing(18);
    grid.add_css_class("app-grid");
    grid.set_halign(gtk::Align::Center);
    grid.set_valign(gtk::Align::Center);

    for app in apps {
        let card = build_app_card(catalog, app);
        grid.append(&card);
        if let Some(parent) = card.parent() {
            parent.set_focusable(false);
        }
    }

    let scroller = gtk::ScrolledWindow::new();
    scroller.set_policy(gtk::PolicyType::Never, gtk::PolicyType::Automatic);
    scroller.set_child(Some(&grid));
    scroller.set_vexpand(true);
    scroller.add_css_class("grid-scroller");

    scroller.into()
}

// ------------------------------------------------------------------ top bar

fn build_top_bar(catalog: &AppCatalog) -> gtk::Widget {
    let top_bar = gtk::CenterBox::new();
    top_bar.add_css_class("top-bar");

    let title_box = gtk::Box::new(gtk::Orientation::Vertical, 0);
    let title = gtk::Label::new(Some("Ubuntu"));
    title.add_css_class("wordmark");
    title.set_halign(gtk::Align::Start);

    let source_text = if catalog.show_all() || catalog.list_path().is_none() {
        "All applications"
    } else {
        "Library"
    };
    let source_label = gtk::Label::new(Some(source_text));
    source_label.add_css_class("subtitle");
    source_label.set_halign(gtk::Align::Start);

    title_box.append(&title);
    title_box.append(&source_label);
    top_bar.set_start_widget(Some(&title_box));

    let end_box = gtk::Box::new(gtk::Orientation::Horizontal, 16);

    let clock_label = gtk::Label::new(Some(&chrono::Local::now().format("%-I:%M %p").to_string()));
    clock_label.add_css_class("clock");
    end_box.append(&clock_label);

    let settings_button = gtk::Button::from_icon_name("emblem-system-symbolic");
    settings_button.add_css_class("settings-button");
    settings_button.set_tooltip_text(Some("Settings"));
    settings_button.set_valign(gtk::Align::Center);
    end_box.append(&settings_button);

    let power_button = gtk::Button::from_icon_name("system-shutdown-symbolic");
    power_button.add_css_class("power-button");
    power_button.set_tooltip_text(Some("Power Options"));
    power_button.set_valign(gtk::Align::Center);
    end_box.append(&power_button);

    top_bar.set_end_widget(Some(&end_box));

    top_bar.into()
}

// -------------------------------------------------------------- home page

fn build_home_page(catalog: &AppCatalog) -> gtk::Widget {
    let page = gtk::Box::new(gtk::Orientation::Vertical, 0);
    page.add_css_class("home-page");

    page.append(&build_top_bar(catalog));

    let content = gtk::Box::new(gtk::Orientation::Vertical, 0);
    content.set_vexpand(true);

    if catalog.apps().is_empty() {
        let empty_state = adw::StatusPage::new();
        empty_state.set_icon_name(Some("application-x-executable-symbolic"));
        empty_state.set_title("No applications");
        empty_state.set_description(Some(
            "Add desktop file IDs to ~/.config/ubuntu-handheld-shell/apps.list, \
             or press Y to show everything that is installed.",
        ));
        empty_state.set_vexpand(true);
        content.append(&empty_state);
    } else {
        content.append(&build_app_grid(catalog));
    }

    page.append(&content);

    let kind = PadKind::Xbox; // no live gamepad wiring yet - see gamepad.rs
    let hints = [
        (PadButton::A, "Play"),
        (PadButton::Y, "All apps"),
        (PadButton::X, "Close"),
        (PadButton::Guide, "Switch"),
    ];
    page.append(&build_hint_bar(kind, &hints));

    page.into()
}

fn build_overlay_window(app: &adw::Application, catalog: &AppCatalog) {
    let window = gtk::Window::new();
    window.init_layer_shell();
    window.set_namespace(Some("ubuntu-handheld-overlay"));
    window.set_layer(Layer::Overlay);
    window.set_keyboard_mode(KeyboardMode::OnDemand);
    for edge in [Edge::Left, Edge::Right, Edge::Top, Edge::Bottom] {
        window.set_anchor(edge, true);
    }
    window.add_css_class("shell-overlay");

    window.set_child(Some(&build_home_page(catalog)));

    app.add_window(&window);
    window.present();
}
