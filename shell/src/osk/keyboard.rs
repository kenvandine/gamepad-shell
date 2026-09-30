// Gamepad Shell - the on-screen keyboard widget
//
// One component, used everywhere a keyboard appears: the system-wide
// keyboard that types into games through the virtual keyboard protocol
// (main.rs), and the one embedded in each Settings page / the Store that
// types into the shell's own text fields (see `super::embedded`). What a
// key press actually *does* to text is the `Target`'s business; this
// module owns everything else - layers, Shift/Caps/Ctrl/Alt latches,
// controller navigation, key repeat, long-press accents, the suggestion
// strip, touch handling and swipe typing - so every keyboard in the shell
// behaves identically.
//
// Controller mapping (the badges drawn on the keys themselves teach it,
// rather than a hint bar costing another row of height):
//
//   D-pad / left stick   move (hold to repeat)     A   type (hold: accents)
//   B    close (or cancel accents)                 X   backspace (repeats)
//   Y    space                                     L1/R1  cursor left/right
//   L2   Shift (double-tap: Caps Lock)             R2  Enter
//   View/Select  cycle ABC -> &123 -> Fn           R3  next layout
//   L3   Caps Lock
//
// The controller cursor is this module's own (`Focus`, drawn with the
// `selected` CSS class) rather than GTK keyboard focus. The system-wide
// keyboard's window never has keyboard focus at all (the game keeps it),
// GTK focus movement has needed workaround after workaround elsewhere in
// this shell, and on the embedded keyboards leaving real focus in the
// text field keeps its caret visible while typing.
//
// Touch goes through one raw event controller on the key surface, not
// per-key buttons, because thumbs overlap: the next key goes down before
// the last one comes up, and GTK's single-sequence gestures would drop
// one of the two. Each touch sequence is tracked separately.
//
// Copyright (C) 2026 Canonical Ltd.
// SPDX-License-Identifier: GPL-3.0-or-later

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::{Rc, Weak};
use std::time::{Duration, Instant};

use gtk::prelude::*;
use gtk::{gdk, graphene};
use gtk4 as gtk;
use libadwaita as adw;

use super::layout::{self, Action, Key, LayerId, Layout, Modifier, Shortcut, Special, U};
use super::nav::{self, Dir, Move};
use super::predict::{self, match_case};
use super::prefs::prefs;
use super::swipe;
use crate::gamepad::PadButton;
use crate::i18n::{gettext, pgettext};
use crate::vkbd::{Mods, VkbdClient};

const HOLD_FOR_ALTERNATES: Duration = Duration::from_millis(420);
const REPEAT_DELAY: Duration = Duration::from_millis(380);
const REPEAT_KEY_INTERVAL: Duration = Duration::from_millis(55);
const REPEAT_NAV_INTERVAL: Duration = Duration::from_millis(85);
const SHIFT_DOUBLE_TAP: Duration = Duration::from_millis(400);
const PRESS_FLASH: Duration = Duration::from_millis(110);
/// Suggestions shown in the strip.
const SUGGESTIONS: usize = 3;
/// Cursor-drag on the space bar: one arrow key per this many key widths.
const SPACE_DRAG_STEP: f64 = 0.45;
/// Punctuation that swallows the space a suggestion/swipe auto-inserted
/// ("word " + "." -> "word. ").
const SMART_PUNCTUATION: &str = ".,!?;:";

fn keycap_label(label: &'static str) -> String {
    pgettext("keycap", label)
}

#[allow(dead_code, unused_must_use)]
fn _keycap_msgids() {
    // TRANSLATORS: on-screen keyboard key; keep very short (fits one key)
    pgettext("keycap", "Space");
    // TRANSLATORS: on-screen keyboard key; keep very short (fits one key)
    pgettext("keycap", "&123");
    // TRANSLATORS: on-screen keyboard key; keep very short (fits one key)
    pgettext("keycap", "ABC");
    // TRANSLATORS: on-screen keyboard key; keep very short (fits one key)
    pgettext("keycap", "Esc");
    // TRANSLATORS: on-screen keyboard key; keep very short (fits one key)
    pgettext("keycap", "Ctrl");
    // TRANSLATORS: on-screen keyboard key; keep very short (fits one key)
    pgettext("keycap", "Alt");
    // TRANSLATORS: on-screen keyboard key; keep very short (fits one key)
    pgettext("keycap", "Tab");
    // TRANSLATORS: on-screen keyboard key; keep very short (fits one key)
    pgettext("keycap", "Caps");
    // TRANSLATORS: on-screen keyboard key; keep very short (fits one key)
    pgettext("keycap", "Enter");
    // TRANSLATORS: on-screen keyboard key; keep very short (fits one key)
    pgettext("keycap", "Fn");
    // TRANSLATORS: on-screen keyboard key; keep very short (fits one key)
    pgettext("keycap", "F1");
    // TRANSLATORS: on-screen keyboard key; keep very short (fits one key)
    pgettext("keycap", "F2");
    // TRANSLATORS: on-screen keyboard key; keep very short (fits one key)
    pgettext("keycap", "F3");
    // TRANSLATORS: on-screen keyboard key; keep very short (fits one key)
    pgettext("keycap", "F4");
    // TRANSLATORS: on-screen keyboard key; keep very short (fits one key)
    pgettext("keycap", "F5");
    // TRANSLATORS: on-screen keyboard key; keep very short (fits one key)
    pgettext("keycap", "F6");
    // TRANSLATORS: on-screen keyboard key; keep very short (fits one key)
    pgettext("keycap", "F7");
    // TRANSLATORS: on-screen keyboard key; keep very short (fits one key)
    pgettext("keycap", "F8");
    // TRANSLATORS: on-screen keyboard key; keep very short (fits one key)
    pgettext("keycap", "F9");
    // TRANSLATORS: on-screen keyboard key; keep very short (fits one key)
    pgettext("keycap", "F10");
    // TRANSLATORS: on-screen keyboard key; keep very short (fits one key)
    pgettext("keycap", "F11");
    // TRANSLATORS: on-screen keyboard key; keep very short (fits one key)
    pgettext("keycap", "F12");
    // TRANSLATORS: on-screen keyboard key; keep very short (fits one key)
    pgettext("keycap", "Del");
    // TRANSLATORS: on-screen keyboard key; keep very short (fits one key)
    pgettext("keycap", "Ins");
    // TRANSLATORS: on-screen keyboard key; keep very short (fits one key)
    pgettext("keycap", "Home");
    // TRANSLATORS: on-screen keyboard key; keep very short (fits one key)
    pgettext("keycap", "PgUp");
    // TRANSLATORS: on-screen keyboard key; keep very short (fits one key)
    pgettext("keycap", "Undo");
    // TRANSLATORS: on-screen keyboard key; keep very short (fits one key)
    pgettext("keycap", "Cut");
    // TRANSLATORS: on-screen keyboard key; keep very short (fits one key)
    pgettext("keycap", "Copy");
    // TRANSLATORS: on-screen keyboard key; keep very short (fits one key)
    pgettext("keycap", "Paste");
    // TRANSLATORS: on-screen keyboard key; keep very short (fits one key)
    pgettext("keycap", "PrtSc");
    // TRANSLATORS: on-screen keyboard key; keep very short (fits one key)
    pgettext("keycap", "End");
    // TRANSLATORS: on-screen keyboard key; keep very short (fits one key)
    pgettext("keycap", "PgDn");
    // TRANSLATORS: on-screen keyboard key; keep very short (fits one key)
    pgettext("keycap", "Redo");
    // TRANSLATORS: on-screen keyboard key; keep very short (fits one key)
    pgettext("keycap", "Select all");
    // TRANSLATORS: on-screen keyboard key; keep very short (fits one key)
    pgettext("keycap", "Find");
    // TRANSLATORS: on-screen keyboard key; keep very short (fits one key)
    pgettext("keycap", "Save");
    // TRANSLATORS: on-screen keyboard key; keep very short (fits one key)
    pgettext("keycap", "Menu");
    // TRANSLATORS: on-screen keyboard key; keep very short (fits one key)
    pgettext("keycap", "ScrLk");
    // TRANSLATORS: on-screen keyboard key; keep very short (fits one key)
    pgettext("keycap", "Pause");
    // TRANSLATORS: on-screen keyboard key; keep very short (fits one key)
    pgettext("keycap", "Alt+Tab");
}

/// What kind of text is being typed - picks the starting layer and
/// whether suggestions/swipe are allowed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InputHint {
    Text,
    /// Digits and punctuation (IP addresses, times, dates): starts on the
    /// &123 layer's numpad.
    Number,
    /// A password: no suggestions, no swipe, nothing read back.
    Sensitive,
    /// Free text where dictionary words don't belong - a live filter or
    /// search box, where a suggestion's trailing space would break the
    /// match. Letters layer, no suggestions or swipe.
    Plain,
}

