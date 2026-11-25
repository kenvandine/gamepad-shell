// Gamepad Shell - gamepadd: player profiles
//
// A player profile is a person: a name, a colour, a photo, a PIN (see
// pins.rs), and the system account their games and settings live in.
// The accounts are made ahead of time by the device's provisioning
// (pc-gamepad-gadget's install-device hook, gamepad-model's
// gamepad-connect-setup.sh) since a strict snap can't create them:
// `player` (uid 1000) belongs to the owner, and p2..p8 (uids 1001..1007)
// are slots handed out as profiles are added. This root daemon keeps
// the registry of who has which slot:
//
//   $SNAP_COMMON/profiles/<id>/info        key=value: account, name, colour, role, created
//   $SNAP_COMMON/profiles/<id>/avatar.png  optional, 512x512 at most 2 MB
//
// Both world-readable, so every player's shell can draw everyone's
// tile on the lock screen without asking. Writes go through the
// Daemon1 methods in api.rs, which decide who may change what.
//
// The owner profile ("owner", account `player`) is always there: it is
// created on first use, so an existing device needs no migration.
//
// Switching players and wiping a removed profile's account are done by
// two unconfined helpers on the device (gamepad-switch-player.sh,
// gamepad-profile-wipe.sh), which this daemon asks by writing a request
// file under $SNAP_COMMON/session; see `Session`.
//
// Copyright (C) 2026 Canonical Ltd.
// SPDX-License-Identifier: GPL-3.0-or-later

use std::collections::BTreeMap;
use std::fs;
use std::io::{Read, Write};
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};

use crate::pins::{self, OWNER_PROFILE};

/// The owner's account.
pub const OWNER_ACCOUNT: &str = "player";

/// Every account a profile can use, owner's first.
pub const ACCOUNTS: &[&str] = &["player", "p2", "p3", "p4", "p5", "p6", "p7", "p8"];

/// Profile colours, by name; the shell maps each to its own shade.
pub const COLOURS: &[&str] = &["blue", "green", "orange", "purple", "red", "teal", "pink", "yellow"];

pub const MAX_NAME_CHARS: usize = 32;
pub const MAX_AVATAR_BYTES: usize = 2 * 1024 * 1024;
const PNG_SIGNATURE: &[u8] = b"\x89PNG\r\n\x1a\n";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    Owner,
    Player,
}

impl Role {
    pub fn name(self) -> &'static str {
        match self {
            Role::Owner => "owner",
            Role::Player => "player",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Profile {
    pub id: String,
    pub account: String,
    pub name: String,
    pub colour: String,
    pub role: Role,
    pub created: u64,
    /// Set when the profile has a photo.
    pub avatar: Option<PathBuf>,
}

#[derive(Debug)]
pub enum ProfileError {
    /// No profile with that id.
    NotFound,
    /// Every slot account is in use (or missing on this device).
    NoFreeSlot,
    InvalidName,
    InvalidColour,
    InvalidAvatar,
    /// The owner profile can't be removed.
    IsOwner,
    Io(std::io::Error),
}

impl std::fmt::Display for ProfileError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ProfileError::NotFound => write!(f, "no such profile"),
            ProfileError::NoFreeSlot => write!(f, "there is no room for another player"),
            ProfileError::InvalidName => write!(f, "a name is 1-{MAX_NAME_CHARS} characters, on one line"),
            ProfileError::InvalidColour => write!(f, "not one of the profile colours"),
            ProfileError::InvalidAvatar => write!(f, "a photo is a PNG of at most 2 MB"),
            ProfileError::IsOwner => write!(f, "the owner's profile can't be removed"),
            ProfileError::Io(error) => write!(f, "{error}"),
        }
    }
}

impl From<std::io::Error> for ProfileError {
    fn from(error: std::io::Error) -> Self {
        ProfileError::Io(error)
    }
}

/// A display name: trimmed, 1-32 characters, nothing that isn't
/// printable (no newline, which would break the info file).
pub fn clean_name(name: &str) -> Option<String> {
    let name = name.trim();
    let count = name.chars().count();
    if count == 0 || count > MAX_NAME_CHARS || name.chars().any(char::is_control) {
        return None;
    }
    Some(name.to_string())
}

