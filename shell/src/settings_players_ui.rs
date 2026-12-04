// Gamepad Shell - Settings: Players page (GTK widget)
//
// Everyone who plays on this device (see profiles.rs and gamepadd's
// profiles.rs). Every player sees the list and can change their own
// name, colour and photo; the owner can also add players, change
// anyone's profile, clear a forgotten PIN, and remove a player (which
// deletes everything in that player's account). gamepadd enforces all of
// that; this page only hides what the caller can't do.
//
// Five views in a stack: the list, one player's details, the name and
// colour editor (for a new player too), the "remove?" confirmation, and
// phone setup: a QR code and a code for a phone on the same Wi-Fi to
// open a page that changes this player's name, colour and photo (see
// gamepadd's phone_setup.rs). The phone can change nothing until Allow
// is pressed here, and leaving the view ends the session.
// settings_ui.rs forwards gamepad presses to `handle_button()` first, so
// B steps back through them before it leaves the page. The editor's
// name field types on the page's own on-screen keyboard.
//
// Copyright (C) 2026 Canonical Ltd.
// SPDX-License-Identifier: GPL-3.0-or-later

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use gtk4 as gtk;
use gtk::prelude::*;

use crate::gamepad::PadButton;
use crate::i18n::{gettext, pgettext};
use crate::osk::EmbeddedOsk;
use crate::profiles::{self, ProfileInfo, COLOURS, MAX_PROFILES};
use crate::qr::{self, QrCode};

/// What the editor is for.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Editing {
    New,
    Existing(String),
}

pub struct PlayersPageState {
    stack: gtk::Stack,
    list_box: gtk::Box,
    list_status: gtk::Label,
    add_button: gtk::Button,
    detail_header: gtk::Box,
    detail_status: gtk::Label,
    edit_button: gtk::Button,
    phone_button: gtk::Button,
    reset_pin_button: gtk::Button,
    remove_button: gtk::Button,
    edit_title: gtk::Label,
    name_entry: gtk::Entry,
    colour_button: gtk::Button,
    save_button: gtk::Button,
    edit_message: gtk::Label,
    confirm_text: gtk::Label,
    confirm_button: gtk::Button,
    confirm_cancel: gtk::Button,
    phone_qr: gtk::DrawingArea,
    phone_code: gtk::Label,
    phone_url: gtk::Label,
    phone_status: gtk::Label,
    allow_button: gtk::Button,
    block_button: gtk::Button,
    restart_button: gtk::Button,
    phone_stop: gtk::Button,
    qr_code: RefCell<Option<QrCode>>,
    phone_poll: RefCell<Option<gtk::glib::SourceId>>,
    /// The stage last shown, so focus moves only when it changes.
    phone_stage: RefCell<String>,
    phone_open: Cell<bool>,
    osk: EmbeddedOsk,
    profiles: RefCell<Vec<ProfileInfo>>,
    /// The player the details view shows.
    current: RefCell<Option<String>>,
    editing: RefCell<Option<Editing>>,
    colour: RefCell<String>,
}

fn section_title(text: &str) -> gtk::Label {
    let label = gtk::Label::new(Some(text));
    label.add_css_class("settings-section-title");
    label.set_halign(gtk::Align::Start);
    label
}

fn description(text: &str) -> gtk::Label {
    let label = gtk::Label::new(Some(text));
    label.add_css_class("settings-option-description");
    label.set_halign(gtk::Align::Start);
    label.set_wrap(true);
    label.set_xalign(0.0);
    label
}

/// The QR code's side, in pixels; the phone page's buttons are no wider.
const PHONE_QR_SIZE: i32 = 260;

fn option_button(text: &str) -> gtk::Button {
    let button = gtk::Button::with_label(text);
    button.add_css_class("settings-option-row");
    button.set_hexpand(true);
    if let Some(label) = button.child().and_downcast::<gtk::Label>() {
        label.set_halign(gtk::Align::Start);
    }
    button
}

