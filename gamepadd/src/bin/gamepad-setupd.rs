// Gamepad Shell - gamepad-setupd: the phone setup web server
//
// A tiny HTTP server a phone on the same Wi-Fi uses to change a player's
// profile: name, colour, and a photo from the phone's camera. It runs
// only while the device has a phone setup session open (see
// gamepadd/src/phone_setup.rs), as the unprivileged snap_daemon user,
// and knows nothing itself: every pairing attempt and every change goes
// to gamepadd over D-Bus, which holds the session's secrets and decides.
//
// It listens on one address only (the device's own on the network its
// default route uses, as gamepadd says) on port 8137, plain HTTP; the
// plan for this service explains why that is acceptable on a home
// network, given the pairing token, the six-digit code, and the Allow
// prompt on the device. Requests must name that address in Host (so a
// web page elsewhere can't reach it through DNS rebinding), and changes
// need the session cookie handed out at pairing.
//
// It exits, telling gamepadd why, when the session ends, when the phone
// says it is done, after five minutes with no request, or after twenty
// minutes in all.
//
// Copyright (C) 2026 Canonical Ltd.
// SPDX-License-Identifier: GPL-3.0-or-later

use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use gamepadd::phone_setup::{constant_time_eq, hex, random_bytes, MAX_LIFETIME};

const BUS_NAME: &str = "com.ubuntu.Gamepad.Daemon";
const OBJECT_PATH: &str = "/com/ubuntu/Gamepad/Daemon";
const INTERFACE: &str = "com.ubuntu.Gamepad.Daemon1";

const IDLE_LIMIT: Duration = Duration::from_secs(5 * 60);
const MAX_HEADER_BYTES: usize = 8 * 1024;
const MAX_JSON_BYTES: usize = 4 * 1024;
const MAX_PHOTO_BYTES: usize = 4 * 1024 * 1024;
const MAX_CONNECTIONS: usize = 8;
const AVATAR_SIZE: u32 = 512;

const INDEX_HTML: &str = include_str!("setupd/index.html");
const APP_JS: &str = include_str!("setupd/app.js");

/// gamepadd, over the system bus.
struct Daemon {
    runtime: tokio::runtime::Runtime,
    connection: zbus::Connection,
}

impl Daemon {
    fn connect() -> Result<Self, String> {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .enable_all()
            .build()
            .map_err(|e| e.to_string())?;
        let connection = runtime.block_on(zbus::Connection::system()).map_err(|e| e.to_string())?;
        Ok(Self { runtime, connection })
    }

    fn call<B, R>(&self, method: &str, body: &B) -> Result<R, String>
    where
        B: serde::Serialize + zbus::zvariant::DynamicType,
        R: for<'d> zbus::zvariant::DynamicDeserialize<'d>,
    {
        self.runtime.block_on(async {
            let reply = self
                .connection
                .call_method(Some(BUS_NAME), OBJECT_PATH, Some(INTERFACE), method, body)
                .await
                .map_err(|e| match e {
                    zbus::Error::MethodError(_, Some(text), _) => text,
                    other => other.to_string(),
                })?;
            reply.body().deserialize::<R>().map_err(|e| e.to_string())
        })
    }

    fn state(&self) -> String {
        self.call::<_, String>("PhoneSetupState", &()).unwrap_or_else(|_| "ended".to_string())
    }

    fn end(&self, reason: &str) {
        if let Err(error) = self.call::<_, ()>("PhoneSetupEnd", &(reason,)) {
            tracing::warn!(%error, "could not tell gamepadd the session ended");
        }
    }
}

struct Shared {
    daemon: Daemon,
    /// "192.168.1.20:8137" - what Host must say.
    host: String,
    /// The paired phone's session cookie.
    cookie: Mutex<Option<String>>,
    last_request: Mutex<Instant>,
    started: Instant,
    connections: AtomicUsize,
}

struct Request {
    method: String,
    path: String,
    headers: HashMap<String, String>,
    body: Vec<u8>,
}

