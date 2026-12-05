// Gamepad Shell - first-boot setup (out-of-box experience)
//
// A full-screen layer-shell window shown once, the first time the device
// starts (see oobe.rs for when that is, and for the step order):
//
//   Language -> Keyboard -> Wi-Fi (skippable) -> Time Zone
//     -> PIN (skippable) -> Tutorial (skippable) -> Done
//
// Wi-Fi is left out when the device is already online (e.g. ethernet).
// Picking a language other than the one the shell is running in stores
// it, hands it to gamepadd for games and apps, saves "keyboard" as the
// step to resume at and re-executes the shell (language::restart_shell())
// - gettext only reads the language at startup, and a fresh process
// re-renders every string in it without any widget having to be rebuilt.
// Every later step is saved the same way, so a crash or power cut
// resumes where it left off rather than starting over.
//
// The Tutorial pages are built when the step is shown, for the controller
// connected then: button glyphs match it, and on a handheld whose
// touchscreen swipes replace the Guide-button shortcuts (see
// `Quirks::disable_button_overlay_shortcuts`) the Guide page says so.
//
// Gamepad: the D-pad moves focus, A presses, B goes back a step (or
// closes the Wi-Fi page's keyboard / steps back inside the PIN flow /
// turns back a Tutorial page); LB/RB also turn Tutorial pages.
// main.rs forwards every press here while setup is showing and keeps the
// launcher and system keyboard out of the way until `on_finish` runs.
//
// Copyright (C) 2026 Canonical Ltd.
// SPDX-License-Identifier: GPL-3.0-or-later

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use gtk4 as gtk;
use gtk::glib;
use gtk::prelude::*;
use gtk4_layer_shell::{Edge, KeyboardMode, Layer, LayerShell};
use libadwaita as adw;

use gp_shell::device_pin::PinStore;
use gp_shell::gamepad::{PadButton, PadKind};
use gp_shell::i18n::{fmt, gettext, pgettext};
use gp_shell::language::{self, LANGUAGES};
use gp_shell::multi_app;
use gp_shell::network_manager::{DeviceState, NetworkManagerClient};
use gp_shell::oobe::{self, Lesson, PageTurn, Step};
use gp_shell::osk::{layout, prefs, EmbeddedOsk};
use gp_shell::pin_pad_ui::{self, PinPad};
use gp_shell::settings_network_ui;
use gp_shell::timedate_manager::{self, TimedateEvent, TimedateManagerClient};
use gp_shell::CHANNEL_POLL;

use crate::{build_hint_bar, button_glyph};

const ONLINE_POLL: std::time::Duration = std::time::Duration::from_secs(2);

