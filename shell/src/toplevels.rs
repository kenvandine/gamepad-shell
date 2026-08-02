// Ubuntu Handheld Shell - running application tracking
//
// Wraps zwlr_foreign_toplevel_management_v1, which is how the shell learns
// what is running without being the compositor. The compositor only offers
// this protocol to the shell binary itself. Direct port of
// shell/hh-toplevels.c.
//
// The live client (`ToplevelClient`) borrows GDK's own Wayland connection
// rather than opening a second one: `gdk4_wayland::WaylandDisplay::wl_display()`
// hands back a `wayland-client` proxy for the same underlying libwayland
// `wl_display`, and `Proxy::backend().upgrade()` lets us reconstruct a full
// `Connection` from it. We then open our own `EventQueue` on that shared
// connection - libwayland demultiplexes incoming messages by queue itself
// (that is what `wl_display_create_queue` et al. are for), so GDK's own
// main-loop integration keeps reading the socket and feeding our queue's
// buffer even though we never read the fd ourselves. All we have to do is
// periodically call `dispatch_pending()` (never a blocking read) to drain
// whatever GDK already demultiplexed for us - see `dispatch()`.
//
// Copyright (C) 2026 Canonical Ltd.
// SPDX-License-Identifier: GPL-3.0-or-later

use gio::prelude::*;
use gio_unix::DesktopAppInfo;

use gdk4_wayland::{gdk, WaylandDisplay};
use gdk4_wayland::gdk::prelude::*;
use wayland_client::protocol::{wl_registry, wl_seat};
use wayland_client::{event_created_child, Connection, Dispatch, EventQueue, Proxy, QueueHandle};
use wayland_protocols_wlr::foreign_toplevel::v1::client::zwlr_foreign_toplevel_handle_v1::{
    self, ZwlrForeignToplevelHandleV1,
};
use wayland_protocols_wlr::foreign_toplevel::v1::client::zwlr_foreign_toplevel_manager_v1::{
    self, ZwlrForeignToplevelManagerV1,
};

const FOREIGN_TOPLEVEL_VERSION: u32 = 3;
/// zwlr_foreign_toplevel_handle_v1's "state" enum value for "activated" -
/// the wire protocol sends the `state` event's contents as a raw byte
/// array (packed little/native-endian u32s) rather than a typed list, so
/// this is compared against manually rather than through a generated enum.
const STATE_ACTIVATED: u32 = 2;

#[derive(Clone, Debug)]
pub struct Toplevel {
    pub id: u64,
    pub title: Option<String>,
    pub app_id: Option<String>,
    pub activated: bool,
    pub closed: bool,
}

impl Toplevel {
    pub fn new(id: u64) -> Self {
        Self { id, title: None, app_id: None, activated: false, closed: false }
    }
}

/// MRU reordering: moves the toplevel with the given `id` to the front of
/// `items`, a no-op if it is already there or not found. Keeping the
/// model in most-recently-used order is what lets the switcher default to
/// "the app you were just in".
pub fn move_to_front(items: &mut Vec<Toplevel>, id: u64) {
    let Some(position) = items.iter().position(|t| t.id == id) else { return };
    if position == 0 {
        return;
    }
    let item = items.remove(position);
    items.insert(0, item);
}

/// Toolkits set app_id from a few different places, so try the obvious
/// spellings before falling back to a StartupWMClass scan.
pub fn resolve_app_info(app_id: Option<&str>) -> Option<gio::AppInfo> {
    let app_id = app_id.filter(|id| !id.is_empty())?;

    let desktop_id = format!("{app_id}.desktop");
    if let Some(info) = DesktopAppInfo::new(&desktop_id) {
        return Some(info.upcast());
    }

    let lowered = desktop_id.to_lowercase();
    if let Some(info) = DesktopAppInfo::new(&lowered) {
        return Some(info.upcast());
    }

    for info in gio::AppInfo::all() {
        let Some(desktop_info) = info.downcast_ref::<DesktopAppInfo>() else { continue };
        let Some(wm_class) = desktop_info.startup_wm_class() else { continue };
        if wm_class.as_str().eq_ignore_ascii_case(app_id) {
            return Some(info);
        }
    }

    None
}

// -------------------------------------------------------------- live client

struct Entry {
    handle: ZwlrForeignToplevelHandleV1,
    toplevel: Toplevel,
    pending_title: Option<String>,
    pending_app_id: Option<String>,
    pending_activated: bool,
}

#[derive(Default)]
struct ToplevelState {
    manager: Option<ZwlrForeignToplevelManagerV1>,
    seat: Option<wl_seat::WlSeat>,
    entries: Vec<Entry>,
    next_id: u64,
    /// Set whenever `entries` (or a member's title/app_id/activated/closed)
    /// changes; `ToplevelClient::dispatch()` reports and clears it, so a
    /// caller only has to rebuild its own UI when something actually moved.
    changed: bool,
}

