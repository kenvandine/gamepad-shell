// Gamepad Shell - device PIN: hashing, storage and wrong-attempt backoff
//
// The PIN that unlocks the device after it sleeps (see lock_screen.rs in
// the binary crate) and that the first-boot setup and Settings > Security
// let the player set, change or remove.
//
// Never stored in plain text. What lands on disk is a PBKDF2-HMAC-SHA256
// hash of it with a random 16-byte salt and a deliberately slow iteration
// count, plus those parameters, in a 0600 file next to the shell's own
// settings.ini (`$XDG_STATE_HOME/gamepad-shell/device-pin` - under the
// snap, ~/snap/gamepad-shell/common/.local/state/gamepad-shell/). Not in
// GSettings: that is a world-readable-by-convention settings store whose
// contents also get copied around by migrate_from_default_backend(), and
// a 4-8 digit PIN hash is only as strong as the time an attacker needs to
// try all 10^8 candidates - it should not be any easier to read than it
// has to be.
//
// No crypto crate is vendored (the build is offline, from vendor/), so
// PBKDF2 and HMAC are implemented here over GLib's own SHA-256
// (glib::Checksum) - a few dozen lines of RFC 2104/RFC 8018, checked
// against the published PBKDF2-HMAC-SHA256 test vectors below.
//
// Wrong attempts are counted and, after the first five, answered with an
// exponentially growing wait (see `backoff_secs`). That count lives in a
// second 0600 file (`device-pin-lockout`), so restarting the shell does
// not reset it.
//
// Forgotten PIN: delete both files (or run `gamepad-shell --reset-pin` as
// the device's user) - see docs/device-pin.md.
//
// Where the PIN lives now: gamepadd. With player profiles every player is
// a separate account, and one player's shell can't read another's 0600
// file, so the PIN record and its backoff moved into gamepadd
// (gamepadd/src/pins.rs, same file format) and this store now only asks
// it over D-Bus (CheckPin, SetPin, ClearPin, PinStatus). On the first
// start with a gamepadd that has those methods, `migrate_to_daemon()`
// hands the existing record over unchanged (ImportPin) and deletes the
// local files. The local files are still used, exactly as before, when
// there is no such gamepadd (a desktop or nested run) - and whenever a
// local PIN file still exists, e.g. one too damaged to import, so a
// failed migration fails closed rather than dropping the lock. Once a
// PIN has been handed over, a `pin-in-gamepadd` marker file is left
// behind: if gamepadd is then unreachable (early at boot, or crashed),
// the device stays locked (`Attempt::Unavailable`) instead of looking
// as if no PIN were set.
//
// Copyright (C) 2026 Canonical Ltd.
// SPDX-License-Identifier: GPL-3.0-or-later

use std::fs;

use glib::prelude::ToVariant;
use std::io::{Read, Write};
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

pub const MIN_DIGITS: usize = 4;
pub const MAX_DIGITS: usize = 4;

/// PBKDF2 rounds for newly-set PINs - about 0.25 s on a desktop CPU,
/// somewhat more on a handheld's. Stored alongside each hash, so raising it later only
/// affects PINs set from then on.
pub const DEFAULT_ITERATIONS: u32 = 400_000;

/// Wrong attempts allowed before any waiting starts.
pub const FREE_ATTEMPTS: u32 = 5;
const BASE_BACKOFF_SECS: u64 = 30;
const MAX_BACKOFF_SECS: u64 = 60 * 60;

const PIN_FILE: &str = "device-pin";
const LOCKOUT_FILE: &str = "device-pin-lockout";
/// Upper bound accepted when reading a record back, so a tampered file
/// can't make every check take minutes.
const MAX_ITERATIONS: u32 = 10_000_000;
const SALT_LEN: usize = 16;
const HASH_LEN: usize = 32;
const FORMAT_VERSION: &str = "1";
const ALGORITHM: &str = "pbkdf2-sha256";

/// 4-8 ASCII digits, nothing else.
pub fn is_valid_pin(pin: &str) -> bool {
    (MIN_DIGITS..=MAX_DIGITS).contains(&pin.len()) && pin.bytes().all(|b| b.is_ascii_digit())
}

// ------------------------------------------------------------ PBKDF2 / HMAC

const SHA256_BLOCK: usize = 64;

fn sha256(parts: &[&[u8]]) -> Vec<u8> {
    let mut checksum = glib::Checksum::new(glib::ChecksumType::Sha256).expect("GLib always has SHA-256");
    for part in parts {
        checksum.update(part);
    }
    checksum.digest()
}

/// HMAC-SHA256 with the key schedule done once: the inner and outer
/// states after absorbing `key ^ ipad` / `key ^ opad` are kept and cloned
/// for every message, which is what makes a six-figure PBKDF2 iteration
/// count affordable.
struct HmacSha256 {
    inner: glib::Checksum,
    outer: glib::Checksum,
}

impl HmacSha256 {
    fn new(key: &[u8]) -> Self {
        let mut block = [0u8; SHA256_BLOCK];
        if key.len() > SHA256_BLOCK {
            let digest = sha256(&[key]);
            block[..digest.len()].copy_from_slice(&digest);
        } else {
            block[..key.len()].copy_from_slice(key);
        }
        let ipad: Vec<u8> = block.iter().map(|b| b ^ 0x36).collect();
        let opad: Vec<u8> = block.iter().map(|b| b ^ 0x5c).collect();
        let mut inner = glib::Checksum::new(glib::ChecksumType::Sha256).expect("GLib always has SHA-256");
        inner.update(&ipad);
        let mut outer = glib::Checksum::new(glib::ChecksumType::Sha256).expect("GLib always has SHA-256");
        outer.update(&opad);
        Self { inner, outer }
    }

    fn mac(&self, parts: &[&[u8]]) -> Vec<u8> {
        let mut inner = self.inner.clone();
        for part in parts {
            inner.update(part);
        }
        let inner = inner.digest();
        let mut outer = self.outer.clone();
        outer.update(&inner);
        outer.digest()
    }
}