/// The colour's name as players see it.
pub fn colour_label(colour: &str) -> String {
    match colour {
        "blue" => pgettext("profile colour", "Blue"),
        "green" => pgettext("profile colour", "Green"),
        "orange" => pgettext("profile colour", "Orange"),
        "purple" => pgettext("profile colour", "Purple"),
        "red" => pgettext("profile colour", "Red"),
        "teal" => pgettext("profile colour", "Teal"),
        "pink" => pgettext("profile colour", "Pink"),
        "yellow" => pgettext("profile colour", "Yellow"),
        other => other.to_string(),
    }
}

/// "Owner · You · Playing now · PIN" - what sets this player apart.
fn subtitle(profile: &ProfileInfo) -> String {
    let mut parts = Vec::new();
    if profile.owner {
        parts.push(gettext("Owner"));
    }
    if profile.is_me() {
        parts.push(gettext("You"));
    } else if profile.active {
        parts.push(gettext("Playing now"));
    }
    parts.push(match profile.pin.as_str() {
        "none" => gettext("No PIN"),
        _ => gettext("PIN set"),
    });
    parts.join(" \u{00B7} ")
}

fn i_am_owner(state: &PlayersPageState) -> bool {
    state.profiles.borrow().iter().any(|p| p.is_me() && p.owner)
}

fn find(state: &PlayersPageState, id: &str) -> Option<ProfileInfo> {
    state.profiles.borrow().iter().find(|p| p.id == id).cloned()
}

fn profile_row(profile: &ProfileInfo) -> gtk::Button {
    let row = gtk::Box::new(gtk::Orientation::Horizontal, 14);
    row.append(&profiles::avatar(profile, 48));
    let text = gtk::Box::new(gtk::Orientation::Vertical, 2);
    text.set_valign(gtk::Align::Center);
    let name = gtk::Label::new(Some(&profile.name));
    name.set_halign(gtk::Align::Start);
    name.add_css_class("profile-row-name");
    text.append(&name);
    let sub = gtk::Label::new(Some(&subtitle(profile)));
    sub.set_halign(gtk::Align::Start);
    sub.add_css_class("settings-option-description");
    text.append(&sub);
    row.append(&text);
    let button = gtk::Button::new();
    button.add_css_class("settings-option-row");
    button.add_css_class("profile-row");
    button.set_hexpand(true);
    button.set_child(Some(&row));
    button
}

/// Reloads the players from gamepadd and redraws the list.
fn refresh(state: &Rc<PlayersPageState>) {
    *state.profiles.borrow_mut() = profiles::list();
    while let Some(child) = state.list_box.first_child() {
        state.list_box.remove(&child);
    }
    let all = state.profiles.borrow().clone();
    if all.is_empty() {
        state.list_status.set_text(&gettext("Players aren't available right now."));
        state.add_button.set_visible(false);
        return;
    }
    let owner = i_am_owner(state);
    state.list_status.set_text(&if owner {
        gettext("Each player has their own games' saves, sign-ins and settings, and their own PIN. Switch players from the player button in the top bar or the lock screen.")
    } else {
        gettext("Each player has their own games' saves, sign-ins and settings, and their own PIN. Only the device owner can add or remove players.")
    });
    for profile in &all {
        let button = profile_row(profile);
        let weak = Rc::downgrade(state);
        let id = profile.id.clone();
        button.connect_clicked(move |_| {
            if let Some(state) = weak.upgrade() {
                show_detail(&state, &id);
            }
        });
        state.list_box.append(&button);
    }
    state.add_button.set_visible(owner && all.len() < MAX_PROFILES);
}

fn show_list(state: &Rc<PlayersPageState>) {
    state.osk.hide();
    *state.current.borrow_mut() = None;
    *state.editing.borrow_mut() = None;
    refresh(state);
    state.stack.set_visible_child_name("list");
    if let Some(first) = state.list_box.first_child() {
        first.grab_focus();
    }
}

