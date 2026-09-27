# 3. Finding Your Way Around

This chapter covers the parts of Ubuntu Gamepad that work the same way no
matter which controller you're holding — the built-in one, or a Bluetooth
controller you've paired later. Button names below (**A**, **B**, **X**,
**Y**, **Guide**, **Start**, **Select**) refer to the standard Xbox-style
layout; the device-specific chapters show exactly where each one lives on
your particular controller.

## The Home screen

Home is your app library. Use the **D-pad** or **left stick** to move
between tiles, and **A** to launch the highlighted app or jump to it if
it's already running.

![the full Home screen with a handful of app tiles and the top status bar visible, annotated (if possible) with labels pointing at the clock, battery, Wi-Fi icon, and gear icon.](screenshots/15-home-overview.png)

| Button | Action |
| --- | --- |
| **D-pad / Left Stick** | Move the highlight around the grid |
| **A** | Launch the highlighted app, or switch to it if already running |
| **B** | Go back / dismiss the current screen |
| **X** | Close the highlighted app |
| **Y** (tap) | Switch between your curated library and *all* installed apps |
| **Y** (hold) | While browsing "all apps": pin/unpin the highlighted app to your library |
| **LB / RB** | Jump between rows quickly |

![the Home screen after pressing **Y** to reveal the full list of installed apps (not just the curated library).](screenshots/16-home-all-apps.png)

## The Guide button

The **Guide button** is the branded button in the middle of the
controller (see your device's own chapter for what it looks like and
where it sits). It's the one button that always does something useful,
everywhere:

| Press | Action |
| --- | --- |
| **Tap** | Toggle the Home screen open/closed over whatever's running |
| **Hold** (about a third of a second) | Open the **Task Switcher** |
| **Guide + A** | Open the **Quick Access Menu** |
| **Guide + Y** | Show/hide the **Performance HUD** |
| **Guide + Select** (held) | Open **Controller Test** — see [Troubleshooting](07-troubleshooting.md#testing-your-buttons-sticks-and-triggers) |
| **Guide + X** | Open the **Ubuntu Store** — see below |

> On the MSI Claw and Legion Go S, the Guide button's tap and hold
> meanings above are handled by touchscreen edge-swipes instead (see
> [Touchscreen edge swipes](#touchscreen-edge-swipes) below), which
> leaves the Guide button itself free to do just one thing: a plain
> **tap** opens the **Ubuntu Store** directly, no **+ X** needed. See
> your device's own control chapter for details.

While Steam or a game is running, a plain **tap** of the Guide button is
left for Steam's own quick-access menu instead — use a **hold** to reach
the Ubuntu Gamepad switcher no matter what's currently running. If your
device has a touchscreen, edge swipes reach the same three destinations
without touching the Guide button at all — see
[Touchscreen edge swipes](#touchscreen-edge-swipes) below.

## The Task Switcher

Holding **Guide** opens a strip of your recently-used apps and games, most
recent first.

![the task switcher overlay with two or three recent apps shown.](screenshots/17-task-switcher.png)

- **LB / RB** step left/right through the list.
- Release **Guide** to jump straight to whichever app is highlighted.
- **B** cancels and returns you to whatever you were doing.

## The Quick Access Menu

**Guide + A** opens a slide-in panel over your game — dimmed but still
visible behind it — for the things worth adjusting without quitting:

![the Quick Access Menu open over a running game, showing its tabs.](screenshots/18-quick-access-menu.png)

It has three tabs:

- **Quick Settings** — screen brightness, volume and audio output, Wi-Fi
  and Bluetooth on/off, Airplane Mode.
- **Performance** — power/TDP limit, GPU mode, and the Performance HUD's
  detail level and screen corner.
- **System** — at-a-glance device status.

Press **B**, or **Guide + A** again, to close it and return to your game.

## The Ubuntu Store

**Guide + X** opens the **Ubuntu Store** — a curated list of games that
have been tested and verified to work well on your device. On the MSI
Claw and Legion Go S, a plain **tap** of the Guide button opens it
instead (no **+ X** needed — see the note above). See
[Installing Games](08-installing-games.md) for the full walkthrough:
browsing, searching, installing, and pinning a game to your Home library.

## Touchscreen edge swipes

If your device has a touchscreen, you can reach Home, the Task Switcher, the
Quick Access Menu, and the on-screen keyboard with a swipe instead of the
Guide button or **Start**, any time a game or app is running full-screen:

| Gesture | Action |
| --- | --- |
| Swipe in from the **left edge** | Open the Task Switcher |
| Swipe in from the **right edge** | Open the Quick Access Menu |
| Swipe down from the **top edge** | Show the Home screen |
| Swipe up from the **bottom edge** | Open the on-screen keyboard |

These work exactly like their Guide-button (or **Start**) equivalents above
— they're just a second way to reach the same destinations, handy since a
game running full-screen can occasionally end up fighting the controller
for the Guide button. They only respond while a game or app owns the
screen; inside the launcher or Settings, use the controller or D-pad as
usual.

As soon as your finger touches down inside an edge, a small on-screen guide
appears so you can see exactly what's being detected: a ring follows your
fingertip, and a line grows from where you first touched down out to the
point your finger needs to reach — brighter along the part you've already
covered, dimmer for what's left — so you always know which direction to
keep going and how much farther.

![a game running full-screen mid-swipe from the left edge, showing the touch ring following the fingertip and the direction/distance guide line running from the start point toward the target.](screenshots/48-edge-gesture-guide.png)

On the **left and right edges** specifically, the swipe doesn't need to be
perfectly horizontal: a thumb swiping in from the side bezel while that
same hand still grips the device naturally curves toward the bottom of the
screen rather than travelling dead level, and the gesture is tuned to
expect that.

## The Performance HUD

**Guide + Y** raises a small corner overlay showing live frame rate while
you play — handy for checking whether a game is running smoothly. Press
**Guide + Y** again to dismiss it. Its position and level of detail can be
changed from the Quick Access Menu's Performance tab or from
**Settings > Performance**.

![a game running with the corner Performance HUD visible.](screenshots/19-performance-hud.png)

> 🖼️ **Screenshot needed:** `screenshots/19-performance-hud.png` — a game
> running with the corner Performance HUD visible.

## The on-screen keyboard

Whenever you need to type — a Wi-Fi password, a Steam login, a search box
— press **Start** while an app is running (or swipe up from the bottom
edge) to summon the on-screen keyboard. It's a full PC keyboard: Esc, Tab,
Ctrl, Alt, the arrow keys and F1–F12 are all there, so it works for games
that expect a real keyboard, not just for typing text.

The buttons that do the most common things are printed on the keys
themselves, so you don't need to memorize this table:

| Button | Action (on-screen keyboard) |
| --- | --- |
| **D-pad / Left Stick** | Move between keys (hold to keep moving) |
| **A** | Type the highlighted key — **hold** it on a letter for accents (é, ñ, ü…) |
| **B** | Close the keyboard |
| **X** | Backspace (hold to keep deleting) |
| **Y** | Space |
| **LB / RB** | Move the text cursor left / right |
| **LT** | Shift — press twice quickly for Caps Lock |
| **RT** | Enter |
| **View** | Switch between letters, symbols (**&123**) and F-keys (**Fn**) |
| **Right stick press** | Switch keyboard language (when more than one is enabled) |

Push **Up** from the top row to reach the bar above the keys: word
suggestions as you type, the language switcher, and the hide button.

On a touchscreen, just tap the keys. Hold a letter for its accents, drag
along the space bar to move the text cursor, and — if you turn on **Swipe
typing** in **Settings > Keyboard** — slide across the letters to type a
whole word at once. **Ctrl** and **Alt** stay latched for the next key
after one tap (tap again to lock them on), so shortcuts like Ctrl+V work
from the controller too; the **Fn** page also has one-press Copy, Paste,
Undo and friends.

If the keyboard covers the text box you're typing into, the **⇅** button
in that top bar moves it to the top of the screen.

## Settings

Open **Settings** from the gear icon in the top bar (see
[Chapter 1](01-first-boot-and-wifi.md#opening-settings)). It's organized
as tiles rather than a menu list:

| Tile | What's there |
| --- | --- |
| **About** | Device and OS info, plus live CPU/GPU/RAM usage |
| **Network** | Wi-Fi and Ethernet |
| **Bluetooth** | Pairing and managing Bluetooth controllers |
| **Display** | Resolution, refresh rate, and scale |
| **Time** | Timezone and clock |
| **Keyboard** | On-screen keyboard languages, word suggestions, and swipe typing |
| **Performance** | Power limit, GPU mode, and the Performance HUD |

![the Settings > Bluetooth page, showing "Saved & Paired Devices" and "Discovered Devices" sections (used again in (Chapter 6)(06-bluetooth-controllers.md)).](screenshots/20-settings-bluetooth.png)

## Hardware buttons

A couple of buttons live on the device itself rather than as part of the
controller layout:

- **Power button**: press once to sleep/wake, or press and hold to bring
  up a **Restart / Suspend / Power Off** menu.
- **Volume rocker**: raises/lowers the volume, with an on-screen level
  indicator.

![the power menu with Restart, Suspend, and Power Off options.](screenshots/21-power-menu.png)

Next, pick the chapter for your controller:

- **[MSI Claw Controls →](04-msi-claw-controls.md)**
- **[Legion Go S Controls →](05-legion-go-s-controls.md)**
- **[Bluetooth Controllers (Xbox & DS4) →](06-bluetooth-controllers.md)**