struct Response {
    status: u16,
    content_type: &'static str,
    body: Vec<u8>,
    set_cookie: Option<String>,
}

impl Response {
    fn json(status: u16, value: serde_json::Value) -> Self {
        Self { status, content_type: "application/json", body: value.to_string().into_bytes(), set_cookie: None }
    }

    fn error(status: u16, message: &str) -> Self {
        Self::json(status, serde_json::json!({ "error": message }))
    }

    fn text(status: u16, content_type: &'static str, body: &str) -> Self {
        Self { status, content_type, body: body.as_bytes().to_vec(), set_cookie: None }
    }
}

fn reason_phrase(status: u16) -> &'static str {
    match status {
        200 => "OK",
        400 => "Bad Request",
        403 => "Forbidden",
        404 => "Not Found",
        405 => "Method Not Allowed",
        409 => "Conflict",
        413 => "Payload Too Large",
        421 => "Misdirected Request",
        _ => "Error",
    }
}

/// Reads one request. `Err` with a status to send back for a bad one.
fn read_request(stream: &TcpStream) -> Result<Request, u16> {
    let mut reader = BufReader::new(stream.try_clone().map_err(|_| 400u16)?);
    let mut head = Vec::new();
    loop {
        let mut line = Vec::new();
        let n = reader.by_ref().take((MAX_HEADER_BYTES - head.len()) as u64 + 1).read_until(b'\n', &mut line).map_err(|_| 400u16)?;
        if n == 0 {
            return Err(400);
        }
        head.extend_from_slice(&line);
        if head.len() > MAX_HEADER_BYTES {
            return Err(413);
        }
        if line == b"\r\n" || line == b"\n" {
            break;
        }
    }
    let head = String::from_utf8(head).map_err(|_| 400u16)?;
    let mut lines = head.lines();
    let mut first = lines.next().ok_or(400u16)?.split_whitespace();
    let (method, path) = (first.next().ok_or(400u16)?.to_string(), first.next().ok_or(400u16)?.to_string());
    let headers: HashMap<String, String> = lines
        .filter_map(|line| line.split_once(':'))
        .map(|(name, value)| (name.trim().to_ascii_lowercase(), value.trim().to_string()))
        .collect();
    let length: usize = match headers.get("content-length") {
        Some(value) => value.parse().map_err(|_| 400u16)?,
        None => 0,
    };
    let limit = if path == "/api/photo" { MAX_PHOTO_BYTES } else { MAX_JSON_BYTES };
    if length > limit {
        return Err(413);
    }
    let mut body = vec![0; length];
    reader.read_exact(&mut body).map_err(|_| 400u16)?;
    Ok(Request { method, path, headers, body })
}

fn write_response(mut stream: &TcpStream, response: &Response) {
    let mut head = format!(
        "HTTP/1.1 {} {}\r\nContent-Type: {}\r\nContent-Length: {}\r\nConnection: close\r\nCache-Control: no-store\r\n\
         X-Content-Type-Options: nosniff\r\nX-Frame-Options: DENY\r\nReferrer-Policy: no-referrer\r\n\
         Content-Security-Policy: default-src 'none'; script-src 'self'; style-src 'unsafe-inline'; img-src 'self' blob: data:; connect-src 'self'; form-action 'none'; frame-ancestors 'none'; base-uri 'none'\r\n",
        response.status,
        reason_phrase(response.status),
        response.content_type,
        response.body.len()
    );
    if let Some(cookie) = &response.set_cookie {
        head.push_str(&format!("Set-Cookie: sid={cookie}; Path=/; HttpOnly; SameSite=Strict\r\n"));
    }
    head.push_str("\r\n");
    let _ = stream.write_all(head.as_bytes());
    let _ = stream.write_all(&response.body);
    let _ = stream.flush();
}

fn cookie_of(request: &Request) -> Option<String> {
    request.headers.get("cookie")?.split(';').find_map(|part| part.trim().strip_prefix("sid=").map(str::to_string))
}

