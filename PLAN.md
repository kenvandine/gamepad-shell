# Ubuntu Handheld Shell — design and implementation plan

A Wayland desktop shell for handheld gaming devices, built on the Mir
compositor, driven entirely by a game controller, themed as Ubuntu 26.04
"Resolute Raccoon".

This document is the working design record: what was built, why it was built
that way, what is verified, and what is left.

---

## 1. Goals

From the original request:

| # | Requirement | Where it lives |
| --- | --- | --- |
| G1 | Wayland shell on the Mir compositor | `compositor/` |
| G2 | Controller-friendly launcher over a curated desktop-file list | `shell/hh-app-catalog.c`, `shell/main.c` |
| G3 | Launch selected apps fullscreen | `compositor/handheld_window_manager.cpp` |
| G4 | Controller-friendly app switching (Alt-Tab equivalent) | `shell/hh-toplevels.c`, `shell/main.c` |
| G5 | Standard Linux/freedesktop mechanisms for config and app discovery | XDG dirs, GSettings, `GDesktopAppInfo`, evdev |
| G6 | Slick, polished, Ubuntu 26.04 Yaru theming + default wallpaper | `shell/style.css` |
| G7 | Appears as a session in GDM; autologin for OEM, manual for testing | `data/` |
| G8 | QEMU emulator matching a Steam Deck panel, Xbox controller input | `emulator/` |
| G9 | Emulator image is Ubuntu 26.04 desktop, `ubuntu` user autologin, shell installed as a `.deb`, create + update workflows | `emulator/`, `debian/` |
| G10 | Debian packaging | `debian/` |

---

## 2. Architecture

```
                      ┌──────────────────────────────────────────┐
                      │  ubuntu-handheld-compositor  (C++/MirAL) │
                      │                                          │
   evdev ────────────►│  • fullscreen-only window policy         │
   (gamepad, direct)  │  • global shortcut event filter          │
        │             │  • layer-shell + foreign-toplevel,       │
        │             │    granted only to the shell binary      │
        │             │  • control socket (owner)                │
        │             └───────────┬──────────────────────────────┘
        │                         │ Wayland          ▲ unix socket
        │                         ▼                  │ (newline protocol)
        │             ┌──────────────────────────────┴───────────┐
        └────────────►│  ubuntu-handheld-shell  (C/GTK4/libadwaita)│
                      │                                          │
                      │  background layer  → wallpaper           │
                      │  overlay layer     → launcher + switcher │
                      └──────────────────────────────────────────┘
```

Two processes, deliberately:

* The **compositor** is the only thing that must be C++ (MirAL is a C++ API),
  and keeping it small keeps the risky process simple.
* The **shell** is an ordinary Wayland client. If it crashes, the compositor
  survives and can restart it; a crash in the UI never takes the display down.

### 2.1 Why these protocols

| Need | Mechanism | Why not the alternative |
| --- | --- | --- |
| Shell surfaces above fullscreen games | `zwlr_layer_shell_v1` | Mir supports it; an xdg-toplevel could not reliably sit above a fullscreen window |
| Enumerating and activating running apps | `zwlr_foreign_toplevel_manager_v1` | The shell is a client, not the compositor, so it cannot see the window list any other way. `ext_foreign_toplevel_list_v1` is read-only — it cannot activate |
| Global shortcuts | `miral::PrependEventFilter` | See §4.1 — the window-management policy never sees them |
| Controller input | Raw evdev (`/dev/input/event*`) | Wayland has **no** game-controller protocol. Reading evdev also means the shell sees the guide button while a fullscreen game holds keyboard focus |

Both privileged protocols are granted with `conditionally_enable()` and a
predicate that resolves the connecting client's PID to `/proc/PID/exe` and
compares it against the shell binary path. Privilege is tied to the
executable, not to a name a client could claim.

### 2.2 Control socket

`$XDG_RUNTIME_DIR/ubuntu-handheld-shell-$WAYLAND_DISPLAY.sock`, newline
delimited. The compositor binds and listens; the shell connects and retries.
Named after the display so nested test instances never collide with a real
session.

**Compositor → shell**