/// PBKDF2 (RFC 8018 section 5.2) with HMAC-SHA256 as the PRF.
pub fn pbkdf2_sha256(password: &[u8], salt: &[u8], iterations: u32, out_len: usize) -> Vec<u8> {
    let prf = HmacSha256::new(password);
    let mut out = Vec::with_capacity(out_len);
    let mut block_index: u32 = 1;
    while out.len() < out_len {
        let mut u = prf.mac(&[salt, &block_index.to_be_bytes()]);
        let mut t = u.clone();
        for _ in 1..iterations.max(1) {
            u = prf.mac(&[&u]);
            for (acc, byte) in t.iter_mut().zip(&u) {
                *acc ^= byte;
            }
        }
        let take = (out_len - out.len()).min(t.len());
        out.extend_from_slice(&t[..take]);
        block_index += 1;
    }
    out
}

/// Equal-length comparison whose running time does not depend on where
/// (or whether) the inputs differ.
pub fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (x, y) in a.iter().zip(b) {
        diff |= x ^ y;
    }
    std::hint::black_box(diff) == 0
}

fn to_hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn from_hex(text: &str) -> Option<Vec<u8>> {
    if text.len() % 2 != 0 {
        return None;
    }
    (0..text.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(text.get(i..i + 2)?, 16).ok())
        .collect()
}

fn random_salt() -> std::io::Result<[u8; SALT_LEN]> {
    let mut salt = [0u8; SALT_LEN];
    fs::File::open("/dev/urandom")?.read_exact(&mut salt)?;
    Ok(salt)
}

// ------------------------------------------------------------- PIN record

/// A hashed PIN and everything needed to check a candidate against it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PinRecord {
    pub iterations: u32,
    pub salt: Vec<u8>,
    pub hash: Vec<u8>,
}

impl PinRecord {
    pub fn new(pin: &str, salt: &[u8], iterations: u32) -> Self {
        Self {
            iterations,
            salt: salt.to_vec(),
            hash: pbkdf2_sha256(pin.as_bytes(), salt, iterations, HASH_LEN),
        }
    }

    pub fn verify(&self, pin: &str) -> bool {
        let candidate = pbkdf2_sha256(pin.as_bytes(), &self.salt, self.iterations, self.hash.len());
        constant_time_eq(&candidate, &self.hash)
    }

    /// `version=1`, `algorithm=...`, `iterations=...`, `salt=<hex>`,
    /// `hash=<hex>`, one per line.
    pub fn serialize(&self) -> String {
        format!(
            "version={FORMAT_VERSION}\nalgorithm={ALGORITHM}\niterations={}\nsalt={}\nhash={}\n",
            self.iterations,
            to_hex(&self.salt),
            to_hex(&self.hash)
        )
    }

    pub fn parse(text: &str) -> Option<Self> {
        let (mut version, mut algorithm, mut iterations, mut salt, mut hash) = (None, None, None, None, None);
        for line in text.lines() {
            let Some((key, value)) = line.trim().split_once('=') else { continue };
            match key {
                "version" => version = Some(value.to_owned()),
                "algorithm" => algorithm = Some(value.to_owned()),
                "iterations" => iterations = value.parse::<u32>().ok(),
                "salt" => salt = from_hex(value),
                "hash" => hash = from_hex(value),
                _ => {}
            }
        }
        if version.as_deref() != Some(FORMAT_VERSION) || algorithm.as_deref() != Some(ALGORITHM) {
            return None;
        }
        let record = Self {
            iterations: iterations.filter(|n| (1..=MAX_ITERATIONS).contains(n))?,
            salt: salt?,
            hash: hash?,
        };
        (record.salt.len() == SALT_LEN && record.hash.len() == HASH_LEN).then_some(record)
    }
}

// ---------------------------------------------------------------- backoff

/// Seconds to wait after the `failures`-th consecutive wrong PIN: none
/// for the first FREE_ATTEMPTS, then 30 s, doubling for each further
/// failure, capped at an hour.
pub fn backoff_secs(failures: u32) -> u64 {
    if failures <= FREE_ATTEMPTS {
        return 0;
    }
    let doublings = (failures - FREE_ATTEMPTS - 1).min(16);
    (BASE_BACKOFF_SECS << doublings).min(MAX_BACKOFF_SECS)
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Lockout {
    pub failures: u32,
    /// Unix seconds before which no attempt is accepted.
    pub locked_until: u64,
}

impl Lockout {
    pub fn record_failure(&mut self, now: u64) {
        self.failures = self.failures.saturating_add(1);
        let wait = backoff_secs(self.failures);
        self.locked_until = if wait > 0 { now + wait } else { 0 };
    }

    /// Seconds still to wait at `now`. Never more than the backoff the
    /// failure count itself implies, so a clock that jumped backwards
    /// (no RTC battery, NTP not synced yet) cannot turn a 30 s wait into
    /// days.
    pub fn remaining(&self, now: u64) -> u64 {
        self.locked_until.saturating_sub(now).min(backoff_secs(self.failures))
    }

    /// After the clock jumped backwards the deadline is further away than
    /// the backoff allows; move it to `now` plus that backoff so the wait
    /// counts down again instead of sitting at its cap until the clock
    /// catches up. `true` if it changed.
    pub fn rebase(&mut self, now: u64) -> bool {
        let cap = backoff_secs(self.failures);
        if self.locked_until > now.saturating_add(cap) {
            self.locked_until = if cap > 0 { now + cap } else { 0 };
            return true;
        }
        false
    }

    /// The stricter of two views of the same count: more failures wins,
    /// then the later deadline.
    fn stricter(self, other: Self) -> Self {
        if (other.failures, other.locked_until) > (self.failures, self.locked_until) { other } else { self }
    }

    pub fn serialize(&self) -> String {
        format!("failures={}\nlocked_until={}\n", self.failures, self.locked_until)
    }

    pub fn parse(text: &str) -> Self {
        let mut lockout = Self::default();
        for line in text.lines() {
            match line.trim().split_once('=') {
                Some(("failures", value)) => lockout.failures = value.parse().unwrap_or(0),
                Some(("locked_until", value)) => lockout.locked_until = value.parse().unwrap_or(0),
                _ => {}
            }
        }
        lockout
    }
}

pub fn now_secs() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

// ---------------------------------------------------------------- storage

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Attempt {
    Correct,
    /// Wrong; `wait_secs` is how long until the next try is accepted (0 =
    /// straight away) and `failures` the consecutive count so far.
    Wrong { failures: u32, wait_secs: u64 },
    /// Not checked at all: still waiting out an earlier backoff.
    TooSoon { wait_secs: u64 },
    /// No PIN is set (any more) - treat as unlocked.
    NoPin,
    /// The PIN file exists but can't be read or makes no sense. Nothing
    /// unlocks the device; see the forgotten-PIN recovery in the docs.
    Damaged,
    /// The PIN is held by gamepadd, which can't be reached right now.
    /// Nothing unlocks until it can.
    Unavailable,
}

/// What the PIN file holds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PinState {
    NotSet,
    Set(PinRecord),
    /// Present but unreadable or invalid - treated as set (fail closed).
    Damaged,
    /// Set, and held by gamepadd (no local record).
    Held,
    /// Held by gamepadd, which can't be reached - treated as set.
    Unavailable,
}

