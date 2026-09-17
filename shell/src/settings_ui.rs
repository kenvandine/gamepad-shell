// Gamepad Shell - integrated Settings page (GTK widget)
//
// A vertical rail of category tiles down the left side - wide screens
// have plenty of horizontal room, so a side rail costs nothing there,
// and unlike a top bar it never has to fight the content for width as
// display scale changes (see settings_display.rs's scale picker): it
// just scrolls up/down internally when it runs out of vertical room
// instead. The rail sits beside a content pane in a horizontal row,
// which itself sits above the hint bar in the vertical root box, and
// navigation is plain GTK focus moved with `child_focus()` - the axis
// swap from the old top-bar layout means Left/Right now step between
// the rail and content while Up/Down move within whichever one is
// focused, the mirror image of before. Category tiles are picked up by
// main.rs's existing focus-highlight mechanism (the "settings-tile" CSS
// class).
//
// Wires together the settings pages built by the sibling settings_*_ui
// modules (see CATEGORIES below for the current list) and routes gamepad
// input to whichever one is showing - including forwarding to that
// page's own embedded OSK, via the small `NetworkOskHandle`/
// `TimeOskHandle` types those two pages return (see their module doc
// comments for why a page-owned OSK cannot just be looked up
// generically).
//
// Copyright (C) 2026 Canonical Ltd.
// SPDX-License-Identifier: GPL-3.0-or-later

use std::rc::Rc;

use gtk4 as gtk;
use gtk::prelude::*;
use libadwaita as adw;

use gp_shell::gamepad::{PadButton, PadKind};
use gp_shell::ipc::IpcHandle;

use crate::build_hint_bar;

use gp_shell::settings_bluetooth_ui::BluetoothOskHandle;
use gp_shell::settings_display_ui::DisplayPageState;
use gp_shell::settings_network_ui::NetworkOskHandle;
use gp_shell::settings_perf_ui::PerfPageState;
use gp_shell::settings_time_ui::TimeOskHandle;
use gp_shell::{
    settings_about_ui, settings_audio_ui, settings_bluetooth_ui, settings_display_ui, settings_network_ui, settings_perf_ui,
    settings_time_ui,
};

struct Category {
    name: &'static str,
    label: &'static str,
    icon: &'static str,
}

const CATEGORIES: &[Category] = &[
    Category { name: "about", label: "About", icon: "dialog-information-symbolic" },
    Category { name: "network", label: "Network", icon: "network-wireless-symbolic" },
    Category { name: "bluetooth", label: "Bluetooth", icon: "bluetooth-active-symbolic" },
    Category { name: "display", label: "Display", icon: "video-display-symbolic" },
    Category { name: "audio", label: "Audio", icon: "audio-speakers-symbolic" },
    Category { name: "time", label: "Time", icon: "preferences-system-time-symbolic" },
    // Not speedometer-symbolic: that's Yaru/breeze-specific, absent from
    // Adwaita - confirmed broken (missing-image glyph) live on the
    // actual device, where the active icon theme falls back to Adwaita
    // for anything Yaru doesn't itself provide. power-profile-
    // performance-symbolic is a real freedesktop/GNOME icon name, so it
    // resolves regardless of which theme ends up active.
    Category { name: "performance", label: "Performance", icon: "power-profile-performance-symbolic" },
];

/// A page's embedded OSK, if it has one - see the module doc comment.
/// `None` covers About/Display, which have no text fields.
#[derive(Clone)]
enum PageOsk {
    None,
    Network(NetworkOskHandle),
    Bluetooth(BluetoothOskHandle),
    Time(TimeOskHandle),
}

impl PageOsk {
    fn widget(&self) -> Option<gtk::Widget> {
        match self {
            PageOsk::None => None,
            PageOsk::Network(handle) => Some(handle.widget()),
            PageOsk::Bluetooth(handle) => Some(handle.widget()),
            PageOsk::Time(handle) => Some(handle.widget()),
        }
    }

