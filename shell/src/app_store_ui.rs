// Gamepad Shell - Ubuntu Store page (GTK widget)
//
// The curated-catalog browse/install/remove experience described in this
// feature's design: a card grid styled like the Home launcher's own
// (reuses `app-card`/`app-grid`/`grid-scroller` - see style.css), backed
// entirely by `gp_shell::app_store` for catalog fetch/search and
// `gp_shell::snapd_client` for install/remove/interface-connect. Default
// view is every catalog game sorted alphabetically ("browse"); a search
// entry filters it with `app_store::filter_and_sort()`'s name-beats-
// summary-beats-description ranking. Selecting a card opens a "detail"
// sub-view with the full description, screenshots (fetched from the
// catalog's `icon_url`/`screenshots[].url`, which point at the Snap
// Store's own CDN), and an Install/Remove button that drives a real
// progress bar off `app_store::start_install()`/`start_remove()`'s
// channel of `InstallEvent`s.
//
// A standalone top-level view (`main.rs`'s `View::Store`), the same
// shape as qam_ui.rs/controller_test_ui.rs: this module owns its own
// gamepad routing via `handle_button()`, invoked from a dedicated
// dispatch block in `on_pad_button()`, not through the Home-specific
// `navigate()`/`activate_focused()` functions. Also owns its own inline
// on-screen keyboard for the search entry, the same "page-owned OSK"
// shape as settings_network_ui.rs/settings_time_ui.rs (see those
// modules' doc comments) - except, unlike those, nothing outside this
// module ever needs to drive it, since Store's `handle_button()` is not
// routed through settings_ui.rs's shared page router, so there is no
// need for a `*OskHandle` wrapper type here.
//
// Bin-private (`main.rs`'s `mod app_store_ui;`), not part of the `gp_shell`
// library crate, because it needs to call back into `main.rs` itself
// (`rebuild_app_grid()`/`AppCatalog::reload()`) once an install/remove
// finishes, so a freshly installed game's desktop entry shows up (and can
// be pinned) on Home without waiting for a restart - see `set_on_changed()`
// below.
//
// Copyright (C) 2026 Canonical Ltd.
// SPDX-License-Identifier: GPL-3.0-or-later

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::mpsc::Receiver;

use gio::prelude::*;
use gtk4 as gtk;
use gtk::prelude::*;

use gp_shell::app_store::{self, CatalogGame, FetchResult, InstallEvent};
use gp_shell::gamepad::PadButton;
use gp_shell::osk::{self, build_osk_grid};
use gp_shell::snapd_client::{self, InstalledSnap};
use gp_shell::CHANNEL_POLL;

/// Card icon/screenshot pixel size - matches Home's own default tile icon
/// size closely enough that the two views read as the same visual
/// language, per this feature's "should look like the launcher" design
/// goal. Not derived from `TileMetrics` (main.rs's panel-height-driven
/// sizing) since the Store's card grid is content-driven (arbitrary
/// catalog size) rather than a fixed handful of launcher tiles.
const CARD_ICON_SIZE: i32 = 96;
const DETAIL_ICON_SIZE: i32 = 128;
const SCREENSHOT_HEIGHT: i32 = 220;

pub struct StorePageState {
    root: gtk::Widget,
    inner_stack: gtk::Stack,

    search_entry: gtk::Entry,
    grid: gtk::FlowBox,
    empty_label: gtk::Label,
    browse_status: gtk::Label,

    detail_icon: gtk::Image,
    detail_title: gtk::Label,
    detail_publisher: gtk::Label,
    detail_summary: gtk::Label,
    detail_description: gtk::Label,
    detail_screens: gtk::Box,
    detail_screens_scroller: gtk::Widget,
    detail_install_button: gtk::Button,
    detail_remove_button: gtk::Button,
    detail_not_removable_note: gtk::Label,
    detail_progress: gtk::ProgressBar,
    detail_progress_label: gtk::Label,
    detail_status: gtk::Label,

    catalog: RefCell<Vec<CatalogGame>>,
    installed: RefCell<Vec<InstalledSnap>>,
    query: RefCell<String>,
    current_game: RefCell<Option<CatalogGame>>,