pub fn is_valid_colour(colour: &str) -> bool {
    COLOURS.contains(&colour)
}

/// Enough of a check that what we store and hand to every shell is a
/// PNG: the signature, an IHDR first, and the size limit. Decoding is
/// left to the shell's image loader (gdk-pixbuf), which already handles
/// untrusted images; the phone setup service re-encodes what it gets.
pub fn is_valid_avatar(png: &[u8]) -> bool {
    png.len() <= MAX_AVATAR_BYTES && png.len() > 33 && png.starts_with(PNG_SIGNATURE) && &png[12..16] == b"IHDR"
}

/// Accounts on this system, by name -> uid, from the passwd files NSS
/// uses on Core (`files extrausers`).
pub fn read_accounts(passwd_files: &[PathBuf]) -> BTreeMap<String, u32> {
    let mut accounts = BTreeMap::new();
    for path in passwd_files {
        let Ok(text) = fs::read_to_string(path) else { continue };
        for line in text.lines() {
            let mut fields = line.split(':');
            let (Some(name), Some(_), Some(uid)) = (fields.next(), fields.next(), fields.next()) else { continue };
            if let Ok(uid) = uid.parse() {
                accounts.entry(name.to_string()).or_insert(uid);
            }
        }
    }
    accounts
}

pub fn default_passwd_files() -> Vec<PathBuf> {
    if let Some(list) = std::env::var_os("GAMEPADD_PASSWD") {
        return std::env::split_paths(&list).collect();
    }
    vec![PathBuf::from("/etc/passwd"), PathBuf::from("/var/lib/extrausers/passwd")]
}

fn state_base() -> PathBuf {
    std::env::var_os("GAMEPADD_STATE_DIR")
        .or_else(|| std::env::var_os("SNAP_COMMON"))
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/var/lib/gamepadd"))
}

fn parse_info(text: &str) -> BTreeMap<String, String> {
    text.lines()
        .filter_map(|line| line.split_once('='))
        .map(|(key, value)| (key.trim().to_string(), value.to_string()))
        .collect()
}

#[derive(Debug, Clone)]
pub struct Registry {
    dir: PathBuf,
    passwd_files: Vec<PathBuf>,
}

impl Registry {
    pub fn system() -> Self {
        Self::at(state_base().join("profiles"), default_passwd_files())
    }