    fn is_visible(&self) -> bool {
        match self {
            PageOsk::None => false,
            PageOsk::Network(handle) => handle.is_visible(),
            PageOsk::Bluetooth(handle) => handle.is_visible(),
            PageOsk::Time(handle) => handle.is_visible(),
        }
    }

    fn hide(&self) {
        match self {
            PageOsk::None => {}
            PageOsk::Network(handle) => handle.hide(),
            PageOsk::Bluetooth(handle) => handle.hide(),
            PageOsk::Time(handle) => handle.hide(),
        }
    }

    fn backspace(&self) {
        match self {
            PageOsk::None => {}
            PageOsk::Network(handle) => handle.backspace(),
            PageOsk::Bluetooth(handle) => handle.backspace(),
            PageOsk::Time(handle) => handle.backspace(),
        }
    }

    fn toggle_shift(&self) {
        match self {
            PageOsk::None => {}
            PageOsk::Network(handle) => handle.toggle_shift(),
            PageOsk::Bluetooth(handle) => handle.toggle_shift(),
            PageOsk::Time(handle) => handle.toggle_shift(),
        }
    }

    fn show_for_editable(&self, entry: gtk::Editable) {
        match self {
            PageOsk::None => {}
            PageOsk::Network(handle) => handle.show_for_editable(entry),
            PageOsk::Bluetooth(handle) => handle.show_for_editable(entry),
            PageOsk::Time(handle) => handle.show_for_editable(entry),
        }
    }
}

pub struct SettingsPageState {
    root: gtk::Widget,
    content: gtk::Stack,
    category_buttons: Vec<gtk::Button>,
    /// Same order as `CATEGORIES`.
    page_osks: Vec<PageOsk>,
    /// Same order as `CATEGORIES` - `Some` only for pages with no
    /// focusable widgets of their own (the About page: see its module
    /// doc comment) naming that page's own `ScrolledWindow`. Doubles as
    /// the explicit Right-entry fallback target (see `PadButton::Right`)
    /// and, via its `vadjustment()`, the Up/Down manual-scroll fallback
    /// in `scroll_or_focus()`.
    page_scroll_targets: Vec<Option<gtk::ScrolledWindow>>,
    display: Rc<DisplayPageState>,
    perf: Rc<PerfPageState>,
    /// This page's own hint bar glyphs, folded into main.rs's
    /// `ShellState::hint_glyphs` at overlay construction (see
    /// `hint_glyphs()` below) so `refresh_hint_glyphs()` relabels them
    /// for the real controller kind along with every other view's.
    hint_glyphs: Vec<(gtk::Label, PadButton)>,
    /// The hint bar's (A) *text* label - see `refresh_a_hint()`.
    a_hint_label: gtk::Label,
}

/// See `SettingsPageState::hint_glyphs`'s doc comment.
pub fn hint_glyphs(state: &SettingsPageState) -> Vec<(gtk::Label, PadButton)> {
    state.hint_glyphs.clone()
}

/// What the caller (main.rs) should do after routing a button through
/// this page - `RequestClose` tells main.rs to hide the overlay.
#[derive(PartialEq, Eq)]
pub enum SettingsAction {
    Handled,
    RequestClose,
}

pub fn widget(state: &Rc<SettingsPageState>) -> gtk::Widget {
    state.root.clone()
}

/// Explicit fan-out to the Display and Performance pages' IPC handling -
/// see settings_display_ui.rs's module doc comment for why this cannot
/// just be an independent signal subscription.
pub fn handle_ipc_command(state: &Rc<SettingsPageState>, command: &str) {
    settings_display_ui::handle_ipc_command(&state.display, command);
    settings_perf_ui::handle_ipc_command(&state.perf, command);
}

fn select_category(state: &Rc<SettingsPageState>, index: usize) {
    state.content.set_visible_child_name(CATEGORIES[index].name);
}

