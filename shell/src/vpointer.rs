// Ubuntu Handheld Shell - synthetic pointer input
//
// Wraps zwlr_virtual_pointer_manager_v1, which lets the shell drive the
// pointer of whatever surface it is over - a desktop app with no gamepad
// support of its own, or the shell's own launcher. The compositor only
// offers this protocol to the shell binary itself, the same way it gates
// layer-shell, foreign-toplevel and the virtual keyboard. Direct port of
// shell/hh-vpointer.c; the live client borrows GDK's Wayland connection
// the same way vkbd.rs's VkbdClient does - see that module's doc comment
// for why.
//
// Copyright (C) 2026 Canonical Ltd.
// SPDX-License-Identifier: GPL-3.0-or-later

use gdk4_wayland::gdk::prelude::*;
use gdk4_wayland::{gdk, WaylandDisplay};
use wayland_client::protocol::wl_pointer::ButtonState;
use wayland_client::protocol::wl_registry;
use wayland_client::{Connection, Dispatch, Proxy, QueueHandle};
use wayland_protocols_wlr::virtual_pointer::v1::client::zwlr_virtual_pointer_manager_v1::ZwlrVirtualPointerManagerV1;
use wayland_protocols_wlr::virtual_pointer::v1::client::zwlr_virtual_pointer_v1::ZwlrVirtualPointerV1;

#[derive(Default)]
struct VpointerState {
    manager: Option<ZwlrVirtualPointerManagerV1>,
}

impl Dispatch<wl_registry::WlRegistry, ()> for VpointerState {
    fn event(
        state: &mut Self,
        registry: &wl_registry::WlRegistry,
        event: wl_registry::Event,
        _: &(),
        _: &Connection,
        qh: &QueueHandle<Self>,
    ) {
        let wl_registry::Event::Global { name, interface, version } = event else { return };

        if interface == ZwlrVirtualPointerManagerV1::interface().name {
            state.manager = Some(registry.bind::<ZwlrVirtualPointerManagerV1, _, _>(name, version.min(1), qh, ()));
        }
    }
}

wayland_client::delegate_noop!(VpointerState: ignore ZwlrVirtualPointerManagerV1);
wayland_client::delegate_noop!(VpointerState: ignore ZwlrVirtualPointerV1);

fn current_time_ms() -> u32 {
    let now = std::time::Duration::from(nix::time::clock_gettime(nix::time::ClockId::CLOCK_MONOTONIC).expect("clock_gettime"));
    now.as_millis() as u32
}

/// Live handle to the compositor's virtual pointer. `None` both off-
/// Wayland and when the compositor does not offer the protocol - see
/// `hh_vpointer_new()`'s doc comment.
pub struct VpointerClient {
    /// Kept alive so the reconstructed connection outlives the pointer
    /// object; every send flushes through it explicitly since nothing
    /// else pumps it (mirrors VkbdClient's same field).
    connection: Connection,
    pointer: ZwlrVirtualPointerV1,
}

impl VpointerClient {
    pub fn new(display: &gdk::Display) -> Option<Self> {
        let wayland_display = display.downcast_ref::<WaylandDisplay>()?;
        let wl_display = wayland_display.wl_display()?;
        let seat = display
            .default_seat()
            .and_then(|seat| seat.downcast::<gdk4_wayland::WaylandSeat>().ok())
            .and_then(|seat| seat.wl_seat())?;

        let backend = wl_display.backend().upgrade()?;
        let connection = Connection::from_backend(backend);
        let mut event_queue = connection.new_event_queue::<VpointerState>();
        let qh = event_queue.handle();

        let mut state = VpointerState::default();
        wl_display.get_registry(&qh, ());
        event_queue.roundtrip(&mut state).ok()?;

        let Some(manager) = state.manager else {
            tracing::info!("compositor does not offer zwlr_virtual_pointer_manager_v1; stick-as-pointer is disabled");
            return None;
        };

        let pointer = manager.create_virtual_pointer(Some(&seat), &qh, ());
        let _ = connection.flush();

        Some(Self { connection, pointer })
    }

    /// Direct port of hh_vpointer_send_motion_absolute().
    pub fn send_motion_absolute(&self, x: f64, y: f64, width: i32, height: i32) {
        if width <= 0 || height <= 0 {
            return;
        }

        let x = x.clamp(0.0, width as f64) as u32;
        let y = y.clamp(0.0, height as f64) as u32;

        self.pointer.motion_absolute(current_time_ms(), x, y, width as u32, height as u32);
        self.pointer.frame();
        let _ = self.connection.flush();
    }

    /// Direct port of hh_vpointer_send_button().
    pub fn send_button(&self, button: u32, pressed: bool) {
        let state = if pressed { ButtonState::Pressed } else { ButtonState::Released };

        self.pointer.button(current_time_ms(), button, state);
        self.pointer.frame();
        let _ = self.connection.flush();
    }
}
