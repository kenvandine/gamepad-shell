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
/// Inline preview height inside the detail page - deliberately modest
/// (a taste of the artwork, not the main event) since the real viewing
/// experience is the popover below.
const SCREENSHOT_HEIGHT: i32 = 220;
/// Margin left around the popover's centered panel when open - the
/// panel itself expands to fill whatever space is left on the actual
/// device's screen (rather than requesting a fixed pixel size that
/// could overflow a smaller display), so "most of the vertical space"
/// scales correctly across every supported resolution.
const SCREENSHOT_POPOVER_MARGIN: i32 = 56;
/// Crossfade/slide duration for stepping between screenshots - short
/// enough to feel responsive to a shoulder-button tap, long enough to
/// actually read as motion rather than a flicker (matches the ~200ms
/// "snappy but visible" feel `main.rs`'s own view-switch animations use
/// elsewhere in the shell).
const SCREENSHOT_TRANSITION_MS: u32 = 220;
/// Left-stick deflection past which `handle_stick_axis()` treats a screenshot
/// flip as pressed - a "flick" gesture (one flip per push past this, not a
/// continuous repeat), mirrored after `trigger_pressed()`'s own digital-
/// from-analog shape.
const SCREENSHOT_STICK_PRESS: f64 = 0.6;
/// Below this, `handle_stick_axis()` re-arms so the next push past
/// `SCREENSHOT_STICK_PRESS` fires again - the hysteresis gap between the two
/// stops a deflection resting near the threshold from chattering between
/// screenshots.
const SCREENSHOT_STICK_RELEASE: f64 = 0.3;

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
    /// The screenshot carousel: one named page per screenshot
    /// (`"0"`, `"1"`, ...), stepped with `GtkStack`'s own slide
    /// transition rather than a hand-rolled animation - see
    /// `go_to_screenshot()`. Each page is a flat, borderless button
    /// wrapping a `GtkPicture` (not a bare image) so activating the
    /// current screenshot (click, or **A** once it has focus) is what
    /// opens `screenshot_popover` - see `open_screenshot_popover()`.
    detail_screens_stack: gtk::Stack,
    /// The composite widget (stack + overlaid prev/next buttons +
    /// indicator label) - this whole thing gets *reparented* between
    /// `inline_screens_slot` (its home inside the normal detail page
    /// layout) and the popover's own content box when the popover opens
    /// and closes, rather than existing as two separate copies. See
    /// `open_screenshot_popover()`/`close_screenshot_popover()`.
    detail_screens_viewer: gtk::Widget,
    /// Stable placeholder `detail_screens_viewer` normally lives in,
    /// inside the regular (non-popover) detail page flow - reparenting
    /// a GTK widget requires somewhere stable to put it back.
    inline_screens_slot: gtk::Box,
    detail_screens_prev: gtk::Button,
    detail_screens_next: gtk::Button,
    detail_screens_indicator: gtk::Label,
    /// The "most of the vertical space" screenshot viewer this
    /// feature's design asked for - a custom full-screen backdrop
    /// (added as an overlay layer on the store page's own `gtk::Overlay`,
    /// same pattern this file's own OSK overlay uses) rather than a
    /// native `GtkPopover`: a `GtkPopover`'s surface-positioning logic
    /// anchors relative to a parent widget's rectangle and has no
    /// "center on screen" mode, whereas a plain `GtkBox` with
    /// `halign`/`valign` set to `Center` centers its content reliably
    /// using ordinary GTK layout, regardless of where the triggering
    /// screenshot happens to sit on the (scrollable) detail page.
    screenshot_popover: gtk::Box,
    /// The centered panel inside `screenshot_popover` -
    /// `open_screenshot_popover()` appends `detail_screens_viewer` into
    /// this each time it opens; `close_screenshot_popover()` moves it
    /// back out.
    screenshot_popover_box: gtk::Box,
    /// Which page of `detail_screens_stack` is current - kept alongside
    /// the stack's own child name so `next_screenshot()`/
    /// `prev_screenshot()` don't need to parse it back out of a string
    /// on every step.
    screenshot_index: Cell<usize>,
    screenshot_count: Cell<usize>,
    /// Left-stick "armed" state for `handle_stick_axis()`'s flick gesture -
    /// `true` once a push has fired a flip, cleared once the stick returns
    /// past `SCREENSHOT_STICK_RELEASE`, so holding the stick over doesn't
    /// repeat-fire every axis event.
    screenshot_stick_armed: Cell<bool>,
    detail_install_button: gtk::Button,
    detail_remove_button: gtk::Button,
    detail_not_removable_note: gtk::Label,
    detail_progress: gtk::ProgressBar,
    detail_progress_label: gtk::Label,
    detail_status: gtk::Label,

    catalog: RefCell<Vec<CatalogGame>>,
    installed: RefCell<Vec<InstalledSnap>>,
    /// Every snap name the device's model assertion requires - see
    /// `app_store::is_removable()`'s doc comment for why this, not the
    /// catalog's own `removable` flag, is the authoritative "not
    /// removable" signal. Refreshed alongside `installed` (same
    /// `refresh_installed()` call) since both only change on Store-view
    /// open or after an install/remove completes.
    model_snaps: RefCell<Vec<String>>,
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

