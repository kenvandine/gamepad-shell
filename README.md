# Ubuntu Handheld Shell

A Wayland desktop shell designed specifically for handheld gaming devices, built on the **Mir** compositor, driven entirely by game controller input, and styled with the **Ubuntu 26.04 "Resolute Raccoon"** Yaru theme.

---

## Architecture Overview

The system uses a clean two-process architecture separating compositor window management from the shell user interface:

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

* **Compositor (`ubuntu-handheld-compositor`)**: Written in C++ using MirAL. Manages Wayland clients, enforces a fullscreen window management policy, captures global shortcuts via event filters, and exports a Unix control socket. Privileged protocols (`zwlr_layer_shell_v1` and `zwlr_foreign_toplevel_manager_v1`) are restricted strictly to the verified shell binary.
* **Shell (`ubuntu-handheld-shell`)**: Written in C using GTK4, libadwaita, and gtk4-layer-shell. Operates as an unprivileged client with two layers:
  * **Background Layer**: Renders Ubuntu wallpaper and scrim. Always mapped to prevent black flashes between app switches.
  * **Overlay Layer**: Renders the game launcher grid, application task switcher, and status bar (clock, battery, network). Auto-hides when a game or app is running to pass keyboard focus back to the client.

---

## Key Features

* **Gamepad-First Navigation**: Direct `/dev/input/event*` evdev access with Linux kernel input normalization (`BTN_SOUTH`, etc.), hotplug monitoring, analogue stick deadzones, and exclusive input grabbing (`EVIOCGRAB`) when the shell overlay is active.
* **Curated App Launcher**: Supports a prioritized `apps.list` configuration (XDG user config → `/etc/xdg` OEM config → default system catalog). Live-reloaded via `GFileMonitor`.
* **Task Switcher**: Controller-friendly task switching powered by `zwlr_foreign_toplevel_manager_v1` with Most Recently Used (MRU) order.
* **Integrated Settings**: A full-screen page, opened from the gear icon in the top bar, built directly into the shell instead of launching an external app - About (device/OS/hardware info), Network (Wi-Fi and Ethernet, via NetworkManager/libnm), Bluetooth (pairing and managing devices, primarily game controllers, via BlueZ), Display (a curated set of resolution/refresh/scale layouts), and Time (timezone, network time, manual override). The shell no longer launches `gnome-control-center`; the emulator/ISO images deliberately still ship it *installed* (just unused) rather than removing it, because removing it cascades to removing GDM itself - see PLAN.md §4.8.
* **Bluetooth Controller Pairing**: Xbox One, PS5 (DualSense) and Steam Controller are all supported out of the box - the kernel's `xpad`/`hid-playstation`/`hid-steam` drivers already normalise them to the same generic gamepad interface `shell/hh-gamepad.c` reads regardless of whether they're connected over USB or Bluetooth. Settings > Bluetooth handles pairing (auto-accepted, no PIN entry UI - all three pair via Just Works).
* **On-Screen Keyboard**: A gamepad-navigable keyboard panel (`shell/hh-osk.c`) summoned over a running app with Start, for logging into things like a Steam account without a physical keyboard. Types into whatever has keyboard focus via `zwp_virtual_keyboard_manager_v1` (`shell/hh-vkbd.c`), restricted to the shell the same way layer-shell and foreign-toplevel are.
* **Ubuntu Yaru Styling**: Authentic Ubuntu 26.04 "Resolute Raccoon" look-and-feel with Yaru dark theme integration, status bar (UPower, NetworkManager, clock), and custom animated tile focus feedback.
* **Session & GDM Integration**: Includes a Wayland session entry (`ubuntu-handheld.desktop`) and GDM autologin configuration helpers for handheld appliances.
* **Testing & Emulator Suite**: Nested runner (`tools/run-nested.sh`) for rapid desktop iteration, plus QEMU emulator tools tailored for a 1920x1200 Legion-Go-S-class panel (with a `performance` display layout that drops to 1280x800, selected via `MIR_SERVER_DISPLAY_LAYOUT`) and raw input passthrough.

---

## Controls & Keybindings

