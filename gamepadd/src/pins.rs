// Gamepad Shell - gamepadd: player PIN storage, checking and backoff
//
// The PINs that unlock the device used to live in the player's own snap
// state (shell/src/device_pin.rs, `$XDG_STATE_HOME/gamepad-shell/
// device-pin`). With player profiles every player is a separate Linux
// account, so one player's shell cannot read another player's 0600 file,
// and a player could reset their own wrong-guess counter by deleting a
// file in their own home. So the PINs move here, into this root daemon,
// one record per profile under `$SNAP_COMMON/pins/` (`/var/lib/gamepadd/
// pins/` outside the snap), and the shell only ever asks over D-Bus
// whether a PIN is right (see api.rs's PIN methods and the player
// profiles plan).
//
// The record and lockout formats are byte-for-byte the ones
// device_pin.rs writes - PBKDF2-HMAC-SHA256, a 16-byte random salt, the
// iteration count stored with the hash - so the shell can hand an
// existing record over unchanged (`import`) and nobody has to choose
// their PIN again. Same backoff too: 5 free wrong guesses, then 30 s
// doubling up to an hour, kept on disk so a restart does not reset it.
//
// gamepadd has no GLib and no crypto crate is vendored (the build is
// offline, from ../vendor), so SHA-256 itself is implemented here
// (FIPS 180-4), with HMAC (RFC 2104) and PBKDF2 (RFC 8018) over it. The
// tests check all three against published vectors, and check that a
// record written by device_pin.rs's own test vectors verifies here.
//
// Copyright (C) 2026 Canonical Ltd.
// SPDX-License-Identifier: GPL-3.0-or-later

use std::fs;
use std::io::{Read, Write};
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

pub const MIN_DIGITS: usize = 4;
pub const MAX_DIGITS: usize = 8;

/// PBKDF2 rounds for newly set PINs. Matches device_pin.rs.
pub const DEFAULT_ITERATIONS: u32 = 400_000;

pub const FREE_ATTEMPTS: u32 = 5;
const BASE_BACKOFF_SECS: u64 = 30;
const MAX_BACKOFF_SECS: u64 = 60 * 60;

const MAX_ITERATIONS: u32 = 10_000_000;
const SALT_LEN: usize = 16;
const HASH_LEN: usize = 32;
const FORMAT_VERSION: &str = "1";
const ALGORITHM: &str = "pbkdf2-sha256";

/// The one profile that exists before player profiles land: the device
/// owner, i.e. today's single `player` account.
pub const OWNER_PROFILE: &str = "owner";

pub fn is_valid_pin(pin: &str) -> bool {
    (MIN_DIGITS..=MAX_DIGITS).contains(&pin.len()) && pin.bytes().all(|b| b.is_ascii_digit())
}

/// Profile ids become file names, so only a short, plain slug is
/// accepted - no `/`, no `..`, nothing hidden.
pub fn is_valid_profile(profile: &str) -> bool {
    (1..=32).contains(&profile.len())
        && profile.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        && !profile.starts_with('-')
}

// ----------------------------------------------------------------------
// SHA-256 (FIPS 180-4), HMAC-SHA256 (RFC 2104), PBKDF2 (RFC 8018)

const SHA256_BLOCK: usize = 64;

const K: [u32; 64] = [
    0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4, 0xab1c5ed5, 0xd807aa98, 0x12835b01,
    0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe, 0x9bdc06a7, 0xc19bf174, 0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc,
    0x2de92c6f, 0x4a7484aa, 0x5cb0a9dc, 0x76f988da, 0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7, 0xc6e00bf3, 0xd5a79147,
    0x06ca6351, 0x14292967, 0x27b70a85, 0x2e1b2138, 0x4d2c6dfc, 0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85,
    0xa2bfe8a1, 0xa81a664b, 0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070, 0x19a4c116, 0x1e376c08,
    0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3, 0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208,
    0x90befffa, 0xa4506ceb, 0xbef9a3f7, 0xc67178f2,
];

const H0: [u32; 8] = [0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab, 0x5be0cd19];

#[derive(Clone)]
struct Sha256 {
    state: [u32; 8],
    buffer: [u8; SHA256_BLOCK],
    buffered: usize,
    length: u64,
}