/// LB/RB one-touch tab switching (UI_UX_POLISH_PLAN.md §2, "Bumper-First
/// Hierarchy") - unlike the tile row's own Left/Right child_focus()
/// traversal, this works from anywhere in the view, including deep
/// inside a page's content, and always lands focus back on the newly
/// selected category's tile so the switch is visually unambiguous.
fn step_category(state: &Rc<SettingsPageState>, delta: i32) {
    let count = CATEGORIES.len() as i32;
    let current = current_category_index(state) as i32;
    let next = (current + delta).rem_euclid(count) as usize;
    select_category(state, next);
    state.category_buttons[next].grab_focus();
}

/// Up/Down within the content pane: normally just moves focus, but a
/// page with no focusable widgets at all (the About page) has nothing
/// for that to land on, so `child_focus()` is a silent no-op there -
/// detected here by comparing focus before and after, and worked around
/// by scrolling that page's own `ScrolledWindow` by hand instead (see
/// `page_scroll_targets`' doc comment).
fn scroll_or_focus(state: &Rc<SettingsPageState>, root_window: &gtk::Window, before: Option<&gtk::Widget>, direction: gtk::DirectionType) {
    state.root.child_focus(direction);
    let after = gtk::prelude::GtkWindowExt::focus(root_window);
    if !same_widget(before, after.as_ref()) {
        return;
    }
    let Some(target) = &state.page_scroll_targets[current_category_index(state)] else {
        return;
    };
    let adjustment = target.vadjustment();
    let step = adjustment.step_increment().max(48.0);
    let delta = if direction == gtk::DirectionType::Up { -step } else { step };
    let upper = (adjustment.upper() - adjustment.page_size()).max(adjustment.lower());
    adjustment.set_value((adjustment.value() + delta).clamp(adjustment.lower(), upper));
}

fn current_category_index(state: &Rc<SettingsPageState>) -> usize {
    let visible = state.content.visible_child_name();
    CATEGORIES.iter().position(|category| Some(category.name) == visible.as_deref()).unwrap_or(0)
}

/// Same helper as main.rs's own same_widget() - `gtk::Widget` doesn't
/// implement `PartialEq` itself (only via `==` on the concrete subclass
/// types, which `Option<gtk::Widget>` values here aren't), so pointer
/// identity is compared through `Widget::eq`'s underlying `GObject`
/// comparison by hand instead.
fn same_widget(a: Option<&gtk::Widget>, b: Option<&gtk::Widget>) -> bool {
    match (a, b) {
        (Some(a), Some(b)) => a == b,
        (None, None) => true,
        _ => false,
    }
}

pub fn focus_default(state: &Rc<SettingsPageState>) {
    select_category(state, 0);
    state.category_buttons[0].grab_focus();
    refresh_a_hint(state, None);
}

/// UI_UX_POLISH_PLAN.md §2 "Text Inputs": filter/address fields gave no
/// on-screen sign that (A) opens the keyboard rather than just
/// "selecting" - unlike a button, pressing (A) on a focused
/// `gtk::Editable` opens the OSK (see the (A) branch below), so the
/// hint bar's (A) label flips to name that explicitly whenever focus is
/// on one. Called after every button dispatch (focus may have just
/// moved) rather than wired to a focus signal, since main.rs already
/// re-enters this module on every gamepad press anyway.
fn refresh_a_hint(state: &Rc<SettingsPageState>, root_window: Option<&gtk::Window>) {
    let on_editable = root_window
        .and_then(gtk::prelude::GtkWindowExt::focus)
        .is_some_and(|focus| focus.downcast::<gtk::Editable>().is_ok());
    state.a_hint_label.set_text(if on_editable { "Keyboard" } else { "Select" });
}

pub fn handle_button(state: &Rc<SettingsPageState>, root_window: &gtk::Window, button: PadButton) -> SettingsAction {
    let action = handle_button_inner(state, root_window, button);
    refresh_a_hint(state, Some(root_window));
    action
}

