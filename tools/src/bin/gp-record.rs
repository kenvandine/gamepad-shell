// Gamepad Shell - record the screen of a running handheld session
//
// A wlr-screencopy client that grabs frames continuously and pipes them
// into ffmpeg to encode an MP4, so a demo can be captured on the device
// and pulled off with scp - no capture card, no HDMI splitter, and no
// X11/VNC forwarding over ssh (this is a Wayland session; there is
// nothing to forward). compositor/main.cpp enables the capture protocol
// unconditionally, so nothing extra needs to be passed to
// gamepad-compositor to use this, real device or nested dev session
// alike.
//
// Audio is captured too, by default (disable with --no-audio): ffmpeg's
// own `pulse` input device grabs the default sink's monitor (what's
// actually playing - game audio, UI sounds - not the microphone) over
// PipeWire's Pulse-compat socket, the same one shell/src/volume_manager.rs
// talks to - see this file's own pulse_server() for the snap-confinement
// path remap that mirrors that module's.
//
// Installed on the device as gamepad-record (see debian/rules); the
// source stays gp-record.rs, this tree's convention for dev-tool source
// files regardless of what the built binary ends up named. On a strict-
// confinement snap build, exposed instead as the `gamepad-shell.record`
// app (see snap/snapcraft.yaml) - `ffmpeg` is staged into the snap for
// exactly this, since Command::new("ffmpeg") can only ever find a copy
// bundled inside the snap under strict confinement, never the host's.
//
// Typical use over ssh, where WAYLAND_DISPLAY is not already in the
// environment the way it would be in a real graphical login:
//
//   ssh player@handheld 'gamepad-record -d 20 demo.mp4'          # .deb
//   ssh player@handheld 'snap run gamepad-shell.record -d 20 demo.mp4'  # snap
//   scp player@handheld:demo.mp4 .
//
// Works equally with a plain `ssh host 'command'` (no pty, no real
// controlling terminal on the far end - Ctrl-C locally just kills the ssh
// client) or `ssh -t`/a real login shell (Ctrl-C becomes a real SIGINT):
// either way, this process notices the caller going away - see
// caller_gone() - closes ffmpeg's stdin, and waits for it to finish
// writing a properly finalized file before exiting.
//
// If WAYLAND_DISPLAY is unset, this looks for exactly one wayland-*
// socket under XDG_RUNTIME_DIR (falling back to /run/user/<uid>) and
// uses it, printing what it picked - see find_wayland_display(). With
// more than one candidate (e.g. a nested dev session alongside the real
// one) it asks the caller to set WAYLAND_DISPLAY explicitly rather than
// guessing.
//
// Copyright (C) 2026 Canonical Ltd.
// SPDX-License-Identifier: GPL-3.0-or-later

