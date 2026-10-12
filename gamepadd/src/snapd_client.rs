// Gamepad Shell - gamepadd: snapd REST API client (Ubuntu Store)
//
// Talks to `/run/snapd.socket` directly over HTTP/1.1-on-AF_UNIX rather
// than shelling out to the `snap` CLI. This lives in gamepadd, not the
// shell (see this file's own git history: it started life as
// `shell/src/snapd_client.rs`, connecting straight from gamepad-shell's
// own, unprivileged, `daemon-scope: user` process) because that
// original design turned out not to work: confirmed live against a real
// device that snapd's own request authorizer
// (`daemon/access.go`'s `authenticatedAccess`, which is what
// `POST /v2/snaps/{name}` install/remove actually uses) requires the
// connecting process's peer UID to be 0 (root), a logged-in macaroon
// user, or polkit-authorized - the `snapd-control` interface only grants
// the AppArmor rule to open `/run/snapd.socket` at all, it does **not**
// make snapd itself treat a non-root confined process as pre-authorized
// the way the shell's own earlier doc comments here assumed. A plain,
// unprivileged `player`-uid request to install a snap gets a flat
// `401 {"message":"access denied","kind":"login-required"}` back,
// confirmed with a raw HTTP request over the socket by hand; the
// identical request run as root gets past that check entirely.
//
// gamepadd already runs as real root (`data/gamepadd.service`'s
// `User=root`, needed for RAPL/MSR/hidraw access - see backend.rs/
// ryzenadj.rs/msi_claw.rs) and is still a confined snap app, so it needs
// its own `snapd-control` plug connected (see snap/snapcraft.yaml's
// `gamepadd` app entry) purely to unlock the AppArmor rule to open the
// socket - snapd's own authorization then passes because gamepadd's
// peer UID really is 0. The shell's own `snapd_client.rs` is now a thin
// D-Bus client of `api.rs`'s new `InstallSnap`/`RemoveSnap`/
// `PollChange`/`ListInstalledSnaps`/`ConnectInterface` methods instead of
// touching this socket directly - see that file's own module doc
// comment.
//
// No HTTP client crate is vendored for this: pulling in reqwest/hyper
// for a handful of JSON endpoints on a loopback socket is a lot of
// dependency tree for very little, so this is a small hand-rolled
// HTTP/1.1 client, the same "write the small protocol by hand" choice
// the shell's own ipc.rs and status_client.rs already make.
//
// Copyright (C) 2026 Canonical Ltd.
// SPDX-License-Identifier: GPL-3.0-or-later

use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::net::UnixStream;
use std::time::Duration;

const SNAPD_SOCKET: &str = "/run/snapd.socket";

/// One HTTP round trip's parsed result: the status line's code and the
/// response body (snapd always sends a JSON object, even for errors).
struct RawResponse {
    status: u16,
    body: String,
}

/// Everything that can go wrong talking to snapd - deliberately flat
/// (not per-endpoint) since every caller handles failure the same way:
/// report it back over D-Bus as a plain string error.
#[derive(Debug)]
pub enum SnapdError {
    Connect(std::io::Error),
    Io(std::io::Error),
    /// The body did not parse as the JSON shape snapd's docs promise.
    BadResponse(String),
    /// snapd answered but reported `"type": "error"` - the wrapped string
    /// is its `result.message`.
    Snapd(String),
}

impl std::fmt::Display for SnapdError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            SnapdError::Connect(e) => write!(f, "could not connect to snapd: {e}"),
            SnapdError::Io(e) => write!(f, "snapd request failed: {e}"),
            SnapdError::BadResponse(s) => write!(f, "unexpected snapd response: {s}"),
            SnapdError::Snapd(s) => write!(f, "{s}"),
        }
    }
}

/// One task inside an in-flight snapd "change" (install/remove), as
/// reported by `GET /v2/changes/{id}` - see `poll_change()`.
#[derive(Debug, Clone)]
pub struct ChangeProgress {
    /// Human-readable task summary, e.g. "Download snap
    /// \"antsy-alien-attack-pico\" (123) from channel \"stable\"" - shown
    /// as-is under the progress bar (see the shell's app_store_ui.rs's
    /// `build_install_progress()`).
    pub label: String,
    pub done: u64,
    pub total: u64,
    pub ready: bool,
    pub err: Option<String>,
}