impl Dispatch<wl_registry::WlRegistry, ()> for ToplevelState {
    fn event(
        state: &mut Self,
        registry: &wl_registry::WlRegistry,
        event: wl_registry::Event,
        _: &(),
        _: &Connection,
        qh: &QueueHandle<Self>,
    ) {
        let wl_registry::Event::Global { name, interface, version } = event else { return };

        if interface == ZwlrForeignToplevelManagerV1::interface().name {
            state.manager = Some(registry.bind::<ZwlrForeignToplevelManagerV1, _, _>(
                name,
                version.min(FOREIGN_TOPLEVEL_VERSION),
                qh,
                (),
            ));
        }
    }
}

impl Dispatch<ZwlrForeignToplevelManagerV1, ()> for ToplevelState {
    fn event(
        state: &mut Self,
        _manager: &ZwlrForeignToplevelManagerV1,
        event: zwlr_foreign_toplevel_manager_v1::Event,
        _: &(),
        _: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
        use zwlr_foreign_toplevel_manager_v1::Event;

        match event {
            Event::Toplevel { toplevel } => {
                let id = state.next_id;
                state.next_id += 1;

                // New windows go to the front: the user just asked for
                // this one - matches manager_toplevel()'s comment.
                state.entries.insert(
                    0,
                    Entry {
                        handle: toplevel,
                        toplevel: Toplevel::new(id),
                        pending_title: None,
                        pending_app_id: None,
                        pending_activated: false,
                    },
                );
                state.changed = true;
            }
            Event::Finished => {
                state.manager = None;
                if !state.entries.is_empty() {
                    state.entries.clear();
                    state.changed = true;
                }
            }
            _ => {}
        }
    }

    event_created_child!(ToplevelState, ZwlrForeignToplevelManagerV1, [
        zwlr_foreign_toplevel_manager_v1::EVT_TOPLEVEL_OPCODE => (ZwlrForeignToplevelHandleV1, ()),
    ]);
}

impl Dispatch<ZwlrForeignToplevelHandleV1, ()> for ToplevelState {
    fn event(
        state: &mut Self,
        handle: &ZwlrForeignToplevelHandleV1,
        event: zwlr_foreign_toplevel_handle_v1::Event,
        _: &(),
        _: &Connection,
        _qh: &QueueHandle<Self>,
    ) {
        use zwlr_foreign_toplevel_handle_v1::Event;

        let Some(index) = state.entries.iter().position(|entry| &entry.handle == handle) else { return };

        match event {
            Event::Title { title } => state.entries[index].pending_title = Some(title),
            Event::AppId { app_id } => state.entries[index].pending_app_id = Some(app_id),
            Event::State { state: bytes } => {
                state.entries[index].pending_activated = bytes
                    .chunks_exact(4)
                    .any(|word| u32::from_ne_bytes(word.try_into().unwrap()) == STATE_ACTIVATED);
            }
            // Atomically applies whatever title/app_id/state events came
            // before it - matches handle_done()'s change-then-notify shape.
            Event::Done => {
                let entry = &mut state.entries[index];
                let mut activated_now = false;

                if entry.pending_title != entry.toplevel.title {
                    entry.toplevel.title = entry.pending_title.clone();
                    state.changed = true;
                }
                if entry.pending_app_id != entry.toplevel.app_id {
                    entry.toplevel.app_id = entry.pending_app_id.clone();
                    state.changed = true;
                }
                if entry.toplevel.activated != entry.pending_activated {
                    entry.toplevel.activated = entry.pending_activated;
                    activated_now = entry.toplevel.activated;
                    state.changed = true;
                }

                // Keeping the model in most-recently-used order is what
                // lets the switcher default to "the app you were in
                // before this one" - same as move_to_front().
                if activated_now && index != 0 {
                    let entry = state.entries.remove(index);
                    state.entries.insert(0, entry);
                }
            }
            Event::Closed => {
                state.entries[index].toplevel.closed = true;
                state.entries.remove(index);
                state.changed = true;
            }
            _ => {}
        }
    }
}

/// Live handle to the compositor's running-application list. Only the
/// shell's own compositor offers this protocol, so `new()` returns `None`
/// both off-Wayland and when running nested/standalone without it - see
/// `hh_toplevel_manager_new()`'s doc comment.
pub struct ToplevelClient {
    /// Kept alive so the reconstructed connection (and the shared backend
    /// it wraps) outlives `event_queue`; requests are flushed through it
    /// explicitly in `activate()`/`close()` since nothing else pumps it.
    connection: Connection,
    event_queue: EventQueue<ToplevelState>,
    state: ToplevelState,
}