    pub fn at(dir: impl Into<PathBuf>, passwd_files: Vec<PathBuf>) -> Self {
        Self { dir: dir.into(), passwd_files }
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    pub fn accounts(&self) -> BTreeMap<String, u32> {
        read_accounts(&self.passwd_files)
    }

    /// The player account with this uid, if it is one.
    pub fn account_for_uid(&self, uid: u32) -> Option<String> {
        self.accounts().into_iter().find(|(name, id)| *id == uid && ACCOUNTS.contains(&name.as_str())).map(|(name, _)| name)
    }

    fn info_path(&self, id: &str) -> PathBuf {
        self.dir.join(id).join("info")
    }

    pub fn avatar_path(&self, id: &str) -> PathBuf {
        self.dir.join(id).join("avatar.png")
    }

    fn read(&self, id: &str) -> Option<Profile> {
        if !pins::is_valid_profile(id) {
            return None;
        }
        let info = parse_info(&fs::read_to_string(self.info_path(id)).ok()?);
        let account = info.get("account")?.clone();
        if !ACCOUNTS.contains(&account.as_str()) {
            return None;
        }
        let role = if id == OWNER_PROFILE { Role::Owner } else { Role::Player };
        let avatar = self.avatar_path(id);
        Some(Profile {
            id: id.to_string(),
            account,
            name: info.get("name").and_then(|n| clean_name(n)).unwrap_or_else(|| "Player".to_string()),
            colour: info.get("colour").filter(|c| is_valid_colour(c)).cloned().unwrap_or_else(|| COLOURS[0].to_string()),
            role,
            created: info.get("created").and_then(|c| c.parse().ok()).unwrap_or(0),
            avatar: avatar.exists().then_some(avatar),
        })
    }

    fn write(&self, profile: &Profile) -> std::io::Result<()> {
        let text = format!(
            "account={}\nname={}\ncolour={}\nrole={}\ncreated={}\n",
            profile.account,
            profile.name,
            profile.colour,
            profile.role.name(),
            profile.created
        );
        write_public(&self.info_path(&profile.id), text.as_bytes())
    }

    /// Makes the owner profile if there isn't one yet.
    fn ensure_owner(&self) -> std::io::Result<()> {
        if self.read(OWNER_PROFILE).is_some() {
            return Ok(());
        }
        self.write(&Profile {
            id: OWNER_PROFILE.to_string(),
            account: OWNER_ACCOUNT.to_string(),
            name: "Player".to_string(),
            colour: COLOURS[0].to_string(),
            role: Role::Owner,
            created: pins::now_secs(),
            avatar: None,
        })
    }

    /// Every profile, owner first, then by when it was added. Two
    /// profiles claiming one account (a hand-edited registry) keep only
    /// the older.
    pub fn list(&self) -> Vec<Profile> {
        if let Err(error) = self.ensure_owner() {
            tracing::warn!(%error, dir = %self.dir.display(), "could not create the owner profile");
        }
        let mut all: Vec<Profile> = fs::read_dir(&self.dir)
            .into_iter()
            .flatten()
            .flatten()
            .filter_map(|entry| entry.file_name().to_str().and_then(|id| self.read(id)))
            .collect();
        all.sort_by_key(|p| (p.role != Role::Owner, p.created, p.id.clone()));
        let mut seen = std::collections::HashSet::new();
        all.retain(|p| seen.insert(p.account.clone()));
        all
    }

    pub fn get(&self, id: &str) -> Option<Profile> {
        self.list().into_iter().find(|p| p.id == id)
    }

    pub fn by_account(&self, account: &str) -> Option<Profile> {
        self.list().into_iter().find(|p| p.account == account)
    }

    /// Adds a profile in the first free slot account.
    pub fn create(&self, name: &str, colour: &str) -> Result<Profile, ProfileError> {
        let name = clean_name(name).ok_or(ProfileError::InvalidName)?;
        if !is_valid_colour(colour) {
            return Err(ProfileError::InvalidColour);
        }
        let current = self.list();
        // Strictly after every existing profile, so the order players
        // were added in holds even for two added within one second.
        let created = current.iter().map(|p| p.created + 1).max().unwrap_or(0).max(pins::now_secs());
        let taken: Vec<String> = current.into_iter().map(|p| p.account).collect();
        let existing = self.accounts();
        let account = ACCOUNTS
            .iter()
            .skip(1)
            .find(|a| existing.contains_key(**a) && !taken.iter().any(|t| t == *a))
            .ok_or(ProfileError::NoFreeSlot)?;
        let mut id = new_id();
        while self.dir.join(&id).exists() {
            id = new_id();
        }
        let profile = Profile {
            id,
            account: account.to_string(),
            name,
            colour: colour.to_string(),
            role: Role::Player,
            created,
            avatar: None,
        };
        self.write(&profile)?;
        Ok(profile)
    }

    pub fn rename(&self, id: &str, name: &str) -> Result<Profile, ProfileError> {
        let mut profile = self.get(id).ok_or(ProfileError::NotFound)?;
        profile.name = clean_name(name).ok_or(ProfileError::InvalidName)?;
        self.write(&profile)?;
        Ok(profile)
    }

    pub fn set_colour(&self, id: &str, colour: &str) -> Result<Profile, ProfileError> {
        let mut profile = self.get(id).ok_or(ProfileError::NotFound)?;
        if !is_valid_colour(colour) {
            return Err(ProfileError::InvalidColour);
        }
        profile.colour = colour.to_string();
        self.write(&profile)?;
        Ok(profile)
    }

    pub fn set_avatar(&self, id: &str, png: &[u8]) -> Result<(), ProfileError> {
        self.get(id).ok_or(ProfileError::NotFound)?;
        if !is_valid_avatar(png) {
            return Err(ProfileError::InvalidAvatar);
        }
        write_public(&self.avatar_path(id), png)?;
        Ok(())
    }

    pub fn clear_avatar(&self, id: &str) -> Result<(), ProfileError> {
        self.get(id).ok_or(ProfileError::NotFound)?;
        match fs::remove_file(self.avatar_path(id)) {
            Err(error) if error.kind() != std::io::ErrorKind::NotFound => Err(error.into()),
            _ => Ok(()),
        }
    }

    /// Removes a profile from the registry and returns it; the caller
    /// still has to remove its PIN and have its account wiped.
    pub fn delete(&self, id: &str) -> Result<Profile, ProfileError> {
        let profile = self.get(id).ok_or(ProfileError::NotFound)?;
        if profile.role == Role::Owner {
            return Err(ProfileError::IsOwner);
        }
        fs::remove_dir_all(self.dir.join(id))?;
        Ok(profile)
    }
}

/// "p-" and eight hex digits from the kernel's random source.
fn new_id() -> String {
    let mut bytes = [0u8; 4];
    if fs::File::open("/dev/urandom").and_then(|mut f| f.read_exact(&mut bytes)).is_err() {
        let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.subsec_nanos()).unwrap_or(0);
        bytes = (nanos ^ std::process::id()).to_le_bytes();
    }
    format!("p-{:02x}{:02x}{:02x}{:02x}", bytes[0], bytes[1], bytes[2], bytes[3])
}

