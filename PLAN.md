# Gamepad Shell — design and implementation plan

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
| G2 | Controller-friendly launcher over a curated desktop-file list | `shell/src/app_catalog.rs`, `shell/src/main.rs` |
| G3 | Launch selected apps fullscreen | `compositor/window_manager.cpp` |
| G4 | Controller-friendly app switching (Alt-Tab equivalent) | `shell/src/toplevels.rs`, `shell/src/main.rs` |
| G5 | Standard Linux/freedesktop mechanisms for config and app discovery | XDG dirs, GSettings, `GDesktopAppInfo`, evdev |
| G6 | Slick, polished, Ubuntu 26.04 Yaru theming + default wallpaper | `shell/style.css` |
| G7 | Appears as a session in GDM; autologin for OEM, manual for testing | `data/` |
| G8 | QEMU emulator matching a Legion-Go-S-class panel, Xbox controller input | `emulator/` |
| G9 | Emulator image is Ubuntu 26.04 desktop, `ubuntu` user autologin, shell installed as a `.deb`, create + update workflows | `emulator/`, `debian/` |
| G10 | Debian packaging | `debian/` |
| G11 | Gamepad-navigable on-screen keyboard, for logging into things like a Steam account | `shell/src/osk.rs`, `shell/src/vkbd.rs` |
| G12 | Integrated Settings (About, Network, Bluetooth, Display, Time) built into the shell; nothing launches `gnome-control-center` anymore | `shell/src/settings_*.rs`, `shell/src/network_manager.rs`, `shell/src/bluetooth_manager.rs` |
| G13 | Bluetooth pairing/management, and Xbox One/PS5/Steam Controller support over both USB and Bluetooth | `shell/src/bluetooth_manager.rs`, `shell/src/gamepad.rs` |
| G14 | Integrated app store: install curated game snaps (a hand-tested catalog, not a live Snap Store search) via gamepadd's private D-Bus API (which itself calls snapd's REST API as real root), no sudo/polkit prompt, opened with Guide + X | `shell/src/app_store.rs`, `shell/src/app_store_ui.rs`, `shell/src/snapd_client.rs`, `gamepadd/src/snapd_client.rs`, [`kenvandine/gamepad-game-store`](https://github.com/kenvandine/gamepad-game-store) |

---

## 2. Architecture

```
                      ┌──────────────────────────────────────────┐
                      │  gamepad-compositor  (C++/MirAL) │
                      │                                          │
   evdev ────────────►│  • fullscreen-only window policy         │
   (gamepad, direct)  │  • global shortcut event filter          │
        │             │  • layer-shell + foreign-toplevel +      │
        │             │    virtual-keyboard, granted only to     │
        │             │    the shell binary                      │
        │             │  • control socket (owner)                │
        │             └───────────┬──────────────────────────────┘
        │                         │ Wayland          ▲ unix socket
        │                         ▼                  │ (newline protocol)
        │             ┌──────────────────────────────┴───────────┐
        └────────────►│  gamepad-shell  (C/GTK4/libadwaita)│
                      │                                          │
                      │  background layer  → wallpaper           │
                      │  overlay layer     → launcher + switcher │
                      │  keyboard layer    → on-screen keyboard  │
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
| Typing into a running app from the on-screen keyboard | `zwp_virtual_keyboard_manager_v1` | The keyboard panel is a separate surface that must not take Wayland keyboard focus away from the app; injecting synthetic key events is the only way to reach whatever surface the compositor currently has focused |

All three privileged protocols are granted with `conditionally_enable()` and a
predicate that resolves the connecting client's PID to `/proc/PID/exe` and
compares it against the shell binary path. Privilege is tied to the
executable, not to a name a client could claim.

### 2.2 Control socket

`$XDG_RUNTIME_DIR/gamepad-shell-$WAYLAND_DISPLAY.sock`, newline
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
| `osk-toggle` | `GAMEPAD_DEBUG_KEYS=1` alias for Start, for keyboard-only testing |
| `quit-request` | Ctrl+Alt+Backspace |
| `display-layouts <name,…>` | Reply to `display-list`: the named layouts `data/gamepad-compositor.display` defines |
| `display-current <name>` | The active layout, sent with `display-layouts` and again after any `display-select` |

**Shell → compositor**

| Message | Meaning |
| --- | --- |
| `close-active` | Ask the focused app to quit |
| `quit` | End the session |
| `ping` | Liveness check (replies `pong`) |
| `overlay-state <hidden\|qam\|full>` | What the overlay is showing. `full` (Home, switcher, Settings, Store) takes focus from the game so it can pause itself; `qam` and `hidden` give it back. Also keeps edge swipes off while the overlay is up |
| `display-list` | Settings > Display asking what layouts exist and which is active |
| `display-select <name>` | Settings > Display picking a layout for the *next* session start (see §4.10 — `select_layout()` does not reconfigure the running server); ignored if `<name>` isn't one `display-list` reported |

Ordering matters: `apps-present` **must** precede `overlay-hide`, because the
shell refuses to hide its overlay while it believes nothing is running (that
would strand the user on bare wallpaper). This was a real bug, found and
fixed during testing.

---

## 3. Component detail

### 3.1 Compositor (`compositor/`)

* `main.cpp` — MirAL wiring: extension policy, event filter, external client
  launch, environment for child apps, `CursorTheme{"Yaru"}`,
  `miral::DisplayConfiguration` (reads `/etc/xdg/gamepad-compositor.display`,
  see §4.6).
* `window_manager.{h,cpp}` — derives `miral::MinimalWindowManager`.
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

A pure Cargo crate using GTK4, libadwaita and gtk4-layer-shell via gtk4-rs
(lib target `gp_shell`).

| File | Responsibility |
| --- | --- |
| `main.rs` | Layer surfaces, views, input routing, launching |
| `app_catalog.rs` | Curated app list, usage stats, live reload |
| `gamepad.rs` | evdev controllers, hotplug, deadzone, repeat, grab |
| `native_gamepad.rs` | Apps that handle gamepad input themselves; keyboard-passthrough opt-out |
| `toplevels.rs` | `zwlr_foreign_toplevel_manager_v1` client, MRU order |
| `ipc.rs` | Compositor control channel with reconnect |
| `status.rs` / `status_client.rs` / `status_ui.rs` | Clock, battery (UPower), network (NetworkManager), Bluetooth — pure formatting, D-Bus client, and GTK widget kept apart |
| `vkbd.rs` | `zwp_virtual_keyboard_manager_v1` client: xkb keymap upload, char → evdev keycode |
| `osk.rs` | On-screen keyboard grid: focus navigation, Shift, key press → `vkbd.rs`, or straight into a local `GtkEditable` |
| `settings_ui.rs` | Settings page: category tile row (About/Network/Display/Time/Performance) + content pane, gamepad router for all of them |
| `settings_about_ui.rs` / `system_info.rs` | About page UI (launcher-style tile grid, live CPU/GPU/RAM usage sparklines) and its local `/proc`, `/sys`, `/etc/os-release` reads |
| `settings_network_ui.rs` / `network_manager.rs` | Network page UI (Wi-Fi scan/connect/forget, Ethernet DHCP/static) and its `NMClient` (libnm)-backed D-Bus client |
| `settings_bluetooth_ui.rs` / `bluetooth_manager.rs` | Bluetooth page UI (adapter power, discovery, pair/connect/forget) and its `org.bluez` `DBusObjectManagerClient`/`DBusProxy` wrapper + pairing agent |
| `settings_display_ui.rs` / `settings_display.rs` | Display page UI and its layout label/persisted-choice logic |
| `settings_time_ui.rs` / `timedate_manager.rs` | Time page UI and its `org.freedesktop.timedate1` client |
| `settings_perf_ui.rs` / `hud.rs` | Performance page UI and the corner performance HUD overlay |
| `app_store.rs` / `snapd_client.rs` (shell) + `gamepadd/src/snapd_client.rs` | Ubuntu Store catalog fetch/cache/search stays in the shell; install/remove/interface-connect are relayed over gamepadd's private D-Bus API to `gamepadd/src/snapd_client.rs`, which talks to snapd's REST API (`/run/snapd.socket`) as real root — no `snap` CLI, no polkit prompt. Confirmed live that `snapd-control` alone does not authorize a non-root process for install/remove, hence the split |
| `app_store_ui.rs` | Ubuntu Store page UI: card-grid browse/search, per-game detail view (screenshots, description), install/remove progress bar |
| `network_info.rs` / `network_info_ui.rs` | Debug-mode IP address display |
| `power.rs` | System reboot/power off |
| `vpointer.rs` | `zwlr_virtual_pointer_manager_v1` client for pointer emulation |
| `style.css` | The entire visual design |

Three windows:

1. **Background** — `GTK_LAYER_SHELL_LAYER_BACKGROUND`, keyboard `NONE`,
   exclusive zone `-1`. Wallpaper + scrim. Always mapped, so there is never a
   black flash between apps.
2. **Overlay** — `GTK_LAYER_SHELL_LAYER_OVERLAY`, keyboard `EXCLUSIVE` when
   shown. A `GtkStack` with `home`, `switcher` and `settings` pages. Unmapped
   while a game is playing, which is what returns keyboard focus to the game.
3. **On-screen keyboard** — `GTK_LAYER_SHELL_LAYER_OVERLAY`, anchored to the
   bottom edge, keyboard mode **always** `NONE`. It never takes Wayland
   keyboard focus, on purpose: whatever the user is typing into (a game, a
   Steam login prompt) keeps it, and keys picked on the panel go out through
   `vkbd.rs` instead. Mutually exclusive with the overlay — showing one hides
   the other — and shares the same gamepad grab bookkeeping.

   The Settings pages that need text entry (Network, Bluetooth, Time,
   Keyboard) and the Store do **not** use this window: it can never be
   shown at the same time as the overlay, but their fields live inside the
   overlay itself. Each embeds its own `osk::EmbeddedOsk` (the same
   `osk::Keyboard` component, hidden until a field is activated) that types
   straight into the focused `GtkEditable` rather than injecting via
   `vkbd.rs` — see settings_ui.rs's `page_osks` for how the shared gamepad
   router finds and drives whichever one is active, and `shell/src/osk/`
   for the keyboard itself.

#### Launcher behaviour

* Curated list resolution, most specific wins:
  1. `$XDG_CONFIG_HOME/gamepad-shell/apps.list`
  2. `$XDG_CONFIG_DIRS/gamepad-shell/apps.list` (`/etc/xdg` — OEM images)
  3. `/usr/share/gamepad-shell/apps.list` (shipped default)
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
* Usage counts persist to `$XDG_DATA_HOME/gamepad-shell/usage.ini`.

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
| Start (while a game is running) | — (`F11` debug alias) | Show / hide the on-screen keyboard |
| — | `Ctrl`+`Alt`+`Backspace` | End session |

The gear icon in the top bar (focused like any other button, `A` to open)
opens Settings — see below — instead of launching an external app.

#### On-screen keyboard

Summoned with Start while a game owns the screen (`shell/src/osk.rs`,
`shell/src/vkbd.rs`). A-Z, 0-9, `@ - _ .`, space, enter and backspace — enough
for a username, email or password, not a full symbol set. Shift is
single-shot, like a mobile keyboard: arm it, type one capital, it drops back
down. D-pad moves the highlight (GTK's own directional focus algorithm, the
same mechanism as the app grid); A presses the highlighted key; B closes the
panel; X and Y are Backspace/Shift shortcuts so the common cases do not need
a d-pad trip. The panel itself is not a text-input client — the compositor
grants it `zwp_virtual_keyboard_manager_v1` and it injects synthetic key
events, which the compositor delivers to whatever surface actually has
keyboard focus, i.e. the app underneath.

#### Settings

A fourth overlay page (`shell/src/settings_ui.rs`), replacing what used to be an
external `gnome-control-center`/`org.gnome.Settings` launch. A row of
category tiles (About / Network / Display / Time / Performance, `GtkButton`s
styled the same launcher-card way as the home page's app grid and
focus-highlighted the same way as everything else — see Navigation above)
sits above the content pane, rather than a sidebar list. D-pad moves
between and within both; `A` activates whatever is focused; `B` steps back
one level at a time (a text field's own on-screen keyboard, if one is
showing → the category tiles → `closed`, which the shell treats exactly
like `B` anywhere else: back to the running app, or Home if nothing is
running).

* **About** — a tile grid, not a row list: three live tiles (CPU/GPU/RAM)
  each showing a sparkline sampled once a second while the page is visible
  (`/proc/stat` deltas for CPU, `/proc/meminfo` for RAM, `amdgpu`'s
  `gpu_busy_percent` sysfs counter for GPU — `None` on any other driver),
  plus static read-only tiles (OS, kernel, device model, storage, shell
  version). No D-Bus or network dependency, so it always has something to
  show.
* **Network** — Wi-Fi (scan, connect with a PSK, forget) and Ethernet (DHCP
  or static IPv4), via `libnm`'s `NMClient` (`shell/src/network_manager.rs`) — a
  separate connection from `status_client.rs`'s own lightweight, read-only NM
  status proxy used for the top-bar icon. Degrades to an "unavailable"
  message if NetworkManager isn't running.
* **Bluetooth** — adapter power, discovery, and pair/connect/forget for any
  nearby device (not filtered to a "controller" class — a general device
  list, like a real Bluetooth panel), over BlueZ's `org.bluez` D-Bus API
  (`shell/src/bluetooth_manager.rs`). There is no client library for Bluetooth
  the way libnm exists for NetworkManager, so this is plain
  `gio::DBusObjectManagerClient`/`gio::DBusProxy`, closer in style to
  `status_client.rs`'s proxies than to the Network page's `NMClient`.
  Registers the shell as the
  system's pairing agent with `NoInputNoOutput` capability — every pairing
  request is auto-accepted, no PIN-entry UI exists here or is needed: Xbox
  One, PS5 (DualSense) and Steam Controller all pair via Just Works /
  Secure Simple Pairing. A device that genuinely requires a displayed PIN
  (some older headsets/keyboards) cannot be paired from this page.
  Degrades to "unavailable" if `bluetoothd` is not reachable — which is the
  case in the QEMU emulator itself, since it passes through no Bluetooth
  adapter at all (`bluetooth.service` has
  `ConditionPathIsDirectory=/sys/class/bluetooth`, which never exists
  there), so real pairing has only been checked by code review, not
  end-to-end against real hardware.
* **Display** — lists the named layouts `data/gamepad-compositor.display`
  defines (see §4.6) and picks one to apply **the next time the session
  starts** (§4.10: `miral::DisplayConfiguration::select_layout()`, called at
  runtime over the control socket via §2.2's `display-list`/`display-select`,
  does not reconfigure the already-running server — confirmed empirically,
  not just undocumented). Not a free-form resolution/refresh/scale picker
  either way: Mir has no protocol for that here (no `zwlr_output_manager_v1`).
  The choice is persisted to `$XDG_STATE_HOME/gamepad-shell/display-layout`,
  which `gamepad-session.in` reads on the next login (an explicit
  `MIR_SERVER_DISPLAY_LAYOUT` from `session.conf` still wins, unchanged) —
  the page says as much and points at Power → Restart for anyone who wants
  it applied immediately.
* **Time** — timezone, network-time toggle and manual date/time, over
  `org.freedesktop.timedate1` on the system bus (same `gio::DBusProxy`
  pattern as `status_client.rs`'s UPower/NM usage, no new library). See §4.7: this page
  does nothing at all without the polkit rule in `data/`, because there is
  no authentication agent in this session to answer the prompt its actions
  would otherwise trigger.

### 3.3 Gamepad input

Direct evdev rather than SDL, for one decisive reason: **exclusive grab**.
While the overlay is open the shell issues `EVIOCGRAB` on every controller, so
navigating the launcher does not also press buttons in the game underneath.
SDL keeps its own file descriptors, so a second grabbing descriptor would
simply steal events from SDL.

The kernel's `xpad`, `hid-playstation`, `hid-nintendo` and `hid-steam`
drivers already normalise face buttons to `BTN_SOUTH`/`EAST`/`WEST`/`NORTH`,
so no per-controller mapping database is required. Devices are recognised
by `BTN_SOUTH` plus an analogue or hat axis. Hotplug via `GFileMonitor` on
`/dev/input`, with a 300 ms delay because udev applies the seat ACL just after
the node appears. This is transport-agnostic by construction — a Bluetooth
HID gamepad creates the same `/dev/input/eventN` node the same way a USB one
does, so Xbox One, PS5 (DualSense) and Steam Controller pads all Just Work
once connected, over USB or Bluetooth, with no controller-specific code
here. Confirmed by code review, not by testing each of those three over
Bluetooth against real hardware (none was attached to the dev environment
this was checked in) — DualSense's extra motion-sensor and touchpad evdev
interfaces are excluded correctly since neither reports `BTN_SOUTH`.

Deadzone is a generous 45 % of half-range: worn handheld sticks drift, and a
launcher that scrolls on its own is unusable.

The actual gap for "supports Xbox One/PS5/Steam Controller out of the box"
was never gamepad *recognition* — it was that nothing in the shell could
*pair* a Bluetooth controller in the first place. See "Settings" below.

### 3.4 Session (`data/`)

* `gamepad.desktop` → `/usr/share/wayland-sessions/`, so it appears in
  the GDM session menu for manual testing on a desktop or laptop.
* `gamepad-session` — sets `XDG_CURRENT_DESKTOP`, toolkit backends
  (Wayland preferred, X11 fallback for games), Yaru, `MIR_SERVER_CURSOR=null`
  (no pointer on a handheld), idle timeout; sources
  `/etc/gamepad-shell/session.conf` for site overrides; wraps in
  `dbus-run-session` when no session bus exists.
* `com.ubuntu.Gamepad.gschema.xml` — `wallpaper-uri`, `show-all-apps`,
  `sort-order`.
* `examples/autologin.conf` — OEM GDM autologin. Sets both
  `/etc/gdm3/custom.conf` **and** AccountsService, because GDM takes the
  session to start from AccountsService and `custom.conf` alone is not enough.

Wallpaper resolution: `com.ubuntu.Gamepad wallpaper-uri` →
`org.gnome.desktop.background picture-uri-dark` →
`/usr/share/backgrounds/ubuntu-wallpaper-d.png` → flat gradient.

### 3.5 Emulator (`emulator/`)

* `gamepad-emu-build-image` — builds the `.deb`, downloads the Ubuntu 26.04
  cloud image, generates a cloud-init seed carrying the `.deb` and the
  autologin config, boots once headless to install `ubuntu-desktop` and the
  Steam snap, powers off by itself and verifies a `GAMEPAD-PROVISION-OK` marker.
  `--ppa` installs gamepad-shell straight from `ppa:ken-vandine/gamepad`
  (as a plain apt package, alongside gamepad-settings which already always
  comes from there) instead of building or copying a local `.deb`.
  The curated `apps.list` ships `steam_steam`, `org.gnome.TwentyFortyEight`
  and `org.gnome.Calculator`. Steam's own desktop file just runs
  `/snap/bin/steam %U`; `write_files` overrides
  `/usr/share/applications/steam_steam.desktop` (earlier in `$XDG_DATA_DIRS`
  than snapd's own copy, so this shadows it everywhere) to add `-gamepadui`
  and `SteamDeck=1`, which is what launches Steam straight into its
  Deck-style interface instead of the desktop client.
* `gamepad-emu` — boots at **1920x1200** (an 8", 16:10 panel matching
  Legion-Go-S-class handhelds) with `virtio-vga-gl`, and passes a controller
  through with `virtio-input-host-pci`, which forwards the **raw evdev
  device** so the guest sees a genuine gamepad with correct buttons and axes.
  `usb-host` is documented as an alternative. `--performance` (or
  `--resolution 1280x800`) resizes the QEMU window and boot framebuffer —
  see §4.6 for why that alone does not change what the compositor renders
  at, and `data/gamepad-compositor.display` for the actual switch.
* `gamepad-emu-update` — rebuilds the `.deb`, scp's it into the running VM,
  installs it and restarts the session. This is the inner development loop.
  `--ppa` instead reinstalls from `ppa:ken-vandine/gamepad` over ssh, no
  local build or scp - the emulator's own apt sources already have that PPA
  configured from image build time.

### 3.6 Packaging (`debian/`)

One source package, `dh` + meson buildsystem, native source format,
producing four binary packages:

* `gamepad-shell` — the shell and compositor. Depends on
  `mir-graphics-drivers-desktop`, Yaru, `ubuntu-wallpapers`, `fonts-ubuntu`,
  and `gamepad-btinputd`; Recommends `gamepad-settings`.
* `gamepad-btinputd` — the Bluetooth reconnect daemon (`btinputd/`).
* `gamepad-settings` — gaming-optimized gsettings defaults
  (`data/20_gamepad-settings.gschema.override`), merged in from the
  formerly separate ubuntu-handheld-settings source package - it is pure
  config with no code of its own, kept as its own binary package (rather
  than folded into `gamepad-shell`) so a site can remove or replace it
  independently.
* `gamepad-emulator` — the QEMU dev-emulator scripts (`emulator/`).

### 3.7 Development tools (`tools/`)

* `run-nested.sh` — runs the compositor as a 1920x1200 window (override with
  `RESOLUTION=WxH`) inside an existing desktop using Mir's X11 platform (the
  only platform that takes an exact output size), against in-tree data
  files. Nothing needs installing.
* `gp-shot.rs` — a minimal `zwlr_screencopy_v1` client that writes a PNG.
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
runs ahead of client dispatch. Confirmed with `GAMEPAD_DEBUG_KEYS=1`.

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
  them. `GAMEPAD_DEBUG_KEYS=1` adds `F9`/`F10`/`F12` aliases for
  exactly this case.
* `pkill -x` silently matches nothing for names longer than 15 characters, and
  `pkill -f gamepad-compositor` matches the killing command's own
  command line. Use `pkill -f -- '[u]buntu-handheld-compositor'`.
* XTest key injection into the nested window is unreliable under XWayland even
  with X input focus confirmed. The emulator (QEMU `sendkey` + `screendump`)
  is the reliable path for input-driven testing.

### 4.6 The emulator booted at 720x400, not 1920x1200

Found by actually booting the built image and checking `journalctl` for
"Initial display configuration", after `gamepad-emu` reported "booting
1920x1200" but the compositor's own log showed `Current mode 720x400
143.98Hz`. `/sys/class/drm/card0-Virtual-1/modes` on the guest confirmed
1920x1200 (and many other sizes) were genuinely available — QEMU's
`virtio-vga-gl,xres=,yres=` sets the *boot-time* framebuffer, not what the
guest driver reports as its *preferred* mode, and Mir picks preferred with
no configuration. 720x400 is apparently what virtio-gpu falls back to.

Fixed with `miral::DisplayConfiguration`, which Mir already ships for
exactly this (a YAML file it watches live, matched by output name). Two
gotchas finding the right values: the mode string needs an exact refresh
match (`1920x1200@59.9`, not just `1920x1200`) or the layout is rejected —
found by enabling the mechanism with no file present and reading the
default template Mir writes, which lists every mode the connector actually
supports with its refresh; and per-user config
(`$HOME/.config/<app-name>.display`) is only auto-written when *no* file is
found anywhere, so shipping ours to `/etc/xdg/` up front means it is always
what a fresh device finds — an existing per-user file from before this fix
existed still shadows it on an image built earlier in this session.

This also quietly meant `--resolution`/`--performance` never changed what
the compositor actually rendered at, before or after this fix — they only
ever touched the QEMU-side framebuffer. The fix ships a second
`performance` layout (1280x800) in the same file, switched with
`MIR_SERVER_DISPLAY_LAYOUT=performance`, since there is no channel from a
host-side QEMU flag into the guest's persisted display config.

### 4.7 Settings > Time silently does nothing without a polkit rule

`org.freedesktop.timedate1`'s `SetTime`/`SetTimezone`/`SetNTP` are
`auth_admin` by default upstream — meant to pop a "type your password"
dialog. This session has no polkit authentication agent running to answer
one (no desktop shell, no login prompt, single user with no separate admin
account), so the D-Bus call would not fail loudly, it would just hang.
`NetworkManager.settings.modify.system` (needed by the Network page to edit
an Ethernet connection profile it does not itself own — e.g. static IP on
one NetworkManager auto-created) has the same shape of problem, though most
other NM actions already default to `allow_active=yes` and need nothing
extra.

Fixed by shipping `data/50-gamepad-settings.rules`, a polkit rule
that grants exactly those actions to the active local session — the same
scope `allow_active` itself already means for the actions that ship with a
more permissive default. Installed to `/usr/share/polkit-1/rules.d/` (not
`/etc/`, which is for local sysadmin overrides, not package-shipped rules).

### 4.8 `apt-get remove gnome-control-center` took GDM down with it

The image build scripts originally force-removed `gnome-control-center`
outright once the shell stopped launching it, on the assumption that an
unused package is just dead weight. Booting the resulting emulator image
landed on a bare console login instead of the handheld session — found by
SSHing in (autologin's SSH access survives even when the graphical session
does not) and checking `systemctl status gdm3` (a hollow LSB-compat unit,
`active (exited)`, no actual process) and `dpkg -l gdm3` (`rc`: removed,
not just purged of configs — the binary package was gone).

`grep -A2 Remove: /var/log/apt/history.log` showed why: GDM's own greeter
session is itself a `gnome-shell` instance, and `gnome-shell-ubuntu-extensions`
— which that greeter session depends on — itself has a hard
`Depends: gnome-control-center` (confirmed with
`apt-cache depends gnome-shell-ubuntu-extensions`). Removing
gnome-control-center therefore forces apt to remove
`gnome-shell-ubuntu-extensions` too, which forces removing `gnome-shell`,
which forces removing `gdm3` — all in the same transaction, all silently
accepted by `apt-get remove -y … || true`.

Fixed by not removing the package at all: leaving `gnome-control-center`
installed-but-unused is harmless (a few MB), losing GDM is not. The `||
true`-wrapped removal in both `gamepad-emu-build-image` and
`gamepad-iso-build` was deleted outright rather than guarded further —
there is no flag that means "remove X but not anything X's own reverse
dependents need", because such a system would be broken by definition.

### 4.9 Settings > Time: "Could not list timezones" every time

`shell/src/timedate_manager.rs`'s `org.freedesktop.timedate1` proxy originally
copied `status_client.rs`'s `gio::DBusProxyFlags::DO_NOT_AUTO_START` verbatim.
That flag means what it says for *any* call through the proxy, not just at
construction (confirmed straight from GLib's doc comment: "do not
ask the bus to launch an owner during proxy initialization **or a method
call**") — harmless for `status_client.rs`'s UPower/NetworkManager proxies,
which are always-running services, but `systemd-timedated` is D-Bus
*activated on demand* and stops itself after a short idle timeout
(confirmed with `systemctl status systemd-timedated`: repeated
start/"Deactivated successfully" cycles). Any `ListTimezones` call made
while it happened to be stopped failed outright, with no activation
attempted - which given the idle timeout was most of the time.
`busctl`/`gdbus` calls made directly from a shell worked fine, which is
what made this look like a timedated problem rather than a proxy-flags one
at first.

Fixed by switching to `gio::DBusProxyFlags::DO_NOT_AUTO_START_AT_CONSTRUCTION`
instead - it skips launching the service just because a proxy was created
(so opening the page doesn't needlessly wake it up) while still letting an
actual method call activate it (see the dbus-proxy-auto-start-flag memory).
Also added logging around every failed D-Bus call in this file and in
`network_manager.rs`'s error path - neither logged the real reason before,
which is exactly why this took an SSH session and `busctl` to diagnose
instead of a `journalctl` grep.

### 4.10 Settings > Display's `display-select` doesn't actually apply live

Originally documented (here and in the Settings page's own §3.2 write-up)
as applying instantly, on the assumption that a live-callable method named
`select_layout()` on an object the running compositor already holds a
reference to would, in fact, reconfigure the running server. Asked
directly whether Display settings apply immediately or need a restart,
this got tested for real instead of re-asserted: sent `display-select
performance` straight at the emulator's control socket by hand (Python,
`AF_UNIX` to `$XDG_RUNTIME_DIR/gamepad-shell-*.sock`, bypassing the
UI entirely), got back the expected `display-current performance`
acknowledgement — and a screenshot straight after (`gp-shot`, copied into
the guest and run against its own Wayland socket) was still 1920x1200, not
`performance`'s 1280x800.

Also tried, none of it working: touching the main `.display` file to force
a reparse (re-applied whichever layout was active *at session start*, not
the newly `select_layout()`-ed one - so that selection call really does
appear to have zero effect on the running server); writing the
`<file>-layout` companion override the `miral::DisplayConfiguration` class
docs describe, both next to the system file at `/etc/xdg/` and at the
per-user `$XDG_CONFIG_HOME` path. No combination produced a live change,
and Mir's own logs never showed a new "New display configuration" entry
correlated with any of it except the file-touch (which, again, reapplied
the *original* layout, not the requested one). Mir's source wasn't
available locally to resolve this definitively (no `deb-src` configured),
so this is an empirical finding, not a root-caused one.

Fixed by no longer claiming it: the picked layout is still sent to the
compositor and still persisted to `$XDG_STATE_HOME` exactly as before (so
it correctly becomes the layout the *next* session picks up), but the
Display page now says up front that it applies "the next time the session
starts" and points at Power → Restart. Honest and simple beats a live-apply
mechanism that doesn't actually work.

### 4.11 First real-hardware run: silently stuck in software rendering

Installed on a real laptop (AMD Radeon 840M/860M, `amdgpu`) for the first
time this project has run outside a VM/emulator. Reported symptom: choppy
cursor, ~20 second click response, painful list scrolling everywhere in the
shell, not just Settings. Diagnosed over SSH (`journalctl` — the `player`
user is in `adm`, no `sudo` password needed to read it) rather than
guessed: `GL renderer: llvmpipe (LLVM 21.1.8, 256 bits)` — Mesa's CPU
rasterizer — instead of `radeonsi`. Mir's own driver-selection log showed
why: `mir:gbm-kms`'s rendering platform rated the AMD render node priority
0 (should be the winning driver), and right above that,
`libEGL warning: failed to open /dev/dri/renderD128: Permission denied` —
so Mir fell back to `mir:egl-generic`, which resolved to software
rendering. The *display*/KMS driver selection (a different device node,
`/dev/dri/card1`) succeeded fine, which is why the compositor still drew
something — just entirely on the CPU.

Confirmed this was a boot-time race, not a real permissions bug: opening
the same render node directly (`os.open(..., O_RDWR)`) as the same user
minutes later succeeded without issue, and `getfacl` showed the expected
`user:player:rw-` entry — logind's dynamic per-session `uaccess` ACL on
`/dev/dri/renderD*` was granted, just not yet by the exact moment the
compositor's first process opened it. Mir does not retry after an initial
platform-selection failure, so the whole session was stuck in software
rendering from that point on, with nothing about the symptoms looking like
a permissions error to whoever hit it.

Fixed at two layers:

* **Root cause**: static group membership doesn't have this race — it's
  set on the process's credentials at login, before anything execs, unlike
  a dynamically-applied device ACL. `emulator/gamepad-emu-build-image`'s
  cloud-init `users:` list already put its guest user in `render`/`video`/
  `input` (which is exactly why this was never seen in the emulator);
  `emulator/gamepad-iso-build`'s subiquity `identity:` block has no
  equivalent `groups:` key, so the real-hardware install path never got
  the same treatment. Added a `late-commands` step there
  (`usermod -aG render,video,input`) to close that gap, and corrected
  `data/examples/autologin.conf`'s comment, which had flatly (and now
  provably incorrectly) asserted group membership was unnecessary.
* **Defense in depth**: `gamepad-session.in` now waits (bounded at
  2s, polling every 100ms, opening each `/dev/dri/renderD*` node
  read-write via a plain shell `<>` redirection - no extra tooling needed)
  for a render node to actually be usable before launching the compositor
  at all. Same shape of udev-ACL race as the controller hotplug delay
  described in §3.3, just for a device class nothing previously waited
  for. Should rarely matter once the group-membership fix is in
  place, but is cheap insurance against whatever *other* startup race
  might exist on hardware not yet tested against.

### 4.12 A pre-existing crash loop was quietly costing 2.5 minutes of boot

With §4.11's render-node fix in place, real GPU rendering started working -
but the same laptop then took a genuine ~2m36s to reach the launcher
(black screen the whole time), immediately reported as "gdm3 is broken
again." It was not: `journalctl` showed
`snap.snapd-desktop-integration.snapd-desktop-integration.service`
restarting 67 times, roughly every 2 seconds, for the entire gap
("Failed to do gtk init ... Loop exited. Forcing reload" on each cycle),
with the kernel logging repeated `workqueue ... hogged CPU` warnings and
load average sitting at 13.64 throughout - genuine, sustained CPU
contention, not a coincidence. The compositor's own stalled `gbm-kms`
driver-selection code resumed at the exact same second the 67th restart
finally succeeded.

This service is not part of this project and never was - it ships as part
of `ubuntu-desktop-minimal`'s default snap preseed, exists purely to show
desktop/GNOME-Shell notifications for Snap Store activity, and this
fullscreen gamepad shell has no notification surface for it to integrate
with. Best explanation for why this was never seen before §4.11: with the
render node inaccessible, Mir failed into software rendering in well under
a second, so nothing ever gave this background crash loop enough time to
matter. Once real GPU init took the slower, more failure-sensitive path,
it was exposed for the first time.

Verified live before committing to a fix: `systemctl --user mask
snap.snapd-desktop-integration...service` on the already-running laptop,
followed by a reboot, brought the compositor back up in the normal ~1-2s
- confirming causation, not just correlation.

Fixed by removing it (and four sibling snaps with the same "GNOME
desktop integration nothing here uses" shape -
`desktop-security-center`, `firmware-updater`, `snap-store`,
`prompting-client`) via a new first-boot oneshot systemd unit,
`data/gamepad-remove-unwanted-snaps.service` +
`.sh`, mirroring the existing `gamepad-install-snaps.service`
pattern exactly (`After=`/`Wants=snapd.seeded.service`,
`Before=graphical.target`). Not a build-time seed.yaml edit, for the same
reason `gamepad-install-snaps.sh` already documents: this image is
snap-*preseeded* (state.json computed once by `snap-preseed` and
"unfrozen" on first real boot, seed.yaml never reprocessed), so only a
real running snapd on the target's own first boot can remove them
properly.

### 4.13 Only the layout literally named `default` works on real hardware

Added a scale-only picker (`scale-125`/`scale-175`/`scale-200`, native
resolution, byte-identical to the existing `default`/`compact` entries
apart from the name and the `scale:` value) plus an "Apply Settings"
button that restarted the session to pick it up. Reported immediately:
"the shell isn't starting" after picking `scale-200`. It was starting -
`ps` showed both the compositor and shell running - but the compositor's
own log read `mirserver: * Output 1: eDP connected, unused`. The real
output was left disabled; the shell had nothing to draw on.

Three hypotheses tried and ruled out in order, each with a real test, not
just re-asserted: (1) the layout's `Virtual-1` output key is a QEMU-only
name (see §4.6/the `.display` file's own header) that doesn't match the
real "eDP-1" connector - ruled out because `default` uses the exact same
`Virtual-1` key and works fine; (2) a resource race from restarting too
quickly (plausible given §4.11/§4.12's GPU-init fragility) - ruled out by
waiting 45s before retrying, still broken; (3) a session-only restart
doesn't cleanly hand off DRM state the way a full boot does - ruled out
with a genuine `systemctl reboot`, `scale-200` was still `unused`
afterward. Also confirmed `compact` (pre-existing, shipped long before
this session, presumably never actually selected-and-rebooted-into on
real hardware before) fails exactly the same way. Only `default` -
literally that string - works. Nothing in this repo's own
`compositor/main.cpp` special-cases it; the differential treatment is
somewhere inside MirAL itself. Not root-caused further (no `deb-src`
locally, same limitation as §4.10).

Separately, and worse: the "Apply Settings" restart (a `quit`
control-socket message, relying on GDM autologin to bring up a fresh
session rather than a full reboot, specifically to be lighter/faster than
Settings > Power > Restart) left the device stuck at GDM's interactive
greeter - `AutomaticLoginEnable` only fires at `gdm.service`'s own fresh
start, not when the autologin session dies mid-uptime. A greeter needs a
keyboard to authenticate, which this device has none of by design.

Both found and the device recovered via `ssh player@192.168.1.236`
(temporary passwordless sudo already in place from an earlier session -
see the Bluetooth debugging entries): `echo default >
~/.local/state/gamepad-shell/display-layout` then `sudo
systemctl restart gdm.service`.

Fixed by reverting the scale-125/175/200 layouts and the picker entries
for them entirely (confirmed non-functional, not worth shipping broken),
and switching "Apply Settings" to a real reboot (logind `Reboot`, same
call `Settings > Power > Restart` already makes, proven reliable every
time it was used this session) instead of the lighter session-only
`quit`. Slower, but it actually leaves the user with a working device
either way - and per this section, changing the *layout* still would not
have worked reliably even with autologin fixed, so the lighter restart
was never going to be sufficient on its own regardless.

The underlying "only `default` works" bug is still open. `compact` and
`performance` remain in the picker (pre-existing, not touched this
session) despite this - a bigger call than fixing what this session
broke, left for deliberate follow-up rather than unilaterally removed.

### 4.14 A real device's 150% default silently never applied at all

On an MSI Claw, Settings > Display's scale showed "150%" but the panel
was visibly rendering at 100% - and the live per-user
`gamepad-compositor.display` on that device turned out to have layouts
named `default`/`side_by_side` keyed on `eDP-1`, not the packaged
`default`/`compact`/`performance` keyed on `Virtual-1`. Root cause: the
packaged file is emulator-only (see its own header) - it exists purely to
work around QEMU's virtio-gpu preferred-mode bug (SS4.6) and is keyed on a
QEMU-specific connector name. Every real device reports a different
connector name, so there is no single file this project could ship for
real hardware; miral has to auto-generate one from whatever it actually
detects, and its own default is scale 1.

Two separate problems followed from this, fixed differently:

- The Settings page's scale picker (part of the same session's work) was
  changed from switching between differently-named layouts - which
  `select_layout()` doesn't apply live anyway (SS4.10), and which SS4.13
  already found disables the real panel outright unless the name is
  literally "default" - to rewriting the `scale:` value inside whichever
  layout is already active, in place, directly in the live config file.
  This reuses the exact mechanism SS4.6's own file-header comment
  documents ("Mir watches this file while running, so editing it applies
  live"), confirmed by hand on the Claw before writing any code: editing
  `scale:` directly and saving changed the rendered size immediately, no
  restart. `shell/src/settings_display.rs`'s `rewrite_layout_scale()` (and
  `apply_scale()`/`current_scale()` built on it) implement this from the
  shell process directly - no control-socket round trip needed, since it
  never touches `select_layout()` or the layout name at all.

- A fresh device's *first* boot still has no config file yet, so there is
  nothing for the picker to have edited. `compositor/main.cpp` now
  records whether a per-user config existed before
  `miral::DisplayConfiguration` is constructed and, if not, waits (up to
  2s, polling every 100ms) for miral to finish auto-generating one, then
  runs the same rewrite logic (a separate, independently-tested C++ twin,
  since nothing links this project's C++ and Rust together) against
  whichever layout name `current_layout` resolves to (always "default" on
  a fresh device barring an OEM `MIR_SERVER_DISPLAY_LAYOUT` override).
  This is the riskier half of the fix: unlike the picker, there is no way
  to test this from a dev machine (miral is not installed here, see
  SS4.10/SS4.13's identical limitation), and it depends on an undocumented
  assumption - that miral has finished writing its auto-generated file by
  the time `runner.add_start_callback` fires with a set Wayland display.
  Best-effort by design: on any failure (file still missing/empty/
  unparseable after 20 tries) it logs and leaves miral's own scale-1
  default in place rather than risk repeating SS4.13's stuck-session
  incident. **Not yet verified on real hardware** - see SS5 Remaining.

---

## 5. Status

### Verified by running it

- [x] Both binaries build clean (`-Wall -Wextra`, no warnings)
- [x] Compositor starts nested at exactly 1280x800 (verified before the panel
      default moved to 1920x1200; the mechanism is resolution-agnostic)
- [x] Shell connects to the control socket
- [x] Launcher renders: Resolute Raccoon wallpaper, Ubuntu Sans, Yaru icons,
      orange accent, status bar, hint bar — screenshot captured
- [x] Curated list filters to installed apps only (3 of ~20 entries shown)
- [x] Selection highlight and grid centring — screenshot captured
- [x] Apps launch **fullscreen and undecorated** — screenshot captured
- [x] `apps-present` / `overlay-hide` observed over IPC; overlay auto-hides
- [x] `zwlr_foreign_toplevel_manager_v1` binds successfully
- [x] Global shortcut filter receives keys ahead of clients
- [x] Switcher view renders correctly (needs a real frame-callback-producing
      display; captured nested in a host Wayland session, not the headless
      `mir:virtual` platform — see §4.5)
- [x] `dpkg-buildpackage -us -uc -b` produces a clean `.deb`; `lintian` reports
      only `no-manual-page` and `script-with-language-extension`, no errors
- [x] On-screen keyboard renders correctly over a running app, gated on the
      overlay being hidden, and toggles closed again — screenshot captured
      headless (a freshly-mapped surface paints fine even under
      `mir:virtual`; it is *page transitions within* an existing surface
      that need real frame callbacks)
- [x] `zwp_virtual_keyboard_manager_v1` binds and a keymap uploads without
      warnings under the real compositor
- [x] `gamepad-shell` and `gamepad-emulator` build as separate
      binary packages; `lintian` clean on both (`no-manual-page` only)
- [x] Emulator image built end to end (`gamepad-emu-build-image`), booted,
      updated in place (`gamepad-emu-update --deb`), autologin into the
      handheld session confirmed via SSH + journalctl on each of three
      successive updates
- [x] Compositor negotiates the correct **1920x1200** panel resolution in
      the real emulator, not just nested/headless dev testing (see §4.6 —
      this needed a real fix, it was not already working)
- [x] Xbox controller detected and passed through to the guest
      (`virtio-input-host-pci`); `gamepad-emu` logged
      "passing through controller: Controller"
- [x] Steam snap installs in the emulator; the `steam_steam.desktop`
      override is confirmed to shadow snapd's own copy (checked with
      `Gio.DesktopAppInfo.new()` in the guest: resolves to
      `/usr/share/applications/steam_steam.desktop`, commandline
      `env SteamDeck=1 /snap/bin/steam -gamepadui %U`)
- [x] Compositor and shell build clean against `libnm-dev` and link
      successfully; shell starts, connects to the control socket and renders
      the launcher unchanged with the Settings code paths compiled in
      (screenshot captured, nested, after each milestone)
- [x] Settings driven interactively in the real emulator (not nested) — the
      About, Time and Display pages have all actually been navigated and
      used, not just started and left idle. Found and fixed two real bugs
      this way (§4.9, §4.10) that code review alone had missed
- [x] A Display layout choice persists across a real session restart: it
      showed up as the previously-picked `compact` layout (`display-current
      compact`) after multiple independent `gamepad-emu-update` session
      restarts, not just immediately after being set
- [x] Settings > Bluetooth loads and degrades correctly with no crash and no
      warnings when `bluetoothd` cannot start at all (confirmed directly:
      `bluetooth.service` never starts in the emulator -
      `ConditionPathIsDirectory=/sys/class/bluetooth` is never met, since
      QEMU passes through no Bluetooth adapter here)
- [x] `dpkg-buildpackage`/`lintian` clean with the Bluetooth page and
      `bluetooth_manager.rs` added — no new build dependency was needed
      (BlueZ has no client library the way NetworkManager has libnm; this
      is plain `gio::DBusObjectManagerClient`/`gio::DBusProxy`)
- [x] Real GPU rendering confirmed working on real hardware after the
      §4.11 render-node/group-membership fix: `GL renderer: AMD Radeon
      860M Graphics (radeonsi, krackan1, ACO, ...)` in `journalctl` after a
      clean reboot, no more `llvmpipe`
- [x] §4.12's diagnosis confirmed live before committing to a fix, not
      just theorized: masking `snapd-desktop-integration`'s service by
      hand on the already-running laptop and rebooting brought the
      compositor up in the normal ~1-2s instead of ~2m36s

### Remaining

- [ ] Verify the Ubuntu Store end to end on real hardware: `snap connect
      gamepad-shell:snapd-control` during provisioning, browse/search the
      catalog, install `antsy-alien-attack-pico` from the seed catalog,
      confirm the wayland/joystick interfaces auto-connect and the game is
      actually playable, confirm it appears (and can be pinned) on Home,
      then remove it — the first attempt at this failed live with
      "access denied" even with `snapd-control` connected (traced to
      snapd's own `authenticatedAccess` check on install/remove requiring
      real root, which `snapd-control` does not grant by itself — see
      `gamepadd/src/snapd_client.rs`'s doc comment); install/remove now
      goes through `gamepadd` (real root) over D-Bus instead of directly
      from the shell, but this has only been unit-tested so far, not
      re-verified against a real `snapd` since that fix
- [ ] Verify SS4.14's Settings > Display scale picker on real hardware: pick
      each of 100%/150%/175%/200%, confirm it renders immediately with no
      restart, and that the choice survives a reboot (it should, since it
      edits the persistent per-user config file directly)
- [ ] Verify SS4.14's first-boot scale seed on a genuinely fresh per-user
      config (delete `$HOME/.config/gamepad-compositor.display` -
      `$SNAP_USER_COMMON`'s copy on the snap - and reboot) on real
      hardware: confirm it lands on 1.5, not miral's own scale-1 default,
      and that the retry loop's timing assumption actually holds instead
      of silently giving up every time
- [ ] Rebuild a real ISO with `gamepad-iso-build` end to end (autoinstall,
      `render`/`video`/`input` group membership, the new
      `gamepad-remove-unwanted-snaps.service`) and confirm a truly
      *fresh* install boots straight to the launcher in a couple of
      seconds, GPU-accelerated, no crash-looping snaps - §4.11/§4.12 were
      both diagnosed and fixed against an *already-installed* laptop
      (manual `usermod` + a live `systemctl --user mask` test), not by
      building and installing from a fresh image with these fixes in place
- [ ] Verify on-screen keyboard keystrokes actually land in a focused text
      field (needs a real controller or a receiving app driven end to end,
      not yet exercised)
- [ ] Drive the emulator with the real controller end to end (launcher nav,
      switcher, on-screen keyboard) — passthrough is confirmed, controller
      *behavior* inside the guest is not yet
- [ ] Verify controller passthrough with real target hardware (not the QEMU
      emulator)
- [ ] Confirm Steam actually renders in `-gamepadui` mode and not just that
      the override resolves correctly (needs a GPU-capable run watched
      visually; not exercised beyond confirming the commandline is right)
- [ ] Exercise each Network action against a real AP and a real Ethernet
      link (scan, connect open, connect PSK, forget, DHCP, static IPv4) —
      the libnm calls compile against the real headers but have not been
      run against a live NetworkManager
- [ ] Confirm `data/50-gamepad-settings.rules` actually suppresses
      the polkit prompt for `timedate1` and
      `NetworkManager.settings.modify.system` (needs `pkaction`/a real
      polkitd, not exercised)
- [ ] Pair, connect and forget a real Bluetooth device end to end — the
      QEMU emulator has no Bluetooth adapter to test against at all (see
      above), so this needs either real target hardware or a USB Bluetooth
      dongle passed through to the VM the way the Xbox controller already
      is (`virtio-input-host-pci` is for input devices specifically, not
      applicable here — a generic `usb-host` passthrough of a BT dongle
      would be the equivalent)
- [ ] Pair and use an Xbox One controller, a PS5 (DualSense) controller and
      a Steam Controller over Bluetooth on real hardware — §3.3's claim
      that all three Just Work is by code review of how the kernel drivers
      and `gamepad.rs` interact, not by testing any of the three over
      Bluetooth (none was attached to the dev environment this was built in)

---

## 6. Deliberate non-goals

* **No windowed mode.** Fullscreen-only is the product.
* **No OSK.** The protocols are enabled; no on-screen keyboard is shipped.
* **No audio/brightness UI.** Out of the requested scope.
* **No per-controller mapping database.** The kernel already normalises the
  face buttons that matter.
* **CSD headerbars remain.** GTK apps draw their own; the compositor only
  suppresses *server-side* decorations. Irrelevant for games.