| Message | Meaning |
| --- | --- |
| `home-toggle` | Guide tapped / Super pressed |
| `home-show` | Force the launcher up (last app closed) |
| `overlay-hide` | An app mapped a window; get out of the way |
| `switcher-next` / `switcher-prev` | Alt-Tab stepping |
| `switcher-commit` | Alt released; activate the highlighted app |
| `apps-present` / `apps-empty` | Whether any application window exists |
| `quit-request` | Ctrl+Alt+Backspace |

**Shell → compositor**

| Message | Meaning |
| --- | --- |
| `close-active` | Ask the focused app to quit |
| `quit` | End the session |
| `ping` | Liveness check (replies `pong`) |

Ordering matters: `apps-present` **must** precede `overlay-hide`, because the
shell refuses to hide its overlay while it believes nothing is running (that
would strand the user on bare wallpaper). This was a real bug, found and
fixed during testing.

---

## 3. Component detail

### 3.1 Compositor (`compositor/`)

* `main.cpp` — MirAL wiring: extension policy, event filter, external client
  launch, environment for child apps, `CursorTheme{"Yaru"}`.
* `handheld_window_manager.{h,cpp}` — derives `miral::MinimalWindowManager`.
  * Every normal/freestyle toplevel is forced to `mir_window_state_fullscreen`
    with `server_side_decorated = false`, on map **and** on any later
    `handle_modify_window` — an app does not get to un-fullscreen itself.
  * Dialogs and utility windows are centred, not fullscreened, so file
    pickers still work.
  * Layer-shell surfaces are detected via `mir_window_state_attached` /
    non-application `depth_layer` and left alone.
  * Tracks the set of application windows so it knows when to tell the shell
    the screen is empty.
* `shell_ipc.{h,cpp}` — the control socket, registered on Mir's own main loop
  via `MirRunner::register_fd_handler`, so there is no second event loop and
  no locking.

### 3.2 Shell (`shell/`)

Written in C because GTK4, GObject and `wayland-scanner` output are all C;
C++ would only add interop friction.

| File | Responsibility |
| --- | --- |
| `main.c` | Layer surfaces, views, input routing, launching |
| `hh-app-catalog.{c,h}` | Curated app list, usage stats, live reload |
| `hh-gamepad.{c,h}` | evdev controllers, hotplug, deadzone, repeat, grab |
| `hh-toplevels.{c,h}` | `zwlr_foreign_toplevel_manager_v1` client, MRU order |
| `hh-ipc.{c,h}` | Compositor control channel with reconnect |
| `hh-status.{c,h}` | Clock, battery (UPower), network (NetworkManager) |
| `style.css` | The entire visual design |

Two windows:

1. **Background** — `GTK_LAYER_SHELL_LAYER_BACKGROUND`, keyboard `NONE`,
   exclusive zone `-1`. Wallpaper + scrim. Always mapped, so there is never a
   black flash between apps.
2. **Overlay** — `GTK_LAYER_SHELL_LAYER_OVERLAY`, keyboard `EXCLUSIVE` when
   shown. A `GtkStack` with `home` and `switcher` pages. Unmapped while a
   game is playing, which is what returns keyboard focus to the game.

#### Launcher behaviour

* Curated list resolution, most specific wins:
  1. `$XDG_CONFIG_HOME/ubuntu-handheld-shell/apps.list`
  2. `$XDG_CONFIG_DIRS/ubuntu-handheld-shell/apps.list` (`/etc/xdg` — OEM images)
  3. `/usr/share/ubuntu-handheld-shell/apps.list` (shipped default)
* Entries are freedesktop desktop-file IDs. **Not-installed entries are
  skipped silently**, so one list can ship across SKUs.
* Watched with `GFileMonitor`; edits reload the grid live.
* Empty or missing list falls back to showing everything installed, because a
  launcher you cannot launch anything from is the worse failure.
* Selecting an app that is already running **switches to it** rather than
  starting a second copy — on a handheld there is no window list to notice
  the duplicate with.
* Launch feedback: a "Starting …" banner, cleared when the compositor reports
  the window mapped, with a 20 s timeout so a failed launch cannot wedge the UI.
* Usage counts persist to `$XDG_DATA_HOME/ubuntu-handheld-shell/usage.ini`.