fn show_detail(state: &Rc<PlayersPageState>, id: &str) {
    state.osk.hide();
    *state.editing.borrow_mut() = None;
    let Some(profile) = find(state, id) else {
        show_list(state);
        return;
    };
    *state.current.borrow_mut() = Some(id.to_string());
    while let Some(child) = state.detail_header.first_child() {
        state.detail_header.remove(&child);
    }
    state.detail_header.append(&profiles::avatar(&profile, 96));
    let name = gtk::Label::new(Some(&profile.name));
    name.add_css_class("profile-detail-name");
    state.detail_header.append(&name);
    state.detail_status.set_text(&subtitle(&profile));

    let owner = i_am_owner(state);
    let mine = profile.is_me();
    state.edit_button.set_visible(owner || mine);
    state.phone_button.set_visible(owner || mine);
    state.reset_pin_button.set_visible(owner && !mine && !profile.owner && profile.has_pin());
    state.remove_button.set_visible(owner && !profile.owner && !profile.active);
    state.remove_button.set_label(&gettext("Remove {name}").replace("{name}", &profile.name));
    state.stack.set_visible_child_name("detail");
    for button in [&state.edit_button, &state.phone_button, &state.reset_pin_button, &state.remove_button] {
        if button.is_visible() {
            button.grab_focus();
            break;
        }
    }
}

fn set_editor_colour(state: &PlayersPageState, colour: &str) {
    *state.colour.borrow_mut() = colour.to_string();
    state.colour_button.set_label(&gettext("Color: {name}").replace("{name}", &colour_label(colour)));
    for c in COLOURS {
        state.colour_button.remove_css_class(&format!("profile-colour-{c}"));
    }
    state.colour_button.add_css_class(&format!("profile-colour-{colour}"));
}

fn show_editor(state: &Rc<PlayersPageState>, editing: Editing) {
    let (title, name, colour) = match &editing {
        Editing::New => {
            // The first colour nobody has yet.
            let used: Vec<String> = state.profiles.borrow().iter().map(|p| p.colour.clone()).collect();
            let colour = COLOURS.iter().find(|c| !used.iter().any(|u| u == *c)).unwrap_or(&COLOURS[0]);
            (gettext("Add a player"), String::new(), colour.to_string())
        }
        Editing::Existing(id) => match find(state, id) {
            Some(p) => (gettext("Edit player"), p.name, p.colour),
            None => return show_list(state),
        },
    };
    state.edit_title.set_text(&title);
    state.name_entry.set_text(&name);
    state.edit_message.set_text("");
    state.save_button.set_label(&if editing == Editing::New { gettext("Add player") } else { gettext("Save") });
    set_editor_colour(state, &colour);
    *state.editing.borrow_mut() = Some(editing);
    state.stack.set_visible_child_name("edit");
    state.name_entry.grab_focus();
}

fn next_colour(state: &PlayersPageState) {
    let current = state.colour.borrow().clone();
    let index = COLOURS.iter().position(|c| *c == current).map_or(0, |i| (i + 1) % COLOURS.len());
    set_editor_colour(state, COLOURS[index]);
}

fn save(state: &Rc<PlayersPageState>) {
    state.osk.hide();
    let name = state.name_entry.text().trim().to_string();
    if name.is_empty() {
        state.edit_message.set_text(&gettext("Type a name first."));
        state.name_entry.grab_focus();
        return;
    }
    let colour = state.colour.borrow().clone();
    let editing = state.editing.borrow().clone();
    let result = match &editing {
        Some(Editing::New) => profiles::create(&name, &colour),
        Some(Editing::Existing(id)) => {
            profiles::rename(id, &name).and_then(|()| profiles::set_colour(id, &colour)).map(|()| id.clone())
        }
        None => return,
    };
    match result {
        Ok(id) => {
            refresh(state);
            show_detail(state, &id);
        }
        Err(error) => {
            tracing::warn!(%error, "could not save the player profile");
            state.edit_message.set_text(&gettext("Couldn't save: {name}").replace("{name}", &error));
        }
    }
}

fn reset_pin(state: &Rc<PlayersPageState>) {
    let Some(id) = state.current.borrow().clone() else { return };
    match profiles::reset_pin(&id) {
        Ok(()) => {
            refresh(state);
            show_detail(state, &id);
            state.detail_status.set_text(&gettext("PIN removed. They can choose a new one in Settings > Security."));
        }
        Err(error) => state.detail_status.set_text(&gettext("Couldn't remove the PIN: {name}").replace("{name}", &error)),
    }
}

