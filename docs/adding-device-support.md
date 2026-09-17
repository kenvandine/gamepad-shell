# Adding support for a new controller

Every device-specific quirk this shell knows about - which vendor/product
IDs identify a controller, how to fall back to a DMI-detected handheld
model when the evdev IDs don't, which buttons need remapping, whether the
FF/SYN-noise-clear workaround applies, the on-screen Guide-button label,
and (for hardware whose evdev joystick interface never reports some of
its buttons at all) a second raw-HID channel to read them from - is data,
not code: one TOML file under [`shell/profiles/`](../shell/profiles/),
loaded by [`shell/src/device_profile.rs`](../shell/src/device_profile.rs).
Adding a new controller almost always means adding one file there, not
touching any Rust.

## 1. Find the vendor/product IDs

On the device itself (or with the controller plugged into any Linux
machine):

```
cat /proc/bus/input/devices
```

Find the entry that looks like a gamepad (has `BTN_SOUTH`/`ABS_X` or
`ABS_HAT0X` in its `KEY=`/`ABS=` lines) and note its `I: Bus=... Vendor=...
Product=...` line. `lsusb` works too, but `/proc/bus/input/devices` also
shows you the `Bus=` value you need for step 3.

## 2. Decide what quirks it actually needs

Most controllers need **none** - see `shell/profiles/rog-ally.toml` for
the minimal case: an `id`, a `display_name`, a `layout_family`, an
optional `guide_glyph`, and one or more `[[match.usb]]` entries. Copy
that file as your starting point.

Only add the other sections if you've actually observed the problem they
fix:

- **`[quirks]`** - `clear_stuck_ff_effects` if the device gets stuck
  endlessly re-delivering FF/SYN noise (symptom: a `gamepad device stuck
  delivering only FF/sync noise` warning in the journal); `controller_fix_chord`
  only if this device needs the four-shoulder-buttons-held reset chord;
  `msi_drift_signal` only if you're wiring up a genuine mode-drift signal
  (currently unused by any device - see `record_msi_claw_drift_signal()`'s
  own doc comment).
- **`[button_remap]`** - only if a specific physical button reports a
  *different* raw evdev code than you'd expect (e.g. the MSI Claw's real
  Guide button reports as `BTN_START`, not `BTN_MODE`). Confirm this
  live before writing it down - see the debugging method in §4.
- **`[match.dmi]`** - only for a *built-in* handheld pad whose evdev
  vendor/product doesn't uniquely identify it (a generic/shared USB
  VID:PID). `allow_usb_bus = true` is needed if that same built-in pad
  happens to report over USB rather than an internal bus - see the
  Legion Go S's WCH-based revision in `shell/profiles/legion-go-s.toml`
  for why this exists.
- **`[aux_hid]`** - only if a button genuinely never appears anywhere on
  the joystick evdev interface at all (see §5 before assuming this).

## 3. TOML schema reference

```toml
id = "my-device"                # unique, kebab-case, used as the profile's identity
display_name = "My Device"      # human-readable, not currently shown anywhere but useful in logs
layout_family = "xbox"          # "xbox" | "playstation" - which face-button glyph set to show
guide_glyph = "MyDevice"        # optional - on-screen label for the Guide button; omitted = "Guide"

[[match.usb]]                   # repeatable - one entry per vendor/product pair seen in the wild
vendor = 0x1234                 # hex or decimal, either works in TOML
product = 0x5678                # omit `product` to match *any* product from this vendor

[match.dmi]                     # optional - built-in-handheld fallback, see §2
sys_vendor_contains = "..."      # case-insensitive substring match against /sys/class/dmi/id/sys_vendor
product_name_prefixes = ["..."]  # case-insensitive prefix match against /sys/class/dmi/id/product_name
allow_usb_bus = false            # see §2's [match.dmi] note

[quirks]
clear_stuck_ff_effects = false
controller_fix_chord = false
msi_drift_signal = false

[button_remap]                  # raw evdev button -> corrected button, plain names (case-insensitive)
Start = "Guide"                 # e.g. this device's real Guide button reports as raw Start

[aux_hid]                       # optional - see §5
vendor = 0x1234
product = [0x5678]              # a list - covers multiple firmware-mode product IDs
usage_page = 0xffa0
usage = 0x0001
interface = 6                   # the USB interface number (bInterfaceNumber) this channel is on
report_size = 32                # exact report size in bytes - confirm with a raw read, see §5
[[aux_hid.buttons]]
name = "Guide"                  # any PadButton name (see PadButton::from_name in shell/src/gamepad.rs)
bit_loc = 7                      # see the note on bit_loc below
```

