// Gamepad Shell - player profiles (client)
//
// The shell's side of gamepadd's player profiles (gamepadd/src/
// profiles.rs): who the players are, which one this account is, and the
// calls that add, change, remove and switch between them. gamepadd
// decides who may do what (a player edits their own profile, only the
// owner adds and removes players); this module only asks.
//
// Every call is a short synchronous D-Bus call on the connection
// device_pin.rs holds, so a SwitchTo comes from the same bus name that
// just gave the PIN to CheckPin. `avatar()` builds the round photo-or-
// initial used on the lock screen and in Settings > Players.
//
// Copyright (C) 2026 Canonical Ltd.
// SPDX-License-Identifier: GPL-3.0-or-later

use std::collections::HashMap;
use std::path::PathBuf;

use gtk4 as gtk;
use gtk::gio;
use gtk::glib;
use gtk::prelude::*;

use glib::prelude::ToVariant;

use crate::device_pin::{daemon_call, daemon_connection};

/// The most players a device has: the owner and seven more.
pub const MAX_PROFILES: usize = 8;

/// The colours gamepadd accepts, in the order Settings offers them.
pub const COLOURS: &[&str] = &["blue", "green", "orange", "purple", "red", "teal", "pink", "yellow"];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProfileInfo {
    pub id: String,
    pub account: String,
    pub name: String,
    pub colour: String,
    pub owner: bool,
    pub avatar: Option<PathBuf>,
    /// "none", "set" or "damaged".
    pub pin: String,
    /// Whoever is playing now.
    pub active: bool,
}

impl ProfileInfo {
    fn from_wire(map: &HashMap<String, String>) -> Option<Self> {
        let get = |key: &str| map.get(key).cloned().unwrap_or_default();
        let id = map.get("id")?.clone();
        Some(Self {
            id,
            account: get("account"),
            name: get("name"),
            colour: get("colour"),
            owner: get("role") == "owner",
            avatar: map.get("avatar").filter(|p| !p.is_empty()).map(PathBuf::from),
            pin: get("pin"),
            active: get("active") == "true",
        })
    }

    pub fn has_pin(&self) -> bool {
        self.pin != "none"
    }

    /// This account's own profile.
    pub fn is_me(&self) -> bool {
        self.id == crate::device_pin::my_profile()
    }
}

/// Every player, owner first. Empty when gamepadd can't be reached or
/// predates profiles - callers then behave as a single-player device.
pub fn list() -> Vec<ProfileInfo> {
    match daemon_call("ListProfiles", ().to_variant()) {
        Ok(reply) => reply
            .get::<(Vec<HashMap<String, String>>,)>()
            .map(|(all,)| all.iter().filter_map(ProfileInfo::from_wire).collect())
            .unwrap_or_default(),
        Err(error) => {
            tracing::debug!(%error, "gamepadd ListProfiles unavailable");
            Vec::new()
        }
    }
}

/// This account's own profile, if gamepadd knows it.
pub fn me() -> Option<ProfileInfo> {
    list().into_iter().find(ProfileInfo::is_me)
}

/// The message to show for a refused call: gamepadd's own words, minus
/// the D-Bus error name in front.
fn error_text(error: glib::Error) -> String {
    let text = error.message().to_string();
    match text.split_once(": ") {
        Some((name, rest)) if name.starts_with("GDBus.Error:") => rest.to_string(),
        _ => text,
    }
}

fn call(method: &str, args: glib::Variant) -> Result<glib::Variant, String> {
    daemon_call(method, args).map_err(error_text)
}

/// Adds a player (owner only); returns the new profile's id.
pub fn create(name: &str, colour: &str) -> Result<String, String> {
    let reply = call("CreateProfile", (name, colour).to_variant())?;
    reply.get::<(String,)>().map(|(id,)| id).ok_or_else(|| "unexpected reply".to_string())
}

pub fn rename(id: &str, name: &str) -> Result<(), String> {
    call("RenameProfile", (id, name).to_variant()).map(|_| ())
}

pub fn set_colour(id: &str, colour: &str) -> Result<(), String> {
    call("SetProfileColour", (id, colour).to_variant()).map(|_| ())
}