/// A snap entry as `GET /v2/snaps` reports it - only the fields the
/// shell's app_store.rs reconciliation actually needs.
#[derive(Debug, Clone, serde::Deserialize)]
pub struct InstalledSnap {
    pub name: String,
    pub version: String,
    #[serde(default)]
    pub revision: String,
}

fn connect() -> Result<UnixStream, SnapdError> {
    UnixStream::connect(SNAPD_SOCKET).map_err(SnapdError::Connect)
}

/// Sends one HTTP/1.1 request over a fresh connection and reads the
/// whole response. snapd's REST API is small and low-volume enough
/// (a handful of calls per Store-view visit, not a hot path) that a new
/// connection per call is simpler than pooling, and matches how the
/// upstream `snap` CLI's own `client` package behaves internally.
fn request(method: &str, path: &str, body: Option<&str>) -> Result<RawResponse, SnapdError> {
    request_with_headers(method, path, body, &[])
}

/// Same as `request()`, plus caller-supplied extra header lines - only
/// `model_snap_names()` needs this, to force `Accept: application/json`
/// on `GET /v2/model` (snapd's default response there is the signed
/// assertion body, not the JSON headers this call actually wants).
fn request_with_headers(
    method: &str,
    path: &str,
    body: Option<&str>,
    extra_headers: &[(&str, &str)],
) -> Result<RawResponse, SnapdError> {
    let mut stream = connect()?;
    stream
        .set_read_timeout(Some(Duration::from_secs(20)))
        .map_err(SnapdError::Io)?;

    let payload = body.unwrap_or("");
    let mut request = format!(
        "{method} {path} HTTP/1.1\r\nHost: snapd\r\nConnection: close\r\n"
    );
    for (name, value) in extra_headers {
        request.push_str(&format!("{name}: {value}\r\n"));
    }
    if !payload.is_empty() {
        request.push_str("Content-Type: application/json\r\n");
        request.push_str(&format!("Content-Length: {}\r\n", payload.len()));
    }
    request.push_str("\r\n");
    request.push_str(payload);

    stream.write_all(request.as_bytes()).map_err(SnapdError::Io)?;

    let mut reader = BufReader::new(&mut stream);
    let mut status_line = String::new();
    reader.read_line(&mut status_line).map_err(SnapdError::Io)?;
    let status: u16 = status_line
        .split_whitespace()
        .nth(1)
        .and_then(|s| s.parse().ok())
        .ok_or_else(|| SnapdError::BadResponse(status_line.clone()))?;

    let mut content_length: Option<usize> = None;
    let mut chunked = false;
    loop {
        let mut header = String::new();
        reader.read_line(&mut header).map_err(SnapdError::Io)?;
        let header = header.trim_end();
        if header.is_empty() {
            break;
        }
        if let Some(value) = header.strip_prefix("Content-Length:") {
            content_length = value.trim().parse().ok();
        }
        if header.to_ascii_lowercase().starts_with("transfer-encoding:")
            && header.to_ascii_lowercase().contains("chunked")
        {
            chunked = true;
        }
    }

    let body = if chunked {
        read_chunked_body(&mut reader)?
    } else if let Some(len) = content_length {
        let mut buf = vec![0u8; len];
        reader.read_exact(&mut buf).map_err(SnapdError::Io)?;
        String::from_utf8_lossy(&buf).into_owned()
    } else {
        let mut buf = String::new();
        reader.read_to_string(&mut buf).map_err(SnapdError::Io)?;
        buf
    };

    Ok(RawResponse { status, body })
}