/// Where typed text goes.
pub trait Target {
    /// A character, already in the right case. `mods` carries only
    /// Ctrl/Alt (Shift is implied by the character itself).
    fn commit_char(&self, ch: char, mods: Mods);
    fn commit_text(&self, text: &str);
    /// Deletes `count` characters before the cursor - how a suggestion
    /// replaces the partial word it completes.
    fn delete_before(&self, count: usize);
    fn special(&self, special: Special, mods: Mods);
    fn shortcut(&self, shortcut: Shortcut);
    /// Text before the cursor, when the target can read it back (the
    /// shell's own fields can; a game cannot).
    fn text_before_cursor(&self) -> Option<String> {
        None
    }
    fn hint(&self) -> InputHint {
        InputHint::Text
    }
    /// True for the shell's own text fields: Esc closes the keyboard
    /// rather than being sent anywhere.
    fn is_local(&self) -> bool {
        false
    }
}

/// Types into whatever app has keyboard focus, through the compositor's
/// virtual keyboard. The client is filled in once the display is up
/// (it cannot exist before the windows do - see main.rs).
#[derive(Default)]
pub struct VkbdTarget {
    client: RefCell<Option<Rc<VkbdClient>>>,
}

impl VkbdTarget {
    pub fn new() -> Rc<VkbdTarget> {
        Rc::new(VkbdTarget::default())
    }

    pub fn set_client(&self, client: Option<Rc<VkbdClient>>) {
        *self.client.borrow_mut() = client;
    }
}

impl Target for VkbdTarget {
    fn commit_char(&self, ch: char, mods: Mods) {
        if let Some(client) = self.client.borrow().as_ref() {
            client.send_char(ch, mods);
        }
    }

    fn commit_text(&self, text: &str) {
        if let Some(client) = self.client.borrow().as_ref() {
            client.send_text(text);
        }
    }

    fn delete_before(&self, count: usize) {
        if let Some(client) = self.client.borrow().as_ref() {
            for _ in 0..count {
                client.send_special(Special::Backspace, Mods::NONE);
            }
        }
    }

    fn special(&self, special: Special, mods: Mods) {
        if let Some(client) = self.client.borrow().as_ref() {
            client.send_special(special, mods);
        }
    }

    fn shortcut(&self, shortcut: Shortcut) {
        let Some(client) = self.client.borrow().clone() else { return };
        match shortcut.chord() {
            (Modifier::Alt, '\t') => client.send_special(Special::Tab, Mods { alt: true, ..Mods::NONE }),
            (Modifier::Alt, ch) => {
                client.send_char(ch, Mods { alt: true, ..Mods::NONE });
            }
            (_, ch) => {
                client.send_char(ch, Mods { ctrl: true, ..Mods::NONE });
            }
        }
    }
}

// ------------------------------------------------------------ pad glyphs

thread_local! {
    static GLYPHS: RefCell<HashMap<PadButton, String>> = RefCell::new(default_glyphs());
    static LIVE: RefCell<Vec<Weak<Keyboard>>> = const { RefCell::new(Vec::new()) };
}

fn default_glyphs() -> HashMap<PadButton, String> {
    [
        (PadButton::A, "A"),
        (PadButton::B, "B"),
        (PadButton::X, "X"),
        (PadButton::Y, "Y"),
        (PadButton::L1, "LB"),
        (PadButton::R1, "RB"),
        (PadButton::L2, "LT"),
        (PadButton::R2, "RT"),
        (PadButton::Select, "View"),
        (PadButton::StickClickLeft, "L3"),
        (PadButton::StickClickRight, "R3"),
    ]
    .into_iter()
    .map(|(b, s)| (b, s.to_string()))
    .collect()
}

fn glyph(button: PadButton) -> String {
    GLYPHS.with(|g| g.borrow().get(&button).cloned().unwrap_or_default())
}

/// Relabels the controller-button badges on every keyboard, for the
/// controller actually connected (Xbox letters, PlayStation shapes...).
/// main.rs calls this from its own hint-glyph refresh.
pub fn set_pad_glyphs(glyphs: HashMap<PadButton, String>) {
    GLYPHS.with(|g| g.borrow_mut().extend(glyphs));
    LIVE.with(|live| {
        live.borrow_mut().retain(|weak| weak.strong_count() > 0);
        for keyboard in live.borrow().iter().filter_map(Weak::upgrade) {
            keyboard.refresh_labels();
            keyboard.refresh_strip_badges();
        }
    });
}

