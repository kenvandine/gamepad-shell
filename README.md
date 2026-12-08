# Gamepad Shell

A Wayland desktop shell designed specifically for handheld gaming devices, built on the **Mir** compositor, driven entirely by game controller input, and styled with the **Ubuntu 26.04 "Resolute Raccoon"** Yaru theme.

---

## Architecture Overview

The system uses a clean two-process architecture separating compositor window management from the shell user interface:

```
                      ┌──────────────────────────────────────────┐
                      │  gamepad-compositor  (C++/MirAL) │
                      │                                          │
   evdev ────────────►│  • fullscreen-only window policy         │
   (gamepad, direct)  │  • global shortcut event filter          │
        │             │  • layer-shell + foreign-toplevel,       │
        │             │    granted only to the shell binary      │
        │             │  • control socket (owner)                │
        │             │  • always-on frame-time capture          │
        │             └───────────┬──────────────────────────────┘
        │                         │ Wayland          ▲ unix socket
        │                         ▼                  │ (newline protocol)
        │             ┌──────────────────────────────┴───────────┐
        └────────────►│  gamepad-shell  (Rust/GTK4)      │
                      │                                          │
                      │  background layer  → wallpaper           │
                      │  overlay layer     → launcher + switcher │
                      └──────────────────────────────────────────┘
```