/// snapd's Go `net/http` server falls back to chunked transfer-encoding
/// whenever a handler streams a response without setting an explicit
/// `Content-Length` up front - true for at least some of its JSON
/// handlers depending on version, so this has to be handled rather than
/// assumed away.
fn read_chunked_body(reader: &mut BufReader<&mut UnixStream>) -> Result<String, SnapdError> {
    let mut body = Vec::new();
    loop {
        let mut size_line = String::new();
        reader.read_line(&mut size_line).map_err(SnapdError::Io)?;
        let size = usize::from_str_radix(size_line.trim(), 16)
            .map_err(|_| SnapdError::BadResponse(format!("bad chunk size: {size_line:?}")))?;
        if size == 0 {
            break;
        }
        let mut chunk = vec![0u8; size];
        reader.read_exact(&mut chunk).map_err(SnapdError::Io)?;
        body.extend_from_slice(&chunk);
        // Trailing CRLF after every chunk's data.
        let mut crlf = [0u8; 2];
        reader.read_exact(&mut crlf).map_err(SnapdError::Io)?;
    }
    Ok(String::from_utf8_lossy(&body).into_owned())
}

/// Every snapd response has this envelope
/// (`{"type": "sync"|"async"|"error", "status-code": N, "result": ...}`)
/// - see snapd's `daemon/response.go`. `change` is only present on an
/// `async` response (the id to poll via `poll_change()`).
#[derive(Debug, serde::Deserialize)]
struct Envelope {
    #[serde(rename = "type")]
    kind: String,
    #[serde(default)]
    change: Option<String>,
    #[serde(default)]
    result: serde_json::Value,
}

fn parse_envelope(raw: &RawResponse) -> Result<Envelope, SnapdError> {
    let envelope: Envelope = serde_json::from_str(&raw.body)
        .map_err(|e| SnapdError::BadResponse(format!("{e}: {}", raw.body)))?;
    if envelope.kind == "error" || raw.status >= 400 {
        let message = envelope
            .result
            .get("message")
            .and_then(|m| m.as_str())
            .unwrap_or("unknown snapd error")
            .to_string();
        return Err(SnapdError::Snapd(message));
    }
    Ok(envelope)
}

/// True once `/run/snapd.socket` accepts a connection - used to decide
/// whether the shell's Store view should offer install/remove at all
/// (e.g. the nested development mode PLAN.md describes has no snapd
/// underneath), same "probe, don't assume" shape as bluetooth_manager.rs's
/// own `connect_proxy()`.
pub fn is_available() -> bool {
    UnixStream::connect(SNAPD_SOCKET).is_ok()
}

/// `GET /v2/snaps` - every currently-installed snap, used by the shell's
/// app_store.rs to mark catalog entries "Installed" and to gate the
/// "Remove" action on `removable` catalog games that are actually
/// present.
pub fn list_installed() -> Result<Vec<InstalledSnap>, SnapdError> {
    let raw = request("GET", "/v2/snaps", None)?;
    let envelope = parse_envelope(&raw)?;
    serde_json::from_value(envelope.result)
        .map_err(|e| SnapdError::BadResponse(e.to_string()))
}

/// One entry in a grade dangerous/signed UC20+ model assertion's `snaps`
/// stanza - see `model_snap_names()`. `presence` is absent (meaning
/// "required") for most entries; only ever set to `"optional"` in
/// practice.
#[derive(Debug, serde::Deserialize)]
struct ModelSnapEntry {
    name: String,
    #[serde(default)]
    presence: String,
}

