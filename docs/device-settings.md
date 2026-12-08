# Device-wide settings

Most settings belong to the player: they live in that account's own
`$XDG_STATE_HOME/gamepad-shell/` (under the snap,
`~/snap/gamepad-shell/common/.local/state/gamepad-shell/`). With player
profiles every player is a separate account, so a few settings that
describe the device itself are kept once, for everybody, by `gamepadd`:

| Key | Meaning | Old per-user file |
| --- | --- | --- |
| `display-layout` | Layout picked in Settings > Display, read by `gamepad-session` at session start | `display-layout` |
| `ui-scale` | The shell's UI scale picked in Settings > Display (it suits the screen, so it follows the device across players) | `ui-scale` |
| `timezone-set-manually` | The time zone was picked by hand, so the network guess no longer applies | `timezone-set-manually` |
| `ntp-set-manually` | Network time was switched by hand, so it is no longer forced on | `ntp-set-manually` |
| `setup-complete` | First-boot setup is done for the device | the `setup-complete` GSettings key |

Everything else (language, on-screen keyboard, pinned apps, the
PIN's owner profile...) stays per player.

## Where it lives

`$SNAP_COMMON/device-settings` (`/var/snap/gamepad-shell/common/device-settings`),
or `/var/lib/gamepadd/device-settings` outside the snap. One `key=value` per
line, root-owned, mode `0644`. The shell reads it directly
(`shell/src/device_settings.rs`) and writes through `gamepadd`
(`gamepadd/src/device_settings.rs`):

| Method on `com.ubuntu.Gamepad.Daemon1` | Does |
| --- | --- |
| `DeviceSettings() -> a{ss}` | Every key that has been set |
| `SetDeviceSetting(key, value)` | Sets one. Only the keys above, each with a checked value |

`GAMEPAD_DEVICE_SETTINGS` overrides the path the shell and `gamepad-session`
read, for tests and development.

## Moving over

At start the shell copies any old per-user value the device file doesn't have
yet into it, once. A value in the device file always wins over the per-user
file. Without `gamepadd` (a desktop or nested run) the shell reads and writes
the per-user files exactly as before.