fn show_confirm(state: &Rc<PlayersPageState>) {
    let Some(profile) = state.current.borrow().as_deref().and_then(|id| find(state, id)) else { return };
    state.confirm_text.set_text(
        &gettext("Remove {name} from this device? Everything in their account goes with them: games' saves, sign-ins and settings. Games everyone shares stay installed.")
            .replace("{name}", &profile.name),
    );
    state.confirm_button.set_label(&gettext("Remove {name}").replace("{name}", &profile.name));
    state.stack.set_visible_child_name("confirm");
    state.confirm_cancel.grab_focus();
}

fn remove(state: &Rc<PlayersPageState>) {
    let Some(id) = state.current.borrow().clone() else { return };
    match profiles::delete(&id) {
        Ok(()) => show_list(state),
        Err(error) => {
            show_detail(state, &id);
            state.detail_status.set_text(&gettext("Couldn't remove this player: {name}").replace("{name}", &error));
        }
    }
}

pub fn build_players_settings_page() -> (gtk::Widget, Rc<PlayersPageState>, EmbeddedOsk) {
    // List.
    let list = gtk::Box::new(gtk::Orientation::Vertical, 14);
    list.append(&section_title(&gettext("Players")));
    let list_status = description("");
    list.append(&list_status);
    let list_box = gtk::Box::new(gtk::Orientation::Vertical, 8);
    list.append(&list_box);
    let add_button = option_button(&gettext("Add a player"));
    list.append(&add_button);

    // Details.
    let detail = gtk::Box::new(gtk::Orientation::Vertical, 14);
    let detail_header = gtk::Box::new(gtk::Orientation::Vertical, 10);
    detail_header.set_halign(gtk::Align::Center);
    detail.append(&detail_header);
    let detail_status = description("");
    detail_status.set_halign(gtk::Align::Center);
    detail_status.set_xalign(0.5);
    detail.append(&detail_status);
    let edit_button = option_button(&gettext("Change name and color"));
    let phone_button = option_button(&gettext("Add a photo and more from a phone"));
    let reset_pin_button = option_button(&gettext("Remove their PIN"));
    let remove_button = option_button("");
    remove_button.add_css_class("destructive-row");
    for button in [&edit_button, &phone_button, &reset_pin_button, &remove_button] {
        detail.append(button);
    }

    // Editor.
    let edit = gtk::Box::new(gtk::Orientation::Vertical, 14);
    let edit_title = section_title("");
    edit.append(&edit_title);
    let name_entry = gtk::Entry::new();
    name_entry.set_placeholder_text(Some(&gettext("Name")));
    name_entry.set_max_length(32);
    name_entry.set_input_hints(gtk::InputHints::NO_SPELLCHECK);
    name_entry.add_css_class("settings-entry");
    edit.append(&name_entry);
    let colour_button = option_button("");
    colour_button.add_css_class("profile-colour-button");
    edit.append(&colour_button);
    let save_button = option_button("");
    edit.append(&save_button);
    let edit_cancel = option_button(&gettext("Cancel"));
    edit.append(&edit_cancel);
    let edit_message = description("");
    edit_message.add_css_class("error");
    edit.append(&edit_message);

    // Confirmation.
    let confirm = gtk::Box::new(gtk::Orientation::Vertical, 14);
    confirm.append(&section_title(&gettext("Remove player")));
    let confirm_text = description("");
    confirm.append(&confirm_text);
    let confirm_cancel = option_button(&gettext("Cancel"));
    let confirm_button = option_button("");
    confirm_button.add_css_class("destructive-row");
    confirm.append(&confirm_cancel);
    confirm.append(&confirm_button);

    // Phone setup.
    let phone = gtk::Box::new(gtk::Orientation::Vertical, 12);
    phone.append(&section_title(&gettext("Set up on a phone")));
    phone.append(&description(&gettext(
        "On a phone connected to the same Wi-Fi, scan this code with the camera. Or open the address below and type the code.",
    )));
    let phone_qr = gtk::DrawingArea::new();
    phone_qr.set_content_width(PHONE_QR_SIZE);
    phone_qr.set_content_height(PHONE_QR_SIZE);
    phone_qr.set_halign(gtk::Align::Center);
    phone.append(&phone_qr);
    let phone_url = gtk::Label::new(None);
    phone_url.add_css_class("phone-setup-url");
    phone_url.set_selectable(false);
    phone_url.set_wrap(true);
    phone_url.set_wrap_mode(gtk::pango::WrapMode::Char);
    phone.append(&phone_url);
    let phone_code = gtk::Label::new(None);
    phone_code.add_css_class("phone-setup-code");
    phone.append(&phone_code);
    let phone_status = description("");
    phone_status.set_halign(gtk::Align::Center);
    phone_status.set_xalign(0.5);
    phone.append(&phone_status);
    let allow_button = option_button(&gettext("Allow"));
    let block_button = option_button(&gettext("Block"));
    block_button.add_css_class("destructive-row");
    let restart_button = option_button(&gettext("Start again"));
    let phone_stop = option_button(&gettext("Stop"));
    // Keep these no wider than the QR code above them.
    for button in [&allow_button, &block_button, &restart_button, &phone_stop] {
        button.set_hexpand(false);
        button.set_halign(gtk::Align::Center);
        button.set_size_request(PHONE_QR_SIZE, -1);
        if let Some(label) = button.child().and_downcast::<gtk::Label>() {
            label.set_halign(gtk::Align::Center);
            label.set_ellipsize(gtk::pango::EllipsizeMode::End);
        }
        phone.append(button);
    }

    let stack = gtk::Stack::new();
    stack.set_transition_type(gtk::StackTransitionType::Crossfade);
    stack.add_named(&list, Some("list"));
    stack.add_named(&detail, Some("detail"));
    stack.add_named(&edit, Some("edit"));
    stack.add_named(&confirm, Some("confirm"));
    stack.add_named(&phone, Some("phone"));

    let scroller = gtk::ScrolledWindow::new();
    scroller.set_policy(gtk::PolicyType::Never, gtk::PolicyType::Automatic);
    scroller.set_child(Some(&stack));
    scroller.set_vexpand(true);
    scroller.set_min_content_height(0);

    let root = gtk::Box::new(gtk::Orientation::Vertical, 0);
    root.add_css_class("players-page");
    root.append(&scroller);

    let osk = EmbeddedOsk::new(true);
    osk.set_content(&scroller);
    osk.attach(&name_entry);

    let state = Rc::new(PlayersPageState {
        stack,
        list_box,
        list_status,
        add_button,
        detail_header,
        detail_status,
        edit_button,
        phone_button,
        reset_pin_button,
        remove_button,
        edit_title,
        name_entry,
        colour_button,
        save_button,
        edit_message,
        confirm_text,
        confirm_button,
        confirm_cancel,
        phone_qr,
        phone_code,
        phone_url,
        phone_status,
        allow_button,
        block_button,
        restart_button,
        phone_stop,
        qr_code: RefCell::new(None),
        phone_poll: RefCell::new(None),
        phone_stage: RefCell::new(String::new()),
        phone_open: Cell::new(false),
        osk: osk.clone(),
        profiles: RefCell::new(Vec::new()),
        current: RefCell::new(None),
        editing: RefCell::new(None),
        colour: RefCell::new(COLOURS[0].to_string()),
    });

    let connect = |button: &gtk::Button, action: fn(&Rc<PlayersPageState>)| {
        let weak = Rc::downgrade(&state);
        button.connect_clicked(move |_| {
            if let Some(state) = weak.upgrade() {
                action(&state);
            }
        });
    };
    connect(&state.add_button, |state| show_editor(state, Editing::New));
    connect(&state.edit_button, |state| {
        let current = state.current.borrow().clone();
        if let Some(id) = current {
            show_editor(state, Editing::Existing(id));
        }
    });
    connect(&state.phone_button, start_phone);
    connect(&state.restart_button, start_phone);
    connect(&state.allow_button, |state| answer_phone(state, true));
    connect(&state.block_button, |state| answer_phone(state, false));
    connect(&state.phone_stop, back);
    {
        let weak = Rc::downgrade(&state);
        state.phone_qr.set_draw_func(move |_, cr, width, height| {
            let Some(state) = weak.upgrade() else { return };
            draw_qr(state.qr_code.borrow().as_ref(), cr, width, height);
        });
    }
    connect(&state.reset_pin_button, reset_pin);
    connect(&state.remove_button, show_confirm);
    connect(&state.colour_button, |state| next_colour(state));
    connect(&state.save_button, save);
    connect(&edit_cancel, back);
    connect(&state.confirm_cancel, back);
    connect(&state.confirm_button, remove);
    {
        let weak = Rc::downgrade(&state);
        state.name_entry.connect_activate(move |_| {
            if let Some(state) = weak.upgrade() {
                state.osk.hide();
                state.colour_button.grab_focus();
            }
        });
    }
    {
        let weak = Rc::downgrade(&state);
        root.connect_map(move |_| {
            if let Some(state) = weak.upgrade() {
                if state.stack.visible_child_name().as_deref() == Some("list") {
                    refresh(&state);
                }
            }
        });
    }
    {
        let weak = Rc::downgrade(&state);
        root.connect_unmap(move |_| {
            if let Some(state) = weak.upgrade() {
                state.osk.hide();
                end_phone(&state);
                *state.current.borrow_mut() = None;
                *state.editing.borrow_mut() = None;
                state.stack.set_visible_child_name("list");
            }
        });
    }
    {
        // Another player's shell, the phone page or this one changed
        // something: redraw whatever is showing.
        let weak = Rc::downgrade(&state);
        profiles::connect_changed(move || {
            let Some(state) = weak.upgrade() else { return };
            match state.stack.visible_child_name().as_deref() {
                Some("list") => refresh(&state),
                Some("detail") => {
                    let current = state.current.borrow().clone();
                    if let Some(id) = current {
                        refresh(&state);
                        show_detail(&state, &id);
                    }
                }
                _ => {}
            }
        });
    }
    (root.upcast(), state, osk)
}