/// `GET /v2/model` - every snap name the device's *model assertion*
/// itself requires, i.e. the actual ground truth for "this snap ships
/// with the appliance and should not be removable" (see this feature's
/// design goal, quoted in the shell's app_store.rs).
///
/// Sent with `Accept: application/json` on the (unconfirmed, but
/// harmless to ask for) chance a given snapd version honors it and
/// returns the assertion headers as a JSON object - **confirmed live
/// against a real device that this is not what actually happens**:
/// snapd 1337.2.77 answers `GET /v2/model` with `Content-Type:
/// application/x.ubuntu.assertion` regardless of the Accept header sent,
/// i.e. the HTTP body *is* the raw signed assertion text (headers, a
/// blank line, then the base64 signature) - not a `{"type":...,
/// "result":...}` JSON envelope at all, so `parse_envelope()` cannot be
/// used here. Both shapes are handled below by sniffing the first
/// non-whitespace byte of the body.
///
/// Two model-assertion shapes exist in the wild, so both are checked:
/// - Core16/18-style models: `kernel`/`gadget`/`base` each a plain snap
///   name (optionally `name=channel`, e.g. `"pc-kernel=20"` - only the
///   part before `=` matters here), plus a `required-snaps` list of
///   plain names.
/// - grade dangerous/signed UC20+ models (confirmed the shape a real
///   `gamepad-amd64` device's assertion actually uses): a `snaps` list
///   of objects covering kernel/gadget/base/app snaps alike, each
///   "required" unless explicitly marked `presence: optional`.
///
/// Matching this against an installed snap is by **name only** (see
/// this function's caller, app_store.rs::is_removable()) - deliberately
/// the same key `is_installed()` already uses, since a side-loaded
/// build of a model snap has a different revision and no store
/// snap-id at all, but the same name, and the model assertion only ever
/// pins snaps by name/snap-id, never by revision.
pub fn model_snap_names() -> Result<Vec<String>, SnapdError> {
    let raw = request_with_headers("GET", "/v2/model", None, &[("Accept", "application/json")])?;
    if raw.body.trim_start().starts_with('{') {
        let envelope = parse_envelope(&raw)?;
        return Ok(snap_names_from_model_headers(&envelope.result));
    }
    if raw.status >= 400 {
        return Err(SnapdError::BadResponse(raw.body));
    }
    Ok(snap_names_from_model_assertion(&raw.body))
}

/// Parses the `snaps:`/`required-snaps:`/`kernel:`/`gadget:`/`base:`
/// headers directly out of a raw signed model assertion's text body -
/// the shape `model_snap_names()` actually gets back in practice (see
/// its own doc comment). Deliberately a small hand-written line scanner
/// rather than a pulled-in YAML parser: the assertion header format is
/// YAML-*like*, not full YAML (e.g. its own multi-line string folding
/// rules), and the only two shapes this needs to recognize -
/// `key: value` scalars and `key:` followed by an indented list (either
/// of bare `- value` strings, or of `-`-only markers each followed by
/// indented `sub-key: value` map fields) - are simple enough to scan
/// directly, matching this module's own "small protocol by hand" choice
/// for the HTTP client just above.
///
/// Only the header block is ever scanned: parsing stops at the first
/// blank line, which is what separates an assertion's headers from its
/// (here, empty) body and, after a second blank line, its signature -
/// never reached.
fn snap_names_from_model_assertion(text: &str) -> Vec<String> {
    let mut names = Vec::new();
    let lines: Vec<&str> = text.lines().take_while(|line| !line.is_empty()).collect();

    let mut i = 0;
    while i < lines.len() {
        let line = lines[i];
        // Top-level headers are never indented - an indented line here
        // is a list item already consumed by the `"snaps"`/
        // `"required-snaps"` arms below, so skip it if seen standalone.
        if line.starts_with(' ') {
            i += 1;
            continue;
        }
        let Some((key, value)) = line.split_once(':') else {
            i += 1;
            continue;
        };
        let value = value.trim();
        i += 1;

        match key {
            "kernel" | "gadget" | "base" if !value.is_empty() => {
                if let Some(name) = value.split('=').next().filter(|s| !s.is_empty()) {
                    names.push(name.to_string());
                }
            }
            "required-snaps" => {
                while i < lines.len() {
                    let trimmed = lines[i].trim_start();
                    if !lines[i].starts_with(' ') || !trimmed.starts_with("- ") {
                        break;
                    }
                    let name = trimmed.trim_start_matches("- ").trim();
                    if !name.is_empty() {
                        names.push(name.to_string());
                    }
                    i += 1;
                }
            }
            "snaps" => {
                let mut entry_name: Option<String> = None;
                let mut entry_optional = false;
                while i < lines.len() {
                    let trimmed = lines[i].trim();
                    if !lines[i].starts_with(' ') {
                        break;
                    }
                    if trimmed == "-" {
                        take_snap_entry(&mut names, &mut entry_name, &mut entry_optional);
                    } else if let Some((sub_key, sub_value)) = trimmed.split_once(':') {
                        let sub_value = sub_value.trim();
                        match sub_key {
                            "name" => entry_name = Some(sub_value.to_string()),
                            "presence" => entry_optional = sub_value == "optional",
                            _ => {}
                        }
                    }
                    i += 1;
                }
                take_snap_entry(&mut names, &mut entry_name, &mut entry_optional);
            }
            _ => {}
        }
    }

    names.sort();
    names.dedup();
    names
}

