# 4. MSI Claw Controls

This chapter covers the built-in controller on the MSI Claw. Everything in
[Chapter 3](03-navigating-the-shell.md) applies here — this page just maps
those buttons onto your device's actual layout.

*(For developers: this device's quirks - the X/Y swap and the Guide
button's raw-code remap - are defined in
[`shell/profiles/msi-claw.toml`](../../shell/profiles/msi-claw.toml); see
[`docs/adding-device-support.md`](../adding-device-support.md) if you're
adding support for another controller.)*

![a full front-facing photo or product shot of the MSI Claw, annotated with labels/callout lines pointing to: left stick, right stick, D-pad, A/B/X/Y face buttons, LB/RB, LT/RT, the ≡ (Start/Menu) and ⧉ (Select/View) buttons, the center Guide button, and the volume rocker/power button.](screenshots/22-msi-claw-front-labeled.png)

> 🖼️ **Screenshot needed:** `screenshots/22-msi-claw-front-labeled.png` — a
> full front-facing photo or product shot of the MSI Claw, annotated with
> labels/callout lines pointing to: left stick, right stick, D-pad, A/B/X/Y
> face buttons, LB/RB, LT/RT, the ≡ (Start/Menu) and ⧉ (Select/View)
> buttons, the center Guide button, and the volume rocker/power button.

## Button map

| Claw button | Shell name | What it does |
| --- | --- | --- |
| Left stick | Left Stick | Move the highlight / analog navigation |
| D-pad | D-pad | Move the highlight (same as left stick) |
| **A** | A | Confirm / launch / select |
| **B** | B | Back / cancel |
| **X** | X | Close the highlighted app |
| **Y** | Y | Switch library view (tap) / pin app (hold) |
| **LB** | L1 | Step through rows or switcher entries |
| **RB** | R1 | Step through rows or switcher entries |
| **LT / RT** | L2 / R2 | Analog triggers — used in-game; Shift / Enter on the on-screen keyboard; see also the reset chord below |
| **≡ (menu icon, right of right stick)** | Start | Left to the game (usually its own pause menu). To open the on-screen keyboard, **swipe up from the bottom edge** of the screen instead |
| **⧉ (overlapping-squares icon, left of left stick)** | Select | Step the switcher from the Home screen; switch pages on the on-screen keyboard |
| **Center branded button** | Guide | Opens the **Ubuntu Store** directly (tap) — see [Installing Games](08-installing-games.md). Home, the Task Switcher, and the Quick Access Menu are reached with touchscreen edge-swipes on this device instead — see [Touchscreen edge swipes](03-navigating-the-shell.md#touchscreen-edge-swipes) |

![a close-up of the MSI Claw's center Guide button so a new user can find it at a glance.](screenshots/23-msi-claw-guide-button.png)

> 🖼️ **Screenshot needed:** `screenshots/23-msi-claw-guide-button.png` — a
> close-up of the MSI Claw's center Guide button so a new user can find it
> at a glance.

Everything above matches the universal control table in
[Chapter 3](03-navigating-the-shell.md) — nothing on the Claw is
relabeled or reversed from the standard layout, even though the Claw's
hardware reports some of these differently under the hood. You don't need
to think about that; Ubuntu Gamepad corrects it for you automatically.

## If the D-pad stops responding

Handheld controllers occasionally need a nudge back into the right input
mode after a firmware update or a cold boot. If the D-pad or face buttons
stop responding to input on your Claw:

1. Hold **LB + RB + LT + RT** together for a full **20 seconds**. A
   confirmation appears on screen once the reset has been requested.

![the on-screen confirmation/toast shown once the 20-second hold completes.](screenshots/24-msi-claw-reset-confirmation.png)

> 🖼️ **Screenshot needed:** `screenshots/24-msi-claw-reset-confirmation.png`
> — the on-screen confirmation/toast shown once the 20-second hold
> completes.

2. Restart the device once the confirmation appears.

This is a rare, one-time fix — most people will never need it. See
[Troubleshooting](07-troubleshooting.md) if the issue continues after a
restart.

Next: **[Bluetooth Controllers (Xbox & DS4) →](06-bluetooth-controllers.md)**