Button names (for `button_remap` and `aux_hid.buttons`) are the same
lowercase-with-hyphens names as `PadButton::as_str()`: `up`, `down`,
`left`, `right`, `a`, `b`, `x`, `y`, `l1`, `r1`, `l2`, `r2`, `start`,
`select`, `guide`, `stick-click`, `share`, `m1`, `m2`. Case doesn't
matter in TOML. `m1`/`m2` are the canonical names for the rear paddle
buttons some handhelds have (the MSI Claw's own labels) - a device that
labels them differently (e.g. the Legion Go S's "Y1"/"Y2") can write
`y1`/`y2` instead, accepted as aliases for the same two buttons.

## 4. Confirm a button remap live before writing it down

Don't guess a `button_remap` from a product page or a driver's source -
confirm it on the real device first. The reliable method (used to find
both the MSI Claw's and Legion Go S's Start→Guide collisions):

1. Temporarily add a `tracing::info!(?code, resolved = ?button_for_key(code), "DIAG raw key code")`
   right before the `let Some(button) = button_for_key(code)...` line in
   `shell/src/gamepad.rs`'s `handle_device_readable()` (logs *every* raw
   key code, mapped or not - the existing code already includes an
   equivalent one-off for absolute-axis codes you can copy the shape
   from).
2. Build, install, and tail the log live:
   `ssh player@<device-ip> 'sudo journalctl -f | grep --line-buffered "DIAG raw key code"'`
3. Press **one physical button at a time** and read off its raw code.
4. Remove the temporary logging once you have your answer - it should
   never ship.

## 5. When a button needs `[aux_hid]`

Some buttons genuinely never reach the joystick evdev interface at all -
not a raw-code collision, just absent. Confirmed this way (Legion Go S's
Guide/Share buttons): §4's method shows nothing at all for the button,
*and* a broadened capture across every other `/dev/input` node the
device exposes (temporarily loosen `try_open_keyboard()`'s filter to open
any key-capable device, not just ones with a volume/power key, and add
the same raw-code logging in `handle_keyboard_readable()`) also shows
nothing.

If that's the case, the button likely lives on a separate vendor-specific
raw-HID interface. Two ways to find its layout:

- **If [hhd-dev/hhd](https://github.com/hhd-dev/hhd) already supports the
  device**, its `src/hhd/device/<vendor>/` module documents the exact
  `usage_page`/`usage`/`interface`/`report_size` and each button's bit
  location (its `BM(n)` calls) - `bit_loc` in this project's TOML uses the
  *exact same* bit-offset value as HHD's `BM(n)`, no conversion needed
  (both use `byte = n / 8`, `bit-within-byte = 7 - (n % 8)`, most-
  significant-bit-of-each-byte first - see `hhd`'s `get_button()` in
  `hhd/controller/lib/common.py`, and `crate::aux_hid::decode_bit()` here).
  **Don't just read the source and trust it, though** - firmware
  revisions vary. Confirm live: write a small standalone Python harness
  using `ctypes` against a locally-built `libhidapi-hidraw.so` (see the
  commit that first added Legion Go S support for a worked example of
  exactly this - it ran HHD's real, unmodified `hid.py`/`hidraw.py`
  decode logic directly against the hardware over SSH, no full HHD
  install needed since Ubuntu Core's base image already ships a usable
  Python 3 interpreter) and confirm each button toggles the field HHD's
  source claims it does.
- **If no reference exists**, you're reverse-engineering the raw report
  from scratch: find the right `/dev/hidraw*` node (match
  `device/uevent`'s `HID_ID` against the vendor/product, and the node's
  resolved sysfs path's `<bus>-<port>:<config>.<interface>` component
  against the USB interface number - `interface_number_from_path()` in
  `shell/src/aux_hid.rs` does exactly this), confirm the true report size
  with a single generously-sized read (`sudo dd if=/dev/hidrawN bs=200
  count=1 status=none | wc -c` - the kernel returns exactly one report
  per read, so this reveals the real size unambiguously), then capture
  with the button held vs. released and diff the bytes bit-by-bit.

Either way, add the `[aux_hid]` section per §3, and expect to also need a
new `hidraw-<device>` plug in `snap/snapcraft.yaml` (see the
`hidraw-legion-go-s` plug's own comment for the pattern) - `/dev/hidraw*`
nodes are root:root 0600 with no automatic udev grant the way evdev nodes
have, so snap confinement needs an explicit, per-device interface.
Because snapd's `hidraw` interface only matches by USB vendor/product
(no per-USB-interface attribute - checked against snapd's own
`interfaces/builtin/hidraw.go`), a device exposing several hidraw nodes
under the same vendor/product (like the Legion Go S's six) grants access
to all of them; `aux_hid::find_hidraw_node()` picks the right one back
out itself by USB interface number.

The matching **slot** (the `hidraw` interface's slot side can only be
provided by `core` or a gadget snap - not this one) has to be declared in
the separate `pc-gamepad-gadget` repository: add a `usb-vendor`/
`usb-product`/`path`-scoped slot per product ID to its `snapcraft.yaml`
(one per firmware-mode product ID, same as the two `hidraw-legion-go-s-*`
slots already there), then wire your new plug to it in
`gadget/gadget-amd64.yaml`'s `connections:` (`gadget.yaml` at that repo's
root is a *build-generated copy* of that file - edit
`gadget/gadget-amd64.yaml`, never the generated one, or your change gets
silently overwritten on the next build). Double-check any hex vendor/
product IDs you convert to decimal for these YAML files - `python3 -c
"print(int('e310', 16))"` is safer than doing it by hand.

## 6. Testing checklist

- `cargo test --manifest-path shell/Cargo.toml` - a new profile should be
  covered by a `resolve()`/`correct()` test in
  `shell/src/device_profile.rs`, following the existing ones.
- Build and install the snap on the real device, confirm the controller
  is recognised (`F_KIND`/profile `id` in a `DIAG raw key code`-style log,
  or just watch behavior directly).
- Test every remapped button and, if applicable, every `aux_hid` button
  individually - a chord or combined test can hide one button's field
  being wrong while another's happens to look right.
- Update `docs/user-guide/`'s per-device chapter (see the existing MSI
  Claw and Legion Go S chapters) so end users get an accurate button map,
  not just this developer-facing doc.