use std::io::Write;
use std::os::fd::AsFd;
use std::os::unix::process::CommandExt;
use std::process::{Child, Command, ExitCode, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use nix::poll::{poll, PollFd, PollFlags};
use nix::sys::signal::{signal, SigHandler, Signal};
use nix::unistd::{Pid, Uid};

use wayland_client::protocol::{wl_buffer, wl_output, wl_registry, wl_shm, wl_shm_pool};
use wayland_client::{delegate_noop, Connection, Dispatch, EventQueue, QueueHandle};
use wayland_protocols_wlr::screencopy::v1::client::{
    zwlr_screencopy_frame_v1, zwlr_screencopy_manager_v1,
};

const DEFAULT_FPS: u32 = 15;

static STOP_REQUESTED: AtomicBool = AtomicBool::new(false);

extern "C" fn on_stop_signal(_signum: nix::libc::c_int) {
    STOP_REQUESTED.store(true, Ordering::SeqCst);
}

fn stop_requested() -> bool {
    STOP_REQUESTED.load(Ordering::SeqCst)
}

#[derive(Default)]
struct Recorder {
    shm: Option<wl_shm::WlShm>,
    screencopy: Option<zwlr_screencopy_manager_v1::ZwlrScreencopyManagerV1>,
    output: Option<wl_output::WlOutput>,

    // Created once, from the first frame's requirements, and reused for
    // every frame after that: the output's geometry does not change
    // mid-recording, and re-creating a whole SHM segment 15-30 times a
    // second would be wasteful.
    buffer: Option<wl_buffer::WlBuffer>,
    mmap: Option<memmap2::MmapMut>,

    width: u32,
    height: u32,
    stride: u32,
    format: Option<wl_shm::Format>,

    ready: bool,
    failed: bool,
}

impl Dispatch<wl_registry::WlRegistry, ()> for Recorder {
    fn event(
        state: &mut Self,
        registry: &wl_registry::WlRegistry,
        event: wl_registry::Event,
        _: &(),
        _: &Connection,
        qh: &QueueHandle<Self>,
    ) {
        let wl_registry::Event::Global { name, interface, version } = event else {
            return;
        };

        match interface.as_str() {
            "wl_shm" => {
                state.shm = Some(registry.bind::<wl_shm::WlShm, _, _>(name, 1, qh, ()));
            }
            "wl_output" if state.output.is_none() => {
                state.output = Some(registry.bind::<wl_output::WlOutput, _, _>(
                    name,
                    version.min(3),
                    qh,
                    (),
                ));
            }
            "zwlr_screencopy_manager_v1" => {
                state.screencopy = Some(registry.bind::<zwlr_screencopy_manager_v1::ZwlrScreencopyManagerV1, _, _>(
                    name,
                    version.min(3),
                    qh,
                    (),
                ));
            }
            _ => {}
        }
    }
}

impl Dispatch<zwlr_screencopy_frame_v1::ZwlrScreencopyFrameV1, ()> for Recorder {
    fn event(
        state: &mut Self,
        frame: &zwlr_screencopy_frame_v1::ZwlrScreencopyFrameV1,
        event: zwlr_screencopy_frame_v1::Event,
        _: &(),
        _: &Connection,
        qh: &QueueHandle<Self>,
    ) {
        use zwlr_screencopy_frame_v1::Event;

        match event {
            Event::Buffer { format, width, height, stride } => {
                // First frame: learn the geometry and allocate. Every later
                // frame reports the same thing (the output does not resize
                // mid-recording), so just reuse what is already there.
                if let Some(buffer) = &state.buffer {
                    frame.copy(buffer);
                    return;
                }

                let format = match format.into_result() {
                    Ok(format) => format,
                    Err(error) => {
                        eprintln!("unsupported pixel format: {error}");
                        state.failed = true;
                        return;
                    }
                };

                state.format = Some(format);
                state.width = width;
                state.height = height;
                state.stride = stride;

                let size = stride as usize * height as usize;
                let Ok(file) = tempfile::tempfile() else {
                    state.failed = true;
                    return;
                };
                if file.set_len(size as u64).is_err() {
                    state.failed = true;
                    return;
                }
                // Safety: `file` is a private, freshly-created temp file
                // that nothing else can be concurrently resizing or
                // unlinking out from under us.
                let Ok(mmap) = (unsafe { memmap2::MmapMut::map_mut(&file) }) else {
                    state.failed = true;
                    return;
                };

                let pool = state.shm.as_ref().unwrap().create_pool(file.as_fd(), size as i32, qh, ());
                let buffer = pool.create_buffer(0, width as i32, height as i32, stride as i32, format, qh, ());
                pool.destroy();

                state.mmap = Some(mmap);
                frame.copy(&buffer);
                state.buffer = Some(buffer);
            }
            Event::Ready { .. } => state.ready = true,
            Event::Failed => state.failed = true,
            _ => {}
        }
    }
}

delegate_noop!(Recorder: ignore wl_shm::WlShm);
delegate_noop!(Recorder: ignore wl_output::WlOutput);
delegate_noop!(Recorder: ignore wl_shm_pool::WlShmPool);
delegate_noop!(Recorder: ignore wl_buffer::WlBuffer);
delegate_noop!(Recorder: ignore zwlr_screencopy_manager_v1::ZwlrScreencopyManagerV1);

/// `ssh host 'gamepad-record ...'` (no -t) gives the remote
/// process no controlling terminal at all, so a local Ctrl-C never
/// becomes a SIGINT on this end the way it would in a real login shell -
/// it just kills the ssh client and returns the local prompt, while this
/// process (and the ffmpeg it spawned) keeps running forever, orphaned,
/// on the device. What *does* reliably happen when the client goes away
/// is that this process's stdin, the ssh channel, hits POLLHUP - true
/// whether or not there was ever a pty involved - so that is treated as
/// an equivalent request to stop. Confirmed live (in the C original):
/// killing the local ssh client used to leave both this process and
/// ffmpeg running on the target, still writing to the same file scp had
/// already grabbed a truncated copy of.
fn caller_gone(revents: PollFlags) -> bool {
    revents.intersects(PollFlags::POLLHUP | PollFlags::POLLERR)
}

/// Blocks until the current frame is ready/failed, or stop_requested() -
/// the prepare_read/poll/read pattern is wayland-client's documented way
/// to give a dispatch loop a timeout, here so Ctrl-C (or the caller simply
/// going away - see caller_gone()) is noticed within 200ms instead of
/// only between compositor events.
fn dispatch_until_frame_done(event_queue: &mut EventQueue<Recorder>, rec: &mut Recorder) -> bool {
    let stdin = std::io::stdin();

    while !rec.ready && !rec.failed && !stop_requested() {
        let _ = event_queue.flush();
        let _ = event_queue.dispatch_pending(rec);
        if rec.ready || rec.failed {
            break;
        }

        let Some(guard) = event_queue.prepare_read() else {
            continue; // events already queued by dispatch_pending() above; loop back and process them.
        };

        let stdin_fd = stdin.as_fd();
        let (wayland_readable, stdin_gone) = {
            let mut fds = [
                PollFd::new(guard.connection_fd(), PollFlags::POLLIN),
                PollFd::new(stdin_fd, PollFlags::empty()), // only POLLHUP/POLLERR are of interest
            ];
            let _ = poll(&mut fds, 200u16);
            let wayland_readable = fds[0].revents().is_some_and(|r| r.contains(PollFlags::POLLIN));
            let stdin_gone = fds[1].revents().is_some_and(caller_gone);
            (wayland_readable, stdin_gone)
        };

        if wayland_readable {
            let _ = guard.read();
        } else {
            drop(guard);
        }

        if stdin_gone {
            STOP_REQUESTED.store(true, Ordering::SeqCst);
        }

        let _ = event_queue.dispatch_pending(rec);
    }

    rec.ready
}

/// Wayland shm formats are little-endian packed; ffmpeg's rawvideo demuxer
/// wants a plain pixel-format name. No byte shuffling needed here (unlike
/// gp-shot.rs, which converts to RGBA for the `image` crate) - ffmpeg
/// understands both native layouts directly.
fn ffmpeg_pix_fmt(format: wl_shm::Format) -> Option<&'static str> {
    match format {
        wl_shm::Format::Xrgb8888 | wl_shm::Format::Argb8888 => Some("bgra"), // stored B,G,R,A in memory on little-endian
        wl_shm::Format::Xbgr8888 | wl_shm::Format::Abgr8888 => Some("rgba"),
        _ => None,
    }
}