fn handle_button_inner(state: &Rc<SettingsPageState>, root_window: &gtk::Window, button: PadButton) -> SettingsAction {
    let osk = state.page_osks[current_category_index(state)].clone();

    if osk.is_visible() {
        match button {
            PadButton::Up => {
                if let Some(widget) = osk.widget() {
                    widget.child_focus(gtk::DirectionType::Up);
                }
            }
            PadButton::Down => {
                if let Some(widget) = osk.widget() {
                    widget.child_focus(gtk::DirectionType::Down);
                }
            }
            PadButton::Left => {
                if let Some(widget) = osk.widget() {
                    widget.child_focus(gtk::DirectionType::Left);
                }
            }
            PadButton::Right => {
                if let Some(widget) = osk.widget() {
                    widget.child_focus(gtk::DirectionType::Right);
                }
            }
            PadButton::A => {
                if let Some(focus) = gtk::prelude::GtkWindowExt::focus(root_window) {
                    // Not focus.activate() - confirmed live (a standalone
                    // gtk4-rs repro against this exact GTK 4.22 build)
                    // that gtk_widget_activate() only fires GtkButton's
                    // own "activate" signal, never "clicked" - every
                    // connect_clicked() handler in this codebase (every
                    // OSK key button included) was unreachable by
                    // gamepad as a result. Emitting "clicked" directly is
                    // what actually triggers them.
                    if let Some(button) = focus.downcast_ref::<gtk::Button>() {
                        button.emit_clicked();
                    }
                }
            }
            PadButton::B => osk.hide(),
            PadButton::X => osk.backspace(),
            PadButton::Y => osk.toggle_shift(),
            _ => {}
        }
        return SettingsAction::Handled;
    }

    let focus = gtk::prelude::GtkWindowExt::focus(root_window);

    match button {
        PadButton::Up => scroll_or_focus(state, root_window, focus.as_ref(), gtk::DirectionType::Up),
        PadButton::Down => scroll_or_focus(state, root_window, focus.as_ref(), gtk::DirectionType::Down),
        PadButton::Left => {
            state.root.child_focus(gtk::DirectionType::Left);
            // Carried over from the old top-bar layout's analogous
            // Up-direction fixups (same axis, transposed): defends
            // against the same two failure shapes if the rail's plain
            // vertical Box turns out to share GtkFlowBox's child_focus()
            // quirks under real gamepad input - unconfirmed against
            // hardware for this layout, so left in rather than assumed
            // fixed by the FlowBox-&gt;Box swap alone.
            let after = gtk::prelude::GtkWindowExt::focus(root_window);
            let current = &state.category_buttons[current_category_index(state)];
            let on_wrong_tile = state
                .category_buttons
                .iter()
                .any(|button| same_widget(after.as_ref(), Some(button.upcast_ref())) && !same_widget(after.as_ref(), Some(current.upcast_ref())));
            let stuck = same_widget(focus.as_ref(), after.as_ref()) && focus.as_ref().is_some_and(|widget| widget.is_ancestor(&state.content));
            if stuck || on_wrong_tile {
                current.grab_focus();
            }
        }
        PadButton::Right => {
            state.root.child_focus(gtk::DirectionType::Right);
            // Mirror of the old Down-direction TabForward fallback (see
            // PadButton::Left): Right from a rail tile should land in
            // the content pane even if child_focus(Right) alone doesn't
            // get there.
            let on_a_tile = state.category_buttons.iter().any(|button| same_widget(focus.as_ref(), Some(button.upcast_ref())));
            if on_a_tile && same_widget(focus.as_ref(), gtk::prelude::GtkWindowExt::focus(root_window).as_ref()) {
                state.content.child_focus(gtk::DirectionType::TabForward);
            }
            // Belt and suspenders for a page with no *real* focusable
            // widget of its own (the About page: see page_scroll_targets'
            // doc comment) - whether a plain GtkScrolledWindow with no
            // focusable child nominates itself as the TabForward landing
            // spot just because it's marked focusable is exactly the
            // kind of GTK internal behavior this codebase has repeatedly
            // found not to hold up under real gamepad input (see e.g.
            // PadButton::Left's own comment above), so this does not
            // trust that chain at all: if focus is still stuck on the
            // rail tile after both attempts, grab that page's registered
            // target directly - grab_focus() sets focus on a specific
            // widget outright rather than searching for one, so it
            // cannot be foiled by container focus-chain quirks the way
            // child_focus()/TabForward can.
            let still_stuck = on_a_tile && same_widget(focus.as_ref(), gtk::prelude::GtkWindowExt::focus(root_window).as_ref());
            if still_stuck {
                if let Some(target) = &state.page_scroll_targets[current_category_index(state)] {
                    target.grab_focus();
                }
            }
        }
        PadButton::L1 => step_category(state, -1),
        PadButton::R1 => step_category(state, 1),
        PadButton::A => {
            if let Some(focus) = focus {
                if let Ok(editable) = focus.clone().downcast::<gtk::Editable>() {
                    osk.show_for_editable(editable);
                } else if let Some(button) = focus.downcast_ref::<gtk::Button>() {
                    // Not focus.activate() - see the OSK-visible
                    // PadButton::A branch above for why.
                    button.emit_clicked();
                }
            }
        }
        PadButton::B => {
            let in_content = focus.as_ref().is_some_and(|focus| focus.is_ancestor(&state.content));
            if in_content {
                let index = current_category_index(state);
                state.category_buttons[index].grab_focus();
            } else {
                return SettingsAction::RequestClose;
            }
        }
        _ => {}
    }

    SettingsAction::Handled
}