// ----------------------------------------------------------- gamepadd

const DAEMON_BUS_NAME: &str = "com.ubuntu.Gamepad.Daemon";
const DAEMON_PATH: &str = "/com/ubuntu/Gamepad/Daemon";
const DAEMON_IFACE: &str = "com.ubuntu.Gamepad.Daemon1";
/// gamepadd's profile id for the owner (the `player` account), and the
/// one a shell uses when gamepadd can't say which profile it is.
pub const OWNER_PROFILE: &str = "owner";
const DAEMON_MARKER: &str = "pin-in-gamepadd";
/// A PBKDF2 check takes about a quarter of a second; leave room.
const DAEMON_TIMEOUT_MS: i32 = 10_000;

/// One synchronous call to gamepadd's Daemon1. Safe off the main thread
/// (the PIN checks run on a worker thread).
pub(crate) fn daemon_call(method: &str, args: glib::Variant) -> Result<glib::Variant, glib::Error> {
    daemon_connection()?.call_sync(
        Some(DAEMON_BUS_NAME),
        DAEMON_PATH,
        DAEMON_IFACE,
        method,
        Some(&args),
        None,
        gio::DBusCallFlags::NO_AUTO_START,
        DAEMON_TIMEOUT_MS,
        gio::Cancellable::NONE,
    )
}

/// The system bus connection, held for the life of the process. Held on
/// purpose: GIO keeps only a weak reference to its shared bus connection,
/// and gamepadd lets a caller change a PIN only from the same bus name
/// that just gave the current one to CheckPin - a connection dropped and
/// reopened in between would be a different name.
pub(crate) fn daemon_connection() -> Result<gio::DBusConnection, glib::Error> {
    static CONNECTION: std::sync::Mutex<Option<gio::DBusConnection>> = std::sync::Mutex::new(None);
    let mut held = CONNECTION.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(connection) = held.as_ref().filter(|c| !c.is_closed()) {
        return Ok(connection.clone());
    }
    let connection = gio::bus_get_sync(gio::BusType::System, gio::Cancellable::NONE)?;
    *held = Some(connection.clone());
    Ok(connection)
}

/// This account's player profile id, from gamepadd (cached once it has
/// answered). The owner's when gamepadd can't be reached, predates
/// profiles, or this account isn't a player account (a desktop run).
pub fn my_profile() -> String {
    static CACHED: std::sync::Mutex<Option<String>> = std::sync::Mutex::new(None);
    let mut cached = CACHED.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(id) = cached.as_ref() {
        return id.clone();
    }
    match daemon_call("CallerProfile", ().to_variant()).ok().and_then(|reply| reply.get::<(String,)>()) {
        Some((id,)) => {
            let id = if id.is_empty() { OWNER_PROFILE.to_string() } else { id };
            *cached = Some(id.clone());
            id
        }
        None => OWNER_PROFILE.to_string(),
    }
}

/// gamepadd's `(state, wait_secs)` for `profile`, or `None` if it can't
/// be reached or predates the PIN methods.
fn daemon_status(profile: &str) -> Option<(String, u64)> {
    daemon_call("PinStatus", (profile,).to_variant())
        .inspect_err(|error| tracing::debug!(%error, "gamepadd PinStatus unavailable"))
        .ok()?
        .get::<(String, u64)>()
}

fn daemon_error(error: glib::Error) -> std::io::Error {
    std::io::Error::other(error.to_string())
}

/// Moves a PIN kept in this player's own state directory into gamepadd,
/// once. Run at shell start, before the lock screen is first raised.
/// Does nothing when there is no gamepadd with PIN support. A local
/// record gamepadd refuses (damaged) is left in place, so the lock still
/// holds; see this module's doc comment.
pub fn migrate_to_daemon() {
    let store = PinStore::default();
    let profile = my_profile();
    store.migrate_with(|| daemon_status(&profile), |record, lockout| {
        daemon_call("ImportPin", (profile.as_str(), record, lockout).to_variant())
            .map(|_| ())
            .map_err(|error| error.to_string())
    });
}

/// The in-process copy of each store's wrong-attempt count, so a lockout
/// file that can't be written (full or read-only disk) doesn't turn into
/// unlimited guesses.
fn lockout_memory() -> &'static std::sync::Mutex<std::collections::HashMap<PathBuf, Lockout>> {
    static MEMORY: std::sync::OnceLock<std::sync::Mutex<std::collections::HashMap<PathBuf, Lockout>>> =
        std::sync::OnceLock::new();
    MEMORY.get_or_init(Default::default)
}

/// The two files, in one directory. `PinStore::default()` is the real
/// one; tests point it at a temporary directory.
#[derive(Debug, Clone)]
pub struct PinStore {
    dir: PathBuf,
    /// Whether gamepadd may hold the PIN. Only the real store; tests
    /// pointed at a directory stay local.
    daemon: bool,
    /// Another player's profile (the lock screen's picker), held only by
    /// gamepadd. `None`: this account's own.
    profile: Option<String>,
}

