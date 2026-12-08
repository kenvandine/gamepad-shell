# 8. Troubleshooting

A few quick fixes for the most common things a new user runs into.

## Wi-Fi won't connect

- Double-check the password using the eye/reveal icon next to the
  password field before hitting **Connect**.
- Make sure you're highlighting your own network's name and not a similar
  one nearby (e.g. a neighbor's network with almost the same name).
- Try selecting the network again — if you're already listed as
  "Connected" but have no internet, select it once to forget it, then
  reconnect with the password again.

## Steam won't let me sign in

- Make sure Wi-Fi is connected first — check for the Wi-Fi icon in the
  top bar.
- If Steam Guard asks for a code and none has arrived, check your email's
  spam folder, or open the Steam Mobile app on your phone if you have one
  set up.

## My built-in controller's D-pad or buttons stopped working (MSI Claw)

This is a known, rare hiccup on the MSI Claw after a firmware update or a
cold boot. Hold **LB + RB + LT + RT** together for a full 20 seconds, wait
for the on-screen confirmation, then restart the device. See
[Chapter 4](04-msi-claw-controls.md#if-the-d-pad-stops-responding) for the
full steps. If the problem continues after a restart, a full power-off
(hold the power button until the device turns off completely, not just a
restart) followed by powering back on can help.

## My Bluetooth controller won't pair

- Make sure Bluetooth is turned on: open the Quick Access Menu
  (**Guide + A**, or swipe in from the right edge of the screen on the
  MSI Claw and Legion Go S) and check the Bluetooth toggle.
- Re-enter pairing mode on the controller — most controllers time out of
  pairing mode after a minute or so if nothing connects.
- If the controller previously paired with another device (a PC, a
  console), forget it there first — some controllers only remember one
  paired device at a time and won't advertise for a new one otherwise.
- If it shows up under **Discovered Devices** in **Settings > Bluetooth**
  but won't connect, highlight it and select **Pair** manually.

## My Bluetooth controller connects but won't reconnect after sleep

- Wake the device fully (press a button on the controller, not just the
  device's power button) — most Bluetooth controllers need a button press
  to reconnect after the device wakes from sleep.
- If it still won't reconnect, forget and re-pair it once from
  **Settings > Bluetooth**.

## The screen looks stretched, blurry, or the wrong size

Open **Settings > Display** and choose one of the pre-configured
resolution/refresh rate options for your device rather than a custom one.

![the Settings > Display page, showing the list of pre-configured resolution/refresh rate options.](screenshots/64-settings-display.png)

## Testing your buttons, sticks, and triggers

Hold **Guide + Select** together to open **Controller Test** — a live
diagnostic view that shows exactly what the shell sees for every button,
D-pad direction, stick, and trigger, so you can confirm your controller
is working correctly (or spot exactly which control isn't).

![the Controller Test view open, showing per-button tiles, both sticks' live position, trigger fill-bars, a coverage checklist on the right, and a scrolling raw event log below it.](screenshots/41-controller-test.png)

While it's open, the shell's usual navigation is completely paused —
nothing you press here opens Home, the Quick Access Menu, or anything
else, so you can test freely without it doing something unexpected in
the background. Every control you press lights up on screen and gets
checked off the **coverage checklist** on the right; hold **Select**
alone for about a second to reset the checklist and start over. Hold
**Guide + Select** again to close it and return to normal use.

## Guide + A reboots my Legion Go S

This is a known hardware quirk on some Legion Go S units, not a software
bug: a quick **Guide + A** press reliably restarts the whole device.
Ubuntu Gamepad doesn't use **Guide + A** on this device at all, so just
avoid it — open the Quick Access Menu by **swiping in from the right
edge** of the screen instead. See
[Touchscreen edge swipes](03-navigating-the-shell.md#touchscreen-edge-swipes).

## The sticks do nothing or drift (ONEXPLAYER 3)

If the buttons work in **Controller Test** but both sticks sit at zero or
drift badly, the controller's own firmware needs its stick calibration
run. It takes about a minute and doesn't need Windows or OneXConsole:

1. Hold **Start + Select (Back)** together for about 5 seconds, until the
   controller lighting flashes or turns off. This starts calibration mode.
2. Rotate both thumbsticks all the way around their outer edges **3 full
   times**.
3. Fully press and quickly release both triggers **3 times**.
4. Press **Y** to save and leave calibration mode.

The lighting turns steady again, and the sticks now move smoothly in
**Controller Test** (hold **Guide + Select** to open it).

## The on-screen keyboard won't open

- Over a game or app, **swipe up from the bottom edge** of the screen. On
  the MSI Claw and Legion Go S the built-in **Start** button doesn't open
  it (games use that button for their own menus); on a Bluetooth
  controller, **Start** works too.
- In Settings or the Store, highlight the text field and press **A**, or
  tap the field.
- Edge swipes only respond while a game or app is on screen, not while
  the launcher or Settings is showing.

## The keyboard covers what I'm typing into

Press the **⇅** button in the bar above the keys (push **Up** from the top
row to reach it) to move the keyboard to the top of the screen. Press it
again to move it back.

## Swipe typing doesn't do anything

- Turn it on first: **Settings > Keyboard > Swipe typing** (it's off by
  default).
- Swipe on the letters page — it's not available on the **&123** / **Fn**
  pages, while **Ctrl** or **Alt** is latched, in password fields, or in
  search boxes.
- Start on the first letter of the word and lift on the last; a short
  slide within one key still counts as a tap.

## The screen is in a language I can't read

Open **Settings** (the gear icon in the top bar), then move down the
category list to the **Language** category — it's the one directly above
the keyboard icon, and just below the clock icon. Every language in its list is written in that language
(**English (United States)**, **Deutsch**, **Español**, …), so pick
yours, press **A**, and then press **A** on the highlighted button that
appears at the top of the page to restart. See
[Changing the language](03-navigating-the-shell.md#changing-the-language).

## A game or Steam is still in the old language

Games and Steam pick up the language when they start. After changing it
in **Settings > Language**, quit the game (or Steam) completely and start
it again — or restart the device. Some games have their own language
setting (or, for Steam games, a per-game **Properties > Language** option)
that overrides the system language.

## I forgot my device PIN

The PIN can be removed from a terminal on the device — over SSH from
another computer, logged in as the device's own user:

```sh
sudo gamepad-shell.reset-pin
```

(On a non-snap install run `sudo /usr/libexec/gamepadd --reset-pin`.)
This also clears any wait
from wrong guesses. Then enter any four digits on the lock screen and
select **OK** — with no PIN set, it unlocks. Set a new PIN in
**Settings > Security** if you want one.

The same steps fix a lock screen that says the saved PIN is damaged.

If you can't reach the device over SSH, the only other way back in is
reinstalling it.

## A setting won't stay changed

Settings are saved the moment you change them and kept across restarts.
If one keeps reverting — or you'd like to put every shell setting back to
its default — delete the settings file and restart. Over SSH:

```sh
rm ~/snap/gamepad-shell/common/.local/state/gamepad-shell/settings.ini
```

(On a non-snap install the file is `~/.local/state/gamepad-shell/settings.ini`.)
This resets things like the HUD position, clock format, language, and keyboard
layouts; your Wi-Fi networks, paired controllers, installed games and
device PIN are stored elsewhere and aren't affected.

## Nothing here fixed it

Press and hold the **Power button** to bring up **Restart**, and try a
full restart — it resolves most one-off glitches. If a problem comes back
after a restart, note exactly what you were doing when it happened (which
app, which button, which screen) before reaching out for support, as that
detail makes it much faster to track down.

---

**[← Back to the guide index](README.md)**
