// Gamepad Shell - compositor control channel
//
// Connects to the compositor's control socket and emits a command for
// each line it sends. The compositor forwards global shortcuts this way,
// because a fullscreen game holds keyboard focus and the shell would
// never see them. Connecting is asynchronous (a background thread) and
// retried; the shell stays usable via the controller even if the socket
// never appears. One command per line, newline-terminated, both
// directions.
//
// Copyright (C) 2026 Canonical Ltd.
// SPDX-License-Identifier: GPL-3.0-or-later

use std::io::{BufRead, BufReader, ErrorKind, Write};
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, Receiver, Sender, TryRecvError};
use std::sync::Arc;
use std::time::Duration;

const RECONNECT_INTERVAL: Duration = Duration::from_millis(1000);
const RECONNECT_ATTEMPTS: u32 = 15;
/// How often the connection loop wakes up to check for outbound sends,
/// independent of whatever the compositor is or isn't saying.
const POLL_INTERVAL: Duration = Duration::from_millis(100);

#[derive(Clone)]
pub struct IpcHandle {
    connected: Arc<AtomicBool>,
    to_send: Sender<String>,
}

impl IpcHandle {
    /// Send a command to the compositor. Silently dropped if not connected.
    pub fn send(&self, command: impl Into<String>) {
        let _ = self.to_send.send(command.into());
    }

    pub fn is_connected(&self) -> bool {
        self.connected.load(Ordering::Relaxed)
    }
}

/// The compositor exports `$GAMEPAD_SOCKET`; the fallback keeps
/// the shell runnable by hand against a known display for debugging.
///
/// The fallback's own directory choice matches shell_ipc.cpp's
/// runtime_dir() - not $XDG_RUNTIME_DIR (which gamepad-session.in
/// overrides to the bare, unremapped /run/user/<uid> for other reasons -
/// see gamepad_client_env()'s doc comment), since a strictly confined
/// snap's default AppArmor grant only covers the snap-namespaced
/// /run/user/<uid>/snap.<name>/** unconditionally. WAYLAND_DISPLAY is
/// also taken as just its basename - confirmed on a real boot it can be
/// an absolute path (see gamepad_client_env() again), which would
/// otherwise land in the middle of this fallback's own filename.
fn control_socket_path() -> Option<PathBuf> {
    if let Ok(path) = std::env::var("GAMEPAD_SOCKET") {
        if !path.is_empty() {
            return Some(PathBuf::from(path));
        }
    }

    let display = std::env::var("WAYLAND_DISPLAY").ok()?;
    let display_name = display.rsplit('/').next().unwrap_or(&display);
    let dir = match std::env::var("SNAP_INSTANCE_NAME") {
        Ok(name) => PathBuf::from(format!("/run/user/{}/snap.{name}", nix::unistd::getuid())),
        Err(_) => glib::user_runtime_dir(),
    };
    Some(dir.join(format!("gamepad-shell-{display_name}.sock")))
}

/// Starts the connection thread and returns a handle to send commands
/// plus the receiver for commands the compositor sends. Resolves the
/// socket path from the environment - see `control_socket_path()`.
pub fn spawn() -> (IpcHandle, Receiver<String>) {
    let (event_tx, event_rx) = channel();
    let (send_tx, send_rx) = channel();
    let connected = Arc::new(AtomicBool::new(false));

    match control_socket_path() {
        Some(path) => {
            let connected_clone = connected.clone();
            std::thread::Builder::new()
                .name("gp-ipc".into())
                .spawn(move || run(path, event_tx, send_rx, connected_clone))
                .expect("failed to spawn ipc thread");
        }
        None => {
            tracing::warn!("no WAYLAND_DISPLAY, cannot find the compositor control socket");
        }
    }

    (IpcHandle { connected, to_send: send_tx }, event_rx)
}

/// Same as `spawn()`, but against an explicit socket path rather than one
/// resolved from the environment - what the tests below use, so they
/// never have to mutate process-global environment variables (which
/// `cargo test`'s default concurrent execution would race on).
pub fn spawn_at(path: PathBuf) -> (IpcHandle, Receiver<String>) {
    let (event_tx, event_rx) = channel();
    let (send_tx, send_rx) = channel();
    let connected = Arc::new(AtomicBool::new(false));

    let connected_clone = connected.clone();
    std::thread::Builder::new()
        .name("gp-ipc".into())
        .spawn(move || run(path, event_tx, send_rx, connected_clone))
        .expect("failed to spawn ipc thread");

    (IpcHandle { connected, to_send: send_tx }, event_rx)
}

fn run(path: PathBuf, events: Sender<String>, to_send: Receiver<String>, connected: Arc<AtomicBool>) {
    let mut attempts: u32 = 0;

    loop {
        match UnixStream::connect(&path) {
            Ok(stream) => {
                attempts = 0;
                connected.store(true, Ordering::Relaxed);
                tracing::info!(path = %path.display(), "connected to compositor");

                let shutdown = handle_connection(stream, &events, &to_send);
                connected.store(false, Ordering::Relaxed);

                if shutdown {
                    return;
                }
            }
            Err(error) => {
                tracing::debug!(path = %path.display(), %error, "cannot reach compositor");
            }
        }

        attempts += 1;
        if attempts > RECONNECT_ATTEMPTS {
            tracing::warn!(
                path = %path.display(),
                "giving up on the compositor control socket; keyboard shortcuts will not reach the shell"
            );
            return;
        }

        std::thread::sleep(RECONNECT_INTERVAL);
    }
}

