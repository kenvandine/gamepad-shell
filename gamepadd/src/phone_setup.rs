// Gamepad Shell - gamepadd: phone setup sessions
//
// "Add a photo and more from a phone": the device shows a QR code and a
// six-digit code, and a phone on the same Wi-Fi opens a small web page
// to change that player's profile (name, colour, a photo from its
// camera). The web server is a separate, unprivileged program,
// gamepad-setupd (src/bin/gamepad-setupd.rs), which runs only while a
// session is open: gamepadd starts it when the device asks, and it
// stops when the device says so, when the phone is done, after five
// minutes of nothing, or twenty minutes in all.
//
// This module is the session itself, kept by gamepadd: which profile it
// is for, the secrets the phone must show, and where it has got to.
// Pairing takes either the token in the QR code's URL (it is in the
// fragment, so it is never sent to the server in a request line and
// never logged) or the six-digit code typed by hand; five wrong tries
// end the session. Even then the phone can change nothing until someone
// at the device presses Allow.
//
// Copyright (C) 2026 Canonical Ltd.
// SPDX-License-Identifier: GPL-3.0-or-later

use std::io::Read;
use std::net::{IpAddr, Ipv4Addr, UdpSocket};
use std::time::{Duration, Instant};

pub const PORT: u16 = 8137;
pub const MAX_FAILURES: u32 = 5;
/// The most a session lasts, whatever happens.
pub const MAX_LIFETIME: Duration = Duration::from_secs(20 * 60);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stage {
    /// Showing the code; no phone yet.
    Waiting,
    /// A phone gave the right token or code; waiting for Allow.
    Paired,
    Approved,
    /// Ended: by the device, the phone, a timeout, or too many wrong codes.
    Ended,
}

impl Stage {
    pub fn name(self) -> &'static str {
        match self {
            Stage::Waiting => "waiting",
            Stage::Paired => "paired",
            Stage::Approved => "approved",
            Stage::Ended => "ended",
        }
    }
}

#[derive(Debug, Clone)]
pub struct Session {
    pub profile: String,
    pub token: String,
    pub code: String,
    pub address: IpAddr,
    pub stage: Stage,
    pub failures: u32,
    /// What the phone said it is (its browser), for the Allow prompt.
    pub phone: String,
    /// The last thing the phone changed, for the device to show.
    pub last_change: String,
    pub started: Instant,
    /// Why it ended, once it has.
    pub ended_because: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PairResult {
    Paired,
    Wrong { left: u32 },
    /// Too many wrong tries, or not waiting for a phone any more.
    Closed,
}

impl Session {
    pub fn new(profile: &str, address: IpAddr) -> std::io::Result<Self> {
        Ok(Self {
            profile: profile.to_string(),
            token: hex(&random_bytes::<16>()?),
            code: six_digits()?,
            address,
            stage: Stage::Waiting,
            failures: 0,
            phone: String::new(),
            last_change: String::new(),
            started: Instant::now(),
            ended_because: String::new(),
        })
    }

    /// What the QR code holds.
    pub fn url(&self) -> String {
        format!("http://{}:{}/#t={}", self.address, PORT, self.token)
    }

    /// The device's six-digit code, grouped for reading: "123 456".
    pub fn code_for_display(&self) -> String {
        format!("{} {}", &self.code[..3], &self.code[3..])
    }

    pub fn is_open(&self) -> bool {
        self.stage != Stage::Ended && self.started.elapsed() < MAX_LIFETIME
    }

    pub fn end(&mut self, because: &str) {
        if self.stage != Stage::Ended {
            self.stage = Stage::Ended;
            self.ended_because = because.to_string();
        }
    }

    /// One pairing attempt with whichever secret the phone has: the
    /// QR code's token or the typed code.
    pub fn pair(&mut self, secret: &str, phone: &str) -> PairResult {
        if !self.is_open() || self.stage != Stage::Waiting {
            return PairResult::Closed;
        }
        let secret: String = secret.chars().filter(|c| !c.is_whitespace()).collect();
        let token_ok = constant_time_eq(secret.as_bytes(), self.token.as_bytes());
        let code_ok = constant_time_eq(secret.as_bytes(), self.code.as_bytes());
        if token_ok || code_ok {
            self.stage = Stage::Paired;
            self.phone = phone.chars().filter(|c| !c.is_control()).take(80).collect();
            return PairResult::Paired;
        }
        self.failures += 1;
        if self.failures >= MAX_FAILURES {
            self.end("too-many-tries");
            return PairResult::Closed;
        }
        PairResult::Wrong { left: MAX_FAILURES - self.failures }
    }