/// A vertical rail of category tiles - icon-and-label side by side rather
/// than the old top-bar's icon-over-label, since a rail item reads
/// left-to-right. A plain vertical `gtk::Box` rather than a `FlowBox`:
/// there is nothing to wrap here (a rail always has exactly one column),
/// so the FlowBox-specific child_focus() workarounds the old top-bar
/// needed do not apply - the whole tile list is wrapped in a
/// `ScrolledWindow` instead, so it scrolls internally whenever it runs
/// out of vertical room (e.g. at higher display scale, or simply more
/// categories than fit) rather than needing to wrap or overflow.
fn build_category_rail(category_buttons: &mut Vec<gtk::Button>) -> gtk::Widget {
    let nav_list = gtk::Box::new(gtk::Orientation::Vertical, 6);
    nav_list.add_css_class("settings-nav-list");

    for category in CATEGORIES {
        let button = gtk::Button::new();
        let tile = gtk::Box::new(gtk::Orientation::Horizontal, 14);
        let icon = gtk::Image::from_icon_name(category.icon);
        let label = gtk::Label::new(Some(category.label));

        icon.set_pixel_size(22);
        label.set_halign(gtk::Align::Start);
        label.set_hexpand(true);
        tile.append(&icon);
        tile.append(&label);

        button.set_child(Some(&tile));
        button.set_hexpand(true);
        button.add_css_class("settings-tile");

        nav_list.append(&button);
        category_buttons.push(button);
    }

    let scroller = gtk::ScrolledWindow::new();
    scroller.set_policy(gtk::PolicyType::Never, gtk::PolicyType::Automatic);
    scroller.set_child(Some(&nav_list));
    scroller.set_vexpand(true);
    scroller.add_css_class("settings-nav-rail");
    scroller.into()
}