/// `$XDG_RUNTIME_DIR` (or `/run/user/<uid>`) holds one wayland-N socket per
/// running Wayland server as this user. Over a plain ssh login there is no
/// graphical session to inherit WAYLAND_DISPLAY from, so with exactly one
/// candidate present, just use it - the common case for this tool.
fn find_wayland_display() -> Option<String> {
    let runtime_dir = std::env::var("XDG_RUNTIME_DIR").unwrap_or_else(|_| format!("/run/user/{}", Uid::current()));

    let entries = std::fs::read_dir(&runtime_dir).ok()?;
    let candidates: Vec<String> = entries
        .filter_map(|entry| entry.ok())
        .filter_map(|entry| entry.file_name().into_string().ok())
        .filter(|name| name.starts_with("wayland-") && !name.ends_with(".lock"))
        .collect();

    match candidates.len() {
        1 => Some(candidates.into_iter().next().unwrap()),
        0 => None,
        _ => {
            eprintln!("multiple Wayland sockets in {runtime_dir}, not guessing which one:");
            for candidate in &candidates {
                eprintln!("  {candidate}");
            }
            eprintln!("set WAYLAND_DISPLAY yourself to pick one.");
            None
        }
    }
}

fn program_in_path(name: &str) -> bool {
    let Some(path) = std::env::var_os("PATH") else { return false };
    std::env::split_paths(&path).any(|dir| dir.join(name).is_file())
}