fn is_paired(shared: &Shared, request: &Request) -> bool {
    let held = shared.cookie.lock().unwrap_or_else(|e| e.into_inner());
    match (held.as_deref(), cookie_of(request)) {
        (Some(held), Some(given)) => constant_time_eq(held.as_bytes(), given.as_bytes()),
        _ => false,
    }
}

fn parse_json(body: &[u8]) -> Option<serde_json::Value> {
    serde_json::from_slice(body).ok().filter(serde_json::Value::is_object)
}

/// Decodes the phone's photo and writes it again as a plain 512x512
/// RGBA PNG, so what reaches gamepadd and every shell is a clean file
/// this program made, never the bytes the phone sent.
fn reencode_photo(bytes: &[u8]) -> Result<Vec<u8>, String> {
    let mut decoder = png::Decoder::new_with_limits(std::io::Cursor::new(bytes), png::Limits { bytes: 16 * 1024 * 1024 });
    decoder.set_transformations(png::Transformations::normalize_to_color8() | png::Transformations::ALPHA);
    let mut reader = decoder.read_info().map_err(|e| format!("not a PNG: {e}"))?;
    let (width, height) = (reader.info().width, reader.info().height);
    if (width, height) != (AVATAR_SIZE, AVATAR_SIZE) {
        return Err(format!("the photo must be {AVATAR_SIZE}x{AVATAR_SIZE}"));
    }
    let mut pixels = vec![0; reader.output_buffer_size().ok_or("image too large")?];
    let frame = reader.next_frame(&mut pixels).map_err(|e| format!("broken PNG: {e}"))?;
    let rgba: Vec<u8> = match frame.color_type {
        png::ColorType::Rgba => pixels[..frame.buffer_size()].to_vec(),
        png::ColorType::GrayscaleAlpha => pixels[..frame.buffer_size()].chunks(2).flat_map(|p| [p[0], p[0], p[0], p[1]]).collect(),
        other => return Err(format!("unexpected colour type {other:?}")),
    };
    let mut out = Vec::new();
    {
        let mut encoder = png::Encoder::new(&mut out, AVATAR_SIZE, AVATAR_SIZE);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer = encoder.write_header().map_err(|e| e.to_string())?;
        writer.write_image_data(&rgba).map_err(|e| e.to_string())?;
    }
    Ok(out)
}