    fetch_poll_source: RefCell<Option<glib::SourceId>>,
    install_poll_source: RefCell<Option<glib::SourceId>>,
    installing: Cell<bool>,

    /// Fires once an install/remove completes successfully, so `main.rs`
    /// can reload the curated catalog and rebuild Home's app grid - see
    /// this module's own doc comment on why that lives here rather than
    /// in the `gp_shell` library crate.
    on_changed: RefCell<Option<Box<dyn Fn()>>>,

    /// Already-decoded images this Store visit has fetched, keyed by URL -
    /// avoids re-downloading a game's icon every time its card scrolls back
    /// into view or its detail page is reopened within the same session.
    image_cache: RefCell<HashMap<String, gtk::gdk::Texture>>,

    osk_widget: gtk::Widget,
    osk_first_key: gtk::Widget,
    osk_shift_button: gtk::Button,
    osk_char_buttons: Vec<(gtk::Button, char)>,
    osk_shift_active: Cell<bool>,
    osk_local_entry: RefCell<Option<gtk::Editable>>,
}

#[derive(PartialEq, Eq)]
pub enum StoreAction {
    Handled,
    RequestClose,
}

pub fn widget(state: &Rc<StorePageState>) -> gtk::Widget {
    state.root.clone()
}

/// Registers `callback` to run after any install or remove completes
/// successfully - `main.rs` wires this once, right after constructing
/// `ShellState`, to `{ state.catalog.borrow_mut().reload();
/// rebuild_app_grid(&state); }` (see this module's doc comment).
pub fn set_on_changed(state: &Rc<StorePageState>, callback: impl Fn() + 'static) {
    *state.on_changed.borrow_mut() = Some(Box::new(callback));
}

// ------------------------------------------------------------------ osk

fn hide_osk(state: &Rc<StorePageState>) {
    osk::set_overlay_visible(&state.osk_widget, &state.root, false);
    if let Some(entry) = state.osk_local_entry.borrow().as_ref() {
        entry.grab_focus();
    }
    *state.osk_local_entry.borrow_mut() = None;
}

fn set_osk_shift(state: &Rc<StorePageState>, active: bool) {
    state.osk_shift_active.set(active);
    if active {
        state.osk_shift_button.add_css_class("active");
    } else {
        state.osk_shift_button.remove_css_class("active");
    }
    osk::set_char_button_labels(&state.osk_char_buttons, active);
}

fn osk_backspace(state: &Rc<StorePageState>) {
    let borrowed = state.osk_local_entry.borrow();
    let Some(entry) = borrowed.as_ref() else { return };
    let pos = entry.position();
    if pos > 0 {
        entry.delete_text(pos - 1, pos);
    }
}

fn osk_insert(state: &Rc<StorePageState>, text: &str) {
    let borrowed = state.osk_local_entry.borrow();
    let Some(entry) = borrowed.as_ref() else { return };
    let mut pos = entry.position();
    entry.insert_text(text, &mut pos);
    entry.set_position(pos);
}

