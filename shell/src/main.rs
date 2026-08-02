// Ubuntu Handheld Shell - entry point (rust, work in progress)
//
// Renders the Home view (wallpaper, top bar, app grid, hint bar) under the
// real, unmodified C++ compositor, reusing the exact same style.css, and
// wires it up to the compositor's control socket (hh_shell::ipc) and a
// gamepad (hh_shell::gamepad) for real navigation/launching. Ported from
// shell/main.c's show_overlay/hide_overlay/navigate/on_pad_button/
// on_ipc_command state machine - see RUST-MIGRATION.md for what is not
// covered yet (switcher, OSK, settings) and tests/visual/ for the baseline
// screenshots this is being measured against.
//
// Copyright (C) 2026 Canonical Ltd.
// SPDX-License-Identifier: GPL-3.0-or-later

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Duration;

use gio::prelude::*;
use gtk4 as gtk;
use gtk::prelude::*;
use gtk4_layer_shell::{Edge, KeyboardMode, Layer, LayerShell};
use libadwaita as adw;

use hh_shell::app_catalog::{App, AppCatalog};
use hh_shell::gamepad::{self, GamepadEvent, GamepadHandle, PadButton, PadKind};
use hh_shell::ipc::{self, IpcHandle};

const ICON_SIZE: i32 = 88;
const FALLBACK_WALLPAPER: &str = "/usr/share/backgrounds/ubuntu-wallpaper-d.png";
/// How often the GTK main loop drains the ipc/gamepad background-thread
/// channels. Matches gamepad.rs's own internal poll tick.
const CHANNEL_POLL: Duration = Duration::from_millis(16);

/// Everything the interactive callbacks (gamepad events, IPC commands,
/// button clicks, focus changes) need to share. One instance per process,
/// built once the windows exist, then handed out as `Rc` clones - GTK
/// callbacks are `'static` closures on the main thread, so this plays the
/// role `HhShell *shell` plays in the C version.
struct ShellState {
    overlay_window: gtk::Window,
    app_grid: gtk::FlowBox,
    settings_button: gtk::Button,
    power_button: gtk::Button,
    catalog: RefCell<AppCatalog>,
    overlay_visible: Cell<bool>,
    /// Driven by the compositor's own "apps-present"/"apps-empty" IPC
    /// commands (see compositor/handheld_window_manager.cpp), not by a
    /// local toplevel count - the Wayland toplevel client isn't wired up
    /// yet (see hh_shell::toplevels).
    apps_running: Cell<bool>,
    /// Outbound sends (display-select, etc.) land with the settings pages
    /// that need them (tasks 26-28); kept here now so those additions do
    /// not need to touch ShellState's shape.
    #[allow(dead_code)]
    ipc: IpcHandle,
    gamepad: GamepadHandle,
    selected: RefCell<Option<gtk::Widget>>,
}

fn main() -> glib::ExitCode {
    let app = adw::Application::builder().application_id("com.ubuntu.HandheldShell").build();

    app.connect_activate(|app| {
        adw::StyleManager::default().set_color_scheme(adw::ColorScheme::ForceDark);
        load_style();

        let catalog = AppCatalog::new();

        build_background_window(app);
        let (overlay_window, app_grid, settings_button, power_button, buttons) =
            build_overlay_window(app, &catalog);

        let (ipc, ipc_events) = ipc::spawn();
        let (gamepad, gamepad_events) = gamepad::spawn();

        let state = Rc::new(ShellState {
            overlay_window,
            app_grid,
            settings_button,
            power_button,
            catalog: RefCell::new(catalog),
            overlay_visible: Cell::new(false),
            apps_running: Cell::new(false),
            ipc,
            gamepad,
            selected: RefCell::new(None),
        });

        for (button, id) in buttons {
            let state = state.clone();
            button.connect_clicked(move |_| launch_app(&state, &id));
        }

        wire_focus_highlight(&state);
        wire_channels(&state, ipc_events, gamepad_events);

        // Same order as C's on_activate(): build everything, then show.
        show_overlay_home(&state);
    });

    app.run()
}