/// PNG bytes; empty removes the photo.
pub fn set_avatar(id: &str, png: &[u8]) -> Result<(), String> {
    call("SetProfileAvatar", (id, png.to_vec()).to_variant()).map(|_| ())
}

/// Removes a player and wipes their account (owner only).
pub fn delete(id: &str) -> Result<(), String> {
    call("DeleteProfile", (id,).to_variant()).map(|_| ())
}

/// Clears another player's forgotten PIN (owner only).
pub fn reset_pin(id: &str) -> Result<(), String> {
    call("ResetProfilePin", (id,).to_variant()).map(|_| ())
}

/// Hands the device to `id`. A profile with a PIN needs it given to
/// CheckPin (`PinStore::for_profile(id).attempt()`) just before. This
/// shell's session ends shortly after.
pub fn switch_to(id: &str) -> Result<(), String> {
    call("SwitchTo", (id,).to_variant()).map(|_| ())
}

/// Whether a switch just unlocked this account (see gamepadd's
/// ConsumeUnlock): asked once at startup, before raising the lock.
pub fn consume_unlock() -> bool {
    daemon_call("ConsumeUnlock", ().to_variant())
        .ok()
        .and_then(|reply| reply.get::<(bool,)>())
        .is_some_and(|(unlocked,)| unlocked)
}