    pub fn approve(&mut self, allow: bool) -> bool {
        if self.stage != Stage::Paired || !self.is_open() {
            return false;
        }
        if allow {
            self.stage = Stage::Approved;
        } else {
            self.end("blocked");
        }
        true
    }
}

pub fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

pub fn random_bytes<const N: usize>() -> std::io::Result<[u8; N]> {
    let mut bytes = [0u8; N];
    std::fs::File::open("/dev/urandom")?.read_exact(&mut bytes)?;
    Ok(bytes)
}

pub fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// A uniformly random 000000..999999.
fn six_digits() -> std::io::Result<String> {
    loop {
        let n = u32::from_le_bytes(random_bytes::<4>()?);
        // Reject the top sliver so every code is equally likely.
        if n < u32::MAX - (u32::MAX % 1_000_000) {
            return Ok(format!("{:06}", n % 1_000_000));
        }
    }
}

/// This device's address on the network its default route goes through
/// (the home Wi-Fi, usually) - what a phone on that network can reach.
/// No packet is sent: connecting a UDP socket only picks a route.
pub fn local_address() -> Option<IpAddr> {
    let socket = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0)).ok()?;
    socket.connect((Ipv4Addr::new(192, 0, 2, 1), 9)).ok()?;
    let ip = socket.local_addr().ok()?.ip();
    (!ip.is_unspecified() && !ip.is_loopback()).then_some(ip)
}

/// Starts and stops gamepad-setupd: under the snap, its disabled
/// `setupd` service through snapctl; elsewhere (development, tests) the
/// program named by $GAMEPADD_SETUPD_BIN as a child process.
#[derive(Debug, Clone, Default)]
pub struct Service {
    child: std::sync::Arc<std::sync::Mutex<Option<std::process::Child>>>,
}

pub const SNAP_SERVICE: &str = "gamepad-shell.setupd";

impl Service {
    pub fn start(&self) -> Result<(), String> {
        if std::env::var_os("SNAP").is_some() {
            return snapctl("start");
        }
        let Some(bin) = std::env::var_os("GAMEPADD_SETUPD_BIN") else {
            return Err("no phone setup service on this system".to_string());
        };
        let mut child = self.child.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(running) = child.as_mut() {
            if matches!(running.try_wait(), Ok(None)) {
                return Ok(());
            }
        }
        *child = Some(std::process::Command::new(bin).spawn().map_err(|e| e.to_string())?);
        Ok(())
    }

    pub fn stop(&self) {
        if std::env::var_os("SNAP").is_some() {
            if let Err(error) = snapctl("stop") {
                tracing::warn!(%error, "could not stop gamepad-setupd");
            }
            return;
        }
        if let Some(mut child) = self.child.lock().unwrap_or_else(|e| e.into_inner()).take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

fn snapctl(action: &str) -> Result<(), String> {
    let status = std::process::Command::new("snapctl").args([action, SNAP_SERVICE]).status().map_err(|e| e.to_string())?;
    if status.success() {
        Ok(())
    } else {
        Err(format!("snapctl {action} {SNAP_SERVICE} failed ({status})"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn session() -> Session {
        Session::new("p-01", IpAddr::V4(Ipv4Addr::new(192, 168, 1, 20))).unwrap()
    }

    #[test]
    fn secrets_look_right() {
        let s = session();
        assert_eq!(s.token.len(), 32);
        assert!(s.token.bytes().all(|b| b.is_ascii_hexdigit()));
        assert_eq!(s.code.len(), 6);
        assert!(s.code.bytes().all(|b| b.is_ascii_digit()));
        assert_eq!(s.url(), format!("http://192.168.1.20:8137/#t={}", s.token));
        assert_eq!(s.code_for_display().len(), 7);
    }

    #[test]
    fn pairs_with_token_or_spaced_code() {
        let mut a = session();
        assert_eq!(a.pair(&a.token.clone(), "Phone"), PairResult::Paired);
        assert_eq!(a.stage, Stage::Paired);
        // Only one phone.
        assert_eq!(a.pair(&a.token.clone(), "Other"), PairResult::Closed);
        let mut b = session();
        let typed = b.code_for_display();
        assert_eq!(b.pair(&typed, "Phone\n"), PairResult::Paired);
        assert_eq!(b.phone, "Phone");
    }

    #[test]
    fn five_wrong_codes_end_it() {
        let mut s = session();
        let wrong = if s.code == "000000" { "111111" } else { "000000" };
        for left in (1..MAX_FAILURES).rev() {
            assert_eq!(s.pair(wrong, ""), PairResult::Wrong { left });
        }
        assert_eq!(s.pair(wrong, ""), PairResult::Closed);
        assert_eq!(s.stage, Stage::Ended);
        assert_eq!(s.pair(&s.code.clone(), ""), PairResult::Closed);
    }

    #[test]
    fn approval() {
        let mut s = session();
        assert!(!s.approve(true), "nothing to approve before pairing");
        s.pair(&s.code.clone(), "");
        assert!(s.approve(true));
        assert_eq!(s.stage, Stage::Approved);
        let mut t = session();
        t.pair(&t.code.clone(), "");
        assert!(t.approve(false));
        assert_eq!((t.stage, t.ended_because.as_str()), (Stage::Ended, "blocked"));
    }
}