/// Same fetch/cache/poll machinery as `load_remote_image()`, but for a
/// `GtkPicture` rather than a `GtkImage` - screenshots use `Picture` (not
/// `Image`) so `ContentFit::Contain` can scale each one to fill whatever
/// size the carousel currently has, inline or blown up in
/// `screenshot_popover`, without the "quite small" fixed-icon-style
/// sizing `GtkImage`'s `pixel_size` gives.
fn load_remote_picture(state: &Rc<StorePageState>, url: &str, picture: &gtk::Picture) {
    if url.is_empty() {
        return;
    }

    if let Some(texture) = state.image_cache.borrow().get(url) {
        picture.set_paintable(Some(texture));
        return;
    }

    let (tx, rx) = std::sync::mpsc::sync_channel(1);
    let url_owned = url.to_string();
    std::thread::spawn(move || {
        let result = fetch_image_bytes(&url_owned);
        let _ = tx.send(result);
    });

    let state = state.clone();
    let picture = picture.clone();
    let url_owned = url.to_string();
    let rx: Receiver<Result<Vec<u8>, String>> = rx;
    glib::source::timeout_add_local(CHANNEL_POLL, move || match rx.try_recv() {
        Ok(Ok(bytes)) => {
            if let Ok(texture) = gtk::gdk::Texture::from_bytes(&glib::Bytes::from(&bytes)) {
                picture.set_paintable(Some(&texture));
                state.image_cache.borrow_mut().insert(url_owned.clone(), texture);
            }
            glib::ControlFlow::Break
        }
        Ok(Err(error)) => {
            tracing::debug!(url = %url_owned, %error, "store screenshot fetch failed");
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
    close_screenshot_popover(state);
    state.inner_stack.set_visible_child_name("browse");
}

fn refresh_installed(state: &Rc<StorePageState>) {
    match snapd_client::list_installed() {
        Ok(list) => *state.installed.borrow_mut() = list,
        Err(error) => tracing::debug!(%error, "could not list installed snaps"),
    }
    match snapd_client::list_model_snaps() {
        Ok(names) => *state.model_snaps.borrow_mut() = names,
        Err(error) => tracing::debug!(%error, "could not list model snaps"),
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
    close_screenshot_popover(state);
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

    populate_screenshots(state, &game);

    state.detail_status.set_visible(false);
    state.detail_progress.set_visible(false);
    state.detail_progress_label.set_visible(false);

    *state.current_game.borrow_mut() = Some(game);
    update_detail_buttons(state);

    state.inner_stack.set_visible_child_name("detail");
    state.detail_install_button.grab_focus();
}

/// (Re)builds the screenshot carousel for `game`: one named `GtkStack`
/// page per screenshot, always starting on page 0 with no transition
/// (`GtkStackTransitionType::None`, restored to `SlideLeftRight`
/// immediately after) so reopening the detail page never animates in
/// from whatever page a previous game happened to be left on. Downloads
/// every screenshot up front, same as the row-of-images layout this
/// replaced - a curated catalog entry only has a handful of screenshots,
/// so there is no paging-heavy image count to worry about deferring.
fn populate_screenshots(state: &Rc<StorePageState>, game: &CatalogGame) {
    while let Some(child) = state.detail_screens_stack.first_child() {
        state.detail_screens_stack.remove(&child);
    }

    let transition = state.detail_screens_stack.transition_type();
    state.detail_screens_stack.set_transition_type(gtk::StackTransitionType::None);

    for (index, shot) in game.screenshots.iter().enumerate() {
        let picture = gtk::Picture::new();
        picture.set_content_fit(gtk::ContentFit::Contain);
        picture.set_can_shrink(true);
        picture.add_css_class("store-screenshot");

        // Wrapped in a flat, borderless button rather than a bare
        // picture: this is the only trigger `open_screenshot_popover()`
        // needs - clicking (or, once it has D-pad focus, pressing **A**
        // via the existing generic "focused button -> emit_clicked()"
        // routing in `handle_button()`) is what opens the popover, with
        // no extra special-case wiring required here.
        let trigger = gtk::Button::new();
        trigger.add_css_class("store-screenshot-trigger");
        trigger.set_child(Some(&picture));
        {
            let state = state.clone();
            trigger.connect_clicked(move |_| open_screenshot_popover(&state));
        }

        state.detail_screens_stack.add_named(&trigger, Some(&index.to_string()));
        load_remote_picture(state, &shot.url, &picture);
    }

    state.screenshot_count.set(game.screenshots.len());
    state.screenshot_index.set(0);
    if !game.screenshots.is_empty() {
        state.detail_screens_stack.set_visible_child_name("0");
    }
    state.detail_screens_stack.set_transition_type(transition);

    state.detail_screens_viewer.set_visible(!game.screenshots.is_empty());
    let multiple = game.screenshots.len() > 1;
    state.detail_screens_prev.set_visible(multiple);
    state.detail_screens_next.set_visible(multiple);
    update_screenshot_indicator(state);
}

fn update_screenshot_indicator(state: &Rc<StorePageState>) {
    let count = state.screenshot_count.get();
    if count > 1 {
        state.detail_screens_indicator.set_visible(true);
        state.detail_screens_indicator.set_text(&format!("{} / {}", state.screenshot_index.get() + 1, count));
    } else {
        state.detail_screens_indicator.set_visible(false);
    }
}

/// Steps the carousel to `new_index`, sliding left for `forward` steps
/// and right otherwise - `GtkStack` picks the slide direction from
/// `set_transition_type()` rather than from the two child names, so this
/// has to be set explicitly on every step (see `GtkStackTransitionType`'s
/// own docs: `SlideLeft`/`SlideRight` are unconditional, unlike
/// `SlideLeftRight` which infers direction from sibling order and would
/// pick the wrong one here since pages are added once, up front, not in
/// visit order).
fn go_to_screenshot(state: &Rc<StorePageState>, new_index: usize, forward: bool) {
    let count = state.screenshot_count.get();
    if count == 0 {
        return;
    }
    state.screenshot_index.set(new_index);
    state.detail_screens_stack.set_transition_type(if forward {
        gtk::StackTransitionType::SlideLeft
    } else {
        gtk::StackTransitionType::SlideRight
    });
    state.detail_screens_stack.set_visible_child_name(&new_index.to_string());
    update_screenshot_indicator(state);
}

/// Wraps forward past the last screenshot back to the first - a
/// carousel, not a bounded strip, so the shoulder-button/arrow-button
/// shortcut never dead-ends.
fn next_screenshot(state: &Rc<StorePageState>) {
    let count = state.screenshot_count.get();
    if count == 0 {
        return;
    }
    let next = (state.screenshot_index.get() + 1) % count;
    go_to_screenshot(state, next, true);
}

fn prev_screenshot(state: &Rc<StorePageState>) {
    let count = state.screenshot_count.get();
    if count == 0 {
        return;
    }
    let prev = (state.screenshot_index.get() + count - 1) % count;
    go_to_screenshot(state, prev, false);
}

/// Blows the carousel up to fill most of the screen, centered: reparents
/// the live `detail_screens_viewer` widget out of its small inline slot
/// and into the centered panel inside `screenshot_popover`'s full-screen
/// backdrop, lets the stack expand to fill the panel (rather than
/// forcing a fixed pixel size that could overflow a smaller display),
/// then shows the backdrop. `close_screenshot_popover()` is the one
/// place that reverses this - called from **B** in `handle_button()` -
/// so there is exactly one reparent-back code path.
fn open_screenshot_popover(state: &Rc<StorePageState>) {
    if state.screenshot_count.get() == 0 {
        return;
    }
    if state.detail_screens_viewer.parent().as_ref() == Some(state.inline_screens_slot.upcast_ref()) {
        state.detail_screens_viewer.unparent();
        state.screenshot_popover_box.append(&state.detail_screens_viewer);
        state.detail_screens_stack.set_size_request(-1, -1);
        state.detail_screens_stack.set_vexpand(true);
        state.detail_screens_viewer.set_vexpand(true);
    }
    state.screenshot_popover.set_visible(true);
}

/// Reverses `open_screenshot_popover()`: moves `detail_screens_viewer`
/// back into its small inline slot, shrinks the stack back down to its
/// inline preview height, and hides the backdrop.
fn close_screenshot_popover(state: &Rc<StorePageState>) {
    if state.detail_screens_viewer.parent().as_ref() == Some(state.screenshot_popover_box.upcast_ref()) {
        state.detail_screens_viewer.unparent();
        state.inline_screens_slot.append(&state.detail_screens_viewer);
        state.detail_screens_viewer.set_vexpand(false);
        state.detail_screens_stack.set_vexpand(false);
        state.detail_screens_stack.set_size_request(-1, SCREENSHOT_HEIGHT);
    }
    state.screenshot_popover.set_visible(false);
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

    let removable = app_store::is_removable(&state.model_snaps.borrow(), &game);
    state.detail_remove_button.set_visible(installed && removable && !busy);
    state.detail_remove_button.set_sensitive(snapd_ok);

    // "Part of the base system" - the "games that were part of the
    // model for the Ubuntu Core appliance should not be removable"
    // design goal, surfaced as a plain note rather than a disabled
    // Remove button (nothing to click makes "why can't I remove this"
    // more confusing, not less).
    state.detail_not_removable_note.set_visible(installed && !removable && !busy);
}

fn start_install_ui(state: &Rc<StorePageState>) {
    let Some(game) = state.current_game.borrow().clone() else { return };
    begin_install_or_remove(state, app_store::start_install(game), "Installing\u{2026}");
}

fn start_remove_ui(state: &Rc<StorePageState>) {
    let Some(game) = state.current_game.borrow().clone() else { return };
    if !app_store::is_removable(&state.model_snaps.borrow(), &game) {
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
    if state.screenshot_popover.is_visible() {
        match button {
            PadButton::B => close_screenshot_popover(state),
            PadButton::Left | PadButton::L1 => prev_screenshot(state),
            PadButton::Right | PadButton::R1 => next_screenshot(state),
            _ => {}
        }
        return StoreAction::Handled;
    }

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
        PadButton::L1 if in_detail => prev_screenshot(state),
        PadButton::R1 if in_detail => next_screenshot(state),
        _ => {}
    }

    StoreAction::Handled
}

/// Left-stick counterpart to `handle_button()`'s D-pad/L1/R1 screenshot
/// navigation - `main.rs` calls this on every `GamepadEvent::StickAxis {
/// left: true, .. }` while the Store view is showing. Reacts in the same
/// two places `handle_button()`'s L1/R1 arm does (the popover, and the
/// inline carousel on the detail page) so the stick is a full substitute
/// for the bumpers, not just a popover-only shortcut.
pub fn handle_stick_axis(state: &Rc<StorePageState>, x: f64) {
    let in_detail = state.inner_stack.visible_child_name().as_deref() == Some("detail");
    if !state.screenshot_popover.is_visible() && !in_detail {
        return;
    }

    if state.screenshot_stick_armed.get() {
        if x.abs() < SCREENSHOT_STICK_RELEASE {
            state.screenshot_stick_armed.set(false);
        }
        return;
    }

    if x <= -SCREENSHOT_STICK_PRESS {
        state.screenshot_stick_armed.set(true);
        prev_screenshot(state);
    } else if x >= SCREENSHOT_STICK_PRESS {
        state.screenshot_stick_armed.set(true);
        next_screenshot(state);
    }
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
    gtk::Stack,
    gtk::Widget,
    gtk::Box,
    gtk::Button,
    gtk::Button,
    gtk::Label,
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

    // Screenshot carousel: a GtkStack (one named page per screenshot,
    // stepped with its own slide transition - see `go_to_screenshot()`)
    // with a round prev/next button overlaid at each edge and a "n / N"
    // indicator underneath. L1/R1 step it too (see `handle_button()`),
    // same "shoulder buttons page something" convention as
    // qam_ui.rs/settings_ui.rs's tab switching - these buttons are just
    // the pointer/focus-navigable equivalent of that shortcut.
    let screens_stack = gtk::Stack::new();
    screens_stack.set_transition_type(gtk::StackTransitionType::SlideLeftRight);
    screens_stack.set_transition_duration(SCREENSHOT_TRANSITION_MS);
    screens_stack.set_size_request(-1, SCREENSHOT_HEIGHT);
    screens_stack.add_css_class("store-screenshot-stack");

    let screens_overlay = gtk::Overlay::new();
    screens_overlay.set_child(Some(&screens_stack));

    let prev_button = gtk::Button::with_label("\u{2039}");
    prev_button.add_css_class("store-screenshot-nav");
    prev_button.set_halign(gtk::Align::Start);
    prev_button.set_valign(gtk::Align::Center);
    prev_button.set_visible(false);
    screens_overlay.add_overlay(&prev_button);

    let next_button = gtk::Button::with_label("\u{203A}");
    next_button.add_css_class("store-screenshot-nav");
    next_button.set_halign(gtk::Align::End);
    next_button.set_valign(gtk::Align::Center);
    next_button.set_visible(false);
    screens_overlay.add_overlay(&next_button);

    let screens_indicator = gtk::Label::new(None);
    screens_indicator.add_css_class("store-screenshot-indicator");
    screens_indicator.set_halign(gtk::Align::Center);
    screens_indicator.set_visible(false);

    let screens_viewer = gtk::Box::new(gtk::Orientation::Vertical, 8);
    screens_viewer.append(&screens_overlay);
    screens_viewer.append(&screens_indicator);

    // A stable placeholder in the normal detail-page flow for
    // `screens_viewer` to live in - it gets reparented out of here and
    // into `screenshot_popover_box` when the popover opens (see
    // `open_screenshot_popover()`), then back into this slot when it
    // closes.
    let inline_screens_slot = gtk::Box::new(gtk::Orientation::Vertical, 0);
    inline_screens_slot.append(&screens_viewer);
    root.append(&inline_screens_slot);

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
        screens_stack,
        screens_viewer.upcast(),
        inline_screens_slot,
        prev_button,
        next_button,
        screens_indicator,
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
        detail_screens_stack,
        detail_screens_viewer,
        detail_inline_screens_slot,
        detail_screens_prev,
        detail_screens_next,
        detail_screens_indicator,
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

    // ------------------------------------------------------------ screenshot popover
    // "Most of the vertical space" viewer for the currently-selected
    // screenshot - a full-screen backdrop layered on top of everything
    // else via this page's own `overlay` (the same "overlay layer"
    // pattern the OSK just above uses), with its panel centered using
    // plain `halign`/`valign` layout rather than `GtkPopover`'s
    // anchor-rectangle positioning, which has no "center on screen" mode
    // and would otherwise anchor near wherever the screenshot happens to
    // sit on the (scrollable) detail page rather than the middle of the
    // actual display.
    let screenshot_popover_hint = gtk::Label::new(Some("B to close \u{2022} \u{2039}/\u{203A}, LB/RB, or left stick to browse"));
    screenshot_popover_hint.add_css_class("store-screenshot-popover-hint");

    let screenshot_popover_box = gtk::Box::new(gtk::Orientation::Vertical, 8);
    screenshot_popover_box.add_css_class("store-screenshot-popover-box");
    // Fill/expand on both axes plus a symmetric margin, rather than a
    // fixed pixel size - the panel becomes "screen size minus a margin"
    // on whatever the real display resolution turns out to be, so it
    // both fills most of the vertical space *and* stays centered without
    // needing per-device tuning.
    screenshot_popover_box.set_halign(gtk::Align::Fill);
    screenshot_popover_box.set_valign(gtk::Align::Fill);
    screenshot_popover_box.set_hexpand(true);
    screenshot_popover_box.set_vexpand(true);
    screenshot_popover_box.set_margin_start(SCREENSHOT_POPOVER_MARGIN);
    screenshot_popover_box.set_margin_end(SCREENSHOT_POPOVER_MARGIN);
    screenshot_popover_box.set_margin_top(SCREENSHOT_POPOVER_MARGIN);
    screenshot_popover_box.set_margin_bottom(SCREENSHOT_POPOVER_MARGIN);
    screenshot_popover_box.append(&screenshot_popover_hint);

    // The backdrop itself fills the whole page (hence Fill/expand on
    // both axes) so its centered child panel lands in the middle of the
    // actual screen no matter where in the detail page the trigger was.
    let screenshot_popover = gtk::Box::new(gtk::Orientation::Vertical, 0);
    screenshot_popover.add_css_class("store-screenshot-popover");
    screenshot_popover.set_hexpand(true);
    screenshot_popover.set_vexpand(true);
    screenshot_popover.set_halign(gtk::Align::Fill);
    screenshot_popover.set_valign(gtk::Align::Fill);
    screenshot_popover.set_visible(false);
    screenshot_popover.append(&screenshot_popover_box);
    overlay.add_overlay(&screenshot_popover);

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
        detail_screens_stack,
        detail_screens_viewer,
        inline_screens_slot: detail_inline_screens_slot,
        detail_screens_prev,
        detail_screens_next,
        detail_screens_indicator,
        screenshot_popover,
        screenshot_popover_box,
        screenshot_index: Cell::new(0),
        screenshot_count: Cell::new(0),
        screenshot_stick_armed: Cell::new(false),
        detail_install_button,
        detail_remove_button,
        detail_not_removable_note,
        detail_progress,
        detail_progress_label,
        detail_status,
        catalog: RefCell::new(Vec::new()),
        installed: RefCell::new(Vec::new()),
        model_snaps: RefCell::new(Vec::new()),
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
    {
        let state = state.clone();
        let button = state.detail_screens_prev.clone();
        button.connect_clicked(move |_| prev_screenshot(&state));
    }
    {
        let state = state.clone();
        let button = state.detail_screens_next.clone();
        button.connect_clicked(move |_| next_screenshot(&state));
    }
    state
}