/// `unix:/run/user/<uid>/snap.pipewire/pulse/native`, only when running
/// under this snap's own confinement - same socket
/// shell/src/volume_manager.rs's own `pulse_server()` talks to (see that
/// module's doc comment for why this specific path). Unlike that
/// module's copy, this does *not* read `$XDG_RUNTIME_DIR` to build it:
/// volume_manager.rs backs the `gamepad-shell` app, daemon-scope: user,
/// which never goes through `snap run` and so keeps the bare,
/// unconfined `$XDG_RUNTIME_DIR`; this binary backs the `record`/
/// `screenshot` apps, which do go through `snap run` and get
/// `$XDG_RUNTIME_DIR` remapped to a per-snap sandbox dir instead - the
/// exact same problem snap/local/gamepad-wayland-client-launch's own
/// doc comment describes and works around for `WAYLAND_DISPLAY`,
/// confirmed live to also bite this real, unconfined `/run/user/<uid>`
/// path every real Wayland/Pulse socket on the system actually lives
/// under, snap or no snap, regardless of `$XDG_RUNTIME_DIR`'s value.
/// `None` on the classic .deb, where ffmpeg's own default pulse socket
/// discovery is already correct as-is. Duplicated here rather than
/// shared via a common crate - see this file's own header comment on
/// dev-tool sources staying self-contained.
fn pulse_server() -> Option<String> {
    std::env::var_os("SNAP")?;
    Some(format!("unix:/run/user/{}/snap.pipewire/pulse/native", Uid::current()))
}

/// Shared by every Pulse-compat CLI tool this module shells out to
/// (just `pactl`, for now) - mirrors shell/src/volume_manager.rs's own
/// `pulse_command()` (see that module's doc comment for why the
/// LD_LIBRARY_PATH append is needed under this snap's confinement).
fn pulse_command(bin: &str) -> Command {
    let mut command = Command::new(bin);
    if let Some(server) = pulse_server() {
        command.arg("--server").arg(server);
    }
    if let Some(snap) = std::env::var_os("SNAP") {
        let mut lib_path = std::env::var_os("LD_LIBRARY_PATH").unwrap_or_default();
        if !lib_path.is_empty() {
            lib_path.push(":");
        }
        lib_path.push(std::path::Path::new(&snap).join("usr/lib/x86_64-linux-gnu/pulseaudio"));
        command.env("LD_LIBRARY_PATH", lib_path);
    }
    command
}

/// The actual monitor source name for whatever the default sink
/// currently is (e.g. `alsa_output.pci-....analog-stereo.monitor`) -
/// resolved up front, rather than just handing ffmpeg's `pulse` indev
/// the PulseAudio CLI's own `@DEFAULT_SINK@`/`@DEFAULT_MONITOR@`
/// macro syntax, because that syntax is a `pactl`/`pa_simple`-only
/// convenience: ffmpeg's indev looks up the device name it's given via
/// `pa_context_get_source_info_by_name()` verbatim, which does not
/// expand those macros - confirmed live, a real recording attempt
/// against the literal string `@DEFAULT_MONITOR@` failed immediately
/// with "Error opening input: No such process" (libpulse's
/// PA_ERR_NOENTITY, translated to that string), never reaching
/// ffmpeg's `default` per-device fallback since a name was given.
/// `None` (and the caller falls back to video-only) if pactl is
/// missing or there is no default sink to have a monitor of.
fn default_monitor_source() -> Option<String> {
    let output = pulse_command("pactl").arg("get-default-sink").output().ok()?;
    if !output.status.success() {
        return None;
    }
    let sink = String::from_utf8_lossy(&output.stdout).trim().to_string();
    (!sink.is_empty()).then(|| format!("{sink}.monitor"))
}