/// Opens a phone setup session for `id`: `(url, code)`, the URL for the
/// QR code and the code to type ("123 456"). The error "no-network"
/// means the device isn't on a network a phone could reach.
pub fn start_phone_setup(id: &str) -> Result<(String, String), String> {
    let reply = call("StartPhoneSetup", (id,).to_variant())?;
    reply.get::<(String, String)>().ok_or_else(|| "unexpected reply".to_string())
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PhoneStatus {
    /// "waiting", "paired", "approved", "ended", or "" for none.
    pub stage: String,
    pub profile: String,
    /// What kind of phone paired ("iPhone", "Android phone", ...).
    pub phone: String,
    /// The last thing it changed: "name", "colour" or "photo".
    pub last_change: String,
    pub ended_because: String,
}

pub fn phone_status() -> PhoneStatus {
    daemon_call("PhoneSetupStatus", ().to_variant())
        .ok()
        .and_then(|reply| reply.get::<(String, String, String, String, String)>())
        .map(|(stage, profile, phone, last_change, ended_because)| PhoneStatus { stage, profile, phone, last_change, ended_because })
        .unwrap_or_default()
}

/// The device's Allow (true) or Block answer to a paired phone.
pub fn approve_phone(allow: bool) -> Result<(), String> {
    call("ApprovePhone", (allow,).to_variant()).map(|_| ())
}

pub fn stop_phone_setup() {
    if let Err(error) = call("StopPhoneSetup", ().to_variant()) {
        tracing::debug!(%error, "StopPhoneSetup");
    }
}

/// Calls `handler` on the main loop whenever gamepadd's profiles change.
/// The subscription lasts for the life of the process.
pub fn connect_changed(handler: impl Fn() + 'static) {
    let Ok(connection) = daemon_connection() else { return };
    // Delivered on the main context this is called from (the main loop).
    // The older call, because its subscription outlives any guard value.
    #[allow(deprecated)]
    let _id = connection.signal_subscribe(
        Some("com.ubuntu.Gamepad.Daemon"),
        Some("com.ubuntu.Gamepad.Daemon1"),
        Some("ProfilesChanged"),
        Some("/com/ubuntu/Gamepad/Daemon"),
        None,
        gio::DBusSignalFlags::NONE,
        move |_, _, _, _, _, _| handler(),
    );
}

/// The first letter of a name, for a profile with no photo.
pub fn initial(name: &str) -> String {
    name.chars().find(|c| c.is_alphanumeric()).map(|c| c.to_uppercase().collect()).unwrap_or_else(|| "?".to_string())
}

/// A round avatar `size` pixels across: the photo, or the initial on the
/// profile's colour.
pub fn avatar(profile: &ProfileInfo, size: i32) -> gtk::Widget {
    let frame = gtk::Box::new(gtk::Orientation::Vertical, 0);
    frame.add_css_class("profile-avatar");
    frame.add_css_class(&format!("profile-colour-{}", if COLOURS.contains(&profile.colour.as_str()) { profile.colour.as_str() } else { "blue" }));
    frame.set_size_request(size, size);
    frame.set_halign(gtk::Align::Center);
    frame.set_valign(gtk::Align::Center);
    frame.set_overflow(gtk::Overflow::Hidden);
    // Explicitly not expanding: the initial's label expands inside the
    // frame to centre itself, which must not make every row that holds
    // an avatar soak up the page's spare space.
    frame.set_hexpand(false);
    frame.set_vexpand(false);
    let photo = profile.avatar.as_ref().and_then(|path| {
        // Loaded now, at the size shown, rather than left to Picture:
        // a missing or broken file falls back to the initial.
        gtk::gdk_pixbuf::Pixbuf::from_file_at_scale(path, size, size, true).ok()
    });
    match photo {
        Some(pixbuf) => {
            // Loaded at the size shown; photos are square (gamepad-setupd
            // makes them 512x512).
            let picture = gtk::Picture::for_paintable(&gtk::gdk::Texture::for_pixbuf(&pixbuf));
            picture.set_content_fit(gtk::ContentFit::Cover);
            picture.set_can_shrink(true);
            picture.set_size_request(size, size);
            frame.append(&picture);
        }
        None => {
            let label = gtk::Label::new(Some(&initial(&profile.name)));
            label.add_css_class("profile-avatar-initial");
            label.set_vexpand(true);
            label.set_valign(gtk::Align::Center);
            let attrs = gtk::pango::AttrList::new();
            attrs.insert(gtk::pango::AttrSize::new_size_absolute(size * gtk::pango::SCALE * 2 / 5));
            label.set_attributes(Some(&attrs));
            frame.append(&label);
        }
    }
    frame.upcast()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn initials() {
        assert_eq!(initial("ana"), "A");
        assert_eq!(initial("  ébène"), "É");
        assert_eq!(initial("!!"), "?");
        assert_eq!(initial(""), "?");
    }

    #[test]
    fn wire_format() {
        let mut map = HashMap::new();
        for (k, v) in [("id", "p-01"), ("account", "p2"), ("name", "Ana"), ("colour", "green"), ("role", "player"), ("avatar", ""), ("pin", "set"), ("active", "false")] {
            map.insert(k.to_string(), v.to_string());
        }
        let p = ProfileInfo::from_wire(&map).unwrap();
        assert_eq!((p.id.as_str(), p.owner, p.avatar.is_none(), p.has_pin(), p.active), ("p-01", false, true, true, false));
        map.remove("id");
        assert!(ProfileInfo::from_wire(&map).is_none());
    }

    /// Against a real gamepadd on DBUS_SYSTEM_BUS_ADDRESS, run as root
    /// (which gamepadd treats as the owner), with GAMEPADD_PASSWD giving
    /// it a p2 account: `cargo test -p gamepad-shell
    /// profiles_round_trip -- --ignored`.
    #[test]
    #[ignore]
    fn profiles_round_trip() {
        use crate::device_pin::{Attempt, PinStore};
        let before = list().len();
        assert!(before >= 1, "no gamepadd with profiles on the system bus");
        let id = create("Test Player", "teal").expect("create");
        let p = list().into_iter().find(|p| p.id == id).unwrap();
        assert_eq!((p.name.as_str(), p.colour.as_str(), p.owner, p.has_pin()), ("Test Player", "teal", false, false));
        rename(&id, "Tess").unwrap();
        assert!(rename(&id, "").is_err());
        let store = PinStore::for_profile(&id);
        store.set("2468").unwrap();
        // Needs the PIN first, from this same connection.
        assert!(switch_to(&id).is_err());
        assert_eq!(store.attempt("1111", crate::device_pin::now_secs()), Attempt::Wrong { failures: 1, wait_secs: 0 });
        assert!(switch_to(&id).is_err());
        assert_eq!(store.attempt("2468", crate::device_pin::now_secs()), Attempt::Correct);
        switch_to(&id).expect("switch after the right PIN");
        // The grant is used up.
        assert!(switch_to(&id).is_err());
        // Can't remove the player whose turn it now is... once the
        // helper has switched; here nothing has, so removal works.
        delete(&id).unwrap();
        assert_eq!(list().len(), before);
    }

    #[test]
    fn colours_match_gamepadd() {
        assert_eq!(COLOURS.len(), MAX_PROFILES);
    }
}