impl Sha256 {
    fn new() -> Self {
        Self { state: H0, buffer: [0; SHA256_BLOCK], buffered: 0, length: 0 }
    }

    fn compress(state: &mut [u32; 8], block: &[u8]) {
        let mut w = [0u32; 64];
        for (i, word) in block.chunks_exact(4).enumerate() {
            w[i] = u32::from_be_bytes([word[0], word[1], word[2], word[3]]);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16].wrapping_add(s0).wrapping_add(w[i - 7]).wrapping_add(s1);
        }
        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut h] = *state;
        for i in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ (!e & g);
            let t1 = h.wrapping_add(s1).wrapping_add(ch).wrapping_add(K[i]).wrapping_add(w[i]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let t2 = s0.wrapping_add(maj);
            h = g;
            g = f;
            f = e;
            e = d.wrapping_add(t1);
            d = c;
            c = b;
            b = a;
            a = t1.wrapping_add(t2);
        }
        for (s, v) in state.iter_mut().zip([a, b, c, d, e, f, g, h]) {
            *s = s.wrapping_add(v);
        }
    }

    fn update(&mut self, mut data: &[u8]) {
        self.length = self.length.wrapping_add(data.len() as u64);
        if self.buffered > 0 {
            let take = (SHA256_BLOCK - self.buffered).min(data.len());
            self.buffer[self.buffered..self.buffered + take].copy_from_slice(&data[..take]);
            self.buffered += take;
            data = &data[take..];
            if self.buffered < SHA256_BLOCK {
                return;
            }
            let block = self.buffer;
            Self::compress(&mut self.state, &block);
            self.buffered = 0;
        }
        let mut blocks = data.chunks_exact(SHA256_BLOCK);
        for block in &mut blocks {
            Self::compress(&mut self.state, block);
        }
        let rest = blocks.remainder();
        self.buffer[..rest.len()].copy_from_slice(rest);
        self.buffered = rest.len();
    }

    fn finish(mut self) -> [u8; 32] {
        let bits = self.length.wrapping_mul(8);
        self.update(&[0x80]);
        while self.buffered != 56 {
            self.update(&[0]);
        }
        self.update(&bits.to_be_bytes());
        let mut out = [0u8; 32];
        for (chunk, word) in out.chunks_exact_mut(4).zip(self.state) {
            chunk.copy_from_slice(&word.to_be_bytes());
        }
        out
    }
}

fn sha256(data: &[u8]) -> [u8; 32] {
    let mut hasher = Sha256::new();
    hasher.update(data);
    hasher.finish()
}

struct HmacSha256 {
    inner: Sha256,
    outer: Sha256,
}

impl HmacSha256 {
    fn new(key: &[u8]) -> Self {
        let mut block = [0u8; SHA256_BLOCK];
        if key.len() > SHA256_BLOCK {
            block[..32].copy_from_slice(&sha256(key));
        } else {
            block[..key.len()].copy_from_slice(key);
        }
        let mut inner = Sha256::new();
        inner.update(&block.map(|b| b ^ 0x36));
        let mut outer = Sha256::new();
        outer.update(&block.map(|b| b ^ 0x5c));
        Self { inner, outer }
    }

    fn mac(&self, parts: &[&[u8]]) -> [u8; 32] {
        let mut inner = self.inner.clone();
        for part in parts {
            inner.update(part);
        }
        let mut outer = self.outer.clone();
        outer.update(&inner.finish());
        outer.finish()
    }
}