/// Runs in the forked child, before exec - puts ffmpeg in its own process
/// group so a Ctrl-C in a real interactive terminal, which sends SIGINT to
/// the whole foreground process group, does not reach it directly (it
/// would otherwise inherit this process's group). The only way ffmpeg
/// should learn recording is over is a clean EOF on its stdin pipe, which
/// is what happens once this process's own SIGINT handler (see
/// on_stop_signal()) stops the capture loop and closes it - a SIGINT
/// landing on ffmpeg itself at some uncoordinated moment produced a
/// moov-atom-less, truncated MP4 in real (Ctrl-C in a terminal) use, a
/// failure `kill -INT` on just this process's PID during development
/// never exercised.
fn spawn_ffmpeg(
    output_path: &str,
    width: u32,
    height: u32,
    fps: u32,
    pix_fmt: &str,
    audio_source: Option<&str>,
    pulse_server: Option<&str>,
) -> std::io::Result<Child> {
    let mut command = Command::new("ffmpeg");
    command.args(["-hide_banner", "-loglevel", "warning", "-nostats", "-y"]);

    // Input 0: the raw frames this process writes to ffmpeg's stdin as
    // they're captured.
    command.args([
        "-f",
        "rawvideo",
        "-pix_fmt",
        pix_fmt,
        "-video_size",
        &format!("{width}x{height}"),
        "-framerate",
        &fps.to_string(),
        "-i",
        "pipe:0",
    ]);

    if let Some(source) = audio_source {
        // Input 1: the default sink's monitor - what's actually playing
        // on the device (game audio, UI sounds), not the microphone,
        // since this is meant to capture a demo of the shell/game, not
        // commentary over it. Resolved to an actual source name by the
        // caller (see default_monitor_source()'s own doc comment for
        // why this cannot just be the `@DEFAULT_MONITOR@` macro).
        // `-server` overrides the pulse indev's own default socket
        // discovery for the snap build, same "compiled-in host path"
        // fixup pulse_server()'s own doc comment describes for the
        // `pactl`/`paplay` case in shell/src/volume_manager.rs; given
        // right before this input's own `-i`, not as a process env
        // var, since options placed before an `-i` apply only to that
        // one input, not every input on the command line (the
        // rawvideo input above takes none of these pulse-specific
        // options).
        if let Some(server) = pulse_server {
            command.args(["-server", server]);
        }
        command.args(["-f", "pulse", "-i", source]);
    }

    if audio_source.is_some() {
        // The pulse input is a live, unbounded stream that never sends
        // EOF on its own - unlike the rawvideo input, which does once
        // this process's own capture loop stops and drops its stdin
        // pipe. Without `-shortest`, ffmpeg would keep waiting on that
        // still-open audio input forever after the video side finishes,
        // so this process's own `ffmpeg.wait()` (see main()) would
        // never return - the Ctrl-C/caller-gone handling above stops
        // *this* process's own capture loop just fine, but then hangs
        // right there, confirmed live as "ctrl-c doesn't stop [the
        // recording]". `-shortest` makes ffmpeg finalize the output as
        // soon as the shorter (here, always the video) input ends.
        command.args(["-map", "0:v", "-map", "1:a", "-shortest"]);
    }

    command.args([
        // yuv444p (full chroma, no subsampling) + crf 0 = lossless
        // libx264 - screen content (flat fills, text edges) shows
        // visible color fringing under yuv420p's 2x2 subsampling.
        // Bigger files and a profile not every player supports,
        // but this is a QA/bug-report tool - quality wins.
        "-pix_fmt",
        "yuv444p",
        "-c:v",
        "libx264",
        "-preset",
        "veryfast",
        "-crf",
        "0",
    ]);

    if audio_source.is_some() {
        command.args(["-c:a", "aac", "-b:a", "192k"]);
    }

    command.args(["-movflags", "+faststart", output_path]);
    command.stdin(Stdio::piped());

    unsafe {
        command.pre_exec(|| nix::unistd::setpgid(Pid::from_raw(0), Pid::from_raw(0)).map_err(std::io::Error::from));
    }

    command.spawn()
}

/// The captured buffer's stride can be wider than width * bytes-per-pixel
/// (compositor-side row alignment); ffmpeg's rawvideo demuxer assumes
/// tightly packed rows, so pad bytes have to be dropped per row rather
/// than writing the buffer to ffmpeg in one shot. Unlike the C original's
/// write_all(), no manual EINTR retry loop is needed here - `Write::write_all`
/// already retries on `ErrorKind::Interrupted` internally.
fn write_frame(stdin: &mut impl Write, rec: &Recorder) -> std::io::Result<()> {
    let mmap = rec.mmap.as_ref().expect("write_frame called before the first buffer was allocated");
    let row_bytes = rec.width as usize * 4;

    for y in 0..rec.height as usize {
        let start = y * rec.stride as usize;
        stdin.write_all(&mmap[start..start + row_bytes])?;
    }

    Ok(())
}

