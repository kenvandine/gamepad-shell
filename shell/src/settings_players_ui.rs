// Gamepad Shell - Settings: Players page (GTK widget)
//
// Everyone who plays on this device (see profiles.rs and gamepadd's
// profiles.rs). Every player sees the list and can change their own
// name, colour and photo; the owner can also add players, change
// anyone's profile, clear a forgotten PIN, and remove a player (which
// deletes everything in that player's account). gamepadd enforces all of
// that; this page only hides what the caller can't do.
//
// Four views in a stack: the list, one player's details, the name and
// colour editor (for a new player too), and the "remove?" confirmation.
// settings_ui.rs forwards gamepad presses to `handle_button()` first, so
// B steps back through them before it leaves the page. The editor's
// name field types on the page's own on-screen keyboard.
//
// Copyright (C) 2026 Canonical Ltd.
// SPDX-License-Identifier: GPL-3.0-or-later

use std::cell::RefCell;
use std::rc::Rc;

use gtk4 as gtk;
use gtk::prelude::*;

use crate::gamepad::PadButton;
use crate::i18n::{gettext, pgettext};
use crate::osk::EmbeddedOsk;
use crate::profiles::{self, ProfileInfo, COLOURS, MAX_PROFILES};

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
    osk: EmbeddedOsk,
    profiles: RefCell<Vec<ProfileInfo>>,
    /// The player the details view shows.
    current: RefCell<Option<String>>,
    editing: RefCell<Option<Editing>>,
    colour: RefCell<String>,
    on_phone_setup: RefCell<Option<Rc<dyn Fn(String)>>>,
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
        gettext("Each player has their own games' saves, sign-ins and settings, and their own PIN. Switch players from the power menu or the lock screen.")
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
    state.phone_button.set_visible((owner || mine) && state.on_phone_setup.borrow().is_some());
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

    let stack = gtk::Stack::new();
    stack.set_transition_type(gtk::StackTransitionType::Crossfade);
    stack.add_named(&list, Some("list"));
    stack.add_named(&detail, Some("detail"));
    stack.add_named(&edit, Some("edit"));
    stack.add_named(&confirm, Some("confirm"));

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
        osk: osk.clone(),
        profiles: RefCell::new(Vec::new()),
        current: RefCell::new(None),
        editing: RefCell::new(None),
        colour: RefCell::new(COLOURS[0].to_string()),
        on_phone_setup: RefCell::new(None),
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
        if let Some(id) = state.current.borrow().clone() {
            show_editor(state, Editing::Existing(id));
        }
    });
    connect(&state.phone_button, |state| {
        let id = state.current.borrow().clone();
        let hook = state.on_phone_setup.borrow().clone();
        if let (Some(id), Some(hook)) = (id, hook) {
            hook(id);
        }
    });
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
                    if let Some(id) = state.current.borrow().clone() {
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

impl PlayersPageState {
    /// What "Add a photo and more from a phone" opens (the phone setup
    /// page), given the player's profile id. The button stays hidden
    /// until this is set.
    pub fn set_on_phone_setup(&self, handler: impl Fn(String) + 'static) {
        *self.on_phone_setup.borrow_mut() = Some(Rc::new(handler));
    }
}

/// One step back: confirmation and editor to the details (or the list
/// for a new player), details to the list.
fn back(state: &Rc<PlayersPageState>) {
    let current = state.current.borrow().clone();
    match (state.stack.visible_child_name().as_deref(), current) {
        (Some("confirm") | Some("edit"), Some(id)) => show_detail(state, &id),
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
        (PadButton::B, Some("detail") | Some("edit") | Some("confirm")) => {
            back(state);
            true
        }
        _ => false,
    }
}