* **Compositor (`gamepad-compositor`)**: Written in C++ using MirAL. Manages Wayland clients, enforces a fullscreen window management policy, captures global shortcuts via event filters, exports a Unix control socket, and continuously records its own frame cadence (see [Performance Visibility](#performance-visibility)). Privileged protocols (`zwlr_layer_shell_v1` and `zwlr_foreign_toplevel_manager_v1`) are restricted strictly to the verified shell binary.
* **Shell (`gamepad-shell`)**: A pure Cargo crate (`shell/`) using GTK4, libadwaita, and gtk4-layer-shell via gtk4-rs. Originally written in C; fully rewritten in Rust, with parity verified via the visual regression suite before each C module was deleted. Operates as an unprivileged client with two layers:
  * **Background Layer**: Renders Ubuntu wallpaper and scrim. Always mapped to prevent black flashes between app switches.
  * **Overlay Layer**: Renders the game launcher grid, application task switcher, and status bar (clock, battery, network). Auto-hides when a game or app is running to pass keyboard focus back to the client.

---

## Key Features

* **Gamepad-First Navigation**: Direct `/dev/input/event*` evdev access with Linux kernel input normalization (`BTN_SOUTH`, etc.), hotplug monitoring, analogue stick deadzones, and exclusive input grabbing (`EVIOCGRAB`) when the shell overlay is active.
* **Curated App Launcher**: Supports a prioritized `apps.list` configuration (XDG user config → `/etc/xdg` OEM config → default system catalog). Live-reloaded via a `GFileMonitor` on the curated list (`shell/src/app_catalog.rs`).
* **Task Switcher**: Controller-friendly task switching powered by `zwlr_foreign_toplevel_manager_v1` with Most Recently Used (MRU) order. On touchscreen devices it can also be raised with a left-edge swipe, alongside the QAM (right edge), Home (top edge) and the on-screen keyboard (bottom edge) - see [Controls & Keybindings](#controls--keybindings). Only available in multi-app mode, which is **off by default** - see [Single-app and multi-app mode](#single-app-and-multi-app-mode).
* **Integrated Settings**: A full-screen page, opened from the gear icon in the top bar, built directly into the shell instead of launching an external app, navigated through a scrollable category rail down the left side - About (device/OS/hardware info, plus live CPU/GPU/RAM usage sparklines), Network (Wi-Fi and Ethernet, via NetworkManager/libnm), Bluetooth (pairing and managing devices, primarily game controllers, via BlueZ), Display (a curated set of resolution/refresh/scale layouts), Audio (output device and a test tone), Time (timezone, network time, manual override), Keyboard (on-screen keyboard languages, word suggestions and swipe typing), and Performance (see below). Everything a Settings page changes is saved to `~/.local/state/gamepad-shell/` - see [Configuration](#configuration). The shell no longer launches `gnome-control-center`; the emulator/ISO images deliberately still ship it *installed* (just unused) rather than removing it, because removing it cascades to removing GDM itself - see PLAN.md §4.8.
* **Device Profiles (Controller HAL)**: Per-controller quirks - vendor/product recognition, a DMI fallback for built-in handheld pads, button remaps, the on-screen Guide-button label, and (for hardware whose evdev interface simply never reports some of its buttons at all) a raw-HID auxiliary channel - are data, not code: one TOML file per device under `shell/profiles/` (`shell/src/device_profile.rs`), bundled at compile time plus optionally overridden at runtime from `/etc/gamepad-shell/device-profiles/` or `$XDG_CONFIG_HOME/gamepad-shell/device-profiles/` (same precedence as the curated app list below). Adding a new controller is almost always just adding one TOML file - see [`docs/adding-device-support.md`](docs/adding-device-support.md).
* **Bluetooth Controller Pairing**: Xbox One, PS5 (DualSense) and Steam Controller are all supported out of the box - the kernel's `xpad`/`hid-playstation`/`hid-steam` drivers already normalise them to the same generic gamepad interface `shell/src/gamepad.rs` reads regardless of whether they're connected over USB or Bluetooth. On a console (PC-class) device the radio defaults to on and pairing is hands-off: put a controller into pairing mode and it gets discovered and paired automatically, no menu required. On a handheld with a built-in controller (chassis type `Handheld`, or a known model - `btinputd/src/formfactor.rs`) Bluetooth defaults to off and nothing is auto-paired; turn it on and pair from Settings > Bluetooth. Once turned on there it stays on across reboots (e.g. for Bluetooth audio). `GAMEPAD_FORM_FACTOR=handheld|console` overrides detection. All of this - adapter power, the pairing agent, host-initiated reconnect, and the auto-pair scan itself (auto-accepted, no PIN entry UI, all three pair via Just Works, whenever no controller is currently connected, retried periodically for as long as that stays true) - lives entirely in a standalone daemon, `gamepad-btinputd` (`btinputd/`, see `btinputd/src/api.rs`'s `autopair_loop()`), so it keeps working even when the shell isn't running. The shell's Settings > Bluetooth page (`shell/src/bluetooth_manager.rs`) is a thin client of btinputd's own private D-Bus API (`com.ubuntu.Gamepad.BtInput1`) rather than talking to BlueZ directly - btinputd is BlueZ's sole client, so the two processes can never race each other's pairing/discovery calls. Settings > Bluetooth is still there for picking a specific device by name, forgetting one, or watching the scan happen.
* **Steam Integration**: The Guide/PS/Xbox button's plain tap is left alone while Steam itself or one of its games is running (`shell/src/native_gamepad.rs`), so Steam's own quick-access menu gets it instead of our Home toggle racing it; a long press still always reaches the shell's switcher. Steam's own per-game shortcuts run a plain `steam steam://rungameid/<id>` that cold-starts Steam in its desktop client rather than gamepadui - the launcher (`launch_app()` in `shell/src/main.rs`) detects that pattern and launches through `-gamepadui`/`SteamDeck=1` instead whenever Steam is not already running. Installed Steam games are also auto-surfaced in the app grid (`shell/src/app_catalog.rs`) without needing to be curated or manually pinned.
* **On-Screen Keyboard**: A full PC-style keyboard (`shell/src/osk/`) summoned over a running app with a bottom-edge swipe (or Start, on an external controller) - Esc/Tab/Ctrl/Alt, arrows, F1–F12, one-tap symbol and editing-shortcut layers, long-press accents, several languages (US/UK English, German, French, Spanish, Italian, Portuguese, Swedish, Finnish), word suggestions and optional swipe typing, all equally usable by controller or touch. Types into whatever has keyboard focus via `zwp_virtual_keyboard_manager_v1` (`shell/src/vkbd.rs`), restricted to the shell the same way layer-shell and foreign-toplevel are; Settings > Keyboard picks the languages. The same component types into the shell's own text fields (Wi-Fi password, Store search...).
* **Ubuntu Yaru Styling**: Authentic Ubuntu 26.04 "Resolute Raccoon" look-and-feel with Yaru dark theme integration, status bar (UPower, NetworkManager, clock), and custom animated tile focus feedback.
* **Session & GDM Integration**: Includes a Wayland session entry (`gamepad.desktop`) and GDM autologin configuration helpers for handheld appliances.
* **Performance Visibility**: The compositor continuously records its own frame cadence at near-zero cost, toggleable and viewable as a live histogram from Settings > Performance, or as an in-game corner HUD raised with Guide + Y - see [Performance Visibility](#performance-visibility) below.
* **Controller Test**: A live diagnostic view (`shell/src/controller_test_ui.rs`), opened with a Guide + Select hold chord and fully short-circuiting the shell's own navigation while active, so every button/D-pad direction/stick/trigger can be exercised and watched (tiles, Cairo stick-position indicators, trigger fill-bars, a raw event log, and a per-session coverage checklist) without also triggering Home/QAM/switcher underneath it.
* **Ubuntu Store**: A curated game-install experience (`shell/src/app_store.rs`/`app_store_ui.rs`), opened with Guide + X, or by focusing the bag button in the top bar (between Volume and Settings) with the D-pad and pressing A - the only route that needs no chord on an external Xbox/DualShock pad (a plain Guide/Legion tap on the MSI Claw and Legion Go S — see the keybinding table below), that browses/searches a hand-tested catalog (published at [`kenvandine/gamepad-game-store`](https://github.com/kenvandine/gamepad-game-store)) rather than the entire Snap Store. Install/remove requests go from the shell to `gamepadd` over its existing private D-Bus API (`shell/src/snapd_client.rs`), which is what actually talks to snapd's REST API (`gamepadd/src/snapd_client.rs`, `/run/snapd.socket`) — confirmed live against a real device that snapd's own request authorizer requires the connecting process to be real root for install/remove, and `snapd-control` alone does *not* satisfy that for an unprivileged process, so those calls now happen inside `gamepadd` (which already runs as root, for TDP/controller-mode fixes) rather than directly from the shell. No `snap` CLI, and no sudo/polkit password prompt ever appears, since the device trusts whoever has physical access to install and remove games on it. `snapd-control` is never auto-connected, so **`snap connect gamepad-shell:snapd-control` must be run once during device setup** before any install/remove will work — Install fails immediately with "access denied" until this is done (see [Installing Games](docs/user-guide/07-installing-games.md#if-the-store-wont-install-anything)). A card-grid browse view (styled like Home's own launcher) defaults to an alphabetical list with a search box that ranks matches by name, then summary, then description; selecting a card shows its full metadata (screenshots — browsable one at a time with a left/right carousel, LB/RB or the on-screen arrow buttons, and openable full-size in a centered popover that fills most of the screen — description, publisher) pulled live from the catalog, with a real progress bar during install. After install, the game's `wayland` and `joystick` interfaces are connected automatically so it's playable immediately, and it's surfaced (and pinnable) on Home right away. Games seeded as part of the device's original model are not removable.
* **Testing & Emulator Suite**: Nested runner (`tools/run-nested.sh`) for rapid desktop iteration, a four-tier test suite (`tests/`, `meson test -C build`), plus QEMU emulator tools tailored for a 1920x1200 Legion-Go-S-class panel (with a `performance` display layout that drops to 1280x800, selected via `MIR_SERVER_DISPLAY_LAYOUT`) and raw input passthrough.

---

## Controls & Keybindings

| Gamepad Input | Keyboard Equivalent | Action |
| --- | --- | --- |
| **Guide (tap)** | `Super` / `F12` | Toggle Launcher / Home |
| **Guide (hold ≥ 380ms)** | `Alt` + `Tab` / `F9` (step) + `F10` (commit) | Open Task Switcher (release to activate selected app) |
| **Guide + Y** (held together) | — | Raise / dismiss the [performance HUD](#performance-visibility) |
| **Guide + Select** (held together) | — | Open / close **Controller Test** (button/stick/trigger diagnostics) |
| **Guide + X** (held together) | — | Open / close the **Ubuntu Store** (browse/search/install curated games). On the MSI Claw and Legion Go S — where Guide's own tap/hold are handled by touchscreen edge-swipes instead (see quirks below) — a plain **Guide tap** opens the Store directly instead of Guide + X |
| **A** | `Enter` / `Return` | Launch application or switch to running window |
| **B** | `Escape` / `Backspace` | Dismiss overlay / Back to active app |
| **X** | `Delete` | Close / Quit highlighted application |
| **Y (tap)** | `F5` | Toggle between curated library and all installed applications |
| **Y (hold ≥ 380ms)** | — | While browsing "all installed applications": pin/unpin the highlighted app to the curated library |
| **LB / RB** | `←` / `→` (in switcher), `Up` / `Down` | Step through task switcher entries or grid rows |
| **≡ (Start)** (while a game is running) | — | Show / hide the on-screen keyboard. External controllers only - on the MSI Claw, Legion Go S and ROG Ally's built-in pads Start is left to the game, and the bottom-edge swipe opens the keyboard instead |
| **≡ (Start) / ⧉ (Select)** (in the launcher) | — | Step the task switcher |
| **D-pad / Left Stick** | Arrow Keys | Navigate app grid / launcher selection / keyboard |
| — | `Ctrl` + `Alt` + `Backspace` | Request session end / exit |
| **Swipe in from the left edge** (touchscreen, over a running game) | — | Open Task Switcher |
| **Swipe in from the right edge** (touchscreen, over a running game) | — | Toggle the Quick Access Menu |
| **Swipe down from the top edge** (touchscreen, over a running game) | — | Show Launcher / Home |
| **Swipe up from the bottom edge** (touchscreen, over a running game) | — | Show the on-screen keyboard |

While the on-screen keyboard is open: **A** types the highlighted key (hold for accents), **B** closes it, **X** is Backspace, **Y** is Space, **LB/RB** move the text cursor, **LT** is Shift (twice for Caps Lock), **RT** is Enter, **View** cycles letters → symbols → F-keys, **L3** toggles Caps Lock and **R3** switches language. **Up** from the top row reaches the suggestion bar. The buttons are also badged on the keys themselves. In the shell's own text fields (Settings, Store search), press **A** on the field or tap it to open the keyboard.

The four edge-swipe gestures above (`compositor/window_manager.cpp`'s
`handle_edge_gesture_touch()`) are an alternative path to the same
Home/Switcher/QAM/keyboard actions the Guide and Start buttons already
reach (and, on the handhelds whose built-in pad leaves Guide and Start
to games, the only path) rather than a replacement for them - they exist because the Guide button's hold timing has
to race Steam's own guide-button menu for ownership of the same physical
press (see `GUIDE_HOLD_STEAM_OWNED` in `shell/src/main.rs`), while a
screen-edge swipe is a physically distinct input channel no game or launcher
has a reason to bind. They only activate while a game (not the shell's own
overlay) has focus, and only for touches starting within a thin band at the
relevant screen edge.

In single-app mode (the default - see [Single-app and multi-app
mode](#single-app-and-multi-app-mode)) every task-switcher row above is
inert: Guide hold opens Home instead, Start/Select and Alt-Tab/F9/F10 are
left to the app, and the left edge is not a gesture band.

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
  cargo \
  rustc \
  libmiral-dev \
  libgtk-4-dev \
  libadwaita-1-dev \
  libgtk4-layer-shell-dev \
  libwayland-dev \
  libudev-dev \
  libupower-glib-dev \
  libnm-dev \
  gsettings-desktop-schemas-dev \
  yaru-theme-gtk \
  yaru-theme-icon
```

### Compiling

The compositor is a Meson/C++ project; the shell and the screenshot/
recording dev tools (see [Screenshots & Screen Recording](#screenshots--screen-recording))
are separate Cargo crates in the same workspace (`Cargo.toml` at the repo
root), alongside the Bluetooth reconnect daemon (`btinputd/`). A full build
needs both:

```bash
# Compositor, session files, test scaffolding
meson setup build
ninja -C build

# Shell + tools (installed as gamepad-shell / gp-shot / gamepad-record)
cargo build --release --manifest-path shell/Cargo.toml --bin gamepad-shell
cargo build --release --manifest-path tools/Cargo.toml --bin gp-shot --bin gamepad-record

# Bluetooth reconnect daemon - deliberately outside the Cargo workspace
# (see Cargo.toml's comment), so it needs its own manifest path too
cargo build --release --manifest-path btinputd/Cargo.toml

# Install to system (optional) - installs the meson-built pieces only;
# see debian/rules for how the .deb wires the cargo binaries in too
sudo ninja -C build install
```

`dpkg-buildpackage` (below) is the reliable way to get a fully installed,
correctly wired result - it runs exactly this sequence via `debian/rules`.

### Building Debian Package

```bash
# Build the binary .deb packages: gamepad-shell, gamepad-btinputd,
# gamepad-emulator, gamepad-settings
dpkg-buildpackage -us -uc -b
```

### Launching on a Device

GDM is not a hard dependency - `gamepad-shell` supports two ways to reach
the compositor session, both driven by the same `gamepad-session` script:

* **GDM session** (the default the `.deb` targets): the shell appears as
  "Gamepad" in GDM's session picker (`gamepad.desktop`); combine with
  `examples/autologin.conf` for a shipping device that boots straight to
  the shell with no login screen.
* **No display manager**: for an image that ships without GDM at all
  (e.g. a minimal/server base), enable the templated systemd unit for a
  specific local account instead:

  ```bash
  sudo systemctl enable --now gamepad-shell@player.service
  ```

  This borrows `PAMName=login` from `getty@.service` to get the account a
  real logind seat/session, the same thing GDM would otherwise provide -
  see `data/gamepad-shell@.service.in`'s own comment. A Core/snap build
  (`snap/snapcraft.yaml`) also runs without a display manager, but can't
  use this same unit (a snapd-managed daemon's systemd unit isn't
  hand-writable, so it has no `PAMName=`); it reaches `gamepad-session`
  through snapd's own daemon mechanism instead, relying on Mir's logind
  D-Bus session registration rather than PAM - see that file's comments.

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
# Build the emulator cloud image with gamepad-shell installed
./emulator/gamepad-emu-build-image

# Launch the emulator VM
./emulator/gamepad-emu

# Update the running emulator VM with a freshly compiled .deb
./emulator/gamepad-emu-update
```

The compositor picks its own resolution once it starts — 1920x1200 by
default — independent of `gamepad-emu`'s own `--resolution`/`--performance`
flags, which only affect the QEMU window and boot framebuffer. The running
session's actual layout (resolution, refresh rate, scale) is chosen from a
curated set defined in `data/gamepad-compositor.display` — pick one
live from Settings > Display in the shell itself, which persists the choice
across restarts, or set `MIR_SERVER_DISPLAY_LAYOUT=performance` (or any
other layout name from that file) in the guest's
`/etc/gamepad-shell/session.conf` for a site-wide default.

---

## Performance Visibility

The compositor continuously records its own frame cadence - one timestamp
per composited frame, wrapped around the real GL renderer via
`miral::CustomRenderer` (`compositor/frame_timing.{h,cpp}`,
`compositor/timing_renderer.{h,cpp}`). This is deliberately compositor-side
rather than a client-side hook like [MangoHud](https://github.com/flightlessmango/MangoHud):
it sees every frame regardless of how the running application is packaged
(including strictly-confined snap games, e.g. the Steam snap, which a
client-side `LD_PRELOAD` overlay cannot reach), and it is the only source
that can measure the compositor's own overhead rather than just a game's
own render time.

**Always on by default, but toggleable.** Capture is a fixed-capacity ring
buffer (60 seconds of samples at 60fps, ~3600 entries), pre-allocated once
at startup - no per-frame allocation, no per-frame IPC traffic. Measured
cost of `record_frame()` in isolation: ~57ns/call uncontended, ~71ns/call
even with a reader thread calling `snapshot()` concurrently every 16ms
(far more often than any real consumer would poll) - against a 144fps
frame budget of ~6.9ms, that is roughly 0.001% of one frame. If you would
still rather it not run at all, **Settings > Performance** has a capture
on/off toggle (sends `perf-capture on`/`off`; checked first thing in
`record_frame()`, before the mutex, so disabling really is zero-cost, not
just cheap).

**Two ways to look at it:**

* **Settings > Performance** - a capture toggle, a one-line summary
  (frame count, average fps, 1% low fps), and a bar-chart histogram of the
  current ring buffer (1ms buckets, rightmost bar is the ≥49ms overflow),
  redrawn every second while the page is open.
* **The corner HUD** - a small always-available overlay (layer-shell,
  never takes keyboard focus) showing live FPS and a compact version of
  the same histogram, meant to be glanced at *during* play rather than
  opened from a menu. Raise or dismiss it with **Guide + Y** on the
  controller - chosen because real handheld platforms already treat
  Guide as system-reserved and never route it to games, so this chord
  cannot collide with anything a game itself binds. Polled faster than
  the Settings page (twice a second) while actually visible, and not at
  all while hidden. Anchored to the top-left corner by default; pick any
  of the 4 corners from Settings > Performance > HUD Position, persisted
  as the `hud-corner` setting (see [Configuration](#configuration)) and
  re-anchored live without needing to toggle the HUD.

Both read the same two IPC commands the compositor answers on demand -
`perf-report` (the summary line) and `perf-histogram` (bucket counts) -
which are also usable by hand against the control socket
(`$GAMEPAD_SOCKET`, or
`$XDG_RUNTIME_DIR/gamepad-shell-$WAYLAND_DISPLAY.sock`):

```bash
python3 - <<'EOF'
import socket, os

path = os.environ.get("GAMEPAD_SOCKET") or \
    f"{os.environ['XDG_RUNTIME_DIR']}/gamepad-shell-{os.environ['WAYLAND_DISPLAY']}.sock"

s = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
s.connect(path)
s.sendall(b"perf-report\n")
print(s.recv(4096).decode())
EOF
```

which prints a line like:

```
perf-report count=3540 mean_ms=16.53 min_ms=13.90 max_ms=41.02 p99_ms=22.10 p999_ms=38.55
```

`p99_ms`/`p999_ms` are the frame-time values at the 99th/99.9th percentile
of the current buffer - what the community calls "1% low"/"0.1% low" -
generally a more useful measure of stutter than the mean.

Connecting a second client to the control socket while the shell is
already connected will disconnect the shell (only one client is serviced
at a time - see `compositor/shell_ipc.cpp`); this does not stop rendering
or the shell's window from working, just its own global-shortcut/IPC
channel until it reconnects.

**Not built yet:**

* GPU/CPU utilization, temperature, and power draw - a separate data
  source from frame timing (shell-side sysfs/hwmon polling, not
  compositor-side; never blocked by anything above, just not written).
* A `gp-bench` tool and a real head-to-head comparison against `gamescope`
  (what SteamOS runs) and plain GNOME/KDE Wayland sessions, to answer "is
  this competitive" with actual numbers rather than assert it.

---

## Screenshots & Screen Recording

Two `tools/` binaries (`tools/src/bin/gp-shot.rs`/`gp-record.rs`), for when
there is no other way to see what a real device's screen looks like - no
capture card, no HDMI splitter, and no X11/VNC forwarding over ssh (this is
a Wayland session; there is nothing to forward). Both are plain
wlr-screencopy clients against the compositor's own always-enabled capture
protocol, so nothing extra needs to be passed to `gamepad-compositor` to
use them.

* **`gp-shot [path]`** (default `handheld-screenshot.png`) - grabs a single
  frame and saves it as a PNG.
* **`gamepad-record [-d seconds] [-fps N] [--no-audio] <path.mp4>`** -
  grabs frames continuously and pipes them into `ffmpeg` to encode an MP4,
  capturing system audio (the default sink's monitor, not the microphone)
  alongside it unless `--no-audio` is given; notices the caller going away
  (e.g. the ssh session dropping) and still waits for `ffmpeg` to finish
  writing a properly finalized file before exiting.

On a `.deb` install, both are on `$PATH` directly:

```bash
ssh player@handheld 'gp-shot shot.png'
ssh player@handheld 'gamepad-record -d 20 demo.mp4'
scp player@handheld:demo.mp4 .
```

On a strict-confinement snap install, they are exposed as the
`gamepad-shell.screenshot`/`gamepad-shell.record` apps instead (see
`snap/snapcraft.yaml`):

```bash
ssh player@handheld 'snap run gamepad-shell.screenshot shot.png'
ssh player@handheld 'snap run gamepad-shell.record -d 20 demo.mp4'
scp player@handheld:demo.mp4 .
```

---

## Configuration

* **Theme (OEM branding)**: provided by a content snap, e.g. `gamepad-shell-<name>`, read once at startup (not changeable from the running shell). The theme snap has a slot `interface: content`, `content: gamepad-shell-theme`, `read: [$SNAP/theme]` (any directory), whose root holds a `theme.conf` and optional wallpaper. It connects to gamepad-shell's `theme` plug (`snap connect gamepad-shell:theme gamepad-shell-<name>:theme`) and is mounted at `$SNAP/gamepad-theme`; there is no theme snap option. `theme.conf` sets `brand` (replaces "Ubuntu" in the wordmark and "Ubuntu Store" text), `wallpaper` (relative path) and a `[colors]` map that rewrites `style.css`'s palette (see `shell/src/theme.rs`). With no theme snap connected the built-in `ubuntu` theme (`data/themes/ubuntu`) applies. For development, `GAMEPAD_THEME=<name>` picks a theme from `data/themes/` and `GAMEPAD_THEME_DIR=<dir>` an arbitrary directory.
* **App Catalog**: Custom app catalogs can be placed in `$XDG_CONFIG_HOME/gamepad-shell/apps.list` or `/etc/xdg/gamepad-shell/apps.list`.
* **Shell settings**: defined by the `com.ubuntu.Gamepad` GSettings schema (`data/com.ubuntu.Gamepad.gschema.xml`), but read and written through a keyfile, `$XDG_STATE_HOME/gamepad-shell/settings.ini` (group `[gamepad]`; `~/snap/gamepad-shell/common/.local/state/gamepad-shell/settings.ini` under the snap, `~/.local/state/gamepad-shell/settings.ini` otherwise), rather than dconf - under the snap's strict confinement dconf writes are refused and silently reverted (`shell/src/gamepad_settings.rs`). Schema defaults and vendor overrides (`*.gschema.override`) still apply; the keyfile only holds what the user changed, and values already in dconf are carried over once. To change one by hand, edit `settings.ini` - `gsettings set com.ubuntu.Gamepad ...` no longer reaches the shell. Deleting the file resets everything to defaults. (The UI scale is the one exception, kept in its own `ui-scale` file in the same directory.)
  * `wallpaper-uri`: Custom wallpaper image URI.
  * `show-all-apps`, `sort-order` (`curated`, `alphabetical`, `recent`): declared in the schema but not currently read - the launcher always starts on the curated library in curated order, and **Y** toggles "all apps" for the session only.
  * `clock-format`: Clock override (`''` follows the system, `12h`, `24h`) - Settings > Time.
  * `hud-corner` / `hud-level`: Performance HUD position and detail - Settings > Performance, Guide + Y.
  * `osk-layouts` / `osk-layout`: On-screen keyboard languages (`us`, `gb`, `de`, `fr`, `es`, `it`, `pt`, `sv`, `fi`) and the current one - Settings > Keyboard. Empty means the session language's layout plus US English.
  * `osk-suggestions` / `osk-swipe`: Word suggestions (default on) and swipe typing (default off).
  * `osk-position`: Where the on-screen keyboard docks (`bottom`, `top`) - its ⇅ button.
* **Single-app / multi-app mode**: see [below](#single-app-and-multi-app-mode).
* **On-screen keyboard word lists**: `data/osk/dict/<lang>.txt` (installed to `/usr/share/gamepad-shell/osk/dict/`); a user's own `~/.local/share/gamepad-shell/osk/dict/<lang>.txt` takes precedence. See `data/osk/dict/README.md` for format and licensing.

### Single-app and multi-app mode

By default the shell runs **one application at a time**: there is no task
switcher (no left-edge swipe, Guide hold, Alt-Tab or Start/Select
stepping), and launching a different app from Home while one is running
asks to close the running one first. This is the only mode a console can
support. A touchscreen handheld's OEM can opt into multi-app instead:

```sh
snap set gamepad-shell multi-app=true    # or false (the default)
```

The snap's configure hook only accepts `true` or `false`. The setting is
read once when the session starts (`data/gamepad-session.in` exports it as
`GAMEPAD_MULTI_APP` to the compositor and shell), so restart the session or
reboot for a change to take effect. Outside the snap, set
`GAMEPAD_MULTI_APP=true` in `/etc/gamepad-shell/session.conf` instead (see
`data/examples/session.conf`).

---

## License

This project is licensed under the **GNU General Public License v3.0 or later** (GPL-3.0-or-later). See the [LICENSE](LICENSE) file for the full text.

Copyright (C) 2026 Canonical Ltd.