struct Args {
    output_path: Option<String>,
    duration_seconds: u64,
    fps: u32,
    audio: bool,
}

fn parse_args() -> Result<Args, ExitCode> {
    let mut output_path = None;
    let mut duration_seconds = 0u64;
    let mut fps = DEFAULT_FPS;
    let mut audio = true;

    let args: Vec<String> = std::env::args().collect();
    let mut i = 1;
    while i < args.len() {
        match args[i].as_str() {
            "-o" | "--output" if i + 1 < args.len() => {
                i += 1;
                output_path = Some(args[i].clone());
            }
            "-d" | "--duration" if i + 1 < args.len() => {
                i += 1;
                duration_seconds = args[i].parse().unwrap_or(0);
            }
            "-r" | "--fps" if i + 1 < args.len() => {
                i += 1;
                fps = args[i].parse().unwrap_or(0);
            }
            "--no-audio" => {
                audio = false;
            }
            "-h" | "--help" => {
                println!(
                    "Usage: {} [-o FILE] [-d SECONDS] [-r FPS] [--no-audio] [FILE]\n\
                     Records the handheld's screen (and its system audio, by\n\
                     default) to an MP4 until Ctrl-C or -d elapses.\n\
                     \x20 -o, --output FILE     output path (default: handheld-demo-<timestamp>.mp4)\n\
                     \x20 -d, --duration SECS   stop automatically after this many seconds\n\
                     \x20 -r, --fps FPS         capture rate (default: {DEFAULT_FPS})\n\
                     \x20     --no-audio        video only, skip capturing system audio",
                    args[0]
                );
                return Err(ExitCode::SUCCESS);
            }
            arg if !arg.starts_with('-') && output_path.is_none() => {
                output_path = Some(arg.to_string());
            }
            _ => {}
        }
        i += 1;
    }

    Ok(Args { output_path, duration_seconds, fps, audio })
}