impl Default for PinStore {
    fn default() -> Self {
        Self { dir: glib::user_state_dir().join("gamepad-shell"), daemon: true, profile: None }
    }
}

/// Where a call goes - see this module's doc comment.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Route {
    Local,
    Daemon { state: String, wait_secs: u64 },
    DaemonDown,
}

impl PinStore {
    pub fn in_dir(dir: impl Into<PathBuf>) -> Self {
        Self { dir: dir.into(), daemon: false, profile: None }
    }

    /// The PIN of player profile `id`, which only gamepadd holds. For
    /// this account's own profile, the same as `default()`.
    pub fn for_profile(id: &str) -> Self {
        if id == my_profile() {
            return Self::default();
        }
        Self { profile: Some(id.to_string()), ..Self::default() }
    }

    /// The gamepadd profile id this store's PIN belongs to.
    pub fn profile_id(&self) -> String {
        self.profile.clone().unwrap_or_else(my_profile)
    }

    fn marker_path(&self) -> PathBuf {
        self.dir.join(DAEMON_MARKER)
    }

    fn route(&self) -> Route {
        let profile = self.profile_id();
        self.route_with(|| daemon_status(&profile))
    }

    fn route_with(&self, status: impl FnOnce() -> Option<(String, u64)>) -> Route {
        // Another player's PIN is only ever in gamepadd.
        if self.profile.is_some() {
            return match status() {
                Some((state, wait_secs)) => Route::Daemon { state, wait_secs },
                None => Route::DaemonDown,
            };
        }
        // A local PIN file still present always wins: not migrated yet,
        // or too damaged to migrate. Never fall through to "no PIN".
        if !self.daemon || self.pin_path().symlink_metadata().is_ok() {
            return Route::Local;
        }
        match status() {
            Some((state, wait_secs)) => Route::Daemon { state, wait_secs },
            None if self.marker_path().exists() => Route::DaemonDown,
            None => Route::Local,
        }
    }