fn route(shared: &Shared, request: &Request) -> Response {
    // Only requests addressed to this device by its own address; a page
    // elsewhere that rebinds a name to it would send its own name.
    if request.headers.get("host").map(String::as_str) != Some(shared.host.as_str()) {
        return Response::error(421, "wrong host");
    }
    if request.method == "POST" {
        if let Some(origin) = request.headers.get("origin") {
            if *origin != format!("http://{}", shared.host) {
                return Response::error(403, "wrong origin");
            }
        }
    }
    let path = request.path.split('?').next().unwrap_or("");
    match (request.method.as_str(), path) {
        ("GET", "/") => Response::text(200, "text/html; charset=utf-8", INDEX_HTML),
        ("GET", "/app.js") => Response::text(200, "text/javascript; charset=utf-8", APP_JS),
        ("POST", "/api/pair") => {
            let Some(json) = parse_json(&request.body) else { return Response::error(400, "bad request") };
            let secret = json["secret"].as_str().unwrap_or("");
            let phone = request.headers.get("user-agent").map(|ua| describe_phone(ua)).unwrap_or_default();
            match shared.daemon.call::<_, (String, u32)>("PhoneSetupPair", &(secret, phone.as_str())) {
                Ok((result, _)) if result == "paired" => {
                    let cookie = match random_bytes::<16>() {
                        Ok(bytes) => hex(&bytes),
                        Err(_) => return Response::error(500, "no randomness"),
                    };
                    *shared.cookie.lock().unwrap_or_else(|e| e.into_inner()) = Some(cookie.clone());
                    let mut response = Response::json(200, serde_json::json!({ "result": "paired" }));
                    response.set_cookie = Some(cookie);
                    response
                }
                Ok((result, left)) => Response::json(200, serde_json::json!({ "result": result, "left": left })),
                Err(error) => Response::error(500, &error),
            }
        }
        ("GET", "/api/state") => {
            if !is_paired(shared, request) {
                return Response::json(200, serde_json::json!({ "stage": "unpaired" }));
            }
            Response::json(200, serde_json::json!({ "stage": shared.daemon.state() }))
        }
        ("GET", "/api/profile") => {
            if !is_paired(shared, request) {
                return Response::error(403, "not paired");
            }
            match shared.daemon.call::<_, HashMap<String, String>>("PhoneSetupProfile", &()) {
                Ok(profile) => Response::json(
                    200,
                    serde_json::json!({
                        "name": profile.get("name"),
                        "colour": profile.get("colour"),
                        "colours": profile.get("colours").map(|c| c.split(',').collect::<Vec<_>>()).unwrap_or_default(),
                        "photo": profile.get("avatar").map(|a| a == "true").unwrap_or(false),
                    }),
                ),
                Err(error) => Response::error(403, &error),
            }
        }
        ("POST", "/api/profile") => {
            if !is_paired(shared, request) {
                return Response::error(403, "not paired");
            }
            let Some(json) = parse_json(&request.body) else { return Response::error(400, "bad request") };
            for key in ["name", "colour"] {
                if let Some(value) = json[key].as_str() {
                    if let Err(error) = shared.daemon.call::<_, ()>("PhoneSetupApply", &(key, value)) {
                        return Response::error(400, &error);
                    }
                }
            }
            Response::json(200, serde_json::json!({ "ok": true }))
        }
        ("POST", "/api/photo") => {
            if !is_paired(shared, request) {
                return Response::error(403, "not paired");
            }
            let png = match reencode_photo(&request.body) {
                Ok(png) => png,
                Err(error) => return Response::error(400, &error),
            };
            match shared.daemon.call::<_, ()>("PhoneSetupAvatar", &(png,)) {
                Ok(()) => Response::json(200, serde_json::json!({ "ok": true })),
                Err(error) => Response::error(400, &error),
            }
        }
        ("POST", "/api/done") => {
            if !is_paired(shared, request) {
                return Response::error(403, "not paired");
            }
            shared.daemon.end("done");
            Response::json(200, serde_json::json!({ "ok": true }))
        }
        (_, "/" | "/app.js" | "/api/pair" | "/api/state" | "/api/profile" | "/api/photo" | "/api/done") => {
            Response::error(405, "method not allowed")
        }
        _ => Response::error(404, "not found"),
    }
}

/// A short, harmless description of the phone for the Allow prompt,
/// from its browser's User-Agent: "iPhone", "Android phone", ...
fn describe_phone(user_agent: &str) -> String {
    let ua = user_agent.to_ascii_lowercase();
    let kind = if ua.contains("iphone") {
        "iPhone"
    } else if ua.contains("ipad") {
        "iPad"
    } else if ua.contains("android") {
        if ua.contains("mobile") { "Android phone" } else { "Android tablet" }
    } else if ua.contains("macintosh") {
        "Mac"
    } else if ua.contains("windows") {
        "Windows PC"
    } else if ua.contains("linux") {
        "Linux computer"
    } else {
        "web browser"
    };
    kind.to_string()
}

fn handle(shared: Arc<Shared>, stream: TcpStream) {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(15)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(15)));
    let response = match read_request(&stream) {
        Ok(request) => {
            *shared.last_request.lock().unwrap_or_else(|e| e.into_inner()) = Instant::now();
            let response = route(&shared, &request);
            tracing::info!(method = request.method.as_str(), path = request.path.split('?').next().unwrap_or(""), status = response.status, "request");
            response
        }
        Err(status) => Response::error(status, "bad request"),
    };
    write_response(&stream, &response);
    shared.connections.fetch_sub(1, Ordering::SeqCst);
}

