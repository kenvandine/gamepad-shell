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
> meanings above — and the **Guide + A** and **Start** shortcuts — are
> handled by touchscreen edge-swipes instead (see
> [Touchscreen edge swipes](#touchscreen-edge-swipes) below), which
> leaves those buttons free for games. The Guide button itself does just
> one thing there: a plain **tap** opens the **Ubuntu Store** directly,
> no **+ X** needed. See your device's own control chapter for details.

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
Guide button or **Start**, any time a game or app is running full-screen.
On the MSI Claw and Legion Go S these swipes are how you reach all four:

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

Whenever you need to type — a Steam login, a chat message, a game's
console — **swipe up from the bottom edge** of the screen while an app is
running to summon the on-screen keyboard. On a Bluetooth controller you
can press **Start** instead. (On the MSI Claw and Legion Go S, the
built-in **Start** button is left for games' own menus, so use the
swipe.) In the shell's own text fields — a Wi-Fi password, the Store's
search box — just press **A** on the field, or tap it.

It's a full PC keyboard: Esc, Tab, Ctrl, Alt, the arrow keys and F1–F12
are all there, so it works for games that expect a real keyboard, not
just for typing text.

![the on-screen keyboard open over a running game on the letters page, with the controller cursor on a key and the controller-button badges visible on Backspace, Space, Shift, Enter and the arrow keys.](screenshots/49-osk-keyboard.png)

> 🖼️ **Screenshot needed:** `screenshots/49-osk-keyboard.png` — the
> on-screen keyboard open over a running game (letters page), with a few
> letters typed and word suggestions showing in the bar above the keys.

When the keyboard opens, no key is highlighted. Your first D-pad (or
Left Stick) or **A** press shows the highlight in the middle of the
keys without typing anything.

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
| **Left stick press** | Caps Lock on/off |
| **Right stick press** | Switch keyboard language (when more than one is enabled) |

The keyboard has three pages, and **View** (or the **&123** / **ABC** /
**Fn** keys) steps between them:

- **Letters** — the everyday keyboard, laid out for your language.
- **&123** — every symbol one press away (no Shift needed), plus a number
  pad on the right: the page for passwords, codes, and addresses.
- **Fn** — F1–F12, Home/End/Page Up/Page Down/Insert/Delete, and one-press
  **Undo**, **Cut**, **Copy**, **Paste**, **Select all**, **Find**,
  **Save**, and **Alt+Tab**.

Push **Up** from the top row to reach the bar above the keys: word
suggestions as you type, the language switcher, and the hide button.
Holding **A** on a letter shows its accented versions in that same bar —
move to the one you want and press **A**, or **B** to cancel.

![the bar above the keys showing accented versions of "e" (é è ê ë ē ė ę) after holding A on the E key.](screenshots/50-osk-accents.png)

> 🖼️ **Screenshot needed:** `screenshots/50-osk-accents.png` — the
> accent choices for a letter (e.g. é è ê ë after holding **A** on **E**)
> showing in the bar above the keys, with the first one highlighted.

On a touchscreen, just tap the keys. Hold a letter for its accents, drag
along the space bar to move the text cursor, and — if you turn on **Swipe
typing** in **Settings > Keyboard** — slide across the letters to type a
whole word at once. If a swiped word comes out wrong, pick the right one
from the bar above the keys, or press Backspace once to remove the whole
word.

![a word being swiped across the letter keys, with the orange trail following the finger and alternative words in the bar above.](screenshots/51-osk-swipe.png)

> 🖼️ **Screenshot needed:** `screenshots/51-osk-swipe.png` — swipe typing
> in progress: a finger (or just the orange trail) mid-way across the
> letters, with the previous word's alternatives in the bar above.

**Ctrl**, **Alt** and **Shift** stay latched for just the next key after
one tap, so shortcuts like Ctrl+V work from the controller too — tap
**Ctrl** or **Alt** twice to lock it on until you tap it again.

If the keyboard covers the text box you're typing into, the **⇅** button
in that top bar moves it to the top of the screen (it remembers where you
put it).

### Keyboard languages and options

**Settings > Keyboard** is where you choose which keyboard layouts the
on-screen keyboard offers, and turn **Word suggestions** (on by
default) and **Swipe typing** (off by default) on or off. With more than
one language enabled, the language button at the left of the bar above
the keys (or a press of the right stick) switches between them. The page
also has a **Try It** box for testing everything out, and a list of every
controller button's job.

The layouts available are:

| Layout | Notes |
| --- | --- |
| **English (US)**, **English (UK)** | |
| **Deutsch**, **Deutsch (Schweiz)** | QWERTZ; the Swiss layout has no ß |
| **Français**, **Français (Belgique)** | AZERTY |
| **Français (Suisse)**, **Français (Canada)** | QWERTZ and QWERTY with French accents |
| **Español**, **Español (Latinoamérica)** | Both have Ñ; the Latin American layout moves ¿ ¡ and the accent keys |
| **Português (Brasil)**, **Português (Portugal)** | Brazilian ABNT2 with Ç, and the Portuguese layout |
| **Italiano**, **Svenska**, **Suomi** | |

Every layout has its own word-suggestion dictionary, so predictions match
the language you're typing in. Hold **A** on a letter to pick an accented
version of it on any layout. Changing the shell's language in
**Settings > Language** (see [below](#changing-the-language)) turns on and
switches to the matching layout for you; any other layouts you've enabled
stay enabled.

Nothing you type is ever learned or saved, and the shell's own password
fields never show suggestions.

![Settings > Keyboard, showing the Try It box, the Word suggestions and Swipe typing toggles, and the list of layouts with English (US) checked.](screenshots/52-settings-keyboard.png)

> 🖼️ **Screenshot needed:** `screenshots/52-settings-keyboard.png` — the
> Settings > Keyboard page (Try It box, Typing toggles, Layouts list).

## Changing the language

**Settings > Language** sets the language of the whole shell — menus,
Settings, the Quick Access Menu, the Store, and the on-screen keyboard's
key labels. It is also passed on to Steam, games, and apps started from
the shell, so games that support your language will pick it up.

The languages available are:

- **English (United States)**
- **English (United Kingdom)**
- **Deutsch** (German)
- **Español** (Spanish)
- **Français** (French)
- **Português (Brasil)** (Brazilian Portuguese)

Each is listed in its own language so you can always find yours, even if
the screen is currently in a language you don't read. **System Default**
at the top of the list goes back to whatever language the device was
installed with.

1. Open **Settings**, highlight **Language**, press **A**, then press
   **Right** to move into the page.
2. Highlight your language and press **A**. A check mark moves to it, and
   the on-screen keyboard switches to the matching layout.
3. Press **A** on **Restart Now**. The shell restarts in a second or two
   in the new language. Anything you had open keeps running, but open
   games and Steam stay in the old language until you quit and start them
   again (or restart the device).

If you'd rather not restart yet, just leave the page — the new language
is used the next time the device starts.

> ℹ️ Translations other than English are machine-generated drafts for now
> and may contain mistakes; they'll be reviewed by native speakers.

![Settings > Language, with Français checked and the Restart Now button highlighted.](screenshots/53-settings-language.png)

> 🖼️ **Screenshot needed:** `screenshots/53-settings-language.png` — the
> Settings > Language page with a non-default language checked and the
> **Restart Now** button visible.

## Settings

Open **Settings** from the gear icon in the top bar (see
[Chapter 1](01-first-boot-and-wifi.md#opening-settings)). Its categories
are listed down the left side — **LB** / **RB** jump between them from
anywhere in Settings. Anything you change is saved straight away and kept
across restarts:

| Tile | What's there |
| --- | --- |
| **About** | Device and OS info, plus live CPU/GPU/RAM usage |
| **Network** | Wi-Fi and Ethernet |
| **Bluetooth** | Pairing and managing Bluetooth controllers |
| **Display** | Resolution, refresh rate, and scale |
| **Audio** | Which output device sound plays through, plus a test tone |
| **Time** | Timezone and clock |
| **Language** | The language of the shell, and of games and apps started from it |
| **Keyboard** | On-screen keyboard layouts, word suggestions, and swipe typing |
| **Security** | Set, change, or remove the device PIN asked for on waking from sleep and at start-up — see [Your device PIN](01-first-boot-and-wifi.md#your-device-pin) |
| **Performance** | Power limit, GPU mode, and the Performance HUD |

![the Settings > Bluetooth page, showing "Saved & Paired Devices" and "Discovered Devices" sections (used again in (Chapter 6)(06-bluetooth-controllers.md)).](screenshots/20-settings-bluetooth.png)

## Hardware buttons

A couple of buttons live on the device itself rather than as part of the
controller layout:

- **Power button**: press once to sleep/wake, or press and hold to bring
  up a **Restart / Suspend / Power Off** menu. Once you've set a device
  PIN, the menu also has **Lock Device** at the top, which shows the lock
  screen right away.
- **Volume rocker**: raises/lowers the volume, with an on-screen level
  indicator.

![the power menu with Restart, Suspend, and Power Off options.](screenshots/21-power-menu.png)

Next, pick the chapter for your controller:

- **[MSI Claw Controls →](04-msi-claw-controls.md)**
- **[Legion Go S Controls →](05-legion-go-s-controls.md)**
- **[Bluetooth Controllers (Xbox & DS4) →](06-bluetooth-controllers.md)**