pub struct Oobe {
    window: gtk::Window,
    stack: gtk::Stack,
    progress: gtk::Label,
    step: Cell<Step>,
    online: Cell<bool>,
    nm: RefCell<NetworkManagerClient>,
    online_source: RefCell<Option<glib::SourceId>>,
    language_rows: Vec<(&'static str, gtk::Button, gtk::Image)>,
    language_status: gtk::Label,
    restarting: Cell<bool>,
    layout_rows: Vec<(&'static str, gtk::Button, gtk::Image, gtk::Label)>,
    keyboard_next: gtk::Button,
    network_osk: EmbeddedOsk,
    network_next: gtk::Button,
    timedate: TimedateManagerClient,
    timezone_current: gtk::Label,
    timezone_continue: gtk::Button,
    timezone_filter: gtk::Entry,
    timezone_list: gtk::Box,
    /// Every zone ListTimezones returned, unfiltered - rebuilt into
    /// `timezone_list` on each filter change, same as
    /// settings_time_ui.rs's identical field.
    all_timezones: RefCell<Vec<String>>,
    timezone_osk: EmbeddedOsk,
    pin_pad: Rc<PinPad>,
    pin_skip: gtk::Button,
    tutorial_cards: gtk::Stack,
    tutorial_page: Cell<usize>,
    tutorial_count: gtk::Label,
    tutorial_previous: gtk::Button,
    tutorial_next: gtk::Button,
    tutorial_skip: gtk::Button,
    pad_kind: RefCell<Box<dyn Fn() -> PadKind>>,
    done_button: gtk::Button,
    on_finish: RefCell<Option<Box<dyn Fn()>>>,
    glyphs: Vec<(gtk::Label, PadButton)>,
}

fn title(text: &str) -> gtk::Label {
    let label = gtk::Label::new(Some(text));
    label.add_css_class("oobe-title");
    label.set_wrap(true);
    label.set_justify(gtk::Justification::Center);
    label
}

fn description(text: &str) -> gtk::Label {
    let label = gtk::Label::new(Some(text));
    label.add_css_class("oobe-description");
    label.set_wrap(true);
    label.set_justify(gtk::Justification::Center);
    label.set_max_width_chars(60);
    label
}

fn action_button(text: &str) -> gtk::Button {
    let button = gtk::Button::with_label(text);
    button.add_css_class("oobe-action");
    button.set_halign(gtk::Align::Center);
    button
}

fn scrolled(child: &impl IsA<gtk::Widget>) -> gtk::ScrolledWindow {
    let scroller = gtk::ScrolledWindow::new();
    scroller.set_policy(gtk::PolicyType::Never, gtk::PolicyType::Automatic);
    scroller.set_child(Some(child));
    scroller.set_vexpand(true);
    scroller.set_min_content_height(0);
    scroller
}

/// A page: heading and explanation on top, `body` filling the middle.
fn page(heading: &str, text: &str, body: &impl IsA<gtk::Widget>) -> gtk::Box {
    let page = gtk::Box::new(gtk::Orientation::Vertical, 14);
    page.add_css_class("oobe-page");
    page.append(&title(heading));
    page.append(&description(text));
    page.append(body);
    page
}

/// A single rounded card of rows, same `.settings-boxed-list` widget as
/// the Wi-Fi network list and time zone list use - zero inter-row
/// spacing so the hairline dividers and first/last-child corner
/// rounding in style.css read as one list, not a stack of separate
/// pills. Rows must carry `settings-list-row` (see
/// settings_language_ui::row(), and the layout row builders here and in
/// settings_keyboard_ui.rs) for that CSS to apply.
fn list_box() -> gtk::Box {
    let list = gtk::Box::new(gtk::Orientation::Vertical, 0);
    list.add_css_class("oobe-list");
    list.add_css_class("settings-boxed-list");
    list.set_halign(gtk::Align::Center);
    list.set_width_request(560);
    list
}

/// Whether this process already runs in `chosen` - the stored language
/// only takes effect at startup (language::apply_to_env()), so compare
/// against the environment it actually started with.
fn running_in(chosen: &language::Language) -> bool {
    let env = |name| std::env::var(name).unwrap_or_default();
    let language = env("LANGUAGE");
    if !language.is_empty() {
        return language == chosen.language;
    }
    let lang = env("LANG");
    lang == chosen.lang || lang.split('.').next() == chosen.lang.split('.').next()
}

pub fn build(app: &adw::Application) -> Rc<Oobe> {
    let window = gtk::Window::new();
    window.init_layer_shell();
    window.set_namespace(Some("gamepad-shell-setup"));
    window.set_layer(Layer::Overlay);
    window.set_keyboard_mode(KeyboardMode::Exclusive);
    for edge in [Edge::Left, Edge::Right, Edge::Top, Edge::Bottom] {
        window.set_anchor(edge, true);
    }
    window.set_exclusive_zone(-1);
    window.add_css_class("oobe-window");

    let stack = gtk::Stack::new();
    stack.set_transition_type(gtk::StackTransitionType::SlideLeftRight);
    stack.set_vexpand(true);

    // ---- language
    let languages = list_box();
    let mut language_rows = Vec::new();
    for language in LANGUAGES {
        let (button, check) = gp_shell::settings_language_ui::row(language.badge, language.name);
        languages.append(&button);
        language_rows.push((language.tag, button, check));
    }
    let language_status = description("");
    language_status.set_visible(false);
    let language_body = gtk::Box::new(gtk::Orientation::Vertical, 10);
    language_body.append(&language_status);
    language_body.append(&scrolled(&languages));
    // Deliberately bilingual-free: each language is listed in its own
    // name, so the heading is the only thing someone who cannot read the
    // current language has to get past.
    stack.add_named(
        &page(&gettext("Welcome"), &gettext("Choose your language."), &language_body),
        Some(Step::Language.nick()),
    );

    // ---- keyboard
    let layouts = list_box();
    let mut layout_rows = Vec::new();
    for layout in layout::all() {
        let button = gtk::Button::new();
        let row = gtk::Box::new(gtk::Orientation::Horizontal, 14);
        let badge = gtk::Label::new(Some(layout.short));
        badge.add_css_class("osk-layout-badge");
        row.append(&badge);
        let names = gtk::Box::new(gtk::Orientation::Vertical, 2);
        names.set_hexpand(true);
        let name = gtk::Label::new(Some(&gettext(layout.name)));
        name.set_halign(gtk::Align::Start);
        names.append(&name);
        let state = gtk::Label::new(None);
        state.add_css_class("settings-option-description");
        state.set_halign(gtk::Align::Start);
        names.append(&state);
        row.append(&names);
        let check = gtk::Image::from_icon_name("object-select-symbolic");
        row.append(&check);
        button.set_child(Some(&row));
        button.add_css_class("settings-option-row");
        button.add_css_class("settings-list-row");
        layouts.append(&button);
        layout_rows.push((layout.id, button, check, state));
    }
    // Continue lives outside the card now that `layouts` is a single
    // boxed-list - it was only ever the list's first child because
    // list_box() used to be a plain stack of individually-bordered
    // pills, where that didn't matter visually.
    let keyboard_next = action_button(&gettext("Continue"));
    keyboard_next.add_css_class("suggested-action");
    let keyboard_body = gtk::Box::new(gtk::Orientation::Vertical, 10);
    keyboard_body.append(&keyboard_next);
    keyboard_body.append(&scrolled(&layouts));
    stack.add_named(
        &page(
            &gettext("Keyboard"),
            &gettext("The on-screen keyboard starts with the layout for your language. Turn on any others you also type in - the keyboard can switch between them."),
            &keyboard_body,
        ),
        Some(Step::Keyboard.nick()),
    );

    // ---- network
    let (network_page, network_osk) = settings_network_ui::build_network_settings_page();
    network_page.set_vexpand(true);
    let network_next = action_button(&gettext("Skip"));
    let network_body = gtk::Box::new(gtk::Orientation::Vertical, 10);
    let network_clamp = adw::Clamp::new();
    network_clamp.set_maximum_size(760);
    network_clamp.set_child(Some(&network_page));
    network_clamp.set_vexpand(true);
    network_body.append(&network_clamp);
    network_body.append(&network_next);
    let network = page(
        &gettext("Connect to Wi-Fi"),
        &gettext("Needed to download games and updates. You can also do this later in Settings."),
        &network_body,
    );
    // The page's keyboard is overlaid on the whole page, as in Settings.
    let network_overlay = gtk::Overlay::new();
    network_overlay.set_child(Some(&network));
    let osk_widget = network_osk.widget();
    osk_widget.set_valign(gtk::Align::End);
    network_overlay.add_overlay(&osk_widget);
    stack.add_named(&network_overlay, Some(Step::Network.nick()));

    // ---- timezone
    let (timedate, timedate_events) = TimedateManagerClient::new();
    let timezone_current = gtk::Label::new(Some(""));
    timezone_current.add_css_class("settings-option-title");
    let timezone_continue = action_button(&gettext("Continue"));
    timezone_continue.add_css_class("suggested-action");
    let timezone_filter = gtk::Entry::new();
    timezone_filter.set_placeholder_text(Some(&gettext("Type to filter, e.g. \u{201c}denver\u{201d} or \u{201c}europe\u{201d}\u{2026}")));
    timezone_filter.add_css_class("settings-entry");
    timezone_filter.set_input_hints(gtk::InputHints::NO_SPELLCHECK);
    let timezone_list = gtk::Box::new(gtk::Orientation::Vertical, 0);
    timezone_list.add_css_class("settings-boxed-list");
    let timezone_body = gtk::Box::new(gtk::Orientation::Vertical, 10);
    timezone_body.append(&timezone_current);
    timezone_body.append(&timezone_continue);
    timezone_body.append(&timezone_filter);
    timezone_body.append(&scrolled(&timezone_list));
    // Same width cap as the network page's clamp above - full screen width
    // read as a wall of rows, not a page, once there were 400+ of them.
    let timezone_clamp = adw::Clamp::new();
    timezone_clamp.set_maximum_size(760);
    timezone_clamp.set_child(Some(&timezone_body));
    timezone_clamp.set_vexpand(true);
    let timezone = page(
        &gettext("Time Zone"),
        &gettext("We've set this automatically where possible. Pick a different one if it's wrong, or continue."),
        &timezone_clamp,
    );
    let timezone_osk = EmbeddedOsk::new(false);
    // Same overlay pattern as the network page above.
    let timezone_overlay = gtk::Overlay::new();
    timezone_overlay.set_child(Some(&timezone));
    let timezone_osk_widget = timezone_osk.widget();
    timezone_osk_widget.set_valign(gtk::Align::End);
    timezone_overlay.add_overlay(&timezone_osk_widget);
    timezone_osk.attach(&timezone_filter);
    stack.add_named(&timezone_overlay, Some(Step::Timezone.nick()));

    // ---- PIN
    let pin_pad = PinPad::new();
    let pin_skip = action_button(&gettext("Skip"));
    let pin_body = gtk::Box::new(gtk::Orientation::Vertical, 18);
    pin_body.set_valign(gtk::Align::Center);
    pin_body.set_vexpand(true);
    pin_body.append(&pin_pad.widget());
    pin_body.append(&pin_skip);
    stack.add_named(
        &page(
            &gettext("Protect this device"),
            &gettext("Choose a PIN to unlock the device whenever the screen wakes up or it starts up. You can change or remove it later in Settings > Security."),
            &pin_body,
        ),
        Some(Step::Pin.nick()),
    );

    // ---- tutorial (pages are filled in by show_tutorial())
    let tutorial_cards = gtk::Stack::new();
    tutorial_cards.set_transition_type(gtk::StackTransitionType::SlideLeftRight);
    tutorial_cards.set_vexpand(true);
    tutorial_cards.set_vhomogeneous(false);
    let tutorial_count = gtk::Label::new(None);
    tutorial_count.add_css_class("oobe-progress");
    let tutorial_previous = action_button(&gettext("Previous"));
    let tutorial_next = action_button(&gettext("Next"));
    tutorial_next.add_css_class("suggested-action");
    let tutorial_skip = action_button(&gettext("Skip Tour"));
    let tutorial_buttons = gtk::Box::new(gtk::Orientation::Horizontal, 16);
    tutorial_buttons.set_halign(gtk::Align::Center);
    tutorial_buttons.append(&tutorial_skip);
    tutorial_buttons.append(&tutorial_previous);
    tutorial_buttons.append(&tutorial_next);
    let tutorial_body = gtk::Box::new(gtk::Orientation::Vertical, 14);
    tutorial_body.append(&tutorial_cards);
    tutorial_body.append(&tutorial_count);
    tutorial_body.append(&tutorial_buttons);
    stack.add_named(
        &page(&gettext("Quick Tour"), &gettext("A few things worth knowing before you start."), &tutorial_body),
        Some(Step::Tutorial.nick()),
    );

    // ---- done
    let done_button = action_button(&gettext("Start Playing"));
    done_button.add_css_class("suggested-action");
    let done_body = gtk::Box::new(gtk::Orientation::Vertical, 18);
    done_body.set_valign(gtk::Align::Center);
    done_body.set_vexpand(true);
    done_body.append(&done_button);
    stack.add_named(
        &page(&gettext("You're All Set"), &gp_shell::theme::brand(&gettext("Your games and apps are on the Home screen. Install more from the Ubuntu Store.")), &done_body),
        Some(Step::Done.nick()),
    );

    let progress = gtk::Label::new(None);
    progress.add_css_class("oobe-progress");

    let hints = build_hint_bar(
        &PadKind::fallback(),
        &[(PadButton::A, pgettext("hint bar", "Select")), (PadButton::B, pgettext("hint bar", "Back"))],
    );

    let root = gtk::Box::new(gtk::Orientation::Vertical, 0);
    root.append(&progress);
    root.append(&stack);
    root.append(&hints.widget);
    window.set_child(Some(&root));
    app.add_window(&window);

    let (nm, _) = NetworkManagerClient::new();

    let oobe = Rc::new(Oobe {
        window,
        stack,
        progress,
        step: Cell::new(Step::Language),
        online: Cell::new(false),
        nm: RefCell::new(nm),
        online_source: RefCell::new(None),
        language_rows,
        language_status,
        restarting: Cell::new(false),
        layout_rows,
        keyboard_next,
        network_osk,
        network_next,
        timedate,
        timezone_current,
        timezone_continue,
        timezone_filter,
        timezone_list,
        all_timezones: RefCell::new(Vec::new()),
        timezone_osk,
        pin_pad,
        pin_skip,
        tutorial_cards,
        tutorial_page: Cell::new(0),
        tutorial_count,
        tutorial_previous,
        tutorial_next,
        tutorial_skip,
        pad_kind: RefCell::new(Box::new(PadKind::fallback)),
        done_button,
        on_finish: RefCell::new(None),
        glyphs: hints.glyphs,
    });
    wire(&oobe);

    // Kept alive for the whole lifetime of setup (not just while the
    // Timezone step is showing), same as settings_time_ui.rs's identical
    // loop - cheap to leave running, and simpler than tearing it down and
    // rebuilding it around go_to().
    {
        let weak = Rc::downgrade(&oobe);
        glib::source::timeout_add_local(CHANNEL_POLL, move || {
            let Some(oobe) = weak.upgrade() else { return glib::ControlFlow::Break };
            while let Ok(event) = timedate_events.try_recv() {
                match event {
                    TimedateEvent::Changed => {
                        oobe.timedate.refresh();
                        oobe.refresh_timezone_current();
                    }
                    TimedateEvent::Error(_) => {}
                    TimedateEvent::TimezonesReady(zones) => {
                        oobe.rebuild_timezones(&zones);
                        oobe.refresh_timezone_current();
                    }
                }
            }
            glib::ControlFlow::Continue
        });
    }

    oobe
}

fn wire(oobe: &Rc<Oobe>) {
    let connect = |button: &gtk::Button, action: Box<dyn Fn(&Rc<Oobe>)>| {
        let weak = Rc::downgrade(oobe);
        button.connect_clicked(move |_| {
            if let Some(oobe) = weak.upgrade() {
                action(&oobe);
            }
        });
    };
    for (tag, button, _) in &oobe.language_rows {
        let tag = *tag;
        connect(button, Box::new(move |oobe| oobe.choose_language(tag)));
    }
    for (id, button, _, _) in &oobe.layout_rows {
        let id = *id;
        connect(
            button,
            Box::new(move |oobe| {
                let prefs = prefs::prefs();
                prefs.set_enabled(id, !prefs.is_enabled(id));
                oobe.refresh_layouts();
            }),
        );
    }
    connect(&oobe.keyboard_next, Box::new(|oobe| oobe.advance()));
    connect(&oobe.network_next, Box::new(|oobe| oobe.advance()));
    connect(&oobe.timezone_continue, Box::new(|oobe| oobe.advance()));
    {
        let weak = Rc::downgrade(oobe);
        oobe.timezone_filter.connect_changed(move |_| {
            if let Some(oobe) = weak.upgrade() {
                oobe.apply_timezone_filter();
            }
        });
    }
    connect(
        &oobe.pin_skip,
        Box::new(|oobe| {
            if !oobe.pin_pad.is_saving() {
                oobe.advance();
            }
        }),
    );
    {
        let skip = oobe.pin_skip.clone();
        oobe.pin_pad.connect_saving_changed(move |saving| skip.set_sensitive(!saving));
    }
    connect(&oobe.tutorial_previous, Box::new(|oobe| oobe.turn_page(false)));
    connect(&oobe.tutorial_next, Box::new(|oobe| oobe.turn_page(true)));
    connect(&oobe.tutorial_skip, Box::new(|oobe| oobe.advance()));
    connect(&oobe.done_button, Box::new(|oobe| oobe.finish()));
}

/// Glyphs for a chord like Guide + A.
fn chord(kind: &PadKind, buttons: &[PadButton]) -> String {
    buttons.iter().map(|button| button_glyph(kind, *button)).collect::<Vec<_>>().join(" + ")
}

/// One Tutorial page: a heading, a line of text and a table of
/// "glyph - what it does" rows.
fn tutorial_card(heading: &str, text: &str, rows: &[(String, String)]) -> gtk::Box {
    let card = gtk::Box::new(gtk::Orientation::Vertical, 12);
    card.add_css_class("oobe-tutorial-card");
    card.set_valign(gtk::Align::Center);
    let heading = gtk::Label::new(Some(heading));
    heading.add_css_class("oobe-tutorial-heading");
    heading.set_wrap(true);
    card.append(&heading);
    let text = description(text);
    card.append(&text);
    let grid = gtk::Grid::new();
    grid.set_row_spacing(10);
    grid.set_column_spacing(18);
    grid.set_halign(gtk::Align::Center);
    for (row, (glyph, meaning)) in rows.iter().enumerate() {
        let glyph = gtk::Label::new(Some(glyph));
        glyph.add_css_class("hint-glyph");
        glyph.add_css_class("oobe-tutorial-glyph");
        glyph.set_halign(gtk::Align::End);
        let meaning = gtk::Label::new(Some(meaning));
        meaning.add_css_class("oobe-tutorial-text");
        meaning.set_halign(gtk::Align::Start);
        meaning.set_xalign(0.0);
        meaning.set_wrap(true);
        let row = row as i32;
        grid.attach(&glyph, 0, row, 1, 1);
        grid.attach(&meaning, 1, row, 1, 1);
    }
    card.append(&grid);
    card
}

fn lesson_card(lesson: Lesson, kind: &PadKind) -> gtk::Box {
    use PadButton::*;
    // A handheld's touchscreen swipes stand in for the Guide-button
    // shortcuts, leaving a plain Guide tap to open the Store - see
    // handle_guide_button() in main.rs.
    let handheld = kind.quirks().disable_button_overlay_shortcuts;
    let store_chord = if handheld { chord(kind, &[Guide]) } else { chord(kind, &[Guide, X]) };
    match lesson {
        Lesson::Buttons => tutorial_card(
            &gettext("Getting Around"),
            &gettext("On the Home screen, and throughout the shell:"),
            &[
                (pgettext("controller button", "D-pad"), gettext("Move the highlight (the left stick works too)")),
                (chord(kind, &[A]), gettext("Select, or launch the highlighted game")),
                (chord(kind, &[B]), gettext("Go back")),
                (chord(kind, &[X]), gettext("Close the highlighted app")),
                (chord(kind, &[Y]), gettext("Switch between your library and all apps - hold to pin an app to your library")),
                (chord(kind, &[L1, R1]), gettext("Jump between rows")),
            ],
        ),
        Lesson::Guide if handheld => {
            let text = fmt(
                &gettext("On this device the {guide} button is left free for your games - swipes on the touchscreen get you around instead."),
                &[("guide", &button_glyph(kind, Guide))],
            );
            tutorial_card(
                &gettext("The Guide Button"),
                &text,
                &[
                    (chord(kind, &[Guide]), gp_shell::theme::brand(&gettext("Open the Ubuntu Store"))),
                    (chord(kind, &[Guide, Y]), gettext("Show or hide the performance overlay")),
                ],
            )
        }
        Lesson::Guide => {
            let mut rows = vec![
                (chord(kind, &[Guide]), gettext("Tap to show or hide the Home screen")),
                (chord(kind, &[Guide, A]), gettext("Quick settings: brightness, volume, Wi-Fi and performance")),
                (chord(kind, &[Guide, X]), gp_shell::theme::brand(&gettext("Open the Ubuntu Store"))),
                (chord(kind, &[Guide, Y]), gettext("Show or hide the performance overlay")),
            ];
            if multi_app::enabled() {
                rows.insert(1, (chord(kind, &[Guide]), gettext("Hold to switch between running apps")));
            }
            tutorial_card(
                &gettext("The Guide Button"),
                &gettext("The button in the middle of the controller works everywhere, even in a game."),
                &rows,
            )
        }
        Lesson::Gestures => tutorial_card(
            &gettext("Touchscreen Swipes"),
            &if handheld {
                gettext("Swipe in from an edge of the screen - even while a game is running:")
            } else {
                gettext("If your device has a touchscreen, you can also swipe in from its edges:")
            },
            &[
                multi_app::enabled().then(|| ("\u{2192}".to_string(), gettext("From the left edge: switch between running apps"))),
                Some(("\u{2190}".to_string(), gettext("From the right edge: quick settings"))),
                Some(("\u{2193}".to_string(), gettext("From the top edge: the Home screen"))),
                Some(("\u{2191}".to_string(), gettext("From the bottom edge: the on-screen keyboard"))),
            ]
            .into_iter()
            .flatten()
            .collect::<Vec<_>>(),
        ),
        Lesson::Store => tutorial_card(
            &gettext("Getting Games"),
            &gp_shell::theme::brand(&gettext("The Ubuntu Store has games from the Snap Store that have been tested on this device. Installing needs an internet connection.")),
            &[
                (store_chord, gp_shell::theme::brand(&gettext("Open the Ubuntu Store"))),
                (chord(kind, &[A]), gettext("On the search box, type to find a game; on a game, see its details")),
                (chord(kind, &[A]), gettext("On Install, download and install the game - no password needed")),
                (chord(kind, &[Y]), gettext("Installed games appear on the Home screen - hold Y on one to pin it to your library")),
                (chord(kind, &[B]), gettext("Close the Store")),
            ],
        ),
    }
}

impl Oobe {
    pub fn hint_glyphs(&self) -> Vec<(gtk::Label, PadButton)> {
        self.glyphs.clone()
    }

    /// Runs once setup is finished (and the window is gone).
    pub fn set_on_finish(&self, handler: impl Fn() + 'static) {
        *self.on_finish.borrow_mut() = Some(Box::new(handler));
    }

    /// Where the Tutorial gets the controller to describe from.
    pub fn set_pad_kind(&self, probe: impl Fn() -> PadKind + 'static) {
        *self.pad_kind.borrow_mut() = Box::new(probe);
    }

    /// Shows setup at the saved step (or the beginning).
    pub fn start(self: &Rc<Self>) {
        self.update_online();
        let step = Step::resume(oobe::saved_step(), self.skip_online());
        self.go_to(step);
        self.window.present();
        self.focus_step();
    }

    /// Hidden (not finished) while the lock screen is up over it.
    pub fn set_suspended(&self, suspended: bool) {
        if suspended {
            self.window.set_keyboard_mode(KeyboardMode::None);
            self.window.set_visible(false);
        } else {
            self.window.set_keyboard_mode(KeyboardMode::Exclusive);
            self.window.present();
            self.focus_step();
        }
    }

    fn update_online(&self) {
        let snapshot = self.nm.borrow_mut().refresh();
        let online = [snapshot.wifi_state, snapshot.ethernet_state].contains(&Some(DeviceState::Activated));
        self.online.set(online);
    }

    /// What `Step::next()`/`back()`/`resume()` should treat the device as
    /// being online for, i.e. whether the Network step gets skipped -
    /// `self.online` itself (used everywhere else: the Network screen's
    /// own "Connected"/Continue-vs-Skip display) always reflects reality,
    /// oobe::show_all_steps() override or not. See that function's doc
    /// comment for why the two need to differ at all.
    fn skip_online(&self) -> bool {
        self.online.get() && !oobe::show_all_steps()
    }

    fn go_to(self: &Rc<Self>, step: Step) {
        self.step.set(step);
        oobe::save_step(step);
        self.stack.set_visible_child_name(step.nick());

        let total = Step::ALL.len() - 1;
        let number = step.index() + 1;
        self.progress.set_text(&if step == Step::Done {
            String::new()
        } else {
            fmt(&gettext("Step {number} of {total}"), &[("number", &number), ("total", &total)])
        });

        if let Some(source) = self.online_source.take() {
            source.remove();
        }
        match step {
            Step::Language => self.refresh_languages(),
            Step::Keyboard => self.refresh_layouts(),
            Step::Network => {
                self.refresh_network_button();
                let weak = Rc::downgrade(self);
                let source = glib::timeout_add_local(ONLINE_POLL, move || {
                    let Some(oobe) = weak.upgrade() else { return glib::ControlFlow::Break };
                    oobe.update_online();
                    oobe.refresh_network_button();
                    glib::ControlFlow::Continue
                });
                *self.online_source.borrow_mut() = Some(source);
            }
            Step::Pin => self.start_pin(),
            Step::Tutorial => self.show_tutorial(),
            Step::Timezone => self.start_timezone(),
            Step::Done => {}
        }
        if step != Step::Network {
            self.network_osk.hide();
        }
        if step != Step::Timezone {
            self.timezone_osk.hide();
        }
    }

    fn focus_step(&self) {
        match self.step.get() {
            Step::Language => {
                let current = language::current().map_or("en_US", |l| l.tag);
                if let Some((_, button, _)) = self.language_rows.iter().find(|(tag, _, _)| *tag == current).or(self.language_rows.first()) {
                    button.grab_focus();
                }
            }
            Step::Keyboard => {
                self.keyboard_next.grab_focus();
            }
            Step::Network => {
                self.network_next.grab_focus();
            }
            Step::Timezone => {
                self.timezone_continue.grab_focus();
            }
            Step::Pin => self.pin_pad.focus_default(),
            Step::Tutorial => {
                self.tutorial_next.grab_focus();
            }
            Step::Done => {
                self.done_button.grab_focus();
            }
        }
    }

    fn advance(self: &Rc<Self>) {
        self.update_online();
        if let Some(next) = self.step.get().next(self.skip_online()) {
            self.go_to(next);
            self.focus_step();
        }
    }

    fn back(self: &Rc<Self>) {
        if let Some(previous) = self.step.get().back(self.skip_online()) {
            self.go_to(previous);
            self.focus_step();
        }
    }

    fn finish(&self) {
        if let Some(source) = self.online_source.take() {
            source.remove();
        }
        oobe::mark_complete();
        self.window.set_keyboard_mode(KeyboardMode::None);
        self.window.set_visible(false);
        if let Some(handler) = self.on_finish.borrow().as_ref() {
            handler();
        }
    }

    fn refresh_languages(&self) {
        let current = language::current().map_or("", |l| l.tag);
        for (tag, button, check) in &self.language_rows {
            let on = *tag == current;
            check.set_opacity(if on { 1.0 } else { 0.0 });
            if on {
                button.add_css_class("current");
            } else {
                button.remove_css_class("current");
            }
        }
    }

    fn choose_language(self: &Rc<Self>, tag: &'static str) {
        if self.restarting.get() {
            return;
        }
        if !gp_shell::settings_language_ui::choose(tag) {
            self.language_status.set_text(&gettext("Couldn't save the language. Try again."));
            self.language_status.set_visible(true);
            return;
        }
        self.language_status.set_visible(false);
        self.refresh_languages();
        let Some(chosen) = language::by_tag(tag) else { return };
        if running_in(chosen) {
            self.advance();
            return;
        }

        // The restarted shell resumes at the saved step; if it can't be
        // saved it would start setup over, so stay put instead.
        if !oobe::save_step(Step::Keyboard) {
            self.language_status.set_text(&gettext("Couldn't save the language. Try again."));
            self.language_status.set_visible(true);
            return;
        }
        self.restarting.set(true);
        self.language_status.set_text(&gettext("Restarting\u{2026}"));
        self.language_status.set_visible(true);
        let weak = Rc::downgrade(self);
        language::set_session_locale(Some(chosen), move |live| {
            tracing::info!(live, "session locale updated; restarting the shell for setup");
            let error = language::restart_shell();
            tracing::error!(%error, "could not restart the shell; setup continues in the old language");
            if let Some(oobe) = weak.upgrade() {
                oobe.restarting.set(false);
                oobe.language_status.set_visible(false);
                oobe.advance();
            }
        });
    }

    fn refresh_layouts(&self) {
        let prefs = prefs::prefs();
        let current = prefs.current_layout().id;
        let enabled = prefs.enabled_layouts();
        for (id, button, check, state) in &self.layout_rows {
            let on = enabled.iter().any(|l| l.id == *id);
            check.set_opacity(if on { 1.0 } else { 0.0 });
            if on {
                button.add_css_class("current");
            } else {
                button.remove_css_class("current");
            }
            state.set_text(&match (on, *id == current) {
                (true, true) => gettext("Enabled (in use now)"),
                (true, false) => pgettext("layout state", "Enabled"),
                (false, _) => pgettext("layout state", "Disabled"),
            });
        }
    }

    fn refresh_network_button(&self) {
        let label = if self.online.get() { gettext("Continue") } else { gettext("Skip") };
        if self.network_next.label().as_deref() != Some(label.as_str()) {
            self.network_next.set_label(&label);
        }
        if self.online.get() {
            self.network_next.add_css_class("suggested-action");
        } else {
            self.network_next.remove_css_class("suggested-action");
        }
    }

    /// Entered from `go_to()`: shows whatever geoip_manager may already
    /// have guessed (see main.rs's `maybe_autodetect_timezone()`) and
    /// fetches the full zone list fresh - same "don't bother keeping it
    /// around, ~400 buttons is cheap to rebuild" reasoning as
    /// settings_time_ui.rs's identical page.
    fn start_timezone(self: &Rc<Self>) {
        if self.timedate.is_available() {
            self.timedate.refresh();
            self.timedate.list_timezones();
        } else {
            self.timezone_current.set_text(&gettext("Timezone selection is not available."));
        }
        self.refresh_timezone_current();
    }

    fn refresh_timezone_current(&self) {
        if !self.timedate.is_available() {
            return;
        }
        let tz = self.timedate.timezone();
        let text = timedate_manager::current_text(tz.as_deref(), self.timedate.ntp_enabled(), self.timedate.ntp_synchronized());
        self.timezone_current.set_text(&text);

        let mut child = self.timezone_list.first_child();
        while let Some(row) = child {
            child = row.next_sibling();
            if row.widget_name() == tz.as_deref().unwrap_or("") {
                row.add_css_class("current");
            } else {
                row.remove_css_class("current");
            }
        }
    }

    fn rebuild_timezones(self: &Rc<Self>, zones: &[String]) {
        *self.all_timezones.borrow_mut() = zones.to_vec();
        self.apply_timezone_filter();
    }

    fn apply_timezone_filter(self: &Rc<Self>) {
        while let Some(child) = self.timezone_list.first_child() {
            self.timezone_list.remove(&child);
        }

        let all_zones = self.all_timezones.borrow();
        if all_zones.is_empty() {
            let label = gtk::Label::new(Some(&gettext("Could not list timezones.")));
            label.add_css_class("settings-status-label");
            self.timezone_list.append(&label);
            return;
        }

        let filter = self.timezone_filter.text().to_lowercase();
        let matches: Vec<&String> = all_zones.iter().filter(|name| filter.is_empty() || name.to_lowercase().contains(&filter)).collect();

        if matches.is_empty() {
            let label = gtk::Label::new(Some(&gettext("No timezones match.")));
            label.add_css_class("settings-status-label");
            self.timezone_list.append(&label);
            return;
        }

        for name in matches {
            let button = gtk::Button::with_label(name);
            button.add_css_class("settings-option-row");
            button.add_css_class("settings-list-row");
            button.set_halign(gtk::Align::Fill);
            // Doubles as the "which row is this" lookup
            // refresh_timezone_current() walks - same trick as
            // settings_time_ui.rs's identical list.
            button.set_widget_name(name);

            let weak = Rc::downgrade(self);
            let tz_name = name.clone();
            button.connect_clicked(move |_| {
                let Some(oobe) = weak.upgrade() else { return };
                oobe.timedate.set_timezone(&tz_name);
                // A manual pick permanently opts out of the network-based
                // auto-guess at startup, same as Settings > Time's picker
                // - see timedate_manager::mark_timezone_set_manually()'s
                // doc comment.
                let _ = timedate_manager::mark_timezone_set_manually();
                oobe.refresh_timezone_current();
            });

            self.timezone_list.append(&button);
        }
    }

    fn start_pin(self: &Rc<Self>) {
        if PinStore::default().is_set() {
            // Set on an earlier run that was interrupted before Done.
            self.pin_pad.set_title(&gettext("A PIN is already set"));
            self.pin_pad.set_message(&gettext("Change or remove it in Settings > Security."), false);
            self.pin_skip.set_label(&gettext("Continue"));
            return;
        }
        self.pin_skip.set_label(&gettext("Skip"));
        let weak = Rc::downgrade(self);
        pin_pad_ui::start_set_pin(&self.pin_pad, move |saved| {
            if let Some(oobe) = weak.upgrade() {
                if saved && oobe.step.get() == Step::Pin {
                    oobe.advance();
                }
            }
        });
    }

    /// (Re)builds the Tutorial pages for the controller in use now and
    /// opens the first.
    fn show_tutorial(&self) {
        while let Some(child) = self.tutorial_cards.first_child() {
            self.tutorial_cards.remove(&child);
        }
        let kind = (self.pad_kind.borrow())();
        for (index, lesson) in Lesson::ALL.into_iter().enumerate() {
            self.tutorial_cards.add_named(&lesson_card(lesson, &kind), Some(&index.to_string()));
        }
        self.show_tutorial_page(0);
    }

    fn show_tutorial_page(&self, page: usize) {
        let pages = Lesson::ALL.len();
        self.tutorial_page.set(page);
        self.tutorial_cards.set_visible_child_name(&page.to_string());
        self.tutorial_count.set_text(&fmt(&gettext("{page} / {pages}"), &[("page", &(page + 1)), ("pages", &pages)]));
        // Page 0's Previous goes back to the PIN step (turn_page() gives
        // PreviousStep), so it stays usable - touch has no B button.
        self.tutorial_next.set_label(&if page + 1 == pages { gettext("Continue") } else { gettext("Next") });
    }

    fn turn_page(self: &Rc<Self>, forward: bool) {
        match oobe::turn_page(self.tutorial_page.get(), Lesson::ALL.len(), forward) {
            PageTurn::Page(page) => self.show_tutorial_page(page),
            PageTurn::NextStep => self.advance(),
            PageTurn::PreviousStep => self.back(),
        }
    }

    fn focused(&self) -> Option<gtk::Widget> {
        gtk::prelude::GtkWindowExt::focus(&self.window)
    }

    pub fn handle_stick(&self, x: f64, y: f64) {
        if self.step.get() == Step::Network && self.network_osk.is_visible() {
            self.network_osk.handle_stick(x, y);
        } else if self.step.get() == Step::Timezone && self.timezone_osk.is_visible() {
            self.timezone_osk.handle_stick(x, y);
        }
    }

    pub fn handle_button(self: &Rc<Self>, button: PadButton, pressed: bool) {
        if self.step.get() == Step::Network && self.network_osk.is_visible() {
            self.network_osk.handle_button(button, pressed);
            return;
        }
        if self.step.get() == Step::Timezone && self.timezone_osk.is_visible() {
            self.timezone_osk.handle_button(button, pressed);
            return;
        }
        if !pressed || self.restarting.get() {
            return;
        }

        if self.step.get() == Step::Pin {
            // A confirmed PIN is being saved; its completion moves on.
            if self.pin_pad.is_saving() {
                return;
            }
            if self.pin_pad.contains_focus() {
                match button {
                    PadButton::B => {
                        if !pin_pad_ui::set_pin_back(&self.pin_pad) {
                            self.back();
                        }
                    }
                    PadButton::Down => {
                        if !self.pin_pad.handle_button(button) {
                            self.pin_skip.grab_focus();
                        }
                    }
                    _ => {
                        self.pin_pad.handle_button(button);
                    }
                }
                return;
            }
            if button == PadButton::Up {
                self.pin_pad.focus_cursor();
                return;
            }
        }

        if self.step.get() == Step::Tutorial {
            match button {
                PadButton::L1 | PadButton::R1 => {
                    self.turn_page(button == PadButton::R1);
                    return;
                }
                PadButton::B => {
                    self.turn_page(false);
                    return;
                }
                _ => {}
            }
        }

        match button {
            PadButton::Up | PadButton::Down | PadButton::Left | PadButton::Right => {
                let direction = match button {
                    PadButton::Up => gtk::DirectionType::Up,
                    PadButton::Down => gtk::DirectionType::Down,
                    PadButton::Left => gtk::DirectionType::Left,
                    _ => gtk::DirectionType::Right,
                };
                let page = self.stack.visible_child();
                let moved = page.as_ref().is_some_and(|page| page.child_focus(direction));
                if !moved && self.focused().is_none_or(|focus| page.is_none_or(|page| !focus.is_ancestor(&page))) {
                    self.focus_step();
                }
            }
            PadButton::A => {
                let Some(focus) = self.focused() else {
                    self.focus_step();
                    return;
                };
                if let Ok(editable) = focus.clone().downcast::<gtk::Editable>() {
                    if self.step.get() == Step::Network {
                        self.network_osk.show_for(editable);
                    } else if self.step.get() == Step::Timezone {
                        self.timezone_osk.show_for(editable);
                    }
                } else if let Some(button) = focus.downcast_ref::<gtk::Button>() {
                    // See settings_ui.rs: activate() never fires "clicked".
                    button.emit_clicked();
                }
            }
            PadButton::B => self.back(),
            _ => {}
        }
    }
}