// -------------------------------------------------------------- interaction

/// Polls the ipc/gamepad background threads' channels on the GTK main
/// loop. Both crates hand back a plain `std::sync::mpsc::Receiver` (they
/// have no GLib dependency of their own), so bridging them onto the main
/// loop is simplest as a periodic drain rather than a dedicated glib
/// channel - the same 16ms tick gamepad.rs already polls `/dev/input` at.
fn wire_channels(
    state: &Rc<ShellState>,
    ipc_events: std::sync::mpsc::Receiver<String>,
    gamepad_events: std::sync::mpsc::Receiver<GamepadEvent>,
) {
    let state = state.clone();
    glib::source::timeout_add_local(CHANNEL_POLL, move || {
        while let Ok(command) = ipc_events.try_recv() {
            handle_ipc_command(&state, &command);
        }
        while let Ok(event) = gamepad_events.try_recv() {
            handle_gamepad_event(&state, event);
        }
        glib::ControlFlow::Continue
    });
}

/// Direct port of on_ipc_command()'s dispatch. switcher-*/osk-toggle are
/// accepted (so the compositor's debug-key forwarding does not warn about
/// an "unknown command") but are no-ops until the switcher/OSK land.
fn handle_ipc_command(state: &Rc<ShellState>, command: &str) {
    tracing::debug!(command, "compositor says");

    match command {
        "home-toggle" => toggle_home(state),
        "home-show" => show_overlay_home(state),
        "overlay-hide" => hide_overlay(state),
        "apps-present" => state.apps_running.set(true),
        "apps-empty" => state.apps_running.set(false),
        "quit-request" => {
            if let Some(app) = state.overlay_window.application() {
                app.quit();
            }
        }
        "switcher-next" | "switcher-prev" | "switcher-commit" | "osk-toggle" => {
            tracing::debug!(command, "not implemented yet");
        }
        _ => tracing::debug!(command, "ignoring unknown compositor command"),
    }
}

/// Subset of on_pad_button(): D-pad/A/B navigate and activate the Home
/// grid, Guide tap toggles the launcher. Y/Start/Select (show-all,
/// favorite-hold, switcher) and X (close) are deferred to when the
/// toplevel/switcher/OSK modules land (tasks 23-25) - there is nothing for
/// them to act on yet.
fn handle_gamepad_event(state: &Rc<ShellState>, event: GamepadEvent) {
    let GamepadEvent::Button { button, pressed } = event else { return };

    if button == PadButton::Guide {
        if !pressed {
            toggle_home(state);
        }
        return;
    }

    if !state.overlay_visible.get() || !pressed {
        return;
    }

    match button {
        PadButton::Up => navigate(state, gtk::DirectionType::Up),
        PadButton::Down => navigate(state, gtk::DirectionType::Down),
        PadButton::Left => navigate(state, gtk::DirectionType::Left),
        PadButton::Right => navigate(state, gtk::DirectionType::Right),
        PadButton::A => activate_focused(state),
        PadButton::B => hide_overlay(state),
        PadButton::L1 => navigate(state, gtk::DirectionType::Up),
        PadButton::R1 => navigate(state, gtk::DirectionType::Down),
        _ => {}
    }
}

fn same_widget(a: Option<&gtk::Widget>, b: Option<&gtk::Widget>) -> bool {
    match (a, b) {
        (Some(a), Some(b)) => a == b,
        (None, None) => true,
        _ => false,
    }
}