pub fn pbkdf2_sha256(password: &[u8], salt: &[u8], iterations: u32, out_len: usize) -> Vec<u8> {
    let prf = HmacSha256::new(password);
    let mut out = Vec::with_capacity(out_len);
    let mut block_index: u32 = 1;
    while out.len() < out_len {
        let mut u = prf.mac(&[salt, &block_index.to_be_bytes()]);
        let mut t = u;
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

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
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
    (0..text.len()).step_by(2).map(|i| u8::from_str_radix(text.get(i..i + 2)?, 16).ok()).collect()
}

fn random_salt() -> std::io::Result<[u8; SALT_LEN]> {
    let mut salt = [0u8; SALT_LEN];
    fs::File::open("/dev/urandom")?.read_exact(&mut salt)?;
    Ok(salt)
}

// ----------------------------------------------------------------------
// Records

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PinRecord {
    pub iterations: u32,
    pub salt: Vec<u8>,
    pub hash: Vec<u8>,
}

impl PinRecord {
    pub fn new(pin: &str, salt: &[u8], iterations: u32) -> Self {
        Self { iterations, salt: salt.to_vec(), hash: pbkdf2_sha256(pin.as_bytes(), salt, iterations, HASH_LEN) }
    }

    pub fn verify(&self, pin: &str) -> bool {
        let candidate = pbkdf2_sha256(pin.as_bytes(), &self.salt, self.iterations, self.hash.len());
        constant_time_eq(&candidate, &self.hash)
    }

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
    pub locked_until: u64,
}

impl Lockout {
    fn record_failure(&mut self, now: u64) {
        self.failures = self.failures.saturating_add(1);
        let wait = backoff_secs(self.failures);
        self.locked_until = if wait > 0 { now + wait } else { 0 };
    }

    /// Never longer than the backoff for the current count, so a clock
    /// set backwards cannot stretch the wait.
    fn remaining(&self, now: u64) -> u64 {
        self.locked_until.saturating_sub(now).min(backoff_secs(self.failures))
    }

    fn rebase(&mut self, now: u64) -> bool {
        let cap = backoff_secs(self.failures);
        if self.locked_until > now.saturating_add(cap) {
            self.locked_until = if cap > 0 { now + cap } else { 0 };
            return true;
        }
        false
    }

    fn serialize(&self) -> String {
        format!("failures={}\nlocked_until={}\n", self.failures, self.locked_until)
    }

    fn parse(text: &str) -> Self {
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

    fn stricter(self, other: Self) -> Self {
        if (other.failures, other.locked_until) > (self.failures, self.locked_until) { other } else { self }
    }
}

pub fn now_secs() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Attempt {
    Correct,
    Wrong { failures: u32, wait_secs: u64 },
    TooSoon { wait_secs: u64 },
    NoPin,
    Damaged,
}

impl Attempt {
    /// `(result, failures, wait_secs)` as CheckPin returns it.
    pub fn to_wire(self) -> (String, u32, u64) {
        let (name, failures, wait) = match self {
            Attempt::Correct => ("correct", 0, 0),
            Attempt::Wrong { failures, wait_secs } => ("wrong", failures, wait_secs),
            Attempt::TooSoon { wait_secs } => ("too-soon", 0, wait_secs),
            Attempt::NoPin => ("no-pin", 0, 0),
            Attempt::Damaged => ("damaged", 0, 0),
        };
        (name.to_string(), failures, wait)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PinState {
    NotSet,
    Set(PinRecord),
    Damaged,
}

impl PinState {
    pub fn name(&self) -> &'static str {
        match self {
            PinState::NotSet => "none",
            PinState::Set(_) => "set",
            PinState::Damaged => "damaged",
        }
    }
}

#[derive(Debug)]
pub enum ImportError {
    /// The profile already has a PIN here; the caller's copy is stale.
    AlreadySet,
    Invalid,
    Io(std::io::Error),
}

/// Where every profile's PIN and lockout live.
#[derive(Debug, Clone)]
pub struct PinStore {
    dir: PathBuf,
    /// The counters as this process last saw them, so a lockout file that
    /// cannot be written still holds until gamepadd restarts.
    memory: std::sync::Arc<std::sync::Mutex<std::collections::HashMap<String, Lockout>>>,
}

impl PinStore {
    /// `$GAMEPADD_STATE_DIR/pins`, else `$SNAP_COMMON/pins`, else
    /// `/var/lib/gamepadd/pins`.
    pub fn system() -> Self {
        let base = std::env::var_os("GAMEPADD_STATE_DIR")
            .or_else(|| std::env::var_os("SNAP_COMMON"))
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("/var/lib/gamepadd"));
        Self::in_dir(base.join("pins"))
    }

    pub fn in_dir(dir: impl Into<PathBuf>) -> Self {
        Self { dir: dir.into(), memory: Default::default() }
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    fn pin_path(&self, profile: &str) -> PathBuf {
        self.dir.join(profile)
    }

    fn lockout_path(&self, profile: &str) -> PathBuf {
        self.dir.join(format!("{profile}.lockout"))
    }

    pub fn state(&self, profile: &str) -> PinState {
        let path = self.pin_path(profile);
        let text = match fs::read_to_string(&path) {
            Ok(text) => text,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return PinState::NotSet,
            Err(error) => {
                tracing::error!(%error, path = %path.display(), "cannot read PIN record");
                return PinState::Damaged;
            }
        };
        match PinRecord::parse(&text) {
            Some(record) => PinState::Set(record),
            None => {
                tracing::error!(path = %path.display(), "PIN record is invalid");
                PinState::Damaged
            }
        }
    }

    pub fn set(&self, profile: &str, pin: &str) -> std::io::Result<()> {
        self.set_with_iterations(profile, pin, DEFAULT_ITERATIONS)
    }

    pub fn set_with_iterations(&self, profile: &str, pin: &str, iterations: u32) -> std::io::Result<()> {
        if !is_valid_pin(pin) {
            return Err(std::io::Error::new(std::io::ErrorKind::InvalidInput, "a PIN is 4-8 digits"));
        }
        let record = PinRecord::new(pin, &random_salt()?, iterations);
        write_private(&self.pin_path(profile), &record.serialize())?;
        self.clear_lockout(profile);
        Ok(())
    }

    /// Takes over a record (and its wrong-guess count) written by the
    /// shell's old per-user store. Only into an empty slot: an existing
    /// PIN here always wins over whatever the caller sends.
    pub fn import(&self, profile: &str, record: &str, lockout: &str) -> Result<(), ImportError> {
        match self.state(profile) {
            PinState::NotSet => {}
            _ => return Err(ImportError::AlreadySet),
        }
        let record = PinRecord::parse(record).ok_or(ImportError::Invalid)?;
        write_private(&self.pin_path(profile), &record.serialize()).map_err(ImportError::Io)?;
        let lockout = Lockout::parse(lockout);
        if lockout != Lockout::default() {
            self.save_lockout(profile, &lockout);
        } else {
            self.clear_lockout(profile);
        }
        Ok(())
    }

    pub fn remove(&self, profile: &str) -> std::io::Result<()> {
        self.clear_lockout(profile);
        match fs::remove_file(self.pin_path(profile)) {
            Err(error) if error.kind() != std::io::ErrorKind::NotFound => Err(error),
            _ => Ok(()),
        }
    }

    fn lockout(&self, profile: &str) -> Lockout {
        let file = fs::read_to_string(self.lockout_path(profile)).map(|t| Lockout::parse(&t)).unwrap_or_default();
        let memory = self.memory.lock().unwrap_or_else(|e| e.into_inner()).get(profile).copied();
        memory.map_or(file, |memory| file.stricter(memory))
    }

    pub fn wait_secs(&self, profile: &str, now: u64) -> u64 {
        let mut lockout = self.lockout(profile);
        if lockout.rebase(now) {
            self.save_lockout(profile, &lockout);
        }
        lockout.remaining(now)
    }

    fn save_lockout(&self, profile: &str, lockout: &Lockout) {
        self.memory.lock().unwrap_or_else(|e| e.into_inner()).insert(profile.to_string(), *lockout);
        if let Err(error) = write_private(&self.lockout_path(profile), &lockout.serialize()) {
            tracing::error!(%error, profile, "cannot persist the failed PIN attempt count");
        }
    }

    fn clear_lockout(&self, profile: &str) {
        self.memory.lock().unwrap_or_else(|e| e.into_inner()).remove(profile);
        let _ = fs::remove_file(self.lockout_path(profile));
    }

    /// One guess, counted against the backoff.
    pub fn attempt(&self, profile: &str, pin: &str, now: u64) -> Attempt {
        let record = match self.state(profile) {
            PinState::Set(record) => record,
            PinState::NotSet => return Attempt::NoPin,
            PinState::Damaged => return Attempt::Damaged,
        };
        let wait_secs = self.wait_secs(profile, now);
        if wait_secs > 0 {
            return Attempt::TooSoon { wait_secs };
        }
        let mut lockout = self.lockout(profile);
        if record.verify(pin) {
            if lockout != Lockout::default() {
                self.clear_lockout(profile);
            }
            Attempt::Correct
        } else {
            lockout.record_failure(now);
            self.save_lockout(profile, &lockout);
            Attempt::Wrong { failures: lockout.failures, wait_secs: lockout.remaining(now) }
        }
    }
}

fn write_private(path: &Path, contents: &str) -> std::io::Result<()> {
    let dir = path.parent().expect("store paths have a parent");
    fs::create_dir_all(dir)?;
    fs::set_permissions(dir, fs::Permissions::from_mode(0o700))?;
    let tmp = path.with_extension("tmp");
    let _ = fs::remove_file(&tmp);
    let mut file = fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(&tmp)?;
    file.set_permissions(fs::Permissions::from_mode(0o600))?;
    file.write_all(contents.as_bytes())?;
    file.sync_all()?;
    fs::rename(&tmp, path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sha256_known_vectors() {
        assert_eq!(to_hex(&sha256(b"")), "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855");
        assert_eq!(to_hex(&sha256(b"abc")), "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
        assert_eq!(
            to_hex(&sha256(b"abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq")),
            "248d6a61d20638b8e5c026930c3e6039a33ce45964ff2167f6ecedd419db06c1"
        );
        let million = vec![b'a'; 1_000_000];
        assert_eq!(to_hex(&sha256(&million)), "cdc76e5c9914fb9281a1c7e284d73e67f1809a48a497200e046d39ccc7112cd0");
        // Same input fed in odd-sized pieces.
        let mut hasher = Sha256::new();
        for chunk in million.chunks(997) {
            hasher.update(chunk);
        }
        assert_eq!(to_hex(&hasher.finish()), "cdc76e5c9914fb9281a1c7e284d73e67f1809a48a497200e046d39ccc7112cd0");
    }

    #[test]
    fn hmac_rfc4231() {
        let mac = HmacSha256::new(&[0x0b; 20]).mac(&[b"Hi There"]);
        assert_eq!(to_hex(&mac), "b0344c61d8db38535ca8afceaf0bf12b881dc200c9833da726e9376c2e32cff7");
        let mac = HmacSha256::new(&[0xaa; 131]).mac(&[b"Test Using Larger Than Block-Size Key - Hash Key First"]);
        assert_eq!(to_hex(&mac), "60e431591ee0b67f0d8a26aacbf5b77f8e0bc6213728c5140546040f0ee37f54");
    }

    #[test]
    fn pbkdf2_known_vectors() {
        assert_eq!(
            to_hex(&pbkdf2_sha256(b"password", b"salt", 1, 32)),
            "120fb6cffcf8b32c43e7225256c4f837a86548c92ccc35480805987cb70be17b"
        );
        assert_eq!(
            to_hex(&pbkdf2_sha256(b"password", b"salt", 4096, 32)),
            "c5e478d59288c841aa530db6845c4c8d962893a001ce4e11a4963873aa98134a"
        );
        assert_eq!(
            to_hex(&pbkdf2_sha256(b"passwordPASSWORDpassword", b"saltSALTsaltSALTsaltSALTsaltSALTsalt", 4096, 40)),
            "348c89dbcbd32b2f32d814b8116e84cf2b17347ebc1800181c4e2a1fb8dd53e1c635518c7dac47e9"
        );
    }

    #[test]
    fn profile_and_pin_validity() {
        assert!(is_valid_profile("owner"));
        assert!(is_valid_profile("p2"));
        assert!(!is_valid_profile(""));
        assert!(!is_valid_profile("../etc"));
        assert!(!is_valid_profile("a/b"));
        assert!(!is_valid_profile(".hidden"));
        assert!(!is_valid_profile("-x"));
        assert!(!is_valid_profile("Owner"));
        assert!(is_valid_pin("1234"));
        assert!(is_valid_pin("12345678"));
        assert!(!is_valid_pin("123"));
        assert!(!is_valid_pin("123456789"));
        assert!(!is_valid_pin("12a4"));
    }

    #[test]
    fn backoff_schedule() {
        assert_eq!(backoff_secs(FREE_ATTEMPTS), 0);
        assert_eq!(backoff_secs(6), 30);
        assert_eq!(backoff_secs(7), 60);
        assert_eq!(backoff_secs(13), 3600);
        assert_eq!(backoff_secs(u32::MAX), 3600);
    }

    fn temp_store(name: &str) -> PinStore {
        let dir = std::env::temp_dir().join(format!("gamepadd-pin-test-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        PinStore::in_dir(dir)
    }

    #[test]
    fn set_attempt_remove() {
        let store = temp_store("basic");
        assert_eq!(store.state(OWNER_PROFILE), PinState::NotSet);
        assert_eq!(store.attempt(OWNER_PROFILE, "1234", 0), Attempt::NoPin);
        store.set_with_iterations(OWNER_PROFILE, "1234", 5).unwrap();
        let mode = fs::metadata(store.pin_path(OWNER_PROFILE)).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
        let dir_mode = fs::metadata(store.dir()).unwrap().permissions().mode() & 0o777;
        assert_eq!(dir_mode, 0o700);
        assert!(!fs::read_to_string(store.pin_path(OWNER_PROFILE)).unwrap().contains("1234"));
        assert_eq!(store.attempt(OWNER_PROFILE, "1234", 0), Attempt::Correct);
        // Profiles are independent.
        assert_eq!(store.attempt("p2", "1234", 0), Attempt::NoPin);
        store.remove(OWNER_PROFILE).unwrap();
        assert_eq!(store.state(OWNER_PROFILE), PinState::NotSet);
    }

    #[test]
    fn backoff_persists_and_resets() {
        let store = temp_store("backoff");
        store.set_with_iterations(OWNER_PROFILE, "1234", 5).unwrap();
        let now = 1_000_000;
        for n in 1..=FREE_ATTEMPTS {
            assert_eq!(store.attempt(OWNER_PROFILE, "0000", now), Attempt::Wrong { failures: n, wait_secs: 0 });
        }
        assert_eq!(store.attempt(OWNER_PROFILE, "0000", now), Attempt::Wrong { failures: 6, wait_secs: 30 });
        // Even the right PIN is refused until the wait is over.
        assert_eq!(store.attempt(OWNER_PROFILE, "1234", now + 10), Attempt::TooSoon { wait_secs: 20 });
        // A fresh process (no memory) still sees the wait from disk.
        let reopened = PinStore::in_dir(store.dir());
        assert_eq!(reopened.wait_secs(OWNER_PROFILE, now + 10), 20);
        assert_eq!(reopened.attempt(OWNER_PROFILE, "1234", now + 31), Attempt::Correct);
        assert_eq!(reopened.wait_secs(OWNER_PROFILE, now + 31), 0);
    }

    #[test]
    fn damaged_record_fails_closed() {
        let store = temp_store("damaged");
        fs::create_dir_all(store.dir()).unwrap();
        fs::write(store.pin_path(OWNER_PROFILE), "garbage").unwrap();
        assert_eq!(store.state(OWNER_PROFILE), PinState::Damaged);
        assert_eq!(store.attempt(OWNER_PROFILE, "1234", 0), Attempt::Damaged);
    }

    #[test]
    fn import_takes_shell_record_only_into_empty_slot() {
        let store = temp_store("import");
        // What device_pin.rs writes, built the same way.
        let record = PinRecord::new("2468", b"0123456789abcdef", 10).serialize();
        assert!(matches!(store.import(OWNER_PROFILE, "nonsense", ""), Err(ImportError::Invalid)));
        store.import(OWNER_PROFILE, &record, "failures=6\nlocked_until=1000030\n").unwrap();
        assert_eq!(store.wait_secs(OWNER_PROFILE, 1_000_010), 20);
        assert_eq!(store.attempt(OWNER_PROFILE, "2468", 1_000_031), Attempt::Correct);
        let other = PinRecord::new("1357", b"fedcba9876543210", 10).serialize();
        assert!(matches!(store.import(OWNER_PROFILE, &other, ""), Err(ImportError::AlreadySet)));
        assert_eq!(store.attempt(OWNER_PROFILE, "2468", 1_000_031), Attempt::Correct);
    }
}