/// Finishes one `snaps:` list item for `snap_names_from_model_assertion()`
/// - called both when a new `-` item marker starts (to flush the
/// previous one) and once more after the loop ends (to flush the last).
fn take_snap_entry(names: &mut Vec<String>, entry_name: &mut Option<String>, entry_optional: &mut bool) {
    if let Some(name) = entry_name.take() {
        if !*entry_optional {
            names.push(name);
        }
    }
    *entry_optional = false;
}

/// The parsing half of `model_snap_names()`, split out so it can be
/// tested against hand-built header JSON without a real snapd socket -
/// see this file's own `tests` module for both model-assertion shapes.
fn snap_names_from_model_headers(headers: &serde_json::Value) -> Vec<String> {
    let mut names = Vec::new();

    for key in ["kernel", "gadget", "base"] {
        if let Some(value) = headers.get(key).and_then(|v| v.as_str()) {
            let name = value.split('=').next().unwrap_or(value);
            if !name.is_empty() {
                names.push(name.to_string());
            }
        }
    }

    if let Some(required) = headers.get("required-snaps").and_then(|v| v.as_array()) {
        names.extend(required.iter().filter_map(|v| v.as_str()).map(str::to_string));
    }

    if let Some(snaps) = headers.get("snaps").and_then(|v| v.as_array()) {
        for entry in snaps {
            if let Ok(entry) = serde_json::from_value::<ModelSnapEntry>(entry.clone()) {
                if entry.presence != "optional" {
                    names.push(entry.name);
                }
            }
        }
    }

    names.sort();
    names.dedup();
    names
}

/// `POST /v2/snaps/{name}` with `{"action": "install", "channel": ...}` -
/// returns the change id to hand to `poll_change()`. `classic` mirrors
/// the catalog entry's own `install_flags` containing `--classic` (see
/// gamepad-game-store's schema).
pub fn start_install(name: &str, channel: &str, classic: bool) -> Result<String, SnapdError> {
    let body = serde_json::json!({
        "action": "install",
        "channel": channel,
        "classic": classic,
    })
    .to_string();
    let raw = request("POST", &format!("/v2/snaps/{name}"), Some(&body))?;
    let envelope = parse_envelope(&raw)?;
    envelope
        .change
        .ok_or_else(|| SnapdError::BadResponse("install response had no change id".into()))
}

/// `POST /v2/snaps/{name}` with `{"action": "remove"}` - callers must
/// have already checked `app_store::is_removable()` (the device model's
/// own snap list, not the catalog's `removable` flag - see that
/// function's doc comment) before offering this at all; nothing on the
/// snapd side enforces that policy, it is UI-level trust per this
/// feature's design.
pub fn start_remove(name: &str) -> Result<String, SnapdError> {
    let body = serde_json::json!({ "action": "remove" }).to_string();
    let raw = request("POST", &format!("/v2/snaps/{name}"), Some(&body))?;
    let envelope = parse_envelope(&raw)?;
    envelope
        .change
        .ok_or_else(|| SnapdError::BadResponse("remove response had no change id".into()))
}

