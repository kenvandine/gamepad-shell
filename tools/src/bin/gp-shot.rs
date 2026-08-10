// Gamepad Shell - capture the screen of a running handheld session
//
// A minimal wlr-screencopy client - compositor/main.cpp enables the
// protocol unconditionally, so nothing extra needs to be passed to
// gamepad-compositor to use this, real device or nested dev session
// alike.
//
// Intended for development, QA and bug reports, where "what does it
// actually look like" is otherwise surprisingly hard to answer on a
// device. On a strict-confinement snap build, exposed as the
// `gamepad-shell.screenshot` app (see snap/snapcraft.yaml); the plain
// Cargo binary here is still `gp-shot`, installed as usr/bin/gp-shot.
//
// Copyright (C) 2026 Canonical Ltd.
// SPDX-License-Identifier: GPL-3.0-or-later

use std::os::fd::AsFd;
use std::process::ExitCode;

use wayland_client::protocol::{wl_buffer, wl_output, wl_registry, wl_shm, wl_shm_pool};
use wayland_client::{delegate_noop, Connection, Dispatch, QueueHandle};
use wayland_protocols_wlr::screencopy::v1::client::{
    zwlr_screencopy_frame_v1, zwlr_screencopy_manager_v1,
};

#[derive(Default)]
struct Shot {
    shm: Option<wl_shm::WlShm>,
    screencopy: Option<zwlr_screencopy_manager_v1::ZwlrScreencopyManagerV1>,
    output: Option<wl_output::WlOutput>,

    width: u32,
    height: u32,
    stride: u32,
    format: Option<wl_shm::Format>,

    mmap: Option<memmap2::MmapMut>,

    y_invert: bool,
    ready: bool,
    failed: bool,
}

impl Dispatch<wl_registry::WlRegistry, ()> for Shot {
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

fn create_shm_buffer(state: &mut Shot, qh: &QueueHandle<Shot>) -> Option<wl_buffer::WlBuffer> {
    let shm = state.shm.as_ref()?;
    let format = state.format?;
    let size = state.stride as usize * state.height as usize;

    let file = tempfile::tempfile().ok()?;
    file.set_len(size as u64).ok()?;

    // Safety: `file` is a private, freshly-created temp file that nothing
    // else can be concurrently resizing or unlinking out from under us.
    let mmap = unsafe { memmap2::MmapMut::map_mut(&file).ok()? };

    let pool = shm.create_pool(file.as_fd(), size as i32, qh, ());
    let buffer = pool.create_buffer(
        0,
        state.width as i32,
        state.height as i32,
        state.stride as i32,
        format,
        qh,
        (),
    );
    pool.destroy();

    state.mmap = Some(mmap);

    Some(buffer)
}

impl Dispatch<zwlr_screencopy_frame_v1::ZwlrScreencopyFrameV1, ()> for Shot {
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

                match create_shm_buffer(state, qh) {
                    Some(buffer) => frame.copy(&buffer),
                    None => state.failed = true,
                }
            }
            Event::Flags { flags } => {
                let flags = flags
                    .into_result()
                    .unwrap_or(zwlr_screencopy_frame_v1::Flags::empty());
                state.y_invert = flags.contains(zwlr_screencopy_frame_v1::Flags::YInvert);
            }
            Event::Ready { .. } => state.ready = true,
            Event::Failed => state.failed = true,
            _ => {}
        }
    }
}

delegate_noop!(Shot: ignore wl_shm::WlShm);
delegate_noop!(Shot: ignore wl_output::WlOutput);
delegate_noop!(Shot: ignore wl_shm_pool::WlShmPool);
delegate_noop!(Shot: ignore wl_buffer::WlBuffer);
delegate_noop!(Shot: ignore zwlr_screencopy_manager_v1::ZwlrScreencopyManagerV1);

/// Wayland shm formats are little-endian packed; `image` wants RGBA bytes.
fn rgba_from_shot(shot: &Shot) -> Option<image::RgbaImage> {
    let mmap = shot.mmap.as_ref()?;
    let swap_rb = match shot.format? {
        wl_shm::Format::Xrgb8888 | wl_shm::Format::Argb8888 => true, // stored BGRA in memory
        wl_shm::Format::Xbgr8888 | wl_shm::Format::Abgr8888 => false,
        other => {
            eprintln!("unsupported pixel format {other:?}");
            return None;
        }
    };

    let mut rgba = vec![0u8; (shot.width * shot.height * 4) as usize];

    for y in 0..shot.height {
        let source_row = if shot.y_invert { shot.height - 1 - y } else { y };
        let src_start = source_row as usize * shot.stride as usize;
        let src = &mmap[src_start..src_start + shot.width as usize * 4];
        let dst_start = y as usize * shot.width as usize * 4;
        let dst = &mut rgba[dst_start..dst_start + shot.width as usize * 4];

        for x in 0..shot.width as usize {
            let b0 = src[x * 4];
            let b1 = src[x * 4 + 1];
            let b2 = src[x * 4 + 2];

            dst[x * 4] = if swap_rb { b2 } else { b0 };
            dst[x * 4 + 1] = b1;
            dst[x * 4 + 2] = if swap_rb { b0 } else { b2 };
            dst[x * 4 + 3] = 0xFF; // the screen is opaque by definition
        }
    }

    image::RgbaImage::from_raw(shot.width, shot.height, rgba)
}

fn main() -> ExitCode {
    let path = std::env::args().nth(1).unwrap_or_else(|| "handheld-screenshot.png".to_string());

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

    let mut shot = Shot::default();

    if event_queue.roundtrip(&mut shot).is_err() {
        eprintln!("Wayland roundtrip failed");
        return ExitCode::FAILURE;
    }

    let (Some(screencopy), Some(output)) = (&shot.screencopy, &shot.output) else {
        eprintln!(
            "compositor does not offer zwlr_screencopy_manager_v1.\n\
             Start it with --add-wayland-extensions=zwlr_screencopy_manager_v1"
        );
        return ExitCode::FAILURE;
    };

    if shot.shm.is_none() {
        eprintln!("compositor did not advertise wl_shm");
        return ExitCode::FAILURE;
    }

    screencopy.capture_output(0, output, &qh, ());

    while !shot.ready && !shot.failed {
        if event_queue.blocking_dispatch(&mut shot).is_err() {
            break;
        }
    }

    if shot.failed || !shot.ready {
        eprintln!("screen capture failed");
        return ExitCode::FAILURE;
    }

    let Some(image) = rgba_from_shot(&shot) else {
        return ExitCode::FAILURE;
    };

    if let Err(error) = image.save(&path) {
        eprintln!("cannot write {path}: {error}");
        return ExitCode::FAILURE;
    }

    println!("wrote {path} ({}x{})", shot.width, shot.height);

    ExitCode::SUCCESS
}
