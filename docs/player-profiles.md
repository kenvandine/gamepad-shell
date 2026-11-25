# Player profiles

Several people can share one device, each with their own games' saves,
sign-ins (Steam and others), shell settings and PIN. Each player is a
separate system account; switching players ends one account's session
and starts the other's.

## Accounts

A strict snap can't create accounts, so the device's provisioning makes
them all up front (pc-gamepad-gadget's `install-device` hook and
gamepad-model's `gamepad-connect-setup.sh`):

| Account | uid  | Used by |
| ------- | ---- | ------- |
| player  | 1000 | the owner, always |
| p2..p8  | 1001..1007 | handed to players as they are added |

Every one of them has the same supplementary groups (render, video,
input, audio aliases) and is in `gamepad-players`, which the polkit rule
trusts. None has a password, an SSH key or sudo; a player reaches their
account only through the shell. Apps are installed system-wide, so every
player sees the same games, but each keeps their own data in their own
home directory (`~/snap/<game>/`, `~/.local/share/Steam`, ...).

## The registry

gamepadd (root) keeps who has which account:

```
/var/snap/gamepad-shell/common/profiles/<id>/info        account, name, colour, role, created
/var/snap/gamepad-shell/common/profiles/<id>/avatar.png  the photo, if any
```

Both are world-readable so every player's lock screen can show everyone.
The owner's profile (`owner`, account `player`) is created the first
time anything asks, so an existing device needs no migration. PINs are
kept per profile in gamepadd's PIN store (see [device-pin.md](device-pin.md)),
under the profile's id.

## Who may do what

gamepadd checks the caller's uid on every call:

| Action | Who |
| ------ | --- |
| List players | everyone |
| Change a name, colour or photo | that player, or the owner |
| Set or remove a PIN | that player only |
| Clear a forgotten PIN (`ResetProfilePin`) | the owner, not for their own |
| Add or remove a player | the owner |
| Install apps | everyone |
| Remove apps | the owner |
| Switch to a player | anyone on a player account, with that player's PIN |

## Switching

On the lock screen, LB/RB picks a player. The right PIN for your own
player unlocks as before; the right PIN for someone else, or A on "Play
as ..." for a player with no PIN, calls `SwitchTo`. The power menu's
**Switch Player** opens the same screen with B to go back.

`SwitchTo` writes the account name to
`/var/snap/gamepad-shell/common/session/switch-request`. A `.path` unit
starts the unconfined `/writable/system-data/gamepad-switch-player.sh`,
which:

1. records the new account in `session/active-account`,
2. turns off the old account's linger and ends its session (which stops
   the compositor and so releases the display), waiting up to 15 s,
3. turns on the new account's linger, which starts its systemd user
   manager and so gamepad-shell, and pushes `WAYLAND_DISPLAY`/`DISPLAY`
   into it.

The new player's shell asks gamepadd `ConsumeUnlock` once at startup;
it is true for two minutes after a `SwitchTo` to that account, so the
player isn't asked for the PIN they just typed. After a reboot the
device comes back to whoever was playing (`gamepad-switch-player.sh
--boot`, run by the provisioning on every boot), locked if they have a
PIN.

Logs: `journalctl -u gamepad-switch-player.service`.

## Removing a player

`DeleteProfile` (owner only; never the owner's profile, never whoever is
playing) removes the registry entry and the PIN, then writes
`session/wipe-request`. `gamepad-profile-wipe.sh` ends any session the
account still has and empties its home directory, so the slot is clean
for the next player. Logs: `journalctl -u gamepad-profile-wipe.service`.

## D-Bus (com.ubuntu.Gamepad.Daemon1)

| Method | Signature |
| ------ | --------- |
| `ListProfiles` | `() -> aa{ss}` (id, account, name, colour, role, created, avatar, pin, active) |
| `CallerProfile` | `() -> s` |
| `ActiveProfile` | `() -> s` |
| `CreateProfile` | `(name, colour) -> id` |
| `RenameProfile` | `(id, name)` |
| `SetProfileColour` | `(id, colour)` |
| `SetProfileAvatar` | `(id, ay png)`; empty clears |
| `DeleteProfile` | `(id)` |
| `ResetProfilePin` | `(id)` |
| `SwitchTo` | `(id)` |
| `ConsumeUnlock` | `() -> b` |
| signal `ProfilesChanged` | `()` |
| property `ProfileColours` | `as` |