/// One step back: confirmation and editor to the details (or the list
/// for a new player), details to the list.
fn back(state: &Rc<PlayersPageState>) {
    end_phone(state);
    let current = state.current.borrow().clone();
    match (state.stack.visible_child_name().as_deref(), current) {
        (Some("confirm") | Some("edit") | Some("phone"), Some(id)) => {
            // The phone may have changed this player meanwhile.
            refresh(state);
            show_detail(state, &id);
        }
        _ => show_list(state),
    }
}

/// Gamepad input for this page, ahead of settings_ui.rs's own routing.
/// `true` if consumed.
pub fn handle_button(state: &Rc<PlayersPageState>, button: PadButton) -> bool {
    if state.osk.is_visible() {
        return false;
    }
    match (button, state.stack.visible_child_name().as_deref()) {
        (PadButton::B, Some("detail") | Some("edit") | Some("confirm") | Some("phone")) => {
            back(state);
            true
        }
        _ => false,
    }
}

// ------------------------------------------------------------ phone setup

fn draw_qr(code: Option<&QrCode>, cr: &gtk::cairo::Context, width: i32, height: i32) {
    let Some(code) = code else { return };
    // Four modules of light all round, as the standard asks.
    let modules = code.size + 8;
    let side = width.min(height) as f64;
    let module = (side / modules as f64).floor().max(1.0);
    let offset_x = ((width as f64 - module * modules as f64) / 2.0).floor();
    let offset_y = ((height as f64 - module * modules as f64) / 2.0).floor();
    cr.set_source_rgb(1.0, 1.0, 1.0);
    cr.rectangle(offset_x, offset_y, module * modules as f64, module * modules as f64);
    let _ = cr.fill();
    cr.set_source_rgb(0.0, 0.0, 0.0);
    for y in 0..code.size {
        for x in 0..code.size {
            if code.get(x, y) {
                cr.rectangle(offset_x + (x + 4) as f64 * module, offset_y + (y + 4) as f64 * module, module, module);
            }
        }
    }
    let _ = cr.fill();
}