/// Direct port of navigate(), minus the switcher/power-popover branches
/// (neither exists yet).
fn navigate(state: &Rc<ShellState>, direction: gtk::DirectionType) {
    let focus = gtk::prelude::GtkWindowExt::focus(&state.overlay_window);

    if same_widget(focus.as_ref(), Some(state.settings_button.upcast_ref())) {
        if direction == gtk::DirectionType::Right {
            state.power_button.grab_focus();
        } else if direction == gtk::DirectionType::Down {
            focus_first_app(state);
        }
        return;
    }

    if same_widget(focus.as_ref(), Some(state.power_button.upcast_ref())) {
        if direction == gtk::DirectionType::Left {
            state.settings_button.grab_focus();
        } else if direction == gtk::DirectionType::Down {
            focus_first_app(state);
        }
        return;
    }

    state.app_grid.child_focus(direction);

    if same_widget(gtk::prelude::GtkWindowExt::focus(&state.overlay_window).as_ref(), focus.as_ref()) {
        if direction == gtk::DirectionType::Up {
            state.settings_button.grab_focus();
            return;
        }
        if focus.is_none() {
            focus_first_app(state);
        }
    }
}

fn activate_focused(state: &Rc<ShellState>) {
    match gtk::prelude::GtkWindowExt::focus(&state.overlay_window) {
        Some(widget) => {
            widget.activate();
        }
        None => focus_first_app(state),
    }
}

fn focus_first_app(state: &Rc<ShellState>) {
    let Some(first) = state.app_grid.first_child() else { return };
    let target = first.downcast_ref::<gtk::FlowBoxChild>().and_then(|child| child.child()).unwrap_or(first);
    target.grab_focus();
}

fn sync_gamepad_grab(state: &Rc<ShellState>) {
    state.gamepad.set_grabbed(state.overlay_visible.get());
}

/// Direct port of show_overlay() for HH_VIEW_HOME - the only view built so
/// far.
fn show_overlay_home(state: &Rc<ShellState>) {
    let was_visible = state.overlay_visible.get();

    if !was_visible {
        state.overlay_window.set_keyboard_mode(KeyboardMode::Exclusive);
        state.overlay_window.set_visible(true);
        state.overlay_window.present();
        state.overlay_visible.set(true);
        sync_gamepad_grab(state);
    }

    let focus = gtk::prelude::GtkWindowExt::focus(&state.overlay_window);
    let in_grid = focus.as_ref().is_some_and(|w| w.is_ancestor(&state.app_grid));
    if !in_grid {
        focus_first_app(state);
    }
}

/// Direct port of hide_overlay(), minus the power-popover/pointer-park
/// steps (neither exists yet).
fn hide_overlay(state: &Rc<ShellState>) {
    if !state.apps_running.get() {
        show_overlay_home(state);
        return;
    }
    if !state.overlay_visible.get() {
        return;
    }

    state.overlay_window.set_keyboard_mode(KeyboardMode::None);
    state.overlay_window.set_visible(false);
    state.overlay_visible.set(false);
    sync_gamepad_grab(state);
}

fn toggle_home(state: &Rc<ShellState>) {
    if state.overlay_visible.get() {
        hide_overlay(state);
    } else {
        show_overlay_home(state);
    }
}

/// Direct port of on_focus_widget_changed(): keeps a "selected" CSS class
/// on whatever has keyboard focus, for the visible focus ring.
fn wire_focus_highlight(state: &Rc<ShellState>) {
    let overlay_window = state.overlay_window.clone();
    let state = state.clone();
    overlay_window.connect_notify_local(Some("focus-widget"), move |window, _| {
        if let Some(previous) = state.selected.borrow_mut().take() {
            previous.remove_css_class("selected");
        }

        let Some(focus) = gtk::prelude::GtkWindowExt::focus(window) else { return };
        let classes = ["app-card", "settings-button", "power-button"];
        if classes.iter().any(|class| focus.has_css_class(class)) {
            focus.add_css_class("selected");
            *state.selected.borrow_mut() = Some(focus);
        }
    });
}