/// Drives one live connection until it drops or the sender side asks us
/// to shut down. Returns `true` if the whole `run()` loop should stop
/// (the `IpcHandle`/receiver were dropped), `false` if it should retry.
fn handle_connection(stream: UnixStream, events: &Sender<String>, to_send: &Receiver<String>) -> bool {
    let mut writer = match stream.try_clone() {
        Ok(stream) => stream,
        Err(_) => return false,
    };

    if stream.set_read_timeout(Some(POLL_INTERVAL)).is_err() {
        return false;
    }

    let mut reader = BufReader::new(stream);
    let mut line = String::new();

    loop {
        loop {
            match to_send.try_recv() {
                Ok(command) => {
                    let framed = format!("{command}\n");
                    if let Err(error) = writer.write_all(framed.as_bytes()) {
                        tracing::debug!(%command, %error, "cannot send to compositor");
                        return false;
                    }
                }
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => return true,
            }
        }

        match reader.read_line(&mut line) {
            Ok(0) => {
                tracing::debug!("compositor closed the control socket");
                return false;
            }
            Ok(_) => {
                if line.ends_with('\n') {
                    let command = line.trim_end_matches('\n');
                    if !command.is_empty() {
                        let _ = events.send(command.to_string());
                    }
                    line.clear();
                }
            }
            Err(error) if matches!(error.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => {
                continue;
            }
            Err(error) => {
                tracing::debug!(%error, "control socket read failed");
                return false;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::net::UnixListener;
    use std::time::Instant;

    fn wait_until(mut predicate: impl FnMut() -> bool, timeout: Duration) -> bool {
        let deadline = Instant::now() + timeout;
        while Instant::now() < deadline {
            if predicate() {
                return true;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        predicate()
    }

    fn temp_socket_path(name: &str) -> PathBuf {
        std::env::temp_dir().join(format!("gp-ipc-rs-test-{}-{name}.sock", std::process::id()))
    }

    #[test]
    fn connects_and_dispatches_command() {
        let path = temp_socket_path("dispatch");
        let _ = std::fs::remove_file(&path);
        let listener = UnixListener::bind(&path).unwrap();

        let (handle, events) = spawn_at(path.clone());

        let (mut server_conn, _) = listener.accept().unwrap();
        assert!(wait_until(|| handle.is_connected(), Duration::from_secs(2)));

        server_conn.write_all(b"home-toggle\n").unwrap();

        let command = events.recv_timeout(Duration::from_secs(2)).expect("should receive a command");
        assert_eq!(command, "home-toggle");

        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn send_frames_with_trailing_newline() {
        let path = temp_socket_path("send");
        let _ = std::fs::remove_file(&path);
        let listener = UnixListener::bind(&path).unwrap();

        let (handle, _events) = spawn_at(path.clone());

        let (server_conn, _) = listener.accept().unwrap();
        assert!(wait_until(|| handle.is_connected(), Duration::from_secs(2)));

        handle.send("close-active");

        let mut reader = BufReader::new(server_conn);
        let mut line = String::new();
        reader.read_line(&mut line).unwrap();
        assert_eq!(line, "close-active\n");

        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn send_multiple_commands_are_line_delimited() {
        let path = temp_socket_path("multi");
        let _ = std::fs::remove_file(&path);
        let listener = UnixListener::bind(&path).unwrap();

        let (handle, _events) = spawn_at(path.clone());

        let (server_conn, _) = listener.accept().unwrap();
        assert!(wait_until(|| handle.is_connected(), Duration::from_secs(2)));

        handle.send("ping");
        handle.send("display-select default");

        let mut reader = BufReader::new(server_conn);
        let mut line = String::new();
        reader.read_line(&mut line).unwrap();
        assert_eq!(line, "ping\n");
        line.clear();
        reader.read_line(&mut line).unwrap();
        assert_eq!(line, "display-select default\n");

        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn compositor_closing_marks_disconnected() {
        let path = temp_socket_path("close");
        let _ = std::fs::remove_file(&path);
        let listener = UnixListener::bind(&path).unwrap();

        let (handle, _events) = spawn_at(path.clone());

        let (server_conn, _) = listener.accept().unwrap();
        assert!(wait_until(|| handle.is_connected(), Duration::from_secs(2)));

        drop(server_conn);

        assert!(wait_until(|| !handle.is_connected(), Duration::from_secs(2)));

        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn send_without_connection_is_a_silent_no_op() {
        let path = temp_socket_path("no-listener-at-all");
        let _ = std::fs::remove_file(&path);

        let (handle, _events) = spawn_at(path);

        assert!(!handle.is_connected());
        handle.send("close-active"); // must not panic
    }
}