/// `POST /v2/interfaces` connecting `snap_name:plug_name` to
/// `slot_snap:slot_name` - used after a successful install to connect
/// `wayland` (to `gamepad-shell:wayland`) and `joystick` (to the core
/// snap's slot), per this feature's post-install wiring. Synchronous
/// (interface connection is fast - no change-polling needed), and
/// intentionally tolerant of failure: a game whose snap does not declare
/// a given plug at all (e.g. no `joystick` plug) fails this call
/// harmlessly, so callers log and move on rather than treating it as
/// fatal to the install - see the shell's app_store.rs's
/// `connect_game_interfaces()`.
pub fn connect_interface(
    plug_snap: &str,
    plug_name: &str,
    slot_snap: &str,
    slot_name: &str,
) -> Result<(), SnapdError> {
    let body = serde_json::json!({
        "action": "connect",
        "plugs": [{"snap": plug_snap, "plug": plug_name}],
        "slots": [{"snap": slot_snap, "slot": slot_name}],
    })
    .to_string();
    let raw = request("POST", "/v2/interfaces", Some(&body))?;
    let envelope = parse_envelope(&raw)?;
    // This endpoint can itself be async (returns a change id) on newer
    // snapd - if so, wait for it inline since callers treat interface
    // wiring as a fire-and-forget best-effort step, not something the UI
    // shows its own progress for.
    if let Some(change_id) = envelope.change {
        let _ = poll_change_until_ready(&change_id, Duration::from_secs(10));
    }
    Ok(())
}

/// `GET /v2/connections?interface=joystick` - every snap whose `joystick`
/// plug is connected, i.e. every snap that reads the gamepad itself. The
/// shell keeps its pointer, arrow-key and Enter emulation away from
/// these (see the shell's native_gamepad.rs): a game reading the pad and
/// also getting the left stick as pointer motion turns its camera with
/// the stick it walks with.
pub fn joystick_snap_names() -> Result<Vec<String>, SnapdError> {
    let raw = request("GET", "/v2/connections?interface=joystick", None)?;
    let envelope = parse_envelope(&raw)?;
    Ok(plug_snaps_from_connections(&envelope.result, "joystick"))
}

/// The plug side's snap of every `established` connection of
/// `interface` in a `GET /v2/connections` result, sorted and without
/// repeats (a snap with two connected joystick plugs is listed once).
fn plug_snaps_from_connections(result: &serde_json::Value, interface: &str) -> Vec<String> {
    let mut names: Vec<String> = result
        .get("established")
        .and_then(|e| e.as_array())
        .into_iter()
        .flatten()
        .filter(|c| c.get("interface").and_then(|i| i.as_str()) == Some(interface))
        .filter_map(|c| c.pointer("/plug/snap").and_then(|s| s.as_str()).map(str::to_string))
        .collect();
    names.sort();
    names.dedup();
    names
}

/// `GET /v2/changes/{id}` once - see `ChangeProgress`'s doc comment.
/// Public so `api.rs`'s `PollChange` D-Bus method (called repeatedly by
/// the shell's own background thread, since a real install/remove can
/// take a while) can call it without this module owning any
/// polling/threading policy itself.
pub fn poll_change(change_id: &str) -> Result<ChangeProgress, SnapdError> {
    let raw = request("GET", &format!("/v2/changes/{change_id}"), None)?;
    let envelope = parse_envelope(&raw)?;
    let result = envelope.result;

    let ready = result.get("ready").and_then(|v| v.as_bool()).unwrap_or(false);
    let err = result
        .get("err")
        .and_then(|v| v.as_str())
        .filter(|s| !s.is_empty())
        .map(str::to_string);

    let tasks = result.get("tasks").and_then(|v| v.as_array());
    let (mut done, mut total, mut label) = (0u64, 0u64, String::new());
    if let Some(tasks) = tasks {
        for task in tasks {
            let progress = task.get("progress");
            done += progress.and_then(|p| p.get("done")).and_then(|v| v.as_u64()).unwrap_or(0);
            total += progress.and_then(|p| p.get("total")).and_then(|v| v.as_u64()).unwrap_or(1);
            // The currently-running task's own summary is the most useful
            // one-line label - later (still-pending) tasks overwrite
            // completed ones here, so this naturally lands on the last
            // task touched, close enough to "current" for a progress
            // label without snapd exposing an explicit "active task".
            if task.get("status").and_then(|v| v.as_str()) == Some("Doing") {
                label = task.get("summary").and_then(|v| v.as_str()).unwrap_or("").to_string();
            }
        }
    }
    if label.is_empty() {
        label = if ready { "Done".to_string() } else { "Working…".to_string() };
    }

    Ok(ChangeProgress { label, done, total: total.max(1), ready, err })
}