#### Navigation

Selection is GTK focus, moved with `gtk_widget_child_focus()`, so `GtkFlowBox`
supplies grid geometry and `GtkScrolledWindow` supplies scroll-into-view for
free. The highlight is applied as an explicit `.selected` CSS class driven by
`notify::focus-widget`, because GTK's `:focus` only paints once GTK decides
focus became "visible" through keyboard use — which never happens when the
input is a gamepad.

#### Controls

| Controller | Keyboard | Action |
| --- | --- | --- |
| Guide (tap) | `Super` | Toggle launcher |
| Guide (hold ≥380 ms) | `Alt`+`Tab` | Task switcher; release commits |
| A | `Enter` | Launch or resume |
| B | `Esc` | Back to the running app |
| X | `Delete` | Quit highlighted app |
| Y | `F5` | Curated list ⇄ all installed |
| LB / RB | `←` / `→` | Step the switcher |
| D-pad / left stick | arrows | Move around the grid |
| — | `Ctrl`+`Alt`+`Backspace` | End session |

### 3.3 Gamepad input

Direct evdev rather than SDL, for one decisive reason: **exclusive grab**.
While the overlay is open the shell issues `EVIOCGRAB` on every controller, so
navigating the launcher does not also press buttons in the game underneath.
SDL keeps its own file descriptors, so a second grabbing descriptor would
simply steal events from SDL.

The kernel's `xpad`, `hid-playstation` and `hid-nintendo` drivers already
normalise face buttons to `BTN_SOUTH`/`EAST`/`WEST`/`NORTH`, so no
per-controller mapping database is required. Devices are recognised by
`BTN_SOUTH` plus an analogue or hat axis. Hotplug via `GFileMonitor` on
`/dev/input`, with a 300 ms delay because udev applies the seat ACL just after
the node appears.

Deadzone is a generous 45 % of half-range: worn handheld sticks drift, and a
launcher that scrolls on its own is unusable.

### 3.4 Session (`data/`)

* `ubuntu-handheld.desktop` → `/usr/share/wayland-sessions/`, so it appears in
  the GDM session menu for manual testing on a desktop or laptop.
* `ubuntu-handheld-session` — sets `XDG_CURRENT_DESKTOP`, toolkit backends
  (Wayland preferred, X11 fallback for games), Yaru, `MIR_SERVER_CURSOR=null`
  (no pointer on a handheld), idle timeout; sources
  `/etc/ubuntu-handheld-shell/session.conf` for site overrides; wraps in
  `dbus-run-session` when no session bus exists.
* `com.ubuntu.HandheldShell.gschema.xml` — `wallpaper-uri`, `show-all-apps`,
  `sort-order`.
* `examples/autologin.conf` — OEM GDM autologin. Sets both
  `/etc/gdm3/custom.conf` **and** AccountsService, because GDM takes the
  session to start from AccountsService and `custom.conf` alone is not enough.

Wallpaper resolution: `com.ubuntu.HandheldShell wallpaper-uri` →
`org.gnome.desktop.background picture-uri-dark` →
`/usr/share/backgrounds/ubuntu-wallpaper-d.png` → flat gradient.

### 3.5 Emulator (`emulator/`)

* `handheld-emu-build-image` — builds the `.deb`, downloads the Ubuntu 26.04
  cloud image, generates a cloud-init seed carrying the `.deb` and the
  autologin config, boots once headless to install `ubuntu-desktop`, powers
  off by itself and verifies a `UHS-PROVISION-OK` marker.
* `handheld-emu` — boots at **1280x800** (Steam Deck LCD and OLED are both
  1280x800, 16:10, 7") with `virtio-vga-gl`, and passes a controller through
  with `virtio-input-host-pci`, which forwards the **raw evdev device** so the
  guest sees a genuine gamepad with correct buttons and axes. `usb-host` is
  documented as an alternative.
* `handheld-emu-update` — rebuilds the `.deb`, scp's it into the running VM,
  installs it and restarts the session. This is the inner development loop.

### 3.6 Packaging (`debian/`)

Single binary package, `dh` + meson buildsystem, native source format.
Depends on `mir-graphics-drivers-desktop`, Yaru, `ubuntu-wallpapers`,
`fonts-ubuntu`.

### 3.7 Development tools (`tools/`)

* `run-nested.sh` — runs the compositor as a 1280x800 window inside an
  existing desktop using Mir's X11 platform (the only platform that takes an
  exact output size), against in-tree data files. Nothing needs installing.