// ------------------------------------------------------------ state

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Latch {
    Off,
    /// Applies to the next key, then releases.
    Once,
    /// Stays on until tapped again (Ctrl/Alt only - Shift's lock is Caps).
    Locked,
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Focus {
    Key(nav::Cursor),
    /// Index into `strip_buttons`.
    Strip(usize),
}

#[derive(Debug, Clone, PartialEq)]
enum StripMode {
    Suggestions(Vec<String>),
    /// Just committed `committed` (a swiped word or picked suggestion,
    /// trailing space included); the options replace it wholesale.
    Replace { committed: String, options: Vec<String> },
    /// Long-press/hold-A accents for the key at `origin`.
    Alternates { chars: Vec<char>, origin: nav::Cursor },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RepeatOwner {
    Pad(PadButton),
    Stick,
    Touch(usize),
}

struct KeyWidget {
    widget: gtk::Overlay,
    main: gtk::Label,
    sub: gtk::Label,
    badge: gtk::Label,
    key: Key,
    badge_button: Option<PadButton>,
}

struct Touch {
    id: usize,
    /// Key-width units, for the swipe decoder.
    points: Vec<(f64, f64)>,
    /// Pixels, for drawing the trail.
    pixels: Vec<(f64, f64)>,
    start: (usize, usize),
    current: (usize, usize),
    swiping: bool,
    /// Already acted on (long-press accents, space-bar drag) - the
    /// release does nothing more.
    consumed: bool,
    repeating: bool,
    space_anchor: Option<f64>,
    long_press: Option<glib::SourceId>,
}

/// Per-instance options.
#[derive(Debug, Clone, Copy, Default)]
pub struct Options {
    /// Show the dock-top/bottom button (system-wide keyboard only).
    pub dockable: bool,
}

pub struct Keyboard {
    me: Weak<Keyboard>,
    root: gtk::Widget,
    clamp: adw::Clamp,
    panel: gtk::Box,
    strip_box: gtk::Box,
    layout_button: gtk::Button,
    layout_label: gtk::Label,
    layout_badge: gtk::Label,
    dock_button: gtk::Button,
    hide_button: gtk::Button,
    hide_badge: gtk::Label,
    surface: gtk::Overlay,
    grid: gtk::Grid,
    trail: gtk::DrawingArea,
    trail_points: Rc<RefCell<Vec<(f64, f64)>>>,

    keys: RefCell<Vec<Vec<KeyWidget>>>,
    nav_grid: RefCell<nav::Grid>,
    layout: Cell<&'static Layout>,
    layer: Cell<LayerId>,
    focus: Cell<Focus>,
    shift: Cell<Latch>,
    last_shift_tap: Cell<Option<Instant>>,
    caps: Cell<bool>,
    ctrl: Cell<Latch>,
    alt: Cell<Latch>,
    word: RefCell<String>,
    auto_space: Cell<bool>,
    strip: RefCell<StripMode>,
    strip_buttons: RefCell<Vec<gtk::Button>>,
    hint: Cell<InputHint>,
    touch_mode: Cell<bool>,
    /// Freshly shown: the cursor is on a middle key but not drawn, so it
    /// doesn't look as if that key were already chosen. The first D-pad,
    /// stick or A press only reveals it.
    cursor_hidden: Cell<bool>,

    target: Rc<dyn Target>,
    on_hide: RefCell<Option<Box<dyn Fn()>>>,
    on_dock: RefCell<Option<Box<dyn Fn()>>>,

    repeat: RefCell<Option<glib::SourceId>>,
    repeat_owner: Cell<Option<RepeatOwner>>,
    a_hold: RefCell<Option<glib::SourceId>>,
    a_pending: Cell<Option<nav::Cursor>>,
    stick_dir: Cell<Option<Dir>>,
    /// Buttons currently down - a second press without a release in
    /// between (an input source that auto-repeats) is ignored, rather
    /// than, say, committing the first accent of a hold-A menu that just
    /// opened.
    held: RefCell<Vec<PadButton>>,
    touches: RefCell<Vec<Touch>>,
}

impl Keyboard {
    pub fn new(target: Rc<dyn Target>, options: Options) -> Rc<Keyboard> {
        let panel = gtk::Box::new(gtk::Orientation::Vertical, 6);
        panel.add_css_class("osk");

        // --- suggestion / tool strip
        let strip = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        strip.add_css_class("osk-strip");

        let layout_label = gtk::Label::new(None);
        let layout_badge = badge_label();
        let layout_button = strip_button_with(&layout_label, &layout_badge);
        layout_button.add_css_class("osk-strip-tool");
        layout_button.set_tooltip_text(Some(&gettext("Switch keyboard layout")));
        strip.append(&layout_button);

        let strip_box = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        strip_box.add_css_class("osk-strip-items");
        strip_box.set_hexpand(true);
        strip_box.set_homogeneous(true);
        strip.append(&strip_box);

        let dock_label = gtk::Label::new(Some("\u{21c5}"));
        let dock_badge = badge_label();
        dock_badge.set_visible(false);
        let dock_button = strip_button_with(&dock_label, &dock_badge);
        dock_button.add_css_class("osk-strip-tool");
        dock_button.set_tooltip_text(Some(&gettext("Move keyboard to the other edge")));
        dock_button.set_visible(options.dockable);
        strip.append(&dock_button);

        let hide_label = gtk::Label::new(Some("\u{2328}\u{2009}\u{25be}"));
        let hide_badge = badge_label();
        let hide_button = strip_button_with(&hide_label, &hide_badge);
        hide_button.add_css_class("osk-strip-tool");
        hide_button.set_tooltip_text(Some(&gettext("Hide keyboard")));
        strip.append(&hide_button);

        panel.append(&strip);

        // --- keys
        let grid = gtk::Grid::new();
        grid.add_css_class("osk-keys");
        grid.set_column_homogeneous(true);
        grid.set_row_homogeneous(true);

        let trail = gtk::DrawingArea::new();
        trail.set_can_target(false);
        trail.add_css_class("osk-trail");

        let surface = gtk::Overlay::new();
        surface.set_child(Some(&grid));
        surface.add_overlay(&trail);
        panel.append(&surface);

        let clamp = adw::Clamp::new();
        clamp.set_child(Some(&panel));
        apply_max_width(&clamp);
        clamp.add_css_class("osk-clamp");

        let prefs = prefs();
        let layout = prefs.current_layout();

        let keyboard = Rc::new_cyclic(|me| Keyboard {
            me: me.clone(),
            root: clamp.clone().upcast(),
            clamp,
            panel,
            strip_box,
            layout_button,
            layout_label,
            layout_badge,
            dock_button,
            hide_button,
            hide_badge,
            surface,
            grid,
            trail,
            trail_points: Rc::new(RefCell::new(Vec::new())),
            keys: RefCell::new(Vec::new()),
            nav_grid: RefCell::new(nav::Grid::from_layer(layout.layer(LayerId::Letters))),
            layout: Cell::new(layout),
            layer: Cell::new(LayerId::Letters),
            focus: Cell::new(Focus::Key(nav::Cursor { row: 0, col: 0, sticky_x2: 0 })),
            shift: Cell::new(Latch::Off),
            last_shift_tap: Cell::new(None),
            caps: Cell::new(false),
            ctrl: Cell::new(Latch::Off),
            alt: Cell::new(Latch::Off),
            word: RefCell::new(String::new()),
            auto_space: Cell::new(false),
            strip: RefCell::new(StripMode::Suggestions(Vec::new())),
            strip_buttons: RefCell::new(Vec::new()),
            hint: Cell::new(InputHint::Text),
            touch_mode: Cell::new(false),
            cursor_hidden: Cell::new(true),
            target,
            on_hide: RefCell::new(None),
            on_dock: RefCell::new(None),
            repeat: RefCell::new(None),
            repeat_owner: Cell::new(None),
            a_hold: RefCell::new(None),
            a_pending: Cell::new(None),
            stick_dir: Cell::new(None),
            held: RefCell::new(Vec::new()),
            touches: RefCell::new(Vec::new()),
        });

        keyboard.wire();
        keyboard.rebuild();
        keyboard.reset_cursor();
        keyboard.refresh_strip();
        LIVE.with(|live| live.borrow_mut().push(Rc::downgrade(&keyboard)));
        keyboard
    }

    fn wire(self: &Rc<Self>) {
        {
            let weak = Rc::downgrade(self);
            self.layout_button.connect_clicked(move |_| {
                if let Some(kb) = weak.upgrade() {
                    kb.cycle_layout();
                }
            });
        }
        {
            let weak = Rc::downgrade(self);
            self.hide_button.connect_clicked(move |_| {
                if let Some(kb) = weak.upgrade() {
                    kb.request_hide();
                }
            });
        }
        {
            let weak = Rc::downgrade(self);
            self.dock_button.connect_clicked(move |_| {
                if let Some(kb) = weak.upgrade() {
                    if let Some(on_dock) = kb.on_dock.borrow().as_ref() {
                        on_dock();
                    }
                }
            });
        }
        {
            let points = self.trail_points.clone();
            self.trail.set_draw_func(move |_, cr, _, _| {
                let points = points.borrow();
                if points.len() < 2 {
                    return;
                }
                // Ubuntu orange, matching the focus ring.
                cr.set_source_rgba(0.914, 0.329, 0.125, 0.75);
                cr.set_line_width(7.0);
                cr.set_line_cap(gtk::cairo::LineCap::Round);
                cr.set_line_join(gtk::cairo::LineJoin::Round);
                cr.move_to(points[0].0, points[0].1);
                for p in &points[1..] {
                    cr.line_to(p.0, p.1);
                }
                let _ = cr.stroke();
            });
        }
        {
            let controller = gtk::EventControllerLegacy::new();
            controller.set_propagation_phase(gtk::PropagationPhase::Capture);
            let weak = Rc::downgrade(self);
            controller.connect_event(move |_, event| match weak.upgrade() {
                Some(kb) => kb.on_touch_event(event),
                None => glib::Propagation::Proceed,
            });
            self.surface.add_controller(controller);
        }
        {
            let weak = Rc::downgrade(self);
            prefs().connect_changed(move || {
                if let Some(kb) = weak.upgrade() {
                    kb.sync_prefs();
                }
            });
        }
    }

    pub fn widget(&self) -> gtk::Widget {
        self.root.clone()
    }

    /// Called for B, the hide key, and (on the shell's own fields) Esc.
    pub fn set_on_hide(&self, f: impl Fn() + 'static) {
        *self.on_hide.borrow_mut() = Some(Box::new(f));
    }

    pub fn set_on_dock(&self, f: impl Fn() + 'static) {
        *self.on_dock.borrow_mut() = Some(Box::new(f));
    }

    fn request_hide(&self) {
        self.stop_all_timers();
        if let Some(on_hide) = self.on_hide.borrow().as_ref() {
            on_hide();
        }
    }

    /// Fresh state for a new typing session: latches released, back on
    /// the letters (or numpad, for a number field), cursor in the middle
    /// of the keys, current layout from preferences. Call every time the
    /// keyboard is shown.
    pub fn reset(&self) {
        // Settings > Display may have changed the UI scale since last time.
        apply_max_width(&self.clamp);
        self.stop_all_timers();
        self.shift.set(Latch::Off);
        self.caps.set(false);
        self.ctrl.set(Latch::Off);
        self.alt.set(Latch::Off);
        self.word.borrow_mut().clear();
        self.auto_space.set(false);
        self.touch_mode.set(false);
        self.cursor_hidden.set(true);
        self.hint.set(self.target.hint());
        self.layout.set(prefs().current_layout());
        self.layer.set(if self.hint.get() == InputHint::Number { LayerId::Symbols } else { LayerId::Letters });
        *self.strip.borrow_mut() = StripMode::Suggestions(Vec::new());
        self.rebuild();
        self.reset_cursor();
        self.refresh_suggestions();
    }

    /// Picks up a layout/suggestion preference changed elsewhere (another
    /// keyboard's layout button, Settings > Keyboard).
    fn sync_prefs(&self) {
        let current = prefs().current_layout();
        if current.id != self.layout.get().id {
            self.layout.set(current);
            self.rebuild();
            self.clamp_cursor();
        } else {
            self.refresh_layout_button();
        }
        // Rebuilds the strip too, which picks up the layout button's new
        // visibility in its controller-navigation order.
        self.refresh_suggestions();
    }

    fn stop_all_timers(&self) {
        self.stop_repeat(None);
        if let Some(source) = self.a_hold.borrow_mut().take() {
            source.remove();
        }
        self.a_pending.set(None);
        self.stick_dir.set(None);
        self.held.borrow_mut().clear();
        for touch in self.touches.borrow_mut().drain(..) {
            if let Some(source) = touch.long_press {
                source.remove();
            }
        }
        self.trail_points.borrow_mut().clear();
        self.trail.queue_draw();
    }

    // ------------------------------------------------------------ building

    fn rebuild(&self) {
        // Another finger may still be down on a key that is about to stop
        // existing (a layer switch mid-typing); forget it rather than let
        // its release land on whatever replaces it.
        for touch in self.touches.borrow_mut().drain(..) {
            if let Some(source) = touch.long_press {
                source.remove();
            }
            if matches!(self.repeat_owner.get(), Some(RepeatOwner::Touch(id)) if id == touch.id) {
                self.stop_repeat(None);
            }
        }
        while let Some(child) = self.grid.first_child() {
            self.grid.remove(&child);
        }
        let layout = self.layout.get();
        let layer = layout.layer(self.layer.get());

        let mut rows = Vec::new();
        for (r, row) in layer.rows.iter().enumerate() {
            let mut col = 0;
            let mut widgets = Vec::new();
            let mut first_shift = true;
            for key in &row.keys {
                let badge_button = match &key.action {
                    Action::Special(Special::Backspace) => Some(PadButton::X),
                    Action::Space => Some(PadButton::Y),
                    Action::Special(Special::Enter) => Some(PadButton::R2),
                    Action::Special(Special::Left) => Some(PadButton::L1),
                    Action::Special(Special::Right) => Some(PadButton::R1),
                    Action::CapsLock => Some(PadButton::StickClickLeft),
                    Action::Modifier(Modifier::Shift) if first_shift => {
                        first_shift = false;
                        Some(PadButton::L2)
                    }
                    Action::Layer(_) if r == layer.rows.len() - 1 => Some(PadButton::Select),
                    _ => None,
                };
                let kw = build_key(key, badge_button);
                self.grid.attach(&kw.widget, col, r as i32, key.width as i32, 1);
                col += key.width as i32;
                widgets.push(kw);
            }
            rows.push(widgets);
        }
        *self.keys.borrow_mut() = rows;
        *self.nav_grid.borrow_mut() = nav::Grid::from_layer(layer);
        set_class(&self.panel, "layer-symbols", self.layer.get() == LayerId::Symbols);
        set_class(&self.panel, "layer-function", self.layer.get() == LayerId::Function);

        self.refresh_layout_button();
        self.refresh_labels();
        self.refresh_strip_badges();
    }

    /// The layout switcher only exists when there is something to switch
    /// to.
    fn refresh_layout_button(&self) {
        self.layout_label.set_text(self.layout.get().short);
        self.layout_button.set_visible(prefs().enabled_layouts().len() > 1);
    }

    fn mods(&self) -> Mods {
        Mods { shift: self.shift.get() != Latch::Off, ctrl: self.ctrl.get() != Latch::Off, alt: self.alt.get() != Latch::Off }
    }

    fn shift_on(&self) -> bool {
        self.shift.get() != Latch::Off
    }

    fn refresh_labels(&self) {
        let shift = self.shift_on();
        let caps = self.caps.get();
        for row in self.keys.borrow().iter() {
            for kw in row {
                match kw.key.action {
                    Action::Char { base, shifted } => {
                        let shown = kw.key.action.output_char(shift, caps).unwrap_or(base);
                        kw.main.set_text(&shown.to_string());
                        // Symbol keys show their other half small, like a
                        // printed keycap; letters don't need to.
                        if layout::is_cased_letter(base, shifted) || base == shifted {
                            kw.sub.set_text("");
                        } else {
                            kw.sub.set_text(&(if shift { base } else { shifted }).to_string());
                        }
                    }
                    Action::Space => kw.main.set_text(&gettext(self.layout.get().name)),
                    _ => kw.main.set_text(&keycap_label(kw.key.label)),
                }

                let latch = match kw.key.action {
                    Action::Modifier(Modifier::Shift) => self.shift.get(),
                    Action::Modifier(Modifier::Ctrl) => self.ctrl.get(),
                    Action::Modifier(Modifier::Alt) => self.alt.get(),
                    Action::CapsLock => {
                        if caps {
                            Latch::Locked
                        } else {
                            Latch::Off
                        }
                    }
                    _ => Latch::Off,
                };
                set_class(&kw.widget, "active", latch != Latch::Off);
                set_class(&kw.widget, "locked", latch == Latch::Locked);

                if let Some(button) = kw.badge_button {
                    kw.badge.set_text(&glyph(button));
                }
            }
        }
        self.refresh_selection();
    }

    fn refresh_strip_badges(&self) {
        self.layout_badge.set_text(&glyph(PadButton::StickClickRight));
        self.hide_badge.set_text(&glyph(PadButton::B));
    }

    fn refresh_selection(&self) {
        set_class(&self.panel, "touch", self.touch_mode.get());
        set_class(&self.panel, "cursor-hidden", self.cursor_hidden.get());
        let focus = self.focus.get();
        for (r, row) in self.keys.borrow().iter().enumerate() {
            for (c, kw) in row.iter().enumerate() {
                let selected = matches!(focus, Focus::Key(cur) if cur.row == r && cur.col == c);
                set_class(&kw.widget, "selected", selected);
            }
        }
        for (i, button) in self.strip_buttons.borrow().iter().enumerate() {
            set_class(button, "selected", focus == Focus::Strip(i));
        }
    }

    fn reset_cursor(&self) {
        // Start near the middle of the letters (or on the numpad for a
        // number field) - the shortest average trip to any key.
        let grid = self.nav_grid.borrow();
        let start = if self.layer.get() == LayerId::Symbols {
            nav::clamp(&grid, nav::Cursor { row: 1, col: 0, sticky_x2: 11 * 2 * U as u32 + U as u32 })
        } else {
            nav::clamp(&grid, nav::Cursor { row: 2, col: 0, sticky_x2: (layout::ROW_UNITS as u32 * 2) / 2 - 4 })
        };
        drop(grid);
        self.focus.set(Focus::Key(start));
        self.refresh_selection();
    }

    fn clamp_cursor(&self) {
        let cursor = match self.focus.get() {
            Focus::Key(cursor) => cursor,
            Focus::Strip(_) => return,
        };
        let clamped = nav::clamp(&self.nav_grid.borrow(), cursor);
        self.focus.set(Focus::Key(clamped));
        self.refresh_selection();
    }

    fn key_at(&self, cursor: nav::Cursor) -> Option<Key> {
        self.keys.borrow().get(cursor.row)?.get(cursor.col).map(|kw| kw.key.clone())
    }

    // ------------------------------------------------------------ strip

    fn refresh_suggestions(&self) {
        if matches!(&*self.strip.borrow(), StripMode::Alternates { .. }) {
            return;
        }
        let words = self.suggestions_for_current_word();
        *self.strip.borrow_mut() = StripMode::Suggestions(words);
        self.refresh_strip();
    }

    fn suggestions_allowed(&self) -> bool {
        prefs().suggestions() && self.hint.get() == InputHint::Text && self.layer.get() == LayerId::Letters
    }

    fn suggestions_for_current_word(&self) -> Vec<String> {
        if !self.suggestions_allowed() || self.ctrl.get() != Latch::Off || self.alt.get() != Latch::Off {
            return Vec::new();
        }
        let word = self.current_word();
        if word.is_empty() {
            return Vec::new();
        }
        match predict::dictionary(self.layout.get().lang) {
            Some(dict) => dict.suggest(&word, SUGGESTIONS),
            None => Vec::new(),
        }
    }

    /// The partial word just before the cursor - read back from the field
    /// when possible, else what this keyboard itself has typed since the
    /// last space/cursor move.
    fn current_word(&self) -> String {
        match self.target.text_before_cursor() {
            Some(text) => {
                let tail: Vec<char> = text.chars().rev().take_while(|c| is_word_char(*c)).collect();
                tail.into_iter().rev().collect()
            }
            None => self.word.borrow().clone(),
        }
    }

    fn refresh_strip(&self) {
        while let Some(child) = self.strip_box.first_child() {
            self.strip_box.remove(&child);
        }
        let mut items: Vec<gtk::Button> = Vec::new();
        let mode = self.strip.borrow().clone();
        match &mode {
            StripMode::Suggestions(words) | StripMode::Replace { options: words, .. } => {
                for word in center_first(words) {
                    let button = gtk::Button::with_label(word);
                    button.add_css_class("osk-suggestion");
                    self.connect_strip_item(&button, StripPick::Word(word.clone()));
                    items.push(button);
                }
            }
            StripMode::Alternates { chars, .. } => {
                for &ch in chars {
                    let button = gtk::Button::with_label(&ch.to_string());
                    button.add_css_class("osk-suggestion");
                    button.add_css_class("osk-alternate");
                    self.connect_strip_item(&button, StripPick::Char(ch));
                    items.push(button);
                }
            }
        }
        set_class(&self.strip_box, "alternates", matches!(mode, StripMode::Alternates { .. }));
        self.strip_box.set_homogeneous(!matches!(mode, StripMode::Alternates { .. }));
        for item in &items {
            item.set_focusable(false);
            self.strip_box.append(item);
        }

        let mut buttons = Vec::new();
        if self.layout_button.is_visible() {
            buttons.push(self.layout_button.clone());
        }
        buttons.extend(items);
        if self.dock_button.is_visible() {
            buttons.push(self.dock_button.clone());
        }
        buttons.push(self.hide_button.clone());
        let count = buttons.len();
        *self.strip_buttons.borrow_mut() = buttons;

        if let Focus::Strip(i) = self.focus.get() {
            self.focus.set(Focus::Strip(i.min(count - 1)));
        }
        self.refresh_selection();
    }

    fn first_item_index(&self) -> usize {
        usize::from(self.layout_button.is_visible())
    }

    fn connect_strip_item(&self, button: &gtk::Button, pick: StripPick) {
        let weak = self.me.clone();
        button.connect_clicked(move |_| {
            if let Some(kb) = weak.upgrade() {
                kb.pick(pick.clone());
            }
        });
    }

    fn pick(&self, pick: StripPick) {
        let mode = self.strip.borrow().clone();
        match (pick, mode) {
            (StripPick::Char(ch), StripMode::Alternates { origin, .. }) => {
                *self.strip.borrow_mut() = StripMode::Suggestions(Vec::new());
                if !self.touch_mode.get() {
                    self.focus.set(Focus::Key(origin));
                }
                self.type_char(ch);
                self.after_action();
            }
            (StripPick::Word(word), StripMode::Replace { committed, options }) => {
                self.target.delete_before(committed.chars().count());
                let replacement = format!("{word} ");
                self.target.commit_text(&replacement);
                let options = options.into_iter().map(|o| if o == word { committed.trim_end().to_string() } else { o }).collect();
                *self.strip.borrow_mut() = StripMode::Replace { committed: replacement, options };
                self.word.borrow_mut().clear();
                self.auto_space.set(true);
                self.refresh_strip();
            }
            (StripPick::Word(word), _) => {
                let typed = self.current_word();
                self.target.delete_before(typed.chars().count());
                self.target.commit_text(&format!("{word} "));
                self.word.borrow_mut().clear();
                self.auto_space.set(true);
                self.release_one_shots();
                *self.strip.borrow_mut() = StripMode::Suggestions(Vec::new());
                self.refresh_labels();
                self.refresh_strip();
            }
            _ => {}
        }
    }

    fn open_alternates(&self, origin: nav::Cursor) -> bool {
        let Some(key) = self.key_at(origin) else { return false };
        let chars = key.alternates_for_state(self.shift_on(), self.caps.get());
        if chars.is_empty() {
            return false;
        }
        *self.strip.borrow_mut() = StripMode::Alternates { chars, origin };
        self.refresh_strip();
        if !self.touch_mode.get() {
            self.focus.set(Focus::Strip(self.first_item_index()));
        }
        self.refresh_selection();
        true
    }

    fn close_alternates(&self) -> bool {
        let origin = match &*self.strip.borrow() {
            StripMode::Alternates { origin, .. } => *origin,
            _ => return false,
        };
        *self.strip.borrow_mut() = StripMode::Suggestions(Vec::new());
        if !self.touch_mode.get() {
            self.focus.set(Focus::Key(origin));
        }
        self.refresh_suggestions();
        true
    }

    // ------------------------------------------------------------ actions

    fn release_one_shots(&self) {
        for latch in [&self.shift, &self.ctrl, &self.alt] {
            if latch.get() == Latch::Once {
                latch.set(Latch::Off);
            }
        }
    }

    fn type_char(&self, ch: char) {
        let mods = Mods { shift: false, ctrl: self.ctrl.get() != Latch::Off, alt: self.alt.get() != Latch::Off };
        if !mods.any() && self.auto_space.get() && SMART_PUNCTUATION.contains(ch) {
            self.target.delete_before(1);
            self.target.commit_char(ch, Mods::NONE);
            self.target.commit_char(' ', Mods::NONE);
            self.word.borrow_mut().clear();
        } else {
            self.target.commit_char(ch, mods);
            if !mods.any() && is_word_char(ch) {
                self.word.borrow_mut().push(ch);
            } else {
                self.word.borrow_mut().clear();
            }
        }
        self.auto_space.set(false);
        self.release_one_shots();
    }

    /// Performs whatever the key at `cursor` does.
    fn activate(&self, cursor: nav::Cursor) {
        let Some(key) = self.key_at(cursor) else { return };
        if matches!(&*self.strip.borrow(), StripMode::Alternates { .. }) {
            *self.strip.borrow_mut() = StripMode::Suggestions(Vec::new());
        }

        match key.action {
            Action::Char { .. } => {
                let ch = key.action.output_char(self.shift_on(), self.caps.get()).expect("char key");
                self.type_char(ch);
            }
            Action::Space => {
                self.target.commit_char(' ', Mods { shift: false, ..self.mods() });
                self.word.borrow_mut().clear();
                self.auto_space.set(false);
                self.release_one_shots();
            }
            Action::Special(special) => self.press_special(special),
            Action::Modifier(Modifier::Shift) => self.tap_shift(),
            Action::Modifier(m) => {
                let latch = if m == Modifier::Ctrl { &self.ctrl } else { &self.alt };
                latch.set(match latch.get() {
                    Latch::Off => Latch::Once,
                    Latch::Once => Latch::Locked,
                    Latch::Locked => Latch::Off,
                });
            }
            Action::CapsLock => {
                self.caps.set(!self.caps.get());
                self.shift.set(Latch::Off);
            }
            Action::Layer(target) => self.set_layer(target),
            Action::Shortcut(shortcut) => {
                self.target.shortcut(shortcut);
                self.word.borrow_mut().clear();
                self.auto_space.set(false);
                self.release_one_shots();
            }
            Action::Spacer => {}
        }
        self.after_action();
    }

    fn press_special(&self, special: Special) {
        if special == Special::Escape && self.target.is_local() {
            self.request_hide();
            return;
        }

        // Right after a swipe, Backspace takes back the whole word - the
        // usual fix for a mis-recognised swipe, one press not six.
        if special == Special::Backspace && !self.mods().any() {
            let committed = match &*self.strip.borrow() {
                StripMode::Replace { committed, .. } => Some(committed.clone()),
                _ => None,
            };
            if let Some(committed) = committed {
                self.target.delete_before(committed.chars().count());
                *self.strip.borrow_mut() = StripMode::Suggestions(Vec::new());
                self.word.borrow_mut().clear();
                self.auto_space.set(false);
                return;
            }
        }

        self.target.special(special, self.mods());
        if special == Special::Backspace && !self.mods().any() {
            self.word.borrow_mut().pop();
        } else {
            self.word.borrow_mut().clear();
        }
        self.auto_space.set(false);
        self.release_one_shots();
    }

    /// Brings the strip and key labels up to date after anything that
    /// may have typed, moved the cursor, or changed a latch.
    fn after_action(&self) {
        // A swipe's alternatives stay on offer until something is typed
        // after it (auto_space is cleared by any typing); a layer switch
        // or Shift tap in between keeps them.
        let stale_replace = matches!(&*self.strip.borrow(), StripMode::Replace { .. }) && !self.auto_space.get();
        if stale_replace {
            *self.strip.borrow_mut() = StripMode::Suggestions(Vec::new());
        }
        if matches!(&*self.strip.borrow(), StripMode::Suggestions(_)) {
            self.refresh_suggestions();
        } else {
            self.refresh_strip();
        }
        self.refresh_labels();
    }

    fn tap_shift(&self) {
        let now = Instant::now();
        let double = self.last_shift_tap.get().is_some_and(|t| now.duration_since(t) < SHIFT_DOUBLE_TAP);
        self.last_shift_tap.set(Some(now));
        match self.shift.get() {
            Latch::Off => self.shift.set(Latch::Once),
            _ if double => {
                self.shift.set(Latch::Off);
                self.caps.set(true);
            }
            _ => self.shift.set(Latch::Off),
        }
    }

    fn set_layer(&self, layer: LayerId) {
        if self.layer.get() == layer {
            return;
        }
        self.layer.set(layer);
        self.rebuild();
        self.clamp_cursor();
        self.refresh_suggestions();
    }

    fn cycle_layout(&self) {
        let next = prefs().next_layout();
        // sync_prefs() (via the change notification) does the rebuild; set
        // it here too for the in-memory fallback's synchronous path.
        prefs().set_current_layout(next.id);
        if self.layout.get().id != next.id {
            self.layout.set(next);
            self.rebuild();
            self.clamp_cursor();
            self.refresh_suggestions();
        }
    }

    fn commit_swipe(&self, mut words: Vec<String>) {
        if words.is_empty() {
            return;
        }
        let case = |w: &str| {
            if self.caps.get() {
                w.to_uppercase()
            } else if self.shift_on() {
                match_case("A", w)
            } else {
                w.to_string()
            }
        };
        words = words.iter().map(|w| case(w)).collect();

        // A swipe right after typed letters (no space yet) starts a new
        // word rather than gluing onto them.
        let needs_space = !self.auto_space.get() && !self.current_word().is_empty();
        let best = words.remove(0);
        let committed = format!("{}{best} ", if needs_space { " " } else { "" });
        self.target.commit_text(&committed);
        self.word.borrow_mut().clear();
        self.auto_space.set(true);
        self.release_one_shots();
        *self.strip.borrow_mut() = StripMode::Replace { committed, options: words };
        self.refresh_strip();
        self.refresh_labels();
    }

    // ------------------------------------------------------------ controller

    fn move_focus(&self, dir: Dir) {
        let focus = match self.focus.get() {
            Focus::Key(cursor) => match nav::step(&self.nav_grid.borrow(), cursor, dir) {
                Move::To(next) => Focus::Key(next),
                Move::ExitTop(x) => Focus::Strip(self.strip_index_at(x)),
            },
            Focus::Strip(i) => {
                let count = self.strip_buttons.borrow().len();
                match dir {
                    Dir::Left => Focus::Strip((i + count - 1) % count),
                    Dir::Right => Focus::Strip((i + 1) % count),
                    Dir::Down => Focus::Key(nav::enter_top(&self.nav_grid.borrow(), self.strip_fraction(i))),
                    Dir::Up => {
                        let grid = self.nav_grid.borrow();
                        let x = self.strip_fraction(i);
                        let top = nav::enter_top(&grid, x);
                        let last = grid.rows.len() - 1;
                        Focus::Key(nav::clamp(&grid, nav::Cursor { row: last, ..top }))
                    }
                }
            }
        };
        self.focus.set(focus);
        self.refresh_selection();
    }

    /// Horizontal center of strip item `i`, as a fraction of the key
    /// surface's width.
    fn strip_fraction(&self, i: usize) -> f64 {
        let buttons = self.strip_buttons.borrow();
        let width = self.surface.width().max(1) as f64;
        buttons
            .get(i)
            .and_then(|b| b.compute_bounds(&self.surface))
            .map(|r| ((r.x() + r.width() / 2.0) as f64 / width).clamp(0.0, 1.0))
            .unwrap_or(0.5)
    }

    fn strip_index_at(&self, x: f64) -> usize {
        // Prefer landing on a suggestion when there are any - that's what
        // anyone pressing Up from the keys is after.
        let buttons = self.strip_buttons.borrow();
        let first = self.first_item_index();
        let items = buttons.len().saturating_sub(first + 1 + usize::from(self.dock_button.is_visible()));
        let candidates: Vec<usize> = if items > 0 { (first..first + items).collect() } else { (0..buttons.len()).collect() };
        drop(buttons);
        candidates
            .into_iter()
            .min_by(|&a, &b| (self.strip_fraction(a) - x).abs().total_cmp(&(self.strip_fraction(b) - x).abs()))
            .unwrap_or(0)
    }

    fn flash(&self, cursor: nav::Cursor) {
        let keys = self.keys.borrow();
        let Some(kw) = keys.get(cursor.row).and_then(|r| r.get(cursor.col)) else { return };
        let widget = kw.widget.clone();
        widget.add_css_class("pressed");
        glib::timeout_add_local_once(PRESS_FLASH, move || widget.remove_css_class("pressed"));
    }

    /// Controller input, press and release. Returns false for a button
    /// the keyboard has no use for, so the host can act on it instead.
    pub fn handle_button(self: &Rc<Self>, button: PadButton, pressed: bool) -> bool {
        if !pressed {
            self.held.borrow_mut().retain(|b| *b != button);
            return self.handle_release(button);
        }
        if self.held.borrow().contains(&button) {
            return true;
        }
        self.held.borrow_mut().push(button);
        if self.touch_mode.get() {
            self.touch_mode.set(false);
            self.refresh_selection();
        }
        if self.reveal_cursor(matches!(
            button,
            PadButton::Up | PadButton::Down | PadButton::Left | PadButton::Right | PadButton::A
        )) {
            return true;
        }

        match button {
            PadButton::Up | PadButton::Down | PadButton::Left | PadButton::Right => {
                let dir = pad_dir(button);
                self.move_focus(dir);
                self.start_repeat(RepeatOwner::Pad(button), REPEAT_NAV_INTERVAL, move |kb| kb.move_focus(dir));
            }
            PadButton::A => self.press_a(),
            PadButton::B => {
                if !self.close_alternates() {
                    self.request_hide();
                }
            }
            PadButton::X => self.repeatable(button, |kb| kb.press_and_refresh(Special::Backspace)),
            PadButton::Y => {
                self.flash_action(|a| *a == Action::Space);
                self.activate_action(Action::Space);
            }
            PadButton::L1 => self.repeatable(button, |kb| kb.press_and_refresh(Special::Left)),
            PadButton::R1 => self.repeatable(button, |kb| kb.press_and_refresh(Special::Right)),
            PadButton::L2 => {
                self.tap_shift();
                self.refresh_labels();
            }
            PadButton::R2 => {
                self.flash_action(|a| *a == Action::Special(Special::Enter));
                self.press_and_refresh(Special::Enter);
            }
            PadButton::Select => self.set_layer(self.layer.get().next()),
            PadButton::StickClickLeft => {
                self.caps.set(!self.caps.get());
                self.shift.set(Latch::Off);
                self.refresh_labels();
            }
            PadButton::StickClickRight => self.cycle_layout(),
            _ => return false,
        }
        true
    }

    fn handle_release(&self, button: PadButton) -> bool {
        if button == PadButton::A {
            if let Some(source) = self.a_hold.borrow_mut().take() {
                source.remove();
            }
            if let Some(cursor) = self.a_pending.take() {
                self.flash(cursor);
                self.activate(cursor);
            }
        }
        self.stop_repeat(Some(RepeatOwner::Pad(button)));
        matches!(
            button,
            PadButton::Up
                | PadButton::Down
                | PadButton::Left
                | PadButton::Right
                | PadButton::A
                | PadButton::B
                | PadButton::X
                | PadButton::Y
                | PadButton::L1
                | PadButton::R1
                | PadButton::L2
                | PadButton::R2
                | PadButton::Select
                | PadButton::StickClickLeft
                | PadButton::StickClickRight
        )
    }

    /// Shows a hidden cursor; `true` if `navigation` (a move or A) was
    /// used up doing so.
    fn reveal_cursor(&self, navigation: bool) -> bool {
        if !self.cursor_hidden.get() {
            return false;
        }
        self.cursor_hidden.set(false);
        self.refresh_selection();
        navigation && matches!(self.focus.get(), Focus::Key(_))
    }

    fn press_a(self: &Rc<Self>) {
        match self.focus.get() {
            Focus::Strip(i) => {
                let button = self.strip_buttons.borrow().get(i).cloned();
                if let Some(button) = button {
                    button.emit_clicked();
                }
            }
            Focus::Key(cursor) => {
                let Some(key) = self.key_at(cursor) else { return };
                if !key.alternates_for_state(self.shift_on(), self.caps.get()).is_empty() {
                    // Decided on release (a tap) or after the hold delay
                    // (accents) - typing on press would type the base
                    // letter before the accents even appear.
                    self.a_pending.set(Some(cursor));
                    let weak = Rc::downgrade(self);
                    let source = glib::timeout_add_local_once(HOLD_FOR_ALTERNATES, move || {
                        if let Some(kb) = weak.upgrade() {
                            kb.a_hold.borrow_mut().take();
                            if let Some(cursor) = kb.a_pending.take() {
                                kb.open_alternates(cursor);
                            }
                        }
                    });
                    *self.a_hold.borrow_mut() = Some(source);
                } else {
                    self.flash(cursor);
                    self.activate(cursor);
                    if matches!(key.action, Action::Special(s) if s.repeats()) {
                        self.start_repeat(RepeatOwner::Pad(PadButton::A), REPEAT_KEY_INTERVAL, move |kb| {
                            kb.flash(cursor);
                            kb.activate(cursor);
                        });
                    }
                }
            }
        }
    }

    fn repeatable(self: &Rc<Self>, button: PadButton, f: impl Fn(&Keyboard) + 'static) {
        f(self);
        self.start_repeat(RepeatOwner::Pad(button), REPEAT_KEY_INTERVAL, f);
    }

    fn press_and_refresh(&self, special: Special) {
        self.flash_action(|a| *a == Action::Special(special));
        if matches!(&*self.strip.borrow(), StripMode::Alternates { .. }) {
            *self.strip.borrow_mut() = StripMode::Suggestions(Vec::new());
        }
        self.press_special(special);
        self.after_action();
    }

    fn activate_action(&self, action: Action) {
        let found = self.keys.borrow().iter().enumerate().find_map(|(r, row)| {
            row.iter().position(|kw| kw.key.action == action).map(|c| nav::Cursor { row: r, col: c, sticky_x2: 0 })
        });
        if let Some(cursor) = found {
            self.activate(cursor);
        }
    }

    fn flash_action(&self, matches: impl Fn(&Action) -> bool) {
        let found = self.keys.borrow().iter().enumerate().find_map(|(r, row)| {
            row.iter().position(|kw| matches(&kw.key.action)).map(|c| nav::Cursor { row: r, col: c, sticky_x2: 0 })
        });
        if let Some(cursor) = found {
            self.flash(cursor);
        }
    }

    /// Left-stick navigation, with the same hold-to-repeat as the D-pad.
    /// A little hysteresis (engage past 0.6, release under 0.35) keeps a
    /// resting thumb from chattering.
    pub fn handle_stick(self: &Rc<Self>, x: f64, y: f64) {
        let magnitude = x.abs().max(y.abs());
        let held = self.stick_dir.get();
        let dir = if magnitude < 0.35 || (held.is_none() && magnitude < 0.6) {
            None
        } else if x.abs() > y.abs() {
            Some(if x > 0.0 { Dir::Right } else { Dir::Left })
        } else {
            Some(if y > 0.0 { Dir::Down } else { Dir::Up })
        };
        if dir == held {
            return;
        }
        self.stick_dir.set(dir);
        self.stop_repeat(Some(RepeatOwner::Stick));
        if let Some(dir) = dir {
            if self.touch_mode.get() {
                self.touch_mode.set(false);
            }
            if self.reveal_cursor(true) {
                return;
            }
            self.move_focus(dir);
            self.start_repeat(RepeatOwner::Stick, REPEAT_NAV_INTERVAL, move |kb| kb.move_focus(dir));
        }
    }

    fn start_repeat(self: &Rc<Self>, owner: RepeatOwner, interval: Duration, f: impl Fn(&Keyboard) + 'static) {
        self.stop_repeat(None);
        self.repeat_owner.set(Some(owner));
        let weak = Rc::downgrade(self);
        let f = Rc::new(f);
        let source = glib::timeout_add_local_once(REPEAT_DELAY, move || {
            let Some(kb) = weak.upgrade() else { return };
            kb.repeat.borrow_mut().take();
            let weak = Rc::downgrade(&kb);
            let f = f.clone();
            let source = glib::timeout_add_local(interval, move || match weak.upgrade() {
                Some(kb) => {
                    f(&kb);
                    glib::ControlFlow::Continue
                }
                None => glib::ControlFlow::Break,
            });
            *kb.repeat.borrow_mut() = Some(source);
        });
        *self.repeat.borrow_mut() = Some(source);
    }

    /// Stops the running repeat - only if `owner` started it, when given,
    /// so releasing X doesn't cancel a D-pad hold still in progress.
    fn stop_repeat(&self, owner: Option<RepeatOwner>) {
        if owner.is_some() && self.repeat_owner.get() != owner {
            return;
        }
        self.repeat_owner.set(None);
        if let Some(source) = self.repeat.borrow_mut().take() {
            source.remove();
        }
    }

    // ------------------------------------------------------------ touch

    fn on_touch_event(self: &Rc<Self>, event: &gdk::Event) -> glib::Propagation {
        let kind = event.event_type();
        let id = match kind {
            gdk::EventType::TouchBegin | gdk::EventType::TouchUpdate | gdk::EventType::TouchEnd | gdk::EventType::TouchCancel => {
                sequence_id(event)
            }
            gdk::EventType::ButtonPress | gdk::EventType::ButtonRelease => {
                if event.is_pointer_emulated() {
                    return glib::Propagation::Proceed;
                }
                let primary = event.downcast_ref::<gdk::ButtonEvent>().is_some_and(|b| b.button() == gdk::BUTTON_PRIMARY);
                if !primary {
                    return glib::Propagation::Proceed;
                }
                POINTER_ID
            }
            gdk::EventType::MotionNotify => {
                if event.is_pointer_emulated() || !self.touches.borrow().iter().any(|t| t.id == POINTER_ID) {
                    return glib::Propagation::Proceed;
                }
                POINTER_ID
            }
            _ => return glib::Propagation::Proceed,
        };
        let Some(point) = self.event_point(event) else { return glib::Propagation::Proceed };

        match kind {
            gdk::EventType::TouchBegin | gdk::EventType::ButtonPress => self.touch_begin(id, point),
            gdk::EventType::TouchUpdate | gdk::EventType::MotionNotify => self.touch_move(id, point),
            gdk::EventType::TouchEnd | gdk::EventType::ButtonRelease => self.touch_end(id, point),
            _ => self.touch_cancel(id),
        }
        glib::Propagation::Stop
    }

    /// Event position in the key surface's own coordinates.
    fn event_point(&self, event: &gdk::Event) -> Option<(f64, f64)> {
        let (x, y) = event.position()?;
        let native = self.surface.native()?;
        let (tx, ty) = native.surface_transform();
        let point = graphene::Point::new((x - tx) as f32, (y - ty) as f32);
        let local = native.upcast_ref::<gtk::Widget>().compute_point(&self.surface, &point)?;
        Some((local.x() as f64, local.y() as f64))
    }

    fn unit(&self) -> f64 {
        (self.surface.width().max(1) as f64 / (layout::ROW_UNITS as f64 / U as f64)).max(1.0)
    }

    /// The key under a point, or the nearest one to it (the gaps between
    /// keys belong to someone).
    fn hit(&self, point: (f64, f64)) -> Option<(usize, usize)> {
        let keys = self.keys.borrow();
        let mut best: Option<((usize, usize), f64)> = None;
        for (r, row) in keys.iter().enumerate() {
            for (c, kw) in row.iter().enumerate() {
                if !kw.key.action.selectable() {
                    continue;
                }
                let Some(b) = kw.widget.compute_bounds(&self.surface) else { continue };
                let (x0, y0, x1, y1) = (b.x() as f64, b.y() as f64, (b.x() + b.width()) as f64, (b.y() + b.height()) as f64);
                let dx = if point.0 < x0 { x0 - point.0 } else if point.0 > x1 { point.0 - x1 } else { 0.0 };
                let dy = if point.1 < y0 { y0 - point.1 } else if point.1 > y1 { point.1 - y1 } else { 0.0 };
                let d = dx * dx + dy * dy;
                if best.is_none_or(|(_, bd)| d < bd) {
                    best = Some(((r, c), d));
                }
            }
        }
        best.map(|(rc, _)| rc)
    }

    fn set_pressed(&self, rc: (usize, usize), pressed: bool) {
        if let Some(kw) = self.keys.borrow().get(rc.0).and_then(|row| row.get(rc.1)) {
            set_class(&kw.widget, "pressed", pressed);
        }
    }

    /// None if `rc` is from before a layer switch and no longer exists.
    fn cursor_for(&self, rc: (usize, usize)) -> Option<nav::Cursor> {
        let grid = self.nav_grid.borrow();
        let cell = *grid.rows.get(rc.0)?.get(rc.1)?;
        Some(nav::Cursor { row: rc.0, col: rc.1, sticky_x2: cell.start * 2 + cell.width })
    }

    fn swipe_allowed(&self) -> bool {
        prefs().swipe()
            && self.layer.get() == LayerId::Letters
            && self.hint.get() == InputHint::Text
            && self.ctrl.get() == Latch::Off
            && self.alt.get() == Latch::Off
            && predict::dictionary(self.layout.get().lang).is_some()
    }

    fn touch_begin(self: &Rc<Self>, id: usize, point: (f64, f64)) {
        if !self.touch_mode.get() {
            self.touch_mode.set(true);
            self.refresh_selection();
        }
        let Some(rc) = self.hit(point) else { return };
        let Some(cursor) = self.cursor_for(rc) else { return };
        let Some(key) = self.key_at(cursor) else { return };
        self.set_pressed(rc, true);

        let unit = self.unit();
        let mut touch = Touch {
            id,
            points: vec![(point.0 / unit, point.1 / unit)],
            pixels: vec![point],
            start: rc,
            current: rc,
            swiping: false,
            consumed: false,
            repeating: false,
            space_anchor: None,
            long_press: None,
        };

        if matches!(key.action, Action::Special(s) if s.repeats()) {
            // Editing keys act on press and repeat while held.
            self.activate(cursor);
            touch.repeating = true;
            self.start_repeat(RepeatOwner::Touch(id), REPEAT_KEY_INTERVAL, move |kb| kb.activate(cursor));
        } else if !key.alternates_for_state(self.shift_on(), self.caps.get()).is_empty() {
            let weak = Rc::downgrade(self);
            touch.long_press = Some(glib::timeout_add_local_once(HOLD_FOR_ALTERNATES, move || {
                let Some(kb) = weak.upgrade() else { return };
                let origin = {
                    let mut touches = kb.touches.borrow_mut();
                    let Some(t) = touches.iter_mut().find(|t| t.id == id) else { return };
                    t.long_press = None;
                    if t.swiping || t.consumed {
                        return;
                    }
                    t.consumed = true;
                    t.start
                };
                kb.set_pressed(origin, false);
                if let Some(cursor) = kb.cursor_for(origin) {
                    kb.open_alternates(cursor);
                }
            }));
        }
        self.touches.borrow_mut().push(touch);
    }

    fn touch_move(&self, id: usize, point: (f64, f64)) {
        let unit = self.unit();
        let hit = self.hit(point);
        let swipe_allowed = self.swipe_allowed();
        let mut arrows: i32 = 0;
        let mut redraw_trail = false;
        let mut press_change: Option<((usize, usize), (usize, usize))> = None;
        let mut unpress: Option<(usize, usize)> = None;
        {
            let mut touches = self.touches.borrow_mut();
            let Some(t) = touches.iter_mut().find(|t| t.id == id) else { return };
            t.points.push((point.0 / unit, point.1 / unit));
            t.pixels.push(point);
            let start_key = self.keys.borrow().get(t.start.0).and_then(|r| r.get(t.start.1)).map(|kw| kw.key.action.clone());
            let Some(start_key) = start_key else { return };

            if start_key == Action::Space && !t.swiping {
                // Drag along the space bar to move the text cursor.
                let x = point.0 / unit;
                let anchor = *t.space_anchor.get_or_insert(t.points[0].0);
                let steps = ((x - anchor) / SPACE_DRAG_STEP).trunc() as i32;
                if steps != 0 {
                    if !t.consumed {
                        unpress = Some(t.start);
                    }
                    t.consumed = true;
                    t.space_anchor = Some(anchor + steps as f64 * SPACE_DRAG_STEP);
                    arrows = steps;
                }
            } else if t.repeating || t.consumed {
                // Nothing: already acted on.
            } else if t.swiping {
                redraw_trail = true;
            } else if swipe_allowed
                && start_key.is_letter()
                && hit.is_some_and(|rc| rc != t.start)
                && swipe::looks_like_swipe(&t.points)
            {
                t.swiping = true;
                if let Some(source) = t.long_press.take() {
                    source.remove();
                }
                unpress = Some(t.current);
                redraw_trail = true;
            } else if let Some(rc) = hit {
                // Slide-to-correct: the key that will be typed is the one
                // the finger lifts off.
                if rc != t.current {
                    press_change = Some((t.current, rc));
                    t.current = rc;
                    if let Some(source) = t.long_press.take() {
                        source.remove();
                    }
                }
            }
            if redraw_trail {
                *self.trail_points.borrow_mut() = t.pixels.clone();
            }
        }
        if let Some(rc) = unpress {
            self.set_pressed(rc, false);
        }
        if let Some((old, new)) = press_change {
            self.set_pressed(old, false);
            self.set_pressed(new, true);
        }
        if redraw_trail {
            self.trail.queue_draw();
        }
        for _ in 0..arrows.unsigned_abs() {
            self.press_special(if arrows > 0 { Special::Right } else { Special::Left });
        }
        if arrows != 0 {
            self.after_action();
        }
    }

    fn touch_end(&self, id: usize, point: (f64, f64)) {
        let touch = {
            let mut touches = self.touches.borrow_mut();
            let Some(index) = touches.iter().position(|t| t.id == id) else { return };
            touches.remove(index)
        };
        if let Some(source) = touch.long_press {
            source.remove();
        }
        self.set_pressed(touch.current, false);
        self.set_pressed(touch.start, false);

        if touch.repeating {
            self.stop_repeat(Some(RepeatOwner::Touch(id)));
        } else if touch.swiping {
            self.trail_points.borrow_mut().clear();
            self.trail.queue_draw();
            let mut points = touch.points;
            let unit = self.unit();
            points.push((point.0 / unit, point.1 / unit));
            self.decode_swipe(&points);
        } else if !touch.consumed {
            let rc = self.hit(point).unwrap_or(touch.current);
            if let Some(cursor) = self.cursor_for(rc) {
                self.activate(cursor);
            }
        }
    }

    fn touch_cancel(&self, id: usize) {
        let touch = {
            let mut touches = self.touches.borrow_mut();
            let Some(index) = touches.iter().position(|t| t.id == id) else { return };
            touches.remove(index)
        };
        if let Some(source) = touch.long_press {
            source.remove();
        }
        self.set_pressed(touch.current, false);
        self.set_pressed(touch.start, false);
        self.stop_repeat(Some(RepeatOwner::Touch(id)));
        self.trail_points.borrow_mut().clear();
        self.trail.queue_draw();
    }

    fn decode_swipe(&self, points: &[(f64, f64)]) {
        let Some(dict) = predict::dictionary(self.layout.get().lang) else { return };
        let unit = self.unit();
        let mut centers = Vec::new();
        for row in self.keys.borrow().iter() {
            for kw in row {
                if let Action::Char { base, .. } = kw.key.action {
                    if base.is_alphabetic() {
                        if let Some(b) = kw.widget.compute_bounds(&self.surface) {
                            centers.push(swipe::KeyCenter {
                                ch: base,
                                x: (b.x() + b.width() / 2.0) as f64 / unit,
                                y: (b.y() + b.height() / 2.0) as f64 / unit,
                            });
                        }
                    }
                }
            }
        }
        let words = swipe::Decoder::new(&centers).decode(points, &dict, SUGGESTIONS + 1);
        self.commit_swipe(words);
    }
}

#[derive(Debug, Clone)]
enum StripPick {
    Word(String),
    Char(char),
}

const POINTER_ID: usize = 1;

/// Only called for touch events, which always carry a sequence.
fn sequence_id(event: &gdk::Event) -> usize {
    use glib::translate::ToGlibPtr;
    let sequence = event.event_sequence();
    let ptr: *mut gdk::ffi::GdkEventSequence = sequence.to_glib_none().0;
    // Never collides with POINTER_ID: a real pointer is aligned.
    ptr as usize | 2
}

/// Widest the keyboard grows, in unscaled pixels - a 15-key row stretched
/// across a whole desktop-sized panel gives absurdly wide keys.
const MAX_WIDTH: f64 = 1360.0;

/// Caps the keyboard's width in step with the shell's UI scale. Key
/// heights come from style.css, which crate::style multiplies by that
/// scale (150% by default); a fixed pixel cap here would leave the keys
/// growing taller but not wider - narrow, near-square keys covering half
/// a 1920x1200 panel at 200%. Scaled together, the keyboard keeps the
/// same shape at every scale and simply fills the width of a handheld's
/// panel at the default.
fn apply_max_width(clamp: &adw::Clamp) {
    let scale: f64 = crate::settings_display::current_ui_scale().parse().unwrap_or(1.0);
    let max = (MAX_WIDTH * scale.max(1.0)).round() as i32;
    clamp.set_maximum_size(max);
    // Full width right up to the maximum - on a handheld-sized panel
    // every pixel of key width counts.
    clamp.set_tightening_threshold(max);
}

/// Most likely suggestion in the middle, runners-up either side - the
/// phone-keyboard convention, and the slot Up reaches from the middle of
/// the keys.
fn center_first(words: &[String]) -> Vec<&String> {
    match words {
        [best, second, third, ..] => vec![second, best, third],
        _ => words.iter().collect(),
    }
}

fn pad_dir(button: PadButton) -> Dir {
    match button {
        PadButton::Up => Dir::Up,
        PadButton::Down => Dir::Down,
        PadButton::Left => Dir::Left,
        _ => Dir::Right,
    }
}

fn is_word_char(c: char) -> bool {
    c.is_alphabetic() || c == '\''
}

fn set_class(widget: &impl IsA<gtk::Widget>, class: &str, on: bool) {
    if on {
        widget.add_css_class(class);
    } else {
        widget.remove_css_class(class);
    }
}

fn badge_label() -> gtk::Label {
    let badge = gtk::Label::new(None);
    badge.add_css_class("osk-badge");
    badge.set_valign(gtk::Align::Center);
    badge
}

fn strip_button_with(label: &gtk::Label, badge: &gtk::Label) -> gtk::Button {
    let content = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    content.append(label);
    content.append(badge);
    let button = gtk::Button::new();
    button.set_child(Some(&content));
    button.set_focusable(false);
    button.set_focus_on_click(false);
    button
}

fn build_key(key: &Key, badge_button: Option<PadButton>) -> KeyWidget {
    let widget = gtk::Overlay::new();
    widget.add_css_class("osk-key");
    let class = match &key.action {
        Action::Char { base, .. } if base.is_alphabetic() => "osk-key-letter",
        Action::Char { .. } => "osk-key-char",
        Action::Space => "osk-key-space",
        Action::Special(Special::Enter) => "osk-key-enter",
        Action::Modifier(_) | Action::CapsLock => "osk-key-mod",
        Action::Layer(_) => "osk-key-layer",
        Action::Shortcut(_) => "osk-key-shortcut",
        Action::Spacer => "osk-key-spacer",
        Action::Special(_) => "osk-key-special",
    };
    widget.add_css_class(class);
    if key.action == Action::Spacer {
        widget.set_can_target(false);
    }

    let main = gtk::Label::new(None);
    main.add_css_class("osk-key-label");
    main.set_halign(gtk::Align::Center);
    main.set_valign(gtk::Align::Center);
    main.set_ellipsize(gtk::pango::EllipsizeMode::End);
    widget.set_child(Some(&main));

    let sub = gtk::Label::new(None);
    sub.add_css_class("osk-key-sub");
    sub.set_halign(gtk::Align::End);
    sub.set_valign(gtk::Align::Start);
    sub.set_can_target(false);
    widget.add_overlay(&sub);

    let badge = badge_label();
    badge.set_halign(gtk::Align::End);
    badge.set_valign(gtk::Align::End);
    badge.set_can_target(false);
    badge.set_visible(badge_button.is_some());
    widget.add_overlay(&badge);
    if badge_button.is_some() {
        widget.add_css_class("has-badge");
    }

    if !key.alternates.is_empty() {
        widget.add_css_class("has-alternates");
    }
    if matches!(key.action, Action::Char { base, .. } if base.is_ascii_digit()) {
        widget.add_css_class("osk-key-digit");
    }

    KeyWidget { widget, main, sub, badge, key: key.clone(), badge_button }
}