/// Subset of launch_app(): uses plain `AppInfo::launch()` rather than
/// `g_desktop_app_info_launch_uris_as_manager()`, so it does not yet track
/// the launched PID or show the "Starting..." banner - both depend on
/// knowing when the launched app's window actually maps, which needs the
/// toplevel client (task 23).
fn launch_app(state: &Rc<ShellState>, id: &str) {
    let info = { state.catalog.borrow().apps().iter().find(|app| app.id() == id).map(|app| app.info().clone()) };
    let Some(info) = info else { return };

    let context = gtk::prelude::WidgetExt::display(&state.overlay_window).app_launch_context();
    if let Err(error) = info.launch(&[], Some(&context)) {
        tracing::warn!(%error, id, "cannot launch app");
        return;
    }

    state.catalog.borrow_mut().note_launch(id);
    hide_overlay(state);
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

fn build_app_card(catalog: &AppCatalog, app: &App) -> (gtk::Button, String) {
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

    (button, app.id().to_string())
}

fn build_app_grid(catalog: &AppCatalog) -> (gtk::Widget, gtk::FlowBox, Vec<(gtk::Button, String)>) {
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

    let mut buttons = Vec::with_capacity(apps.len());
    for app in apps {
        let (card, id) = build_app_card(catalog, app);
        grid.append(&card);
        if let Some(parent) = card.parent() {
            parent.set_focusable(false);
        }
        buttons.push((card, id));
    }

    let scroller = gtk::ScrolledWindow::new();
    scroller.set_policy(gtk::PolicyType::Never, gtk::PolicyType::Automatic);
    scroller.set_child(Some(&grid));
    scroller.set_vexpand(true);
    scroller.add_css_class("grid-scroller");

    (scroller.into(), grid, buttons)
}

// ------------------------------------------------------------------ top bar

fn build_top_bar(catalog: &AppCatalog) -> (gtk::Widget, gtk::Button, gtk::Button) {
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

    (top_bar.into(), settings_button, power_button)
}

// -------------------------------------------------------------- home page

type HomePage = (gtk::Widget, gtk::FlowBox, gtk::Button, gtk::Button, Vec<(gtk::Button, String)>);

fn build_home_page(catalog: &AppCatalog) -> HomePage {
    let page = gtk::Box::new(gtk::Orientation::Vertical, 0);
    page.add_css_class("home-page");

    let (top_bar, settings_button, power_button) = build_top_bar(catalog);
    page.append(&top_bar);

    let content = gtk::Box::new(gtk::Orientation::Vertical, 0);
    content.set_vexpand(true);

    let (grid_widget, grid, buttons) = build_app_grid(catalog);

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
        content.append(&grid_widget);
    }

    page.append(&content);

    let kind = PadKind::Xbox; // no live per-device kind switching yet - see gamepad.rs
    let hints = [
        (PadButton::A, "Play"),
        (PadButton::Y, "All apps"),
        (PadButton::X, "Close"),
        (PadButton::Guide, "Switch"),
    ];
    page.append(&build_hint_bar(kind, &hints));

    (page.into(), grid, settings_button, power_button, buttons)
}

fn build_overlay_window(
    app: &adw::Application,
    catalog: &AppCatalog,
) -> (gtk::Window, gtk::FlowBox, gtk::Button, gtk::Button, Vec<(gtk::Button, String)>) {
    let window = gtk::Window::new();
    window.init_layer_shell();
    window.set_namespace(Some("ubuntu-handheld-overlay"));
    window.set_layer(Layer::Overlay);
    window.set_keyboard_mode(KeyboardMode::OnDemand);
    for edge in [Edge::Left, Edge::Right, Edge::Top, Edge::Bottom] {
        window.set_anchor(edge, true);
    }
    window.add_css_class("shell-overlay");

    let (page, grid, settings_button, power_button, buttons) = build_home_page(catalog);
    window.set_child(Some(&page));

    app.add_window(&window);

    (window, grid, settings_button, power_button, buttons)
}