| Gamepad Input | Keyboard Equivalent | Action |
| --- | --- | --- |
| **Guide (tap)** | `Super` / `F12` | Toggle Launcher / Home |
| **Guide (hold ≥ 380ms)** | `Alt` + `Tab` / `F9` (step) + `F10` (commit) | Open Task Switcher (release to activate selected app) |
| **A** | `Enter` / `Return` | Launch application or switch to running window |
| **B** | `Escape` / `Backspace` | Dismiss overlay / Back to active app |
| **X** | `Delete` | Close / Quit highlighted application |
| **Y (tap)** | `F5` | Toggle between curated library and all installed applications |
| **Y (hold ≥ 380ms)** | — | While browsing "all installed applications": pin/unpin the highlighted app to the curated library |
| **LB / RB** | `←` / `→` (in switcher), `Up` / `Down` | Step through task switcher entries or grid rows |
| **≡ (Start)** (while a game is running) | — | Show / hide the on-screen keyboard |
| **≡ (Start) / ⧉ (Select)** (in the launcher) | — | Step the task switcher |
| **D-pad / Left Stick** | Arrow Keys | Navigate app grid / launcher selection / keyboard |
| — | `Ctrl` + `Alt` + `Backspace` | Request session end / exit |

While the on-screen keyboard is open: **A** types the highlighted key, **B** closes it, **X** is a Backspace shortcut, **Y** toggles Shift.

---

## Building and Installation

### Dependencies

On Ubuntu 24.04 / 26.04, install the required build dependencies:

```bash
sudo apt update
sudo apt install \
  build-essential \
  meson \
  ninja-build \
  pkg-config \
  libmiral-dev \
  libgtk-4-dev \
  libadwaita-1-dev \
  libgtk4-layer-shell-dev \
  libwayland-dev \
  wayland-protocols \
  libudev-dev \
  libupower-glib-dev \
  libnm-dev \
  gsettings-desktop-schemas-dev \
  yaru-theme-gtk \
  yaru-theme-icon
```

### Compiling with Meson

```bash
# Setup build directory
meson setup build

# Compile
ninja -C build

# Install to system (optional)
sudo ninja -C build install
```

### Building Debian Package

```bash
# Build the binary .deb package
dpkg-buildpackage -us -uc -b
```

---

## Running and Development

### Nested Development Mode

Run the compositor and shell inside a 1920x1200 window on your current X11 or Wayland desktop without installing (override with `RESOLUTION=WxH`):

```bash
./tools/run-nested.sh
```

### QEMU Emulator Tooling

The repository provides tools to create and test against an Ubuntu 26.04 cloud image configured for Legion-Go-S-class display geometry (1920x1200, 16:10, 8") and gamepad passthrough:

```bash
# Build the emulator cloud image with ubuntu-handheld-shell installed
./emulator/handheld-emu-build-image

# Launch the emulator VM
./emulator/handheld-emu

# Update the running emulator VM with a freshly compiled .deb
./emulator/handheld-emu-update
```

The compositor picks its own resolution once it starts — 1920x1200 by
default — independent of `handheld-emu`'s own `--resolution`/`--performance`
flags, which only affect the QEMU window and boot framebuffer. The running
session's actual layout (resolution, refresh rate, scale) is chosen from a
curated set defined in `data/ubuntu-handheld-compositor.display` — pick one
live from Settings > Display in the shell itself, which persists the choice
across restarts, or set `MIR_SERVER_DISPLAY_LAYOUT=performance` (or any
other layout name from that file) in the guest's
`/etc/ubuntu-handheld-shell/session.conf` for a site-wide default.

---

## Configuration

* **App Catalog**: Custom app catalogs can be placed in `$XDG_CONFIG_HOME/ubuntu-handheld-shell/apps.list` or `/etc/xdg/ubuntu-handheld-shell/apps.list`.
* **GSettings Schema**: `com.ubuntu.HandheldShell`
  * `wallpaper-uri`: Custom wallpaper image URI.
  * `show-all-apps`: Boolean toggle to display all installed desktop applications.
  * `sort-order`: Grid sorting order (`alphabetical`, `frequent`, `custom`).

---

## License

This project is licensed under the **GNU General Public License v3.0 or later** (GPL-3.0-or-later). See the [LICENSE](LICENSE) file for the full text.

Copyright (C) 2026 Canonical Ltd.