impl ToplevelClient {
    pub fn new(display: &gdk::Display) -> Option<Self> {
        let wayland_display = display.downcast_ref::<WaylandDisplay>()?;
        let wl_display = wayland_display.wl_display()?;

        let backend = wl_display.backend().upgrade()?;
        let connection = Connection::from_backend(backend);
        let mut event_queue = connection.new_event_queue::<ToplevelState>();
        let qh = event_queue.handle();

        let mut state = ToplevelState::default();
        state.seat = display
            .default_seat()
            .and_then(|seat| seat.downcast::<gdk4_wayland::WaylandSeat>().ok())
            .and_then(|seat| seat.wl_seat());

        wl_display.get_registry(&qh, ());

        // Two round trips: the first delivers the globals, the second
        // delivers the toplevels the manager announces as soon as it is
        // bound - same reasoning as hh_toplevel_manager_new().
        if event_queue.roundtrip(&mut state).is_err() {
            return None;
        }
        if state.manager.is_none() {
            tracing::warn!(
                "compositor did not offer zwlr_foreign_toplevel_manager_v1; app switching is unavailable"
            );
            return None;
        }
        if event_queue.roundtrip(&mut state).is_err() {
            return None;
        }

        state.changed = false; // the initial snapshot is not a "change"
        Some(Self { connection, event_queue, state })
    }

    pub fn items(&self) -> impl Iterator<Item = &Toplevel> {
        self.state.entries.iter().map(|entry| &entry.toplevel)
    }

    /// Raise and focus - what makes the switcher a switcher.
    pub fn activate(&self, id: u64) {
        let Some(entry) = self.state.entries.iter().find(|entry| entry.toplevel.id == id) else { return };
        let Some(seat) = &self.state.seat else { return };

        // A minimised toplevel would otherwise be raised but stay hidden.
        entry.handle.unset_minimized();
        entry.handle.activate(seat);
        let _ = self.connection.flush();
    }

    /// Politely ask the application to quit.
    pub fn close(&self, id: u64) {
        let Some(entry) = self.state.entries.iter().find(|entry| entry.toplevel.id == id) else { return };
        entry.handle.close();
        let _ = self.connection.flush();
    }

    /// Drains events GDK's own main loop has already read off the wire and
    /// sorted into our queue - never a blocking read, see the module doc
    /// comment. Returns `true` if `items()` changed since the last call.
    pub fn dispatch(&mut self) -> bool {
        let _ = self.event_queue.dispatch_pending(&mut self.state);
        std::mem::take(&mut self.state.changed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::{test_lock, xdg_paths};

    #[test]
    fn move_to_front_already_first_is_a_no_op() {
        let mut items = vec![Toplevel::new(1), Toplevel::new(2)];
        move_to_front(&mut items, 1);
        assert_eq!(items[0].id, 1);
    }

    #[test]
    fn move_to_front_moves_middle_item_to_front() {
        let mut items = vec![Toplevel::new(1), Toplevel::new(2), Toplevel::new(3)];
        move_to_front(&mut items, 3);
        assert_eq!(items.iter().map(|t| t.id).collect::<Vec<_>>(), vec![3, 1, 2]);
    }

    #[test]
    fn move_to_front_item_not_in_model_is_a_no_op() {
        let mut items = vec![Toplevel::new(1)];
        move_to_front(&mut items, 999); // must not panic
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].id, 1);
    }

    #[test]
    fn resolve_app_info_null_and_empty() {
        let _guard = test_lock().lock().unwrap();
        xdg_paths();

        assert!(resolve_app_info(None).is_none());
        assert!(resolve_app_info(Some("")).is_none());
    }

    #[test]
    fn resolve_app_info_exact_id_match() {
        let _guard = test_lock().lock().unwrap();
        xdg_paths();

        let info = resolve_app_info(Some("normal-one")).expect("should resolve");
        assert_eq!(info.id().as_deref(), Some("normal-one.desktop"));
    }

    #[test]
    fn resolve_app_info_lowercased_fallback() {
        let _guard = test_lock().lock().unwrap();
        xdg_paths();

        let info = resolve_app_info(Some("Normal-One")).expect("should resolve");
        assert_eq!(info.id().as_deref(), Some("normal-one.desktop"));
    }

    #[test]
    fn resolve_app_info_startup_wm_class_fallback() {
        let _guard = test_lock().lock().unwrap();
        xdg_paths();

        let info = resolve_app_info(Some("foo.bar")).expect("should resolve");
        assert_eq!(info.id().as_deref(), Some("wm-class-app.desktop"));
    }

    #[test]
    fn resolve_app_info_wm_class_match_is_case_insensitive() {
        let _guard = test_lock().lock().unwrap();
        xdg_paths();

        let info = resolve_app_info(Some("FOO.BAR")).expect("should resolve");
        assert_eq!(info.id().as_deref(), Some("wm-class-app.desktop"));
    }

    #[test]
    fn resolve_app_info_no_match_is_null() {
        let _guard = test_lock().lock().unwrap();
        xdg_paths();

        assert!(resolve_app_info(Some("nothing-matches-this")).is_none());
    }
}