fn start_phone(state: &Rc<PlayersPageState>) {
    let Some(id) = state.current.borrow().clone() else { return };
    state.stack.set_visible_child_name("phone");
    state.phone_stage.replace(String::new());
    for button in [&state.allow_button, &state.block_button, &state.restart_button] {
        button.set_visible(false);
    }
    match profiles::start_phone_setup(&id) {
        Ok((url, code)) => {
            state.phone_open.set(true);
            *state.qr_code.borrow_mut() = qr::encode(url.as_bytes());
            // The address without the secret token: typing it leads to
            // the page that asks for the code.
            let address = url.split('#').next().unwrap_or(&url).to_string();
            state.phone_url.set_text(&address);
            state.phone_code.set_text(&code);
            state.phone_qr.set_visible(true);
            state.phone_qr.queue_draw();
            update_phone(state);
            let weak = Rc::downgrade(state);
            let source = gtk::glib::timeout_add_seconds_local(1, move || {
                let Some(state) = weak.upgrade() else { return gtk::glib::ControlFlow::Break };
                if !state.phone_open.get() {
                    state.phone_poll.take();
                    return gtk::glib::ControlFlow::Break;
                }
                update_phone(&state);
                gtk::glib::ControlFlow::Continue
            });
            if let Some(old) = state.phone_poll.replace(Some(source)) {
                old.remove();
            }
        }
        Err(error) => {
            *state.qr_code.borrow_mut() = None;
            state.phone_qr.set_visible(false);
            state.phone_url.set_text("");
            state.phone_code.set_text("");
            state.phone_status.set_text(&if error == "no-network" {
                gettext("Connect the device to Wi-Fi first. The phone needs to be on the same network.")
            } else {
                gettext("Couldn't start phone setup: {name}").replace("{name}", &error)
            });
            state.restart_button.set_visible(true);
        }
    }
    let focus = if state.restart_button.is_visible() { &state.restart_button } else { &state.phone_stop };
    focus.grab_focus();
}