fn main() {
    tracing_subscriber::fmt().with_env_filter(tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into())).init();
    let daemon = match Daemon::connect() {
        Ok(daemon) => daemon,
        Err(error) => {
            tracing::error!(%error, "can't reach the system bus");
            std::process::exit(1);
        }
    };
    let (address, port, open) = match daemon.call::<_, (String, u16, bool)>("PhoneSetupAddress", &()) {
        Ok(reply) => reply,
        Err(error) => {
            tracing::error!(%error, "gamepadd refused PhoneSetupAddress");
            std::process::exit(1);
        }
    };
    if !open {
        tracing::info!("no phone setup session open; nothing to do");
        return;
    }
    let host = format!("{address}:{port}");
    let listener = match TcpListener::bind(&host) {
        Ok(listener) => listener,
        Err(error) => {
            tracing::error!(%error, host = host.as_str(), "can't listen");
            daemon.end("error");
            std::process::exit(1);
        }
    };
    tracing::info!(host = host.as_str(), "phone setup listening");
    let shared = Arc::new(Shared {
        daemon,
        host,
        cookie: Mutex::new(None),
        last_request: Mutex::new(Instant::now()),
        started: Instant::now(),
        connections: AtomicUsize::new(0),
    });

    // Ends the process when the session does, or on a timeout.
    {
        let shared = shared.clone();
        std::thread::spawn(move || loop {
            std::thread::sleep(Duration::from_secs(1));
            let idle = shared.last_request.lock().unwrap_or_else(|e| e.into_inner()).elapsed();
            let reason = if shared.daemon.state() == "ended" {
                None
            } else if shared.started.elapsed() > MAX_LIFETIME {
                Some("timeout")
            } else if idle > IDLE_LIMIT {
                Some("idle")
            } else {
                continue;
            };
            if let Some(reason) = reason {
                shared.daemon.end(reason);
            }
            // Let a response in flight (the phone's "done") get out.
            std::thread::sleep(Duration::from_millis(300));
            tracing::info!(reason = reason.unwrap_or("session ended"), "phone setup stopping");
            std::process::exit(0);
        });
    }

    for stream in listener.incoming() {
        let Ok(stream) = stream else { continue };
        if shared.connections.fetch_add(1, Ordering::SeqCst) >= MAX_CONNECTIONS {
            shared.connections.fetch_sub(1, Ordering::SeqCst);
            continue;
        }
        let shared = shared.clone();
        std::thread::spawn(move || handle(shared, stream));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn photo_must_be_512_square() {
        let mut small = Vec::new();
        {
            let mut e = png::Encoder::new(&mut small, 4, 4);
            e.set_color(png::ColorType::Rgb);
            e.write_header().unwrap().write_image_data(&[200; 48]).unwrap();
        }
        assert!(reencode_photo(&small).is_err());
        let mut good = Vec::new();
        {
            let mut e = png::Encoder::new(&mut good, 512, 512);
            e.set_color(png::ColorType::Rgb);
            e.write_header().unwrap().write_image_data(&vec![120; 512 * 512 * 3]).unwrap();
        }
        let out = reencode_photo(&good).unwrap();
        assert!(out.starts_with(b"\x89PNG"));
        assert!(gamepadd::profiles::is_valid_avatar(&out));
        assert!(reencode_photo(b"GIF89a....").is_err());
    }

    #[test]
    fn phones_are_described_briefly() {
        assert_eq!(describe_phone("Mozilla/5.0 (iPhone; CPU iPhone OS 17_0 like Mac OS X)"), "iPhone");
        assert_eq!(describe_phone("Mozilla/5.0 (Linux; Android 14; Pixel 8) Mobile Safari"), "Android phone");
        assert_eq!(describe_phone("curl/8"), "web browser");
    }
}
