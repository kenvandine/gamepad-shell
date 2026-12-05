# Device PIN and lock screen

The player can set an optional 4–8 digit PIN, either during first-boot setup
(`shell/src/oobe_ui.rs`) or in **Settings > Security**
(`shell/src/settings_security_ui.rs`). If a PIN is set, the lock screen
(`shell/src/lock_screen.rs`) asks for it:

- when the device is about to sleep, so the screen that comes back on resume
  is already the lock screen;
- when the device resumes, in case the lock was somehow missed going down;
- when the shell starts. Rebooting must not get around the lock, and the
  shell only restarts on its own after a crash or a language change.

The user guide covers the player-facing side in
[01-first-boot-and-wifi.md](user-guide/01-first-boot-and-wifi.md#your-device-pin)
and [08-troubleshooting.md](user-guide/08-troubleshooting.md#i-forgot-my-device-pin).

## Storage

The PIN is held by `gamepadd`, the root daemon, not by the shell. With
player profiles every player is a separate account, and one player's shell
can't read another player's private files, so the record lives in a
root-only store and the shell only asks over D-Bus whether a PIN is right.
The store is `gamepadd/src/pins.rs`; the shell side is
`shell/src/device_pin.rs`.

| | |
| --- | --- |
| File | `$SNAP_COMMON/pins/<profile>` (`/var/snap/gamepad-shell/common/pins/owner`), or `/var/lib/gamepadd/pins/<profile>` outside the snap. The directory is `0700` root |
| Permissions | `0600` root, written atomically (temp file, then rename) |
| Contents | Format version, `pbkdf2-sha256`, iteration count, salt (16 random bytes) and hash (32 bytes), all hex encoded |
| KDF | PBKDF2-HMAC-SHA256 at 400,000 iterations, off the D-Bus thread |
| Comparison | Constant time |

Profile `owner` is the device's single `player` account until player profiles
land.

### D-Bus methods (`com.ubuntu.Gamepad.Daemon1`)

| Method | Does |
| --- | --- |
| `PinStatus(profile) -> (state, wait_secs)` | `state` is `none`, `set` or `damaged` |
| `CheckPin(profile, pin) -> (result, failures, wait_secs)` | One guess, counted against the backoff. `result` is `correct`, `wrong`, `too-soon`, `no-pin` or `damaged` |
| `SetPin(profile, pin)` | Allowed when no PIN is set, or within 2 minutes of a correct `CheckPin` from the same bus connection |
| `ClearPin(profile)` | Same rule as `SetPin` |
| `ImportPin(profile, record, lockout) -> imported` | Takes over a record from the shell's old per-user store. Only into a profile with no PIN; returns false otherwise |

Every check and change is serialised, so parallel guesses can't race the
wrong-guess counter.

### Moving an existing PIN over

Before this change the record lived in the player's own snap state,
`~/snap/gamepad-shell/common/.local/state/gamepad-shell/device-pin`. When the
shell starts and finds `gamepadd` with the methods above, it sends that
record and its lockout to `ImportPin` unchanged, then deletes its local copy
and writes a `pin-in-gamepadd` marker next to where it was. Nobody has to
choose their PIN again.

- If `gamepadd` refuses the record (it is damaged), the local file stays and
  the shell keeps using it, so the lock still holds.
- Whenever a local PIN file exists, the shell uses it rather than `gamepadd`.
- With no `gamepadd` and no marker (a desktop or nested run), the shell uses
  the local files exactly as before.
- With the marker but no reachable `gamepadd` (early at boot, or after a
  crash), the device stays locked and the lock screen says it can't check the
  PIN right now.

A stored record is only accepted if it has the expected salt and hash
lengths and an iteration count between 1 and 10,000,000. If the file exists
but can't be read or doesn't parse, the device fails closed: it still counts
as having a PIN, the lock screen stays up and says the saved PIN is damaged,
and nothing unlocks it. The fix is the same as for a forgotten PIN (below).

No crypto crate is vendored, so HMAC (RFC 2104) and PBKDF2 (RFC 8018) are
implemented by hand: in the shell over GLib's SHA-256 (`glib::Checksum`), and
in `gamepadd`, which has no GLib, over its own SHA-256 (FIPS 180-4). The unit
tests check both against the published SHA-256, HMAC and PBKDF2-HMAC-SHA256
test vectors. The iteration count is
stored with each hash, so raising `DEFAULT_ITERATIONS` only affects PINs set
from then on.

A 4–8 digit PIN has at most 10⁸ possible values. Offline, the hash only slows
down someone who already has a copy of the file. The file therefore sits in a
root-only directory, not in the settings keyfile. The real
protection against guessing on the device is the backoff below.

## Wrong guesses

After `FREE_ATTEMPTS` (5) consecutive wrong PINs, each further wrong PIN makes
the lock screen refuse attempts for a while. The wait starts at 30 s, doubles
each time, and is capped at 1 hour.

The failure count and the time of the last failure are kept in a second
`0600` file, `<profile>.lockout` next to the PIN record, so restarting the
shell, `gamepadd` or the device doesn't reset them. A player can't reset
them either, since they are root's. A correct PIN resets them, and so does removing the PIN.
If the clock is set backwards, the wait is re-anchored to the current time
(never longer than the backoff for the current failure count) and saved, so it
keeps counting down instead of stretching.

`gamepadd` also keeps the counters in memory. If the lockout file can't be
written, the backoff still applies until `gamepadd` restarts, and the error is
logged.

## Input while locked

The lock screen is a full-screen layer-shell surface on the Overlay layer,
anchored to every edge, with exclusive keyboard focus. It sits above games,
the launcher and every other shell surface, and it takes all touch input. While
it is up, `main.rs` does four things:

- sends every gamepad press to the lock screen and nothing else;
- keeps the controller grabbed with `EVIOCGRAB`, so games reading evdev don't
  see the presses;
- ignores the compositor's navigation shortcuts: the Home, switcher, Quick
  Access Menu and on-screen keyboard shortcuts, plus edge swipes;
- makes the power button only wake the display.

**Limitation:** a game that reads the controller through **hidraw** (such as
Steam Input) bypasses `EVIOCGRAB`. It still receives input while the device
is locked, although nothing it draws can be seen. Closing that gap needs
compositor or udev-level input blocking and is left for later. The volume
OSD may also still appear above the lock screen.

## Locking on demand

The power popover (top-bar power button or a power-key press) has a
**Lock Device** item at the top. `open_power_popover()` shows it only when
`PinStore::is_set()` is true and focuses it. Otherwise it hides the item
and focuses Restart. Choosing it closes the popover and calls
`lock_device()`, the same path sleep uses.

## Sleep

`power::SleepWatcher` does three things:

- subscribes to logind's `PrepareForSleep`;
- holds a logind **delay** inhibitor (`what=sleep`, `mode=delay`);
- on `PrepareForSleep(true)`, raises the lock screen and waits about 250 ms
  for the compositor to present it before releasing the inhibitor. The
  inhibitor is taken again after resume.

The shell's own idle auto-suspend raises the lock before it asks logind to
suspend. The snap's `login-session-control` plug covers the inhibitor.

## Forgotten PIN

As root on the device, for example over SSH:

```sh
sudo gamepad-shell.reset-pin [profile]          # snap
sudo /usr/libexec/gamepadd --reset-pin [profile] # .deb / non-snap
```

Both delete the PIN and the lockout file for that profile (default `owner`).
The next OK on the lock screen then unlocks (with no PIN set there is nothing
to check), and the lock screen no longer appears.

If an old local copy was too damaged to hand over, the lock screen keeps using
it. Remove that one as the device's own user, not with `sudo`:
`gamepad-shell.reset-local-pin` (snap) or `gamepad-shell --reset-pin`.

There is deliberately no on-device recovery. Anything reachable from the lock
screen itself would be a way around it.