    fn migrate_with(
        &self,
        status: impl FnOnce() -> Option<(String, u64)>,
        import: impl FnOnce(&str, &str) -> Result<(), String>,
    ) {
        if !self.daemon || status().is_none() {
            return;
        }
        match fs::read_to_string(self.pin_path()) {
            Ok(record) => {
                let lockout = fs::read_to_string(self.lockout_path()).unwrap_or_default();
                if let Err(error) = import(&record, &lockout) {
                    tracing::error!(%error, "could not hand the device PIN to gamepadd; keeping it here");
                    return;
                }
                tracing::info!("device PIN handed over to gamepadd");
                let _ = fs::remove_file(self.lockout_path());
                if let Err(error) = fs::remove_file(self.pin_path()) {
                    tracing::error!(%error, "could not delete the local copy of the device PIN");
                }
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => {
                tracing::error!(%error, "cannot read the device PIN file; keeping it here");
                return;
            }
        }
        if let Err(error) = write_private(&self.marker_path(), "gamepadd holds this device's PIN\n") {
            tracing::warn!(%error, "could not write the pin-in-gamepadd marker");
        }
    }

    pub fn pin_path(&self) -> PathBuf {
        self.dir.join(PIN_FILE)
    }

    pub fn lockout_path(&self) -> PathBuf {
        self.dir.join(LOCKOUT_FILE)
    }

    pub fn state(&self) -> PinState {
        match self.route() {
            Route::Local => self.local_state(),
            Route::Daemon { state, .. } => match state.as_str() {
                "none" => PinState::NotSet,
                "set" => PinState::Held,
                _ => PinState::Damaged,
            },
            Route::DaemonDown => PinState::Unavailable,
        }
    }

    fn local_state(&self) -> PinState {
        let text = match fs::read_to_string(self.pin_path()) {
            Ok(text) => text,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return PinState::NotSet,
            Err(error) => {
                tracing::error!(%error, path = %self.pin_path().display(), "cannot read the device PIN file");
                return PinState::Damaged;
            }
        };
        match PinRecord::parse(&text) {
            Some(record) => PinState::Set(record),
            None => {
                tracing::error!(path = %self.pin_path().display(), "device PIN file is invalid");
                PinState::Damaged
            }
        }
    }

    /// True for a damaged PIN file too: the device stays locked.
    pub fn is_set(&self) -> bool {
        self.state() != PinState::NotSet
    }

    /// Hashes and stores `pin`, replacing any earlier one, and clears the
    /// wrong-attempt count. Slow (it runs the full PBKDF2) - call it off
    /// the main thread.
    pub fn set(&self, pin: &str) -> std::io::Result<()> {
        self.set_with_iterations(pin, DEFAULT_ITERATIONS)
    }

    pub fn set_with_iterations(&self, pin: &str, iterations: u32) -> std::io::Result<()> {
        if !is_valid_pin(pin) {
            return Err(std::io::Error::new(std::io::ErrorKind::InvalidInput, "a PIN is 4-8 digits"));
        }
        match self.route() {
            Route::Local => {}
            Route::Daemon { .. } => {
                // gamepadd allows this with no PIN set yet, or right after
                // this process gave the current one to CheckPin (which
                // Settings > Security always does first).
                daemon_call("SetPin", (self.profile_id().as_str(), pin).to_variant()).map_err(daemon_error)?;
                let _ = write_private(&self.marker_path(), "gamepadd holds this device's PIN\n");
                return Ok(());
            }
            Route::DaemonDown => return Err(std::io::Error::other("gamepadd is not running")),
        }
        let record = PinRecord::new(pin, &random_salt()?, iterations);
        write_private(&self.pin_path(), &record.serialize())?;
        self.clear_lockout();
        Ok(())
    }

    /// Removes the PIN and the wrong-attempt count. Also what
    /// `gamepad-shell --reset-pin` does.
    pub fn remove(&self) -> std::io::Result<()> {
        match self.route() {
            Route::Local => self.remove_local(),
            Route::Daemon { .. } => daemon_call("ClearPin", (self.profile_id().as_str(),).to_variant()).map(|_| ()).map_err(daemon_error),
            Route::DaemonDown => Err(std::io::Error::other("gamepadd is not running")),
        }
    }

    /// Deletes the local files only - `gamepad-shell --reset-pin`.
    pub fn remove_local(&self) -> std::io::Result<()> {
        self.clear_lockout();
        match fs::remove_file(self.pin_path()) {
            Err(error) if error.kind() != std::io::ErrorKind::NotFound => Err(error),
            _ => Ok(()),
        }
    }

    /// The wrong-attempt count: the stricter of the file and this
    /// process's own copy.
    pub fn lockout(&self) -> Lockout {
        let file = fs::read_to_string(self.lockout_path()).map(|text| Lockout::parse(&text)).unwrap_or_default();
        let memory = lockout_memory().lock().unwrap_or_else(|e| e.into_inner()).get(&self.dir).copied();
        memory.map_or(file, |memory| file.stricter(memory))
    }

    /// Seconds before another attempt is accepted, first moving a
    /// deadline a backwards clock jump left in the future (see
    /// `Lockout::rebase`).
    pub fn wait_secs(&self, now: u64) -> u64 {
        match self.route() {
            Route::Local => self.local_wait_secs(now),
            Route::Daemon { wait_secs, .. } => wait_secs,
            Route::DaemonDown => 0,
        }
    }

    fn local_wait_secs(&self, now: u64) -> u64 {
        let mut lockout = self.lockout();
        if lockout.rebase(now) {
            self.save_lockout(&lockout);
        }
        lockout.remaining(now)
    }

    fn save_lockout(&self, lockout: &Lockout) {
        lockout_memory().lock().unwrap_or_else(|e| e.into_inner()).insert(self.dir.clone(), *lockout);
        if let Err(error) = write_private(&self.lockout_path(), &lockout.serialize()) {
            // The in-memory copy keeps the backoff for this run.
            tracing::error!(%error, "cannot persist the failed PIN attempt count");
        }
    }

    fn clear_lockout(&self) {
        lockout_memory().lock().unwrap_or_else(|e| e.into_inner()).remove(&self.dir);
        let _ = fs::remove_file(self.lockout_path());
    }

    #[cfg(test)]
    fn forget_memory(&self) {
        lockout_memory().lock().unwrap().remove(&self.dir);
    }

    /// Checks `pin`, honouring and updating the persisted backoff. Slow
    /// on a real check - call it off the main thread.
    pub fn attempt(&self, pin: &str, now: u64) -> Attempt {
        match self.route() {
            Route::Local => self.local_attempt(pin, now),
            Route::Daemon { .. } => match daemon_call("CheckPin", (self.profile_id().as_str(), pin).to_variant()) {
                Ok(reply) => match reply.get::<(String, u32, u64)>() {
                    Some((result, failures, wait_secs)) => match result.as_str() {
                        "correct" => Attempt::Correct,
                        "wrong" => Attempt::Wrong { failures, wait_secs },
                        "too-soon" => Attempt::TooSoon { wait_secs },
                        "no-pin" => Attempt::NoPin,
                        _ => Attempt::Damaged,
                    },
                    None => Attempt::Unavailable,
                },
                Err(error) => {
                    tracing::warn!(%error, "gamepadd CheckPin failed");
                    Attempt::Unavailable
                }
            },
            Route::DaemonDown => Attempt::Unavailable,
        }
    }

    fn local_attempt(&self, pin: &str, now: u64) -> Attempt {
        let record = match self.local_state() {
            PinState::Set(record) => record,
            PinState::NotSet => return Attempt::NoPin,
            _ => return Attempt::Damaged,
        };
        let wait_secs = self.local_wait_secs(now);
        let mut lockout = self.lockout();
        if wait_secs > 0 {
            return Attempt::TooSoon { wait_secs };
        }
        if record.verify(pin) {
            if lockout != Lockout::default() {
                self.clear_lockout();
            }
            Attempt::Correct
        } else {
            lockout.record_failure(now);
            self.save_lockout(&lockout);
            Attempt::Wrong { failures: lockout.failures, wait_secs: lockout.remaining(now) }
        }
    }

    /// A plain yes/no check with no backoff bookkeeping - for Settings,
    /// where the device is already unlocked and the current PIN is only
    /// confirming intent. Still slow.
    /// Checks against the local record only, with no backoff (tests).
    pub fn verify(&self, pin: &str) -> bool {
        matches!(self.local_state(), PinState::Set(record) if record.verify(pin))
    }
}

/// Writes `contents` to `path` as a fresh 0600 file (via a same-directory
/// temporary and a rename, so a crash never leaves half a hash behind).
fn write_private(path: &Path, contents: &str) -> std::io::Result<()> {
    let dir = path.parent().expect("store paths have a parent");
    fs::create_dir_all(dir)?;
    let tmp = path.with_extension("tmp");
    let _ = fs::remove_file(&tmp);
    let mut file = fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(&tmp)?;
    file.set_permissions(fs::Permissions::from_mode(0o600))?;
    file.write_all(contents.as_bytes())?;
    file.sync_all()?;
    fs::rename(&tmp, path)
}

/// Runs `work` on a worker thread and hands its result to `done` back on
/// the GTK main loop - PBKDF2 at DEFAULT_ITERATIONS would otherwise
/// freeze the UI for a noticeable moment.
pub fn run_in_background<T: Send + 'static>(work: impl FnOnce() -> T + Send + 'static, done: impl FnOnce(T) + 'static) {
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let _ = tx.send(work());
    });
    let mut done = Some(done);
    glib::source::timeout_add_local(crate::CHANNEL_POLL, move || match rx.try_recv() {
        Ok(result) => {
            if let Some(done) = done.take() {
                done(result);
            }
            glib::ControlFlow::Break
        }
        Err(std::sync::mpsc::TryRecvError::Empty) => glib::ControlFlow::Continue,
        Err(std::sync::mpsc::TryRecvError::Disconnected) => glib::ControlFlow::Break,
    });
}