fn update_phone(state: &Rc<PlayersPageState>) {
    let status = profiles::phone_status();
    let stage = status.stage.clone();
    let changed = *state.phone_stage.borrow() != stage;
    state.phone_stage.replace(stage.clone());
    let name = state.current.borrow().as_deref().and_then(|id| find(state, id)).map(|p| p.name).unwrap_or_default();
    let ended = stage == "ended" || stage.is_empty();
    state.allow_button.set_visible(stage == "paired");
    state.block_button.set_visible(stage == "paired");
    state.restart_button.set_visible(ended);
    state.phone_qr.set_visible(stage == "waiting");
    state.phone_url.set_visible(stage == "waiting");
    state.phone_code.set_visible(stage == "waiting");
    let text = match stage.as_str() {
        "waiting" => gettext("Waiting for a phone\u{2026}"),
        "paired" => gettext("A phone ({phone}) wants to change {name}'s profile. Allow it?")
            .replace("{phone}", &status.phone)
            .replace("{name}", &name),
        "approved" => match status.last_change.as_str() {
            "photo" => gettext("Photo updated. Anything else changed on the phone shows up here."),
            "name" | "colour" => gettext("Profile updated. Anything else changed on the phone shows up here."),
            _ => gettext("Connected. Changes made on the phone show up here."),
        },
        _ => match status.ended_because.as_str() {
            "done" => gettext("All done."),
            "too-many-tries" => gettext("Stopped after too many wrong codes."),
            "blocked" => gettext("Blocked. The phone can't change anything."),
            "idle" | "timeout" => gettext("Phone setup stopped after a while with nothing to do."),
            _ => gettext("Phone setup has ended."),
        },
    };
    state.phone_status.set_text(&text);
    if ended {
        state.phone_open.set(false);
    }
    if changed {
        // The photo and name changed under us: redraw the list's copy.
        refresh(state);
        match stage.as_str() {
            "paired" => state.allow_button.grab_focus(),
            _ if ended => state.restart_button.grab_focus(),
            _ => state.phone_stop.grab_focus(),
        };
    }
}

fn answer_phone(state: &Rc<PlayersPageState>, allow: bool) {
    if let Err(error) = profiles::approve_phone(allow) {
        tracing::warn!(%error, "could not answer the phone's request");
    }
    update_phone(state);
}

