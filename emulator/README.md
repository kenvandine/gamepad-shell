# Handheld emulator

A QEMU virtual machine that behaves like an OEM gaming handheld: a
**1920x1200, 16:10, 8"** panel matching a Legion-Go-S-class device, 3D
acceleration, and a real Xbox controller passed through to the guest.

The compositor picks its own resolution once it starts, independent of
QEMU's boot-time framebuffer size — it defaults to the native 1920x1200 but
also ships a lighter 1280x800 layout for games that need the GPU headroom
more than the native resolution. Select it by setting
`MIR_SERVER_DISPLAY_LAYOUT=performance` in the guest's
`/etc/ubuntu-handheld-shell/session.conf` and restarting the session; see
`handheld-emu --help` for what `--resolution`/`--performance` change
instead (the QEMU window, not the compositor).

The image runs **Ubuntu 26.04 desktop** with an `ubuntu` user configured to
log in automatically to the Ubuntu Handheld session. The shell is installed
from a locally built `.deb`, so the emulator exercises the same packaging a
shipping device would use.

The curated library ships GNOME's 2048 (installed via apt), Calculator, and the Steam snap, so
there is something to launch and switch between out of the box. Steam's
desktop file is overridden to launch with `-gamepadui` and `SteamDeck=1`,
which puts it straight into its Deck-style, controller-first interface
instead of the desktop client — the same trick real Deck-less Linux
handhelds use.

## Create the image

```sh
./emulator/handheld-emu-build-image
```

This will:

1. build `ubuntu-handheld-shell_*.deb` from this source tree,
2. download the Ubuntu 26.04 cloud image (cached in the state directory),
3. generate a cloud-init seed carrying the `.deb` and the autologin config,
4. boot once, headless, to install `ubuntu-desktop` and the shell, then power
   off by itself.

The first boot downloads a full desktop, so expect it to take a while.
Progress goes to `~/.local/share/ubuntu-handheld-emu/provision.log`.

Useful options:

| Option | Effect |
| --- | --- |
| `--minimal` | Install `ubuntu-desktop-minimal` instead of `ubuntu-desktop` |
| `--force` | Rebuild an image that already exists |
| `--deb PATH` | Use a prebuilt `.deb` instead of building one |
| `--disk-size 48G` | Larger virtual disk |
| `--password SECRET` | Password for the `ubuntu` user (default `ubuntu`) |

## Run it

```sh
./emulator/handheld-emu
```

Add `--fullscreen` to fill your monitor, or `--snapshot` for a throwaway run
that discards disk writes on exit.

The guest is reachable over ssh:

```sh
ssh -i ~/.local/share/ubuntu-handheld-emu/id_ed25519 -p 2222 ubuntu@localhost
```

## Push a new build into it

With the emulator running:

```sh
./emulator/handheld-emu-update
```

This rebuilds the `.deb`, installs it in the guest and restarts the session,
which drops you back at the launcher with the new shell. Pass `--no-restart`
to install without interrupting what is on screen.

## Controllers

Passthrough uses QEMU's `virtio-input-host`, which forwards the raw evdev
device. The guest kernel therefore sees a genuine gamepad with the correct
buttons and axes, rather than a synthesised keyboard or mouse — which is what
the shell's evdev input layer needs.

The emulator picks the first device that udev has tagged
`ID_INPUT_JOYSTICK=1`. Choose a specific one with `--controller
/dev/input/eventN`, or disable passthrough with `--no-controller`.

**The host loses the controller while the emulator is running.** That is
inherent to passthrough, and it is also what makes the test realistic.

If the device is not readable, you are probably not on the local seat — udev's
`uaccess` ACLs only grant access to the active session:

```sh
sudo setfacl -m u:$USER:rw /dev/input/eventN
```

A USB controller can alternatively be passed at the USB level, which some
anti-cheat-style setups prefer:

```sh
./emulator/handheld-emu -- -device usb-host,vendorid=0x045e,productid=0x028e
```

## Controls in the guest

| Controller | Keyboard | Action |
| --- | --- | --- |
| Guide (tap) | `Super` | Show or hide the launcher |
| Guide (hold) | `Alt`+`Tab` | Task switcher |
| A | `Enter` | Launch or resume the highlighted app |
| B | `Esc` | Back to the running app |
| X | `Delete` | Quit the highlighted app |
| Y (tap) | `F5` | Toggle curated list vs. all installed apps |
| Y (hold) | — | Pin/unpin the highlighted app to the curated list (while viewing all apps) |
| LB / RB | `←` / `→` | Move through the switcher |
| D-pad / left stick | arrows | Move around the library |
| — | `Ctrl`+`Alt`+`Backspace` | End the session |

## State

Everything lives in `~/.local/share/ubuntu-handheld-emu/`:

| File | Purpose |
| --- | --- |
| `handheld.qcow2` | The VM disk |
| `base-resolute-cloudimg-amd64.img` | Cached Ubuntu cloud image |
| `seed.iso` | cloud-init seed used at first boot |
| `id_ed25519` | ssh key for the guest |
| `provision.log` | First-boot serial output |

Delete the directory to start over.

## Without KVM

The scripts fall back to TCG emulation if `/dev/kvm` is not usable. It works,
but a desktop install under TCG is slow enough that you will want to leave it
running overnight. Add your user to the `kvm` group if the device node exists
but is not writable.