* `hh-shot.c` — a minimal `zwlr_screencopy_v1` client that writes a PNG.
  Screenshotting a Mir session is otherwise surprisingly hard: the host
  compositor's screenshot API is blocked, and rootless XWayland's root window
  is black. Not installed.

---

## 4. Problems hit, and what they taught

### 4.1 `handle_keyboard_event` never fires

`miral::WindowManagementPolicy::handle_keyboard_event` only receives key
events that **no client consumed**. On a handheld a fullscreen app always has
focus, so the policy saw nothing and Alt-Tab reached the game instead of the
shell. Fixed by moving global shortcuts to `miral::PrependEventFilter`, which
runs ahead of client dispatch. Confirmed with `UBUNTU_HANDHELD_DEBUG_KEYS=1`.

### 4.2 IPC ordering

`overlay-hide` was sent before `apps-present`, so the shell — still believing
nothing was running — re-showed the launcher instead of hiding it. Fixed by
reordering; documented in §2.2 because the coupling is not obvious.

### 4.3 Mir takes its socket name from `WAYLAND_DISPLAY`

Nesting inherited the host's `wayland-0`, so Mir tried to take over the host
session's socket and aborted. `run-nested.sh` now sets
`WAYLAND_DISPLAY=wayland-handheld`.

### 4.4 GTK CSS has no `transform`

Selection cannot be animated with a scale. The card therefore animates
`margin`, `padding`, `box-shadow` and `border-color`, which GTK4 does
transition, giving the same "tile grows and lights up" read.

### 4.5 Testing artefacts (not product bugs)

* GNOME's Mutter grabs `Alt`+`Tab` and `Super` before a nested session can see
  them. `UBUNTU_HANDHELD_DEBUG_KEYS=1` adds `F9`/`F10`/`F12` aliases for
  exactly this case.
* `pkill -x` silently matches nothing for names longer than 15 characters, and
  `pkill -f ubuntu-handheld-compositor` matches the killing command's own
  command line. Use `pkill -f -- '[u]buntu-handheld-compositor'`.
* XTest key injection into the nested window is unreliable under XWayland even
  with X input focus confirmed. The emulator (QEMU `sendkey` + `screendump`)
  is the reliable path for input-driven testing.

---

## 5. Status

### Verified by running it

- [x] Both binaries build clean (`-Wall -Wextra`, no warnings)
- [x] Compositor starts nested at exactly 1280x800
- [x] Shell connects to the control socket
- [x] Launcher renders: Resolute Raccoon wallpaper, Ubuntu Sans, Yaru icons,
      orange accent, status bar, hint bar — screenshot captured
- [x] Curated list filters to installed apps only (3 of ~20 entries shown)
- [x] Selection highlight and grid centring — screenshot captured
- [x] Apps launch **fullscreen and undecorated** — screenshot captured
- [x] `apps-present` / `overlay-hide` observed over IPC; overlay auto-hides
- [x] `zwlr_foreign_toplevel_manager_v1` binds successfully
- [x] Global shortcut filter receives keys ahead of clients

### Remaining

- [ ] Capture the switcher view rendering (blocked only by host input grabs;
      drive it over IPC or in the emulator)
- [ ] Build the `.deb` and run `lintian`
- [ ] Build and boot the emulator image end to end
- [ ] Verify controller passthrough with real hardware
- [ ] `README.md`

---

## 6. Deliberate non-goals

* **No windowed mode.** Fullscreen-only is the product.
* **No OSK.** The protocols are enabled; no on-screen keyboard is shipped.
* **No audio/brightness UI.** Out of the requested scope.
* **No per-controller mapping database.** The kernel already normalises the
  face buttons that matter.
* **CSD headerbars remain.** GTK apps draw their own; the compositor only
  suppresses *server-side* decorations. Irrelevant for games.