/// Ends any phone session this page opened.
fn end_phone(state: &PlayersPageState) {
    if state.phone_open.replace(false) {
        profiles::stop_phone_setup();
    }
    if let Some(source) = state.phone_poll.take() {
        source.remove();
    }
    *state.qr_code.borrow_mut() = None;
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pump(ms: u64) {
        let end = std::time::Instant::now() + std::time::Duration::from_millis(ms);
        let context = gtk::glib::MainContext::default();
        while std::time::Instant::now() < end {
            context.iteration(false);
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
    }

    fn shot(window: &gtk::Window, path: &str) {
        pump(400);
        let paintable = gtk::WidgetPaintable::new(Some(window));
        let snapshot = gtk::Snapshot::new();
        paintable.snapshot(&snapshot, window.width() as f64, window.height() as f64);
        let node = snapshot.to_node().expect("something drawn");
        let renderer = window.renderer().expect("realized");
        renderer.render_texture(&node, None).save_to_png(path).unwrap();
    }

    /// Screenshots of the page against a live gamepadd (running as root,
    /// with GAMEPADD_SETUPD_BIN set), under Xvfb:
    /// `PLAYERS_SHOTS=dir xvfb-run cargo test -p gamepad-shell
    /// players_page_screenshots -- --ignored`.
    #[test]
    #[ignore]
    fn players_page_screenshots() {
        let dir = std::env::var("PLAYERS_SHOTS").expect("PLAYERS_SHOTS");
        gtk::init().unwrap();
        let css = gtk::CssProvider::new();
        css.load_from_path(concat!(env!("CARGO_MANIFEST_DIR"), "/style.css"));
        // The shell's overlay window's colours, which this page sits on.
        let backdrop = gtk::CssProvider::new();
        backdrop.load_from_data("window { background: #2C001E; color: #FFFFFF; } .players-page { padding: 24px; }");
        gtk::style_context_add_provider_for_display(&gtk::gdk::Display::default().unwrap(), &backdrop, gtk::STYLE_PROVIDER_PRIORITY_APPLICATION + 1);
        gtk::style_context_add_provider_for_display(&gtk::gdk::Display::default().unwrap(), &css, gtk::STYLE_PROVIDER_PRIORITY_APPLICATION);
        let (page, state, osk) = build_players_settings_page();
        let overlay = gtk::Overlay::new();
        overlay.set_child(Some(&page));
        overlay.add_overlay(&osk.widget());
        let window = gtk::Window::new();
        window.add_css_class("overlay-window");
        window.set_default_size(1000, 760);
        window.set_child(Some(&overlay));
        window.present();
        pump(300);
        if profiles::list().len() < 2 {
            profiles::create("Ana", "purple").unwrap();
        }
        show_list(&state);
        shot(&window, &format!("{dir}/players-1-list.png"));
        let ana = profiles::list().into_iter().find(|p| !p.owner).unwrap();
        show_detail(&state, &ana.id);
        shot(&window, &format!("{dir}/players-2-detail.png"));
        show_editor(&state, Editing::New);
        state.name_entry.set_text("Sam");
        shot(&window, &format!("{dir}/players-3-add.png"));
        show_detail(&state, &ana.id);
        start_phone(&state);
        shot(&window, &format!("{dir}/players-4-phone.png"));
        // A phone pairs with the code.
        let code = state.phone_code.text().replace(' ', "");
        let address = state.phone_url.text().trim_start_matches("http://").trim_end_matches('/').to_string();
        let out = std::process::Command::new("curl")
            .args(["-s", "-A", "Mozilla/5.0 (iPhone)", "-X", "POST", "-d", &format!("{{\"secret\":\"{code}\"}}"), &format!("http://{address}/api/pair")])
            .output()
            .unwrap();
        assert!(String::from_utf8_lossy(&out.stdout).contains("paired"));
        pump(1500);
        shot(&window, &format!("{dir}/players-5-allow.png"));
        answer_phone(&state, true);
        shot(&window, &format!("{dir}/players-6-connected.png"));
        back(&state);
        show_confirm(&state);
        shot(&window, &format!("{dir}/players-7-remove.png"));
    }
}