fn press_osk_key(state: &Rc<StorePageState>, kind: osk::KeyKind, ch: char) {
    match kind {
        osk::KeyKind::Shift => set_osk_shift(state, !state.osk_shift_active.get()),
        osk::KeyKind::Backspace => osk_backspace(state),
        osk::KeyKind::Enter => hide_osk(state),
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

/// See settings_network_ui.rs's `attach_osk_on_tap()` for the full
/// reasoning - same fix, this page's own single search entry instead.
fn attach_osk_on_tap(state: &Rc<StorePageState>, entry: &gtk::Entry) {
    let gesture = gtk::GestureClick::new();
    let state = state.clone();
    let entry_for_closure = entry.clone();
    gesture.connect_pressed(move |_, _, _, _| {
        *state.osk_local_entry.borrow_mut() = Some(entry_for_closure.clone().upcast());
        osk::set_overlay_visible(&state.osk_widget, &state.root, true);
        set_osk_shift(&state, false);
        state.osk_first_key.grab_focus();
    });
    entry.add_controller(gesture);
}

fn show_for_search_entry(state: &Rc<StorePageState>) {
    *state.osk_local_entry.borrow_mut() = Some(state.search_entry.clone().upcast());
    osk::set_overlay_visible(&state.osk_widget, &state.root, true);
    set_osk_shift(state, false);
    state.osk_first_key.grab_focus();
}

// --------------------------------------------------------------- images

/// Best-effort remote image fetch: downloads `url` on a background
/// thread (same `soup::Session::send_and_read()` blocking pattern as
/// `app_store::fetch_blocking()` - no GLib main loop on that thread) and
/// hands the decoded `gtk::gdk::Texture` back to the main thread over a
/// channel, polled the same `CHANNEL_POLL`-cadence way as every other
/// background-thread result in this codebase. A card/detail pane with no
/// image yet (still loading, or the fetch failed) simply keeps whatever
/// placeholder icon it started with - never blocks the grid or detail
/// page on network I/O.
fn load_remote_image(state: &Rc<StorePageState>, url: &str, image: &gtk::Image, pixel_size: i32) {
    if url.is_empty() {
        return;
    }

    if let Some(texture) = state.image_cache.borrow().get(url) {
        image.set_paintable(Some(texture));
        image.set_pixel_size(pixel_size);
        return;
    }

    let (tx, rx) = std::sync::mpsc::sync_channel(1);
    let url_owned = url.to_string();
    std::thread::spawn(move || {
        let result = fetch_image_bytes(&url_owned);
        let _ = tx.send(result);
    });

    let state = state.clone();
    let image = image.clone();
    let url_owned = url.to_string();
    let rx: Receiver<Result<Vec<u8>, String>> = rx;
    glib::source::timeout_add_local(CHANNEL_POLL, move || match rx.try_recv() {
        Ok(Ok(bytes)) => {
            if let Ok(texture) = gtk::gdk::Texture::from_bytes(&glib::Bytes::from(&bytes)) {
                image.set_paintable(Some(&texture));
                image.set_pixel_size(pixel_size);
                state.image_cache.borrow_mut().insert(url_owned.clone(), texture);
            }
            glib::ControlFlow::Break
        }
        Ok(Err(error)) => {
            tracing::debug!(url = %url_owned, %error, "store image fetch failed");
            glib::ControlFlow::Break
        }
        Err(std::sync::mpsc::TryRecvError::Empty) => glib::ControlFlow::Continue,
        Err(std::sync::mpsc::TryRecvError::Disconnected) => glib::ControlFlow::Break,
    });
}

fn fetch_image_bytes(url: &str) -> Result<Vec<u8>, String> {
    use soup::prelude::*;
    let message = soup::Message::new("GET", url).map_err(|e| e.to_string())?;
    let session = soup::Session::new();
    let bytes = session
        .send_and_read(&message, gio::Cancellable::NONE)
        .map_err(|e| e.to_string())?;
    Ok(bytes.to_vec())
}

// --------------------------------------------------------------- browse

fn show_browse(state: &Rc<StorePageState>) {
    state.inner_stack.set_visible_child_name("browse");
}

fn refresh_installed(state: &Rc<StorePageState>) {
    match snapd_client::list_installed() {
        Ok(list) => *state.installed.borrow_mut() = list,
        Err(error) => tracing::debug!(%error, "could not list installed snaps"),
    }
}

/// Kicks off (or re-kicks-off) a catalog refresh: shows whatever is
/// cached on disk immediately (see `app_store::load_cached()`'s doc
/// comment - "something to show immediately on open, and anything at all
/// if offline"), then fetches a fresh copy in the background and
/// re-renders the grid again once that lands.
fn refresh_catalog(state: &Rc<StorePageState>) {
    if let Some(cached) = app_store::load_cached() {
        *state.catalog.borrow_mut() = cached;
        rebuild_grid(state);
    }

    if state.fetch_poll_source.borrow().is_some() {
        // Already refreshing - do not stack a second poll loop on top.
        return;
    }

    state.browse_status.set_text("Refreshing catalog\u{2026}");
    state.browse_status.set_visible(state.catalog.borrow().is_empty());

    let rx = app_store::fetch_async();
    let store_state = state.clone();
    let source = glib::source::timeout_add_local(CHANNEL_POLL, move || match rx.try_recv() {
        Ok(FetchResult::Ok(games)) => {
            *store_state.catalog.borrow_mut() = games;
            store_state.browse_status.set_visible(false);
            *store_state.fetch_poll_source.borrow_mut() = None;
            rebuild_grid(&store_state);
            glib::ControlFlow::Break
        }
        Ok(FetchResult::Err(error)) => {
            *store_state.fetch_poll_source.borrow_mut() = None;
            if store_state.catalog.borrow().is_empty() {
                store_state.browse_status.set_text(&format!("Could not load the store catalog: {error}"));
                store_state.browse_status.set_visible(true);
            } else {
                // Stale-but-present cache is still useful; log rather
                // than replace an otherwise-working browse view with an
                // error banner.
                tracing::debug!(%error, "store catalog refresh failed, keeping cached copy");
            }
            glib::ControlFlow::Break
        }
        Err(std::sync::mpsc::TryRecvError::Empty) => glib::ControlFlow::Continue,
        Err(std::sync::mpsc::TryRecvError::Disconnected) => {
            *store_state.fetch_poll_source.borrow_mut() = None;
            glib::ControlFlow::Break
        }
    });
    *state.fetch_poll_source.borrow_mut() = Some(source);
}

fn rebuild_grid(state: &Rc<StorePageState>) {
    while let Some(child) = state.grid.first_child() {
        state.grid.remove(&child);
    }

    let catalog = state.catalog.borrow();
    let query = state.query.borrow();
    let matches = app_store::filter_and_sort(&catalog, &query);

    state.empty_label.set_visible(matches.is_empty() && !catalog.is_empty());

    let installed = state.installed.borrow();
    for game in matches {
        let card = build_game_card(state, game, &installed);
        state.grid.append(&card);
        if let Some(parent) = card.parent() {
            parent.set_focusable(false);
        }
    }
}

fn build_game_card(state: &Rc<StorePageState>, game: &CatalogGame, installed: &[InstalledSnap]) -> gtk::Button {
    let button = gtk::Button::new();
    let card_box = gtk::Box::new(gtk::Orientation::Vertical, 12);
    let icon_frame = gtk::Box::new(gtk::Orientation::Vertical, 0);

    let icon = gtk::Image::from_icon_name("application-x-executable");
    icon.set_pixel_size(CARD_ICON_SIZE);
    icon.set_halign(gtk::Align::Center);
    icon_frame.add_css_class("app-icon-frame");
    icon_frame.set_halign(gtk::Align::Center);
    icon_frame.set_size_request(CARD_ICON_SIZE, CARD_ICON_SIZE);
    icon_frame.append(&icon);
    load_remote_image(state, &game.icon_url, &icon, CARD_ICON_SIZE);

    let label = gtk::Label::new(Some(&game.title));
    label.add_css_class("app-name");
    label.set_ellipsize(gtk::pango::EllipsizeMode::End);
    label.set_max_width_chars(18);
    label.set_justify(gtk::Justification::Center);
    label.set_lines(2);
    label.set_wrap(true);

    card_box.append(&icon_frame);
    card_box.append(&label);

    if app_store::is_installed(installed, game) {
        let badge = gtk::Label::new(Some("Installed"));
        badge.add_css_class("pinned-badge");
        badge.set_halign(gtk::Align::Center);
        card_box.append(&badge);
    }

    button.set_child(Some(&card_box));
    button.add_css_class("app-card");
    button.set_size_request(CARD_ICON_SIZE + 60, -1);
    button.set_tooltip_text(Some(&game.summary));

    let state = state.clone();
    let game = game.clone();
    button.connect_clicked(move |_| show_detail(&state, game.clone()));

    button
}

fn apply_search_filter(state: &Rc<StorePageState>) {
    *state.query.borrow_mut() = state.search_entry.text().to_string();
    rebuild_grid(state);
}

// --------------------------------------------------------------- detail

fn show_detail(state: &Rc<StorePageState>, game: CatalogGame) {
    state.detail_title.set_text(&game.title);
    state.detail_publisher.set_text(if game.publisher.is_empty() {
        "Ubuntu Store"
    } else {
        &game.publisher
    });
    state.detail_summary.set_text(&game.summary);
    state.detail_description.set_text(&game.description);

    state.detail_icon.set_icon_name(Some("application-x-executable"));
    state.detail_icon.set_pixel_size(DETAIL_ICON_SIZE);
    load_remote_image(state, &game.icon_url, &state.detail_icon, DETAIL_ICON_SIZE);

    while let Some(child) = state.detail_screens.first_child() {
        state.detail_screens.remove(&child);
    }
    for shot in &game.screenshots {
        let image = gtk::Image::new();
        image.set_pixel_size(SCREENSHOT_HEIGHT);
        image.add_css_class("store-screenshot");
        image.set_size_request(-1, SCREENSHOT_HEIGHT);
        state.detail_screens.append(&image);
        load_remote_image(state, &shot.url, &image, SCREENSHOT_HEIGHT);
    }
    state.detail_screens_scroller.set_visible(!game.screenshots.is_empty());

    state.detail_status.set_visible(false);
    state.detail_progress.set_visible(false);
    state.detail_progress_label.set_visible(false);

    *state.current_game.borrow_mut() = Some(game);
    update_detail_buttons(state);

    state.inner_stack.set_visible_child_name("detail");
    state.detail_install_button.grab_focus();
}

fn update_detail_buttons(state: &Rc<StorePageState>) {
    let Some(game) = state.current_game.borrow().clone() else { return };
    let installed = app_store::is_installed(&state.installed.borrow(), &game);
    let snapd_ok = app_store::snapd_available();
    let busy = state.installing.get();

    state.detail_install_button.set_visible(!installed && !busy);
    state.detail_install_button.set_sensitive(snapd_ok);
    state.detail_install_button.set_label(if snapd_ok {
        "Install"
    } else {
        "Store unavailable"
    });

    state.detail_remove_button.set_visible(installed && game.removable && !busy);
    state.detail_remove_button.set_sensitive(snapd_ok);

    // "Part of the base system" - the "games that were part of the
    // model for the Ubuntu Core appliance should not be removable"
    // design goal, surfaced as a plain note rather than a disabled
    // Remove button (nothing to click makes "why can't I remove this"
    // more confusing, not less).
    state.detail_not_removable_note.set_visible(installed && !game.removable && !busy);
}

fn start_install_ui(state: &Rc<StorePageState>) {
    let Some(game) = state.current_game.borrow().clone() else { return };
    begin_install_or_remove(state, app_store::start_install(game), "Installing\u{2026}");
}

fn start_remove_ui(state: &Rc<StorePageState>) {
    let Some(game) = state.current_game.borrow().clone() else { return };
    if !game.removable {
        return;
    }
    begin_install_or_remove(state, app_store::start_remove(game), "Removing\u{2026}");
}

fn begin_install_or_remove(state: &Rc<StorePageState>, rx: Receiver<InstallEvent>, initial_label: &str) {
    state.installing.set(true);
    state.detail_install_button.set_visible(false);
    state.detail_remove_button.set_visible(false);
    state.detail_not_removable_note.set_visible(false);
    state.detail_status.set_visible(false);
    state.detail_progress.set_visible(true);
    state.detail_progress.set_fraction(0.0);
    state.detail_progress_label.set_visible(true);
    state.detail_progress_label.set_text(initial_label);

    if let Some(source) = state.install_poll_source.borrow_mut().take() {
        source.remove();
    }

    let store_state = state.clone();
    let source = glib::source::timeout_add_local(CHANNEL_POLL, move || match rx.try_recv() {
        Ok(InstallEvent::Progress { label, done, total }) => {
            store_state.detail_progress_label.set_text(&label);
            if total > 0 {
                store_state.detail_progress.set_fraction((done as f64 / total as f64).clamp(0.0, 1.0));
            } else {
                store_state.detail_progress.pulse();
            }
            glib::ControlFlow::Continue
        }
        Ok(InstallEvent::Done) => {
            finish_install_or_remove(&store_state, None);
            glib::ControlFlow::Break
        }
        Ok(InstallEvent::Error(error)) => {
            finish_install_or_remove(&store_state, Some(error));
            glib::ControlFlow::Break
        }
        Err(std::sync::mpsc::TryRecvError::Empty) => glib::ControlFlow::Continue,
        Err(std::sync::mpsc::TryRecvError::Disconnected) => {
            finish_install_or_remove(&store_state, Some("lost contact with snapd".to_string()));
            glib::ControlFlow::Break
        }
    });
    *state.install_poll_source.borrow_mut() = Some(source);
}

fn finish_install_or_remove(state: &Rc<StorePageState>, error: Option<String>) {
    state.installing.set(false);
    *state.install_poll_source.borrow_mut() = None;
    state.detail_progress.set_visible(false);
    state.detail_progress_label.set_visible(false);

    refresh_installed(state);
    rebuild_grid(state);
    update_detail_buttons(state);

    if let Some(error) = error {
        state.detail_status.set_text(&format!("Failed: {error}"));
        state.detail_status.set_visible(true);
    } else if let Some(callback) = state.on_changed.borrow().as_ref() {
        callback();
    }
}

// ------------------------------------------------------------ lifecycle

/// Called every time the Store view is shown (see `main.rs`'s
/// `show_overlay()`) - always defaults back to the browse view (not
/// wherever it was left), matching the QAM's own "always resets" choice
/// for the same reason: this is meant as a deliberate destination you
/// navigate *to*, not a place worth remembering scroll/detail position
/// in across visits.
pub fn on_show(state: &Rc<StorePageState>) {
    show_browse(state);
    refresh_installed(state);
    refresh_catalog(state);
    rebuild_grid(state);
}

pub fn focus_default(state: &Rc<StorePageState>) {
    if state.inner_stack.visible_child_name().as_deref() == Some("detail") {
        state.detail_install_button.grab_focus();
    } else {
        state.search_entry.grab_focus();
    }
}

pub fn handle_button(state: &Rc<StorePageState>, root_window: &gtk::Window, button: PadButton) -> StoreAction {
    if state.osk_widget.is_visible() {
        match button {
            PadButton::Up => {
                if let Some(widget) = &state.osk_widget.first_child() {
                    widget.child_focus(gtk::DirectionType::Up);
                }
            }
            PadButton::Down => {
                state.osk_widget.child_focus(gtk::DirectionType::Down);
            }
            PadButton::Left => {
                state.osk_widget.child_focus(gtk::DirectionType::Left);
            }
            PadButton::Right => {
                state.osk_widget.child_focus(gtk::DirectionType::Right);
            }
            PadButton::A => {
                if let Some(focus) = gtk::prelude::GtkWindowExt::focus(root_window) {
                    if let Some(button) = focus.downcast_ref::<gtk::Button>() {
                        button.emit_clicked();
                    }
                }
            }
            PadButton::B => hide_osk(state),
            PadButton::X => osk_backspace(state),
            PadButton::Y => set_osk_shift(state, !state.osk_shift_active.get()),
            _ => {}
        }
        return StoreAction::Handled;
    }

    let in_detail = state.inner_stack.visible_child_name().as_deref() == Some("detail");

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
            if let Some(focus) = gtk::prelude::GtkWindowExt::focus(root_window) {
                if let Ok(editable) = focus.clone().downcast::<gtk::Editable>() {
                    show_for_search_entry(state);
                    let _ = editable;
                } else if let Some(button) = focus.downcast_ref::<gtk::Button>() {
                    button.emit_clicked();
                }
            }
        }
        PadButton::B => {
            if in_detail {
                show_browse(state);
                state.search_entry.grab_focus();
            } else {
                return StoreAction::RequestClose;
            }
        }
        _ => {}
    }

    StoreAction::Handled
}