// -------------------------------------------------------- PIN entry flow

/// The "choose a PIN, then type it again" exchange, shared by first-boot
/// setup and Settings > Security.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SetupStage {
    Enter,
    Confirm { first: String },
    Done { pin: String },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SetupError {
    /// Fewer than MIN_DIGITS (or not only digits).
    TooShort,
    /// The confirmation did not match; the flow is back at Enter.
    Mismatch,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PinSetupFlow {
    stage: SetupStage,
}

impl Default for PinSetupFlow {
    fn default() -> Self {
        Self { stage: SetupStage::Enter }
    }
}

impl PinSetupFlow {
    pub fn stage(&self) -> &SetupStage {
        &self.stage
    }

    pub fn reset(&mut self) {
        self.stage = SetupStage::Enter;
    }

    /// Feeds the digits the player just submitted.
    pub fn submit(&mut self, entry: &str) -> Result<&SetupStage, SetupError> {
        match &self.stage {
            SetupStage::Enter => {
                if !is_valid_pin(entry) {
                    return Err(SetupError::TooShort);
                }
                self.stage = SetupStage::Confirm { first: entry.to_owned() };
            }
            SetupStage::Confirm { first } => {
                if first != entry {
                    self.stage = SetupStage::Enter;
                    return Err(SetupError::Mismatch);
                }
                self.stage = SetupStage::Done { pin: entry.to_owned() };
            }
            SetupStage::Done { .. } => {}
        }
        Ok(&self.stage)
    }

    /// Steps back from Confirm to Enter; `false` if already at the start.
    pub fn back(&mut self) -> bool {
        match self.stage {
            SetupStage::Enter => false,
            _ => {
                self.stage = SetupStage::Enter;
                true
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // RFC 7914 section 11 / widely published PBKDF2-HMAC-SHA256 vectors.
    #[test]
    fn pbkdf2_known_vectors() {
        assert_eq!(
            to_hex(&pbkdf2_sha256(b"password", b"salt", 1, 32)),
            "120fb6cffcf8b32c43e7225256c4f837a86548c92ccc35480805987cb70be17b"
        );
        assert_eq!(
            to_hex(&pbkdf2_sha256(b"password", b"salt", 2, 32)),
            "ae4d0c95af6b46d32d0adff928f06dd02a303f8ef3c251dfd6e2d85a95474c43"
        );
        assert_eq!(
            to_hex(&pbkdf2_sha256(b"password", b"salt", 4096, 32)),
            "c5e478d59288c841aa530db6845c4c8d962893a001ce4e11a4963873aa98134a"
        );
        assert_eq!(
            to_hex(&pbkdf2_sha256(b"passwd", b"salt", 1, 64)),
            "55ac046e56e3089fec1691c22544b605f94185216dde0465e68b9d57c20dacbc\
             49ca9cccf179b645991664b39d77ef317c71b845b1e30bd509112041d3a19783"
        );
        assert_eq!(
            to_hex(&pbkdf2_sha256(b"passwordPASSWORDpassword", b"saltSALTsaltSALTsaltSALTsaltSALTsalt", 4096, 40)),
            "348c89dbcbd32b2f32d814b8116e84cf2b17347ebc1800181c4e2a1fb8dd53e1c635518c7dac47e9"
        );
    }

    #[test]
    fn hmac_long_key_is_hashed_first() {
        // RFC 4231 test case 6: 131-byte key.
        let key = [0xaau8; 131];
        let mac = HmacSha256::new(&key).mac(&[b"Test Using Larger Than Block-Size Key - Hash Key First"]);
        assert_eq!(to_hex(&mac), "60e431591ee0b67f0d8a26aacbf5b77f8e0bc6213728c5140546040f0ee37f54");
    }

    #[test]
    fn pin_validity() {
        assert!(is_valid_pin("1234"));
        assert!(!is_valid_pin("12345"));
        assert!(!is_valid_pin("123"));
        assert!(!is_valid_pin("12a4"));
        assert!(!is_valid_pin("１２３４"));
    }

    #[test]
    fn constant_time_eq_basics() {
        assert!(constant_time_eq(b"abc", b"abc"));
        assert!(!constant_time_eq(b"abc", b"abd"));
        assert!(!constant_time_eq(b"abc", b"abcd"));
    }

    #[test]
    fn record_round_trip_and_verify() {
        let record = PinRecord::new("2468", b"0123456789abcdef", 10);
        let parsed = PinRecord::parse(&record.serialize()).expect("parses");
        assert_eq!(parsed, record);
        assert!(parsed.verify("2468"));
        assert!(!parsed.verify("2469"));
        assert!(!parsed.serialize().contains("2468"));
    }

    #[test]
    fn record_rejects_garbage() {
        assert!(PinRecord::parse("").is_none());
        assert!(PinRecord::parse("version=2\nalgorithm=pbkdf2-sha256\niterations=1\nsalt=00\nhash=00\n").is_none());
        assert!(PinRecord::parse("version=1\nalgorithm=md5\niterations=1\nsalt=00\nhash=00\n").is_none());
        assert!(PinRecord::parse("version=1\nalgorithm=pbkdf2-sha256\niterations=0\nsalt=00\nhash=00\n").is_none());
        assert!(PinRecord::parse("version=1\nalgorithm=pbkdf2-sha256\niterations=1\nsalt=zz\nhash=00\n").is_none());
        let good = PinRecord::new("2468", b"0123456789abcdef", 10).serialize();
        assert!(PinRecord::parse(&good).is_some());
        // One-byte salt/hash, a truncated hash, an absurd iteration count.
        assert!(PinRecord::parse("version=1\nalgorithm=pbkdf2-sha256\niterations=1\nsalt=00\nhash=00\n").is_none());
        let short_hash = good.lines().map(|l| if l.starts_with("hash=") { &l[..l.len() - 2] } else { l }).collect::<Vec<_>>().join("\n");
        assert!(PinRecord::parse(&short_hash).is_none());
        assert!(PinRecord::parse(&good.replace("iterations=10", "iterations=4000000000")).is_none());
    }

    #[test]
    fn backoff_schedule() {
        assert_eq!(backoff_secs(0), 0);
        assert_eq!(backoff_secs(4), 0);
        assert_eq!(backoff_secs(FREE_ATTEMPTS), 0);
        assert_eq!(backoff_secs(6), 30);
        assert_eq!(backoff_secs(7), 60);
        assert_eq!(backoff_secs(8), 120);
        assert_eq!(backoff_secs(12), 1920);
        assert_eq!(backoff_secs(13), 3600);
        assert_eq!(backoff_secs(u32::MAX), 3600);
    }

    #[test]
    fn lockout_counts_and_caps_clock_skew() {
        let mut lockout = Lockout::default();
        for _ in 0..FREE_ATTEMPTS {
            lockout.record_failure(100_000);
        }
        assert_eq!(lockout.remaining(100_000), 0);
        lockout.record_failure(100_000);
        assert_eq!(lockout.remaining(100_000), 30);
        assert_eq!(lockout.remaining(100_020), 10);
        assert_eq!(lockout.remaining(100_030), 0);
        // The clock went backwards a day: still only the 30 s.
        assert_eq!(lockout.remaining(100_000 - 86_400), 30);
        assert_eq!(Lockout::parse(&lockout.serialize()), lockout);
    }

    fn temp_store(name: &str) -> PinStore {
        let dir = std::env::temp_dir().join(format!("gp-pin-test-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        PinStore::in_dir(dir)
    }

    #[test]
    fn store_set_attempt_remove() {
        let store = temp_store("basic");
        assert!(!store.is_set());
        assert_eq!(store.attempt("1234", 0), Attempt::NoPin);
        store.set_with_iterations("1234", 5).expect("stores");
        assert!(store.is_set());
        let mode = fs::metadata(store.pin_path()).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
        assert!(!fs::read_to_string(store.pin_path()).unwrap().contains("1234"));
        assert_eq!(store.attempt("1234", 100), Attempt::Correct);
        assert!(store.verify("1234"));
        assert!(!store.verify("4321"));
        store.remove().expect("removes");
        assert!(!store.is_set());
        let _ = fs::remove_dir_all(store.dir);
    }

    #[test]
    fn store_backoff_persists_and_resets_on_success() {
        let store = temp_store("backoff");
        store.set_with_iterations("1234", 5).unwrap();
        for n in 1..=FREE_ATTEMPTS {
            assert_eq!(store.attempt("0000", 100), Attempt::Wrong { failures: n, wait_secs: 0 });
        }
        assert_eq!(store.attempt("0000", 100), Attempt::Wrong { failures: FREE_ATTEMPTS + 1, wait_secs: 30 });
        // Even the right PIN is refused until the wait is over - and a
        // fresh PinStore (a restarted shell) sees the same.
        let restarted = PinStore::in_dir(store.dir.clone());
        restarted.forget_memory();
        assert_eq!(restarted.attempt("1234", 110), Attempt::TooSoon { wait_secs: 20 });
        assert_eq!(restarted.attempt("1234", 130), Attempt::Correct);
        assert_eq!(restarted.lockout(), Lockout::default());
        let mode = fs::metadata(store.pin_path()).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
        let _ = fs::remove_dir_all(store.dir);
    }

    #[test]
    fn store_fails_closed_on_damaged_pin_file() {
        let store = temp_store("damaged");
        store.set_with_iterations("1234", 5).unwrap();
        fs::write(store.pin_path(), "version=1\nalgorithm=pbkdf2-sha256\niterations=5\nsalt=00\nhash=00\n").unwrap();
        assert_eq!(store.state(), PinState::Damaged);
        assert!(store.is_set());
        assert_eq!(store.attempt("1234", 100), Attempt::Damaged);
        assert!(!store.verify("1234"));
        // Unreadable (here: a directory in its place) is damaged too, not "no PIN".
        fs::remove_file(store.pin_path()).unwrap();
        fs::create_dir(store.pin_path()).unwrap();
        assert_eq!(store.state(), PinState::Damaged);
        assert_eq!(store.attempt("1234", 100), Attempt::Damaged);
        let _ = fs::remove_dir_all(store.dir);
    }

    #[test]
    fn store_keeps_backoff_when_lockout_file_cannot_be_written() {
        let store = temp_store("unwritable");
        store.set_with_iterations("1234", 5).unwrap();
        // A directory where the lockout file goes: every write fails.
        fs::create_dir_all(store.lockout_path()).unwrap();
        for n in 1..=FREE_ATTEMPTS {
            assert_eq!(store.attempt("0000", 100), Attempt::Wrong { failures: n, wait_secs: 0 });
        }
        assert_eq!(store.attempt("0000", 100), Attempt::Wrong { failures: FREE_ATTEMPTS + 1, wait_secs: 30 });
        assert_eq!(store.attempt("1234", 110), Attempt::TooSoon { wait_secs: 20 });
        store.forget_memory();
        let _ = fs::remove_dir_all(store.dir);
    }

    #[test]
    fn store_wait_counts_down_after_clock_jumps_back() {
        let store = temp_store("clock");
        store.set_with_iterations("1234", 5).unwrap();
        for _ in 0..=FREE_ATTEMPTS {
            store.attempt("0000", 100_000);
        }
        assert_eq!(store.wait_secs(100_000), 30);
        // The clock jumps back about a day: the wait restarts from there
        // and then counts down, rather than sitting at 30 s.
        assert_eq!(store.wait_secs(13_600), 30);
        assert_eq!(store.wait_secs(13_620), 10);
        assert_eq!(store.attempt("1234", 13_630), Attempt::Correct);
        let _ = fs::remove_dir_all(store.dir);
    }

    #[test]
    fn store_rejects_invalid_pin() {
        let store = temp_store("invalid");
        assert!(store.set_with_iterations("12", 5).is_err());
        assert!(!store.is_set());
    }

    fn daemon_store(name: &str) -> PinStore {
        PinStore { daemon: true, ..temp_store(name) }
    }

    fn up() -> Option<(String, u64)> {
        Some(("set".into(), 7))
    }

    fn down() -> Option<(String, u64)> {
        None
    }

    #[test]
    fn route_prefers_a_local_pin_file() {
        let store = daemon_store("route-local");
        store.set_with_iterations("1234", 5).unwrap_or_else(|_| {
            // No gamepadd in the test environment: this lands locally.
            panic!("local set failed")
        });
        // Not migrated (or too damaged to migrate): stays local even
        // with gamepadd up, so the lock never silently disappears.
        assert_eq!(store.route_with(up), Route::Local);
        fs::write(store.pin_path(), "garbage").unwrap();
        assert_eq!(store.route_with(up), Route::Local);
        assert_eq!(store.local_state(), PinState::Damaged);
        let _ = fs::remove_dir_all(&store.dir);
    }

    #[test]
    fn route_fails_closed_once_gamepadd_holds_the_pin() {
        let store = daemon_store("route-marker");
        // Never handed over, gamepadd absent: a desktop run, local store.
        assert_eq!(store.route_with(down), Route::Local);
        assert_eq!(store.route_with(up), Route::Daemon { state: "set".into(), wait_secs: 7 });
        write_private(&store.marker_path(), "x").unwrap();
        // Handed over, gamepadd absent (early boot, crash): locked.
        assert_eq!(store.route_with(down), Route::DaemonDown);
        // Test stores never go to gamepadd at all.
        assert_eq!(PinStore::in_dir(store.dir.clone()).route_with(up), Route::Local);
        let _ = fs::remove_dir_all(&store.dir);
    }

    #[test]
    fn migration_hands_over_record_and_lockout_then_deletes_them() {
        let store = daemon_store("migrate");
        store.set_with_iterations("1234", 5).unwrap();
        store.attempt("0000", 100);
        store.forget_memory();
        let record = fs::read_to_string(store.pin_path()).unwrap();
        let sent = std::cell::RefCell::new(None);
        store.migrate_with(up, |r, l| {
            *sent.borrow_mut() = Some((r.to_string(), l.to_string()));
            Ok(())
        });
        let (sent_record, sent_lockout) = sent.into_inner().expect("imported");
        assert_eq!(sent_record, record);
        assert!(sent_lockout.contains("failures=1"));
        assert!(!store.pin_path().exists());
        assert!(!store.lockout_path().exists());
        assert!(store.marker_path().exists());
        let _ = fs::remove_dir_all(&store.dir);
    }

    #[test]
    fn migration_keeps_local_pin_when_gamepadd_refuses_or_is_absent() {
        let store = daemon_store("migrate-refused");
        store.set_with_iterations("1234", 5).unwrap();
        store.migrate_with(up, |_, _| Err("not a valid PIN record".into()));
        assert!(store.pin_path().exists());
        assert!(!store.marker_path().exists());
        store.migrate_with(down, |_, _| panic!("must not import without gamepadd"));
        assert!(store.pin_path().exists());
        let _ = fs::remove_dir_all(&store.dir);
    }

    #[test]
    fn migration_with_no_local_pin_just_marks() {
        let store = daemon_store("migrate-empty");
        store.migrate_with(up, |_, _| panic!("nothing to import"));
        assert!(store.marker_path().exists());
        let _ = fs::remove_dir_all(&store.dir);
    }

    #[test]
    fn setup_flow() {
        let mut flow = PinSetupFlow::default();
        assert_eq!(flow.submit("12"), Err(SetupError::TooShort));
        assert_eq!(flow.stage(), &SetupStage::Enter);
        assert_eq!(flow.submit("1234").cloned(), Ok(SetupStage::Confirm { first: "1234".into() }));
        assert_eq!(flow.submit("1235"), Err(SetupError::Mismatch));
        assert_eq!(flow.stage(), &SetupStage::Enter);
        flow.submit("9876").unwrap();
        assert!(flow.back());
        assert!(!flow.back());
        flow.submit("9876").unwrap();
        assert_eq!(flow.submit("9876").cloned(), Ok(SetupStage::Done { pin: "9876".into() }));
    }

    /// Against a real gamepadd with an empty PIN store, on whatever
    /// DBUS_SYSTEM_BUS_ADDRESS points at: `cargo test -p gamepad-shell
    /// daemon_round_trip -- --ignored`. Migrates a local PIN, checks it,
    /// changes it, removes it.
    #[test]
    #[ignore]
    fn daemon_round_trip() {
        let store = daemon_store("daemon");
        assert!(daemon_status(OWNER_PROFILE).is_some(), "no gamepadd with PIN support on the system bus");
        // An old local PIN gets handed over and checked by gamepadd.
        store.set_with_iterations("1234", 5).unwrap();
        store.migrate_with(|| daemon_status(OWNER_PROFILE), |record, lockout| {
            daemon_call("ImportPin", (OWNER_PROFILE, record, lockout).to_variant()).map(|_| ()).map_err(|e| e.to_string())
        });
        assert!(!store.pin_path().exists());
        assert_eq!(store.state(), PinState::Held);
        assert_eq!(store.attempt("0000", now_secs()), Attempt::Wrong { failures: 1, wait_secs: 0 });
        // Changing needs the current PIN first.
        assert!(store.set("5678").is_err());
        assert_eq!(store.attempt("1234", now_secs()), Attempt::Correct);
        store.set("5678").unwrap();
        assert_eq!(store.attempt("5678", now_secs()), Attempt::Correct);
        store.remove().unwrap();
        assert_eq!(store.state(), PinState::NotSet);
        let _ = fs::remove_dir_all(&store.dir);
    }

    /// Not a correctness test - prints how long DEFAULT_ITERATIONS takes
    /// here (`cargo test -p gamepad-shell pbkdf2_timing -- --ignored
    /// --nocapture`).
    #[test]
    #[ignore]
    fn pbkdf2_timing() {
        let start = std::time::Instant::now();
        pbkdf2_sha256(b"1234", b"0123456789abcdef", DEFAULT_ITERATIONS, 32);
        eprintln!("{DEFAULT_ITERATIONS} iterations: {:?}", start.elapsed());
    }
}