pub fn build_settings_page(ipc: IpcHandle) -> Rc<SettingsPageState> {
    let root = gtk::Box::new(gtk::Orientation::Vertical, 0);
    root.add_css_class("settings-page");

    let mut category_buttons = Vec::new();
    let nav_rail = build_category_rail(&mut category_buttons);

    let content = gtk::Stack::new();
    content.add_css_class("settings-content");
    content.set_hexpand(true);
    content.set_vexpand(true);
    content.set_transition_type(gtk::StackTransitionType::Crossfade);

    // UI_UX_POLISH_PLAN.md §2 "Settings Layout Density": Display/
    // Bluetooth/Time were stretching their rows across the full window
    // width, leaving most of the vertical space looking sparse. Clamping
    // width and centering reads as a deliberate card group regardless of
    // viewport size or display scale, without touching each page's own
    // layout - the clamp only ever shrinks below 880px, on a narrower
    // window or a rail that's currently eating extra width, never grows
    // past it.
    let content_clamp = adw::Clamp::new();
    content_clamp.set_maximum_size(880);
    content_clamp.set_hexpand(true);
    content_clamp.set_vexpand(true);
    content_clamp.set_child(Some(&content));

    let main_row = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    main_row.add_css_class("settings-main-row");
    main_row.set_hexpand(true);
    main_row.set_vexpand(true);
    main_row.append(&nav_rail);
    main_row.append(&content_clamp);
    root.append(&main_row);

    let (about_page, about_scroller) = settings_about_ui::build_about_settings_page();
    content.add_named(&about_page, Some("about"));

    let (network_page, network_osk) = settings_network_ui::build_network_settings_page();
    content.add_named(&network_page, Some("network"));

    let (bluetooth_page, bluetooth_osk) = settings_bluetooth_ui::build_bluetooth_settings_page();
    content.add_named(&bluetooth_page, Some("bluetooth"));

    let (display_page, display_state) = settings_display_ui::build_display_settings_page(ipc.clone());
    content.add_named(&display_page, Some("display"));

    let audio_page = settings_audio_ui::build_audio_settings_page();
    content.add_named(&audio_page, Some("audio"));

    let (time_page, time_osk) = settings_time_ui::build_time_settings_page();
    content.add_named(&time_page, Some("time"));

    let (perf_page, perf_state) = settings_perf_ui::build_performance_settings_page(ipc);
    content.add_named(&perf_page, Some("performance"));

    let page_osks = vec![
        PageOsk::None, // about
        PageOsk::Network(network_osk),
        PageOsk::Bluetooth(bluetooth_osk),
        PageOsk::None, // display
        PageOsk::None, // audio
        PageOsk::Time(time_osk),
        PageOsk::None, // performance
    ];

    let page_scroll_targets = vec![
        Some(about_scroller), // about
        None,                 // network
        None,                 // bluetooth
        None,                 // display
        None,                 // audio
        None,                 // time
        None,                 // performance
    ];

    // Each OSK-owning page (Network/Bluetooth/Time) builds its own grid
    // but does not parent it anywhere in its own returned widget - it is
    // added here instead, as an overlay over the *whole* settings page
    // (nav rail and all), not just that page's own content_clamp'd area.
    // An earlier version overlaid each page's content individually, which
    // is exactly where this bug came from: content_clamp's Stack page can
    // be shorter than the full root box (the hint bar below it eats real
    // height), so anchoring the OSK to the bottom of only that smaller
    // area still wasn't enough room at higher compositor scale (see
    // settings_display.rs's scale picker) - the grid's natural height
    // exceeded it, and the excess overflowed past the Stack's own top
    // edge, which clips its children (needed for its crossfade
    // transition), cutting off the OSK's own top row. Anchoring to the
    // bottom of the full page instead gives it the most headroom this
    // window can offer.
    let overlay = gtk::Overlay::new();
    overlay.set_child(Some(&root));
    for osk in &page_osks {
        if let Some(widget) = osk.widget() {
            // Wrapped in its own ScrolledWindow rather than added to the
            // overlay directly, so it can shrink and scroll internally
            // instead of demanding all-or-nothing from the overlay.
            //
            // set_propagate_natural_height(true) is the fix that actually
            // matters here, confirmed live with temporary allocation
            // logging after two wrong guesses: GtkScrolledWindow's own
            // *natural* height request defaults to ignoring its child
            // entirely (GTK's own docs: "propagate-natural-height ...
            // default FALSE"), falling back to some small built-in size -
            // 14px, measured live, regardless of the ~430px the OSK grid
            // actually wants. That default is harmless for every other
            // scroller in this codebase, which is always vexpand'd inside
            // a Box and so gets "whatever space is left" independent of
            // its own natural-size request - but this one is positioned
            // by its *natural* size (valign: End, not vexpand'd, since it
            // should hug its content rather than fill the overlay), so an
            // unpropagated natural height of ~14px is exactly what
            // GtkOverlay gave it. min_content_height(0) (already correct)
            // still lets it shrink below that natural size and scroll
            // internally on a genuinely short screen.
            let osk_scroller = gtk::ScrolledWindow::new();
            osk_scroller.set_policy(gtk::PolicyType::Never, gtk::PolicyType::Automatic);
            osk_scroller.set_child(Some(&widget));
            osk_scroller.set_propagate_natural_height(true);
            osk_scroller.set_min_content_height(0);
            osk_scroller.set_valign(gtk::Align::End);
            osk_scroller.set_halign(gtk::Align::Fill);
            // Confirmed live (temporary focus-tracing added for the
            // About-page scroll investigation): `set_overlay_visible()`
            // only hides `widget` (the OSK's own grid) - this wrapper
            // stays visible/mapped the whole time regardless of which
            // category is showing or whether that page's OSK is even
            // open, and GtkScrolledWindow defaults to focusable. Every
            // one of these sits as a permanent overlay sibling of the
            // whole settings page (see the loop's own doc comment on why
            // that's needed for layout), so without this,
            // `state.root.child_focus()` could wander sideways from
            // whatever page is actually showing into one of these empty,
            // logically-invisible wrappers instead of moving within (or
            // failing to move within) that page's own content - exactly
            // what happened to the About page's Up/Down scroll fallback.
            // Not needed for the OSK's own functionality: OSK-internal
            // navigation always calls `child_focus()` on `widget` (the
            // grid) directly, in the `osk.is_visible()` branch above,
            // never on this wrapper.
            osk_scroller.set_focusable(false);
            overlay.add_overlay(&osk_scroller);
        }
    }

    for (index, button) in category_buttons.iter().enumerate() {
        let content = content.clone();
        button.connect_clicked(move |_| content.set_visible_child_name(CATEGORIES[index].name));
    }

    // UI_UX_POLISH_PLAN.md §2 "Zero-Dead-End Navigation" / "Bumper-First
    // Hierarchy": every view needs an explicit Back prompt and its
    // shoulder-button shortcuts on screen, not just wired up silently.
    // `kind` defaults to Xbox glyphs the same way build_home_page() and
    // build_switcher_page() do - main.rs's refresh_hint_glyphs() relabels
    // it for the real controller once one is known.
    let kind = PadKind::fallback();
    let hints = [
        (PadButton::L1, "Prev tab"),
        (PadButton::R1, "Next tab"),
        (PadButton::A, "Select"),
        (PadButton::B, "Back"),
    ];
    let hint_bar = build_hint_bar(&kind, &hints);
    root.append(&hint_bar.widget);
    let a_hint_label = hint_bar
        .text_labels
        .into_iter()
        .find_map(|(button, label)| (button == PadButton::A).then_some(label))
        .expect("settings hints always include A");

    Rc::new(SettingsPageState {
        root: overlay.into(),
        content,
        category_buttons,
        page_osks,
        page_scroll_targets,
        display: display_state,
        perf: perf_state,
        hint_glyphs: hint_bar.glyphs,
        a_hint_label,
    })
}