// ---------------------------------------------------------------- build

#[allow(clippy::type_complexity)]
fn build_detail_page() -> (
    gtk::Widget,
    gtk::Image,
    gtk::Label,
    gtk::Label,
    gtk::Label,
    gtk::Label,
    gtk::Box,
    gtk::Widget,
    gtk::Button,
    gtk::Button,
    gtk::Label,
    gtk::ProgressBar,
    gtk::Label,
    gtk::Label,
) {
    let root = gtk::Box::new(gtk::Orientation::Vertical, 18);
    root.add_css_class("store-detail");

    let header = gtk::Box::new(gtk::Orientation::Horizontal, 24);
    let icon = gtk::Image::from_icon_name("application-x-executable");
    icon.set_pixel_size(DETAIL_ICON_SIZE);
    icon.add_css_class("app-icon-frame");
    header.append(&icon);

    let title_box = gtk::Box::new(gtk::Orientation::Vertical, 6);
    let title = gtk::Label::new(None);
    title.add_css_class("store-detail-title");
    title.set_halign(gtk::Align::Start);
    title.set_xalign(0.0);
    let publisher = gtk::Label::new(None);
    publisher.add_css_class("store-detail-publisher");
    publisher.set_halign(gtk::Align::Start);
    publisher.set_xalign(0.0);
    let summary = gtk::Label::new(None);
    summary.add_css_class("store-detail-summary");
    summary.set_halign(gtk::Align::Start);
    summary.set_xalign(0.0);
    summary.set_wrap(true);
    title_box.append(&title);
    title_box.append(&publisher);
    title_box.append(&summary);
    header.append(&title_box);
    root.append(&header);

    let screens = gtk::Box::new(gtk::Orientation::Horizontal, 12);
    let screens_scroller = gtk::ScrolledWindow::new();
    screens_scroller.set_policy(gtk::PolicyType::Automatic, gtk::PolicyType::Never);
    screens_scroller.set_child(Some(&screens));
    screens_scroller.set_min_content_height(SCREENSHOT_HEIGHT + 16);
    root.append(&screens_scroller);

    let description = gtk::Label::new(None);
    description.add_css_class("store-detail-description");
    description.set_wrap(true);
    description.set_halign(gtk::Align::Start);
    description.set_xalign(0.0);
    description.set_justify(gtk::Justification::Left);
    root.append(&description);

    let action_row = gtk::Box::new(gtk::Orientation::Horizontal, 16);
    let install_button = gtk::Button::with_label("Install");
    install_button.add_css_class("settings-tile");
    let remove_button = gtk::Button::with_label("Remove");
    remove_button.add_css_class("settings-tile");
    remove_button.add_css_class("destructive-action");
    let not_removable_note = gtk::Label::new(Some("Part of the base system \u{2014} cannot be removed."));
    not_removable_note.add_css_class("settings-status-label");
    action_row.append(&install_button);
    action_row.append(&remove_button);
    action_row.append(&not_removable_note);
    root.append(&action_row);

    let progress = gtk::ProgressBar::new();
    progress.add_css_class("store-progress");
    progress.set_visible(false);
    let progress_label = gtk::Label::new(None);
    progress_label.add_css_class("settings-status-label");
    progress_label.set_visible(false);
    root.append(&progress);
    root.append(&progress_label);

    let status = gtk::Label::new(None);
    status.add_css_class("settings-status-label");
    status.set_visible(false);
    root.append(&status);

    let scroller = gtk::ScrolledWindow::new();
    scroller.set_policy(gtk::PolicyType::Never, gtk::PolicyType::Automatic);
    scroller.set_child(Some(&root));
    scroller.set_vexpand(true);

    (
        scroller.upcast(),
        icon,
        title,
        publisher,
        summary,
        description,
        screens,
        screens_scroller.upcast(),
        install_button,
        remove_button,
        not_removable_note,
        progress,
        progress_label,
        status,
    )
}