fn main() -> ExitCode {
    let args = match parse_args() {
        Ok(args) => args,
        Err(code) => return code,
    };

    let output_path = args.output_path.unwrap_or_else(|| {
        let stamp = chrono::Local::now().format("%Y%m%d-%H%M%S");
        format!("handheld-demo-{stamp}.mp4")
    });

    if args.fps == 0 {
        eprintln!("fps must be positive");
        return ExitCode::FAILURE;
    }

    if !program_in_path("ffmpeg") {
        eprintln!("ffmpeg not found. Install it first, e.g.:\n  sudo apt install ffmpeg");
        return ExitCode::FAILURE;
    }

    if std::env::var_os("WAYLAND_DISPLAY").is_none() {
        match find_wayland_display() {
            Some(display) => {
                eprintln!("WAYLAND_DISPLAY not set; using {display}");
                std::env::set_var("WAYLAND_DISPLAY", display);
            }
            None => {
                eprintln!(
                    "WAYLAND_DISPLAY is not set and could not be guessed.\n\
                     Run this as the user with the handheld session open, or set\n\
                     WAYLAND_DISPLAY yourself (see /run/user/<uid>/wayland-*)."
                );
                return ExitCode::FAILURE;
            }
        }
    }

    let conn = match Connection::connect_to_env() {
        Ok(conn) => conn,
        Err(_) => {
            eprintln!("cannot connect to a Wayland display (is WAYLAND_DISPLAY set?)");
            return ExitCode::FAILURE;
        }
    };

    let mut event_queue = conn.new_event_queue();
    let qh = event_queue.handle();
    let display = conn.display();
    display.get_registry(&qh, ());

    let mut rec = Recorder::default();
    if event_queue.roundtrip(&mut rec).is_err() {
        eprintln!("Wayland roundtrip failed");
        return ExitCode::FAILURE;
    }

    if rec.screencopy.is_none() {
        eprintln!(
            "compositor does not offer zwlr_screencopy_manager_v1.\n\
             Start it with --add-wayland-extensions=zwlr_screencopy_manager_v1"
        );
        return ExitCode::FAILURE;
    }
    if rec.shm.is_none() || rec.output.is_none() {
        eprintln!("compositor did not advertise wl_shm and wl_output");
        return ExitCode::FAILURE;
    }

    // Safety: both handlers only ever touch a `static AtomicBool`, which is
    // async-signal-safe.
    unsafe {
        let _ = signal(Signal::SIGINT, SigHandler::Handler(on_stop_signal));
        let _ = signal(Signal::SIGTERM, SigHandler::Handler(on_stop_signal));
    }

    // Capture one frame up front just to learn the pixel format, before
    // spawning ffmpeg (which needs it on its own command line).
    {
        let screencopy = rec.screencopy.as_ref().unwrap();
        let output = rec.output.as_ref().unwrap();
        let frame = screencopy.capture_output(0, output, &qh, ());

        if !dispatch_until_frame_done(&mut event_queue, &mut rec) || rec.failed {
            eprintln!("initial screen capture failed");
            frame.destroy();
            return ExitCode::FAILURE;
        }
        frame.destroy();
    }

    let Some(pix_fmt) = rec.format.and_then(ffmpeg_pix_fmt) else {
        eprintln!("unsupported pixel format {:?}", rec.format);
        return ExitCode::FAILURE;
    };

    let pulse_server = pulse_server();
    let audio_source = if args.audio {
        match default_monitor_source() {
            Some(source) => Some(source),
            None => {
                eprintln!("could not determine the default audio sink's monitor; recording video only");
                None
            }
        }
    } else {
        None
    };
    let mut ffmpeg = match spawn_ffmpeg(
        &output_path,
        rec.width,
        rec.height,
        args.fps,
        pix_fmt,
        audio_source.as_deref(),
        pulse_server.as_deref(),
    ) {
        Ok(child) => child,
        Err(error) => {
            eprintln!("cannot start ffmpeg: {error}");
            return ExitCode::FAILURE;
        }
    };
    let mut ffmpeg_stdin = ffmpeg.stdin.take().expect("stdin was requested as piped");

    let mut frame_count = 0u32;
    if write_frame(&mut ffmpeg_stdin, &rec).is_ok() {
        frame_count = 1;

        eprintln!(
            "recording {}x{} at {} fps{} to {output_path}{} - Ctrl-C to stop",
            rec.width,
            rec.height,
            args.fps,
            if audio_source.is_some() { " with audio" } else { " (video only)" },
            if args.duration_seconds > 0 { " (auto-stops)" } else { "" }
        );

        let start_time = Instant::now();
        let frame_interval = Duration::from_secs_f64(1.0 / args.fps as f64);
        let mut next_due = start_time + frame_interval;

        while !stop_requested() {
            if args.duration_seconds > 0 && start_time.elapsed() >= Duration::from_secs(args.duration_seconds) {
                break;
            }

            let now = Instant::now();
            if now < next_due {
                std::thread::sleep(next_due - now);
            }
            next_due += frame_interval;

            rec.ready = false;
            rec.failed = false;
            let screencopy = rec.screencopy.as_ref().unwrap();
            let output = rec.output.as_ref().unwrap();
            let frame = screencopy.capture_output(0, output, &qh, ());

            if !dispatch_until_frame_done(&mut event_queue, &mut rec) {
                frame.destroy();
                break; // stop_requested(), or the compositor connection died
            }

            if rec.failed {
                eprintln!("dropped a frame (compositor reported failure)");
                frame.destroy();
                continue;
            }

            if write_frame(&mut ffmpeg_stdin, &rec).is_err() {
                eprintln!("failed writing to ffmpeg");
                frame.destroy();
                break;
            }
            frame_count += 1;

            frame.destroy();
        }
    } else {
        eprintln!("failed writing to ffmpeg");
    }

    // EOF tells ffmpeg to finish encoding and finalize the file (write the
    // moov atom, etc.) - wait() lets that actually happen before this
    // process, and the ssh command that ran it, exits.
    drop(ffmpeg_stdin);
    let status = ffmpeg.wait();

    match status {
        Ok(status) if status.success() => {
            eprintln!("wrote {output_path} ({frame_count} frames, ~{:.1}s)", frame_count as f64 / args.fps as f64);
            ExitCode::SUCCESS
        }
        _ => {
            eprintln!("ffmpeg exited abnormally; {output_path} may be incomplete");
            ExitCode::FAILURE
        }
    }
}