/// Blocks the calling thread until the change is ready or `timeout`
/// elapses - only used by `connect_interface()`'s own best-effort inline
/// wait above, never called from an async context directly.
fn poll_change_until_ready(change_id: &str, timeout: Duration) -> Result<ChangeProgress, SnapdError> {
    let start = std::time::Instant::now();
    loop {
        let progress = poll_change(change_id)?;
        if progress.ready {
            return Ok(progress);
        }
        if start.elapsed() > timeout {
            return Err(SnapdError::BadResponse("timed out waiting for change".into()));
        }
        std::thread::sleep(Duration::from_millis(300));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_change_progress_from_tasks() {
        let raw = RawResponse {
            status: 200,
            body: serde_json::json!({
                "type": "sync",
                "status-code": 200,
                "result": {
                    "ready": false,
                    "err": "",
                    "tasks": [
                        {"summary": "Download snap", "status": "Done",
                         "progress": {"done": 100, "total": 100}},
                        {"summary": "Mount snap", "status": "Doing",
                         "progress": {"done": 3, "total": 10}},
                    ]
                }
            })
            .to_string(),
        };
        let envelope = parse_envelope(&raw).unwrap();
        let result = envelope.result;
        let ready = result.get("ready").and_then(|v| v.as_bool()).unwrap();
        assert!(!ready);
        let tasks = result.get("tasks").unwrap().as_array().unwrap();
        assert_eq!(tasks.len(), 2);
    }

    #[test]
    fn model_snap_names_parses_core18_style_headers() {
        let headers = serde_json::json!({
            "kernel": "pc-kernel=20",
            "gadget": "pc",
            "base": "core20",
            "required-snaps": ["some-required-app"],
        });
        let mut names = snap_names_from_model_headers(&headers);
        names.sort();
        assert_eq!(names, vec!["core20", "pc", "pc-kernel", "some-required-app"]);
    }

    #[test]
    fn model_snap_names_parses_uc20_snaps_stanza_and_skips_optional() {
        let headers = serde_json::json!({
            "snaps": [
                {"name": "pc-kernel", "id": "abc", "type": "kernel"},
                {"name": "pc", "id": "def", "type": "gadget"},
                {"name": "antsy-alien-attack-pico", "id": "ghi", "type": "app"},
                {"name": "some-optional-app", "id": "jkl", "type": "app", "presence": "optional"},
            ]
        });
        let mut names = snap_names_from_model_headers(&headers);
        names.sort();
        assert_eq!(names, vec!["antsy-alien-attack-pico", "pc", "pc-kernel"]);
    }

    /// Captured verbatim via `snap debug api /v2/model` against a real
    /// `gamepad-amd64` device (`snapd 1337.2.77+g68395ab`) - this, not the
    /// JSON-headers shape above, is what `GET /v2/model` actually returns
    /// in practice (see `model_snap_names()`'s doc comment for the full
    /// story). Truncated after the signing-key line: the parser stops at
    /// the first blank line anyway, so the base64 signature block below it
    /// is never reached.
    const REAL_DEVICE_MODEL_ASSERTION: &str = "type: model
authority-id: EH9A6Xg1QtCjYt4v3QlBVTPLAHDvEIn6
series: 16
brand-id: EH9A6Xg1QtCjYt4v3QlBVTPLAHDvEIn6
model: gamepad-amd64
architecture: amd64
base: core26
grade: dangerous
snaps:
  -
    default-channel: latest/stable
    name: pc-gamepad
    type: gadget
  -
    default-channel: 26/stable
    id: pYVQrBcKmBa0mZ4CCN7ExT6jH8rY1hza
    name: pc-kernel
    type: kernel
  -
    default-channel: latest/stable
    id: cUqM61hRuZAJYmIS898Ux66VY61gBbZf
    name: core26
    type: base
  -
    default-channel: latest/stable
    id: 99T7MUlRhtI3U0QFgl5mXXESAiSwt776
    name: core
    type: core
  -
    default-channel: latest/edge
    name: gamepad-shell
    type: app
  -
    default-channel: latest/edge
    name: gamepad-2048
    type: app
  -
    default-channel: latest/stable
    id: NeoQngJVBf2wKC48bxnF2xqmfEFGdVnx
    name: steam
    type: app
timestamp: 2026-09-03T12:00:00Z
sign-key-sha3-384: yMwfqWZHe8FItvMoFkIeOdE7SlcmyBl6YYb1FBHQ092jUybeQxoP_az9DfIuyrC6

AcLBcwQAAQoAHRYhBFVuUzGxZKe92VYiOBNXvKwNkT5sBQJqrTLCAAoJEBNXvKwNkT5s";

    #[test]
    fn model_snap_names_parses_real_device_assertion_text() {
        let mut names = snap_names_from_model_assertion(REAL_DEVICE_MODEL_ASSERTION);
        names.sort();
        assert_eq!(
            names,
            vec!["core", "core26", "gamepad-2048", "gamepad-shell", "pc-gamepad", "pc-kernel", "steam"]
        );
    }

    #[test]
    fn model_snap_names_from_assertion_skips_optional_snaps_entries() {
        let text = "type: model
snaps:
  -
    name: required-game
    type: app
  -
    name: optional-game
    type: app
    presence: optional
timestamp: 2026-09-03T12:00:00Z

signature-not-parsed";
        let mut names = snap_names_from_model_assertion(text);
        names.sort();
        assert_eq!(names, vec!["required-game"]);
    }

    #[test]
    fn model_snap_names_from_assertion_parses_core18_style_headers() {
        let text = "type: model
kernel: pc-kernel=20
gadget: pc
base: core20
required-snaps:
  - some-required-app
  - another-required-app
timestamp: 2026-09-03T12:00:00Z

signature-not-parsed";
        let mut names = snap_names_from_model_assertion(text);
        names.sort();
        assert_eq!(names, vec!["another-required-app", "core20", "pc", "pc-kernel", "some-required-app"]);
    }

    #[test]
    fn error_envelope_surfaces_message() {
        let raw = RawResponse {
            status: 400,
            body: serde_json::json!({
                "type": "error",
                "status-code": 400,
                "result": {"message": "snap not found"}
            })
            .to_string(),
        };
        let err = parse_envelope(&raw).unwrap_err();
        assert!(matches!(err, SnapdError::Snapd(m) if m == "snap not found"));
    }

    #[test]
    fn joystick_snaps_are_the_plug_side_of_established_connections() {
        let raw = RawResponse {
            status: 200,
            body: serde_json::json!({
                "type": "sync",
                "status-code": 200,
                "result": {
                    "established": [
                        {"slot": {"snap": "snapd", "slot": "joystick"},
                         "plug": {"snap": "verdigris-protocol", "plug": "joystick"},
                         "interface": "joystick", "manual": true},
                        {"slot": {"snap": "snapd", "slot": "joystick"},
                         "plug": {"snap": "foam-frenzy", "plug": "joystick"},
                         "interface": "joystick", "manual": true},
                        {"slot": {"snap": "snapd", "slot": "joystick"},
                         "plug": {"snap": "foam-frenzy", "plug": "pads"},
                         "interface": "joystick"},
                        {"slot": {"snap": "gamepad-shell", "slot": "wayland"},
                         "plug": {"snap": "supertux", "plug": "wayland"},
                         "interface": "wayland"}
                    ],
                    "plugs": [],
                    "slots": []
                }
            })
            .to_string(),
        };
        let envelope = parse_envelope(&raw).unwrap();
        assert_eq!(
            plug_snaps_from_connections(&envelope.result, "joystick"),
            vec!["foam-frenzy", "verdigris-protocol"]
        );
    }

    #[test]
    fn no_established_connections_is_no_joystick_snaps() {
        let result = serde_json::json!({"plugs": [], "slots": []});
        assert!(plug_snaps_from_connections(&result, "joystick").is_empty());
    }
}