/// The request files the device's switch and wipe helpers watch, and
/// the record of which account is playing.
#[derive(Debug, Clone)]
pub struct Session {
    dir: PathBuf,
}

impl Session {
    pub fn system() -> Self {
        Self::at(state_base().join("session"))
    }

    pub fn at(dir: impl Into<PathBuf>) -> Self {
        Self { dir: dir.into() }
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// The account playing now (player until a switch has happened).
    pub fn active_account(&self) -> String {
        fs::read_to_string(self.dir.join("active-account"))
            .ok()
            .map(|text| text.trim().to_string())
            .filter(|account| ACCOUNTS.contains(&account.as_str()))
            .unwrap_or_else(|| OWNER_ACCOUNT.to_string())
    }

    /// The account a switch was asked for that the helper hasn't done yet.
    pub fn pending_switch(&self) -> Option<String> {
        fs::read_to_string(self.dir.join("switch-request")).ok().map(|text| text.trim().to_string())
    }

    pub fn request_switch(&self, account: &str) -> std::io::Result<()> {
        write_public(&self.dir.join("switch-request"), format!("{account}\n").as_bytes())
    }

    pub fn request_wipe(&self, account: &str) -> std::io::Result<()> {
        write_public(&self.dir.join("wipe-request"), format!("{account}\n").as_bytes())
    }
}

fn write_public(path: &Path, contents: &[u8]) -> std::io::Result<()> {
    let dir = path.parent().expect("profile paths have a parent");
    fs::create_dir_all(dir)?;
    fs::set_permissions(dir, fs::Permissions::from_mode(0o755))?;
    let tmp = path.with_extension("tmp");
    let _ = fs::remove_file(&tmp);
    let mut file = fs::OpenOptions::new().write(true).create_new(true).mode(0o644).open(&tmp)?;
    file.set_permissions(fs::Permissions::from_mode(0o644))?;
    file.write_all(contents)?;
    file.sync_all()?;
    fs::rename(&tmp, path)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture(tag: &str, accounts: &[(&str, u32)]) -> (PathBuf, Registry) {
        let root = std::env::temp_dir().join(format!("gamepadd-profiles-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        let passwd: String = accounts.iter().map(|(name, uid)| format!("{name}:x:{uid}:{uid}::/home/{name}:/bin/bash\n")).collect();
        fs::write(root.join("passwd"), passwd).unwrap();
        let registry = Registry::at(root.join("profiles"), vec![root.join("passwd")]);
        (root, registry)
    }

    fn png() -> Vec<u8> {
        let mut bytes = PNG_SIGNATURE.to_vec();
        bytes.extend_from_slice(&[0, 0, 0, 13]);
        bytes.extend_from_slice(b"IHDR");
        bytes.extend_from_slice(&[0; 30]);
        bytes
    }

    #[test]
    fn owner_appears_on_first_use() {
        let (root, registry) = fixture("owner", &[("root", 0), ("player", 1000)]);
        let all = registry.list();
        assert_eq!(all.len(), 1);
        assert_eq!(all[0].id, OWNER_PROFILE);
        assert_eq!(all[0].account, OWNER_ACCOUNT);
        assert_eq!(all[0].role, Role::Owner);
        assert!(matches!(registry.delete(OWNER_PROFILE), Err(ProfileError::IsOwner)));
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn create_uses_free_slots_in_order() {
        let (root, registry) = fixture("slots", &[("player", 1000), ("p2", 1001), ("p3", 1002)]);
        let a = registry.create("  Ana ", "green").unwrap();
        assert_eq!((a.account.as_str(), a.name.as_str()), ("p2", "Ana"));
        let b = registry.create("Ben", "red").unwrap();
        assert_eq!(b.account, "p3");
        assert!(matches!(registry.create("Cy", "red"), Err(ProfileError::NoFreeSlot)));
        registry.delete(&a.id).unwrap();
        let c = registry.create("Cy", "teal").unwrap();
        assert_eq!(c.account, "p2");
        assert_ne!(c.id, a.id);
        let names: Vec<_> = registry.list().into_iter().map(|p| p.name).collect();
        assert_eq!(names, vec!["Player", "Ben", "Cy"]);
        assert_eq!(registry.by_account("p3").unwrap().id, b.id);
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn edits_are_checked() {
        let (root, registry) = fixture("edits", &[("player", 1000), ("p2", 1001)]);
        assert!(matches!(registry.create("", "blue"), Err(ProfileError::InvalidName)));
        assert!(matches!(registry.create("Dee", "beige"), Err(ProfileError::InvalidColour)));
        let p = registry.create("Dee", "blue").unwrap();
        assert!(matches!(registry.rename(&p.id, "a\nname=x"), Err(ProfileError::InvalidName)));
        assert!(matches!(registry.rename(&p.id, &"x".repeat(33)), Err(ProfileError::InvalidName)));
        assert_eq!(registry.rename(&p.id, "Dee Dee").unwrap().name, "Dee Dee");
        assert_eq!(registry.set_colour(&p.id, "pink").unwrap().colour, "pink");
        assert!(matches!(registry.set_avatar(&p.id, b"GIF89a not a png"), Err(ProfileError::InvalidAvatar)));
        registry.set_avatar(&p.id, &png()).unwrap();
        let path = registry.get(&p.id).unwrap().avatar.unwrap();
        assert_eq!(fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o644);
        registry.clear_avatar(&p.id).unwrap();
        assert!(registry.get(&p.id).unwrap().avatar.is_none());
        assert!(matches!(registry.rename("p-nothere", "X"), Err(ProfileError::NotFound)));
        assert!(matches!(registry.rename("../owner", "X"), Err(ProfileError::NotFound)));
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn accounts_and_uids() {
        let (root, registry) = fixture("uids", &[("player", 1000), ("p2", 1001), ("snap_daemon", 584788)]);
        assert_eq!(registry.account_for_uid(1001).as_deref(), Some("p2"));
        assert_eq!(registry.account_for_uid(584788), None);
        assert_eq!(registry.account_for_uid(4242), None);
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn session_files() {
        let root = std::env::temp_dir().join(format!("gamepadd-session-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let session = Session::at(&root);
        assert_eq!(session.active_account(), OWNER_ACCOUNT);
        fs::create_dir_all(&root).unwrap();
        fs::write(root.join("active-account"), "p3\n").unwrap();
        assert_eq!(session.active_account(), "p3");
        fs::write(root.join("active-account"), "root\n").unwrap();
        assert_eq!(session.active_account(), OWNER_ACCOUNT);
        session.request_switch("p2").unwrap();
        assert_eq!(fs::read_to_string(root.join("switch-request")).unwrap(), "p2\n");
        let _ = fs::remove_dir_all(root);
    }
}