pub fn build_store_page() -> Rc<StorePageState> {
    // ------------------------------------------------------------ browse
    let browse_root = gtk::Box::new(gtk::Orientation::Vertical, 0);

    let search_row = gtk::Box::new(gtk::Orientation::Horizontal, 12);
    search_row.add_css_class("store-search-row");
    let search_entry = gtk::Entry::new();
    search_entry.set_placeholder_text(Some("Search games\u{2026}"));
    search_entry.add_css_class("settings-entry");
    search_entry.set_hexpand(true);
    search_row.append(&search_entry);
    browse_root.append(&search_row);

    let empty_label = gtk::Label::new(Some("No games match your search."));
    empty_label.add_css_class("settings-status-label");
    empty_label.set_visible(false);
    browse_root.append(&empty_label);

    let browse_status = gtk::Label::new(None);
    browse_status.add_css_class("settings-status-label");
    browse_status.set_visible(false);
    browse_root.append(&browse_status);

    let grid = gtk::FlowBox::new();
    grid.set_selection_mode(gtk::SelectionMode::None);
    grid.set_homogeneous(true);
    grid.set_min_children_per_line(2);
    grid.set_max_children_per_line(5);
    grid.set_row_spacing(28);
    grid.set_column_spacing(28);
    grid.add_css_class("app-grid");
    grid.set_halign(gtk::Align::Center);
    grid.set_valign(gtk::Align::Start);

    let grid_scroller = gtk::ScrolledWindow::new();
    grid_scroller.set_policy(gtk::PolicyType::Never, gtk::PolicyType::Automatic);
    grid_scroller.set_child(Some(&grid));
    grid_scroller.set_vexpand(true);
    grid_scroller.add_css_class("grid-scroller");
    browse_root.append(&grid_scroller);

    // ------------------------------------------------------------ detail
    let (
        detail_widget,
        detail_icon,
        detail_title,
        detail_publisher,
        detail_summary,
        detail_description,
        detail_screens,
        detail_screens_scroller,
        detail_install_button,
        detail_remove_button,
        detail_not_removable_note,
        detail_progress,
        detail_progress_label,
        detail_status,
    ) = build_detail_page();

    let inner_stack = gtk::Stack::new();
    inner_stack.add_named(&browse_root, Some("browse"));
    inner_stack.add_named(&detail_widget, Some("detail"));
    inner_stack.set_visible_child_name("browse");

    // ------------------------------------------------------------ osk
    let (osk_root, osk_first_key, osk_shift_button, osk_key_buttons) = build_osk_grid();
    osk_root.set_visible(false);
    let osk_char_buttons = osk::char_buttons(&osk_key_buttons);

    let overlay = gtk::Overlay::new();
    overlay.set_child(Some(&inner_stack));

    let osk_scroller = gtk::ScrolledWindow::new();
    osk_scroller.set_policy(gtk::PolicyType::Never, gtk::PolicyType::Automatic);
    osk_scroller.set_child(Some(&osk_root));
    osk_scroller.set_propagate_natural_height(true);
    osk_scroller.set_min_content_height(0);
    osk_scroller.set_valign(gtk::Align::End);
    osk_scroller.set_halign(gtk::Align::Fill);
    osk_scroller.set_focusable(false);
    overlay.add_overlay(&osk_scroller);

    let state = Rc::new(StorePageState {
        root: overlay.upcast(),
        inner_stack,
        search_entry,
        grid,
        empty_label,
        browse_status,
        detail_icon,
        detail_title,
        detail_publisher,
        detail_summary,
        detail_description,
        detail_screens,
        detail_screens_scroller,
        detail_install_button,
        detail_remove_button,
        detail_not_removable_note,
        detail_progress,
        detail_progress_label,
        detail_status,
        catalog: RefCell::new(Vec::new()),
        installed: RefCell::new(Vec::new()),
        query: RefCell::new(String::new()),
        current_game: RefCell::new(None),
        fetch_poll_source: RefCell::new(None),
        install_poll_source: RefCell::new(None),
        installing: Cell::new(false),
        on_changed: RefCell::new(None),
        image_cache: RefCell::new(HashMap::new()),
        osk_widget: osk_root,
        osk_first_key,
        osk_shift_button,
        osk_char_buttons,
        osk_shift_active: Cell::new(false),
        osk_local_entry: RefCell::new(None),
    });

    for (button, kind, ch) in osk_key_buttons {
        let state = state.clone();
        button.connect_clicked(move |_| press_osk_key(&state, kind, ch));
    }

    attach_osk_on_tap(&state, &state.search_entry.clone());

    {
        let state = state.clone();
        let entry = state.search_entry.clone();
        entry.connect_changed(move |_| apply_search_filter(&state));
    }

    {
        let state = state.clone();
        let button = state.detail_install_button.clone();
        button.connect_clicked(move |_| start_install_ui(&state));
    }
    {
        let state = state.clone();
        let button = state.detail_remove_button.clone();
        button.connect_clicked(move |_| start_remove_ui(&state));
    }

    state
}
