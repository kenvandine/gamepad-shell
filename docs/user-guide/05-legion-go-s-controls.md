# 5. Legion Go S Controls

This chapter covers the built-in controller on the Lenovo Legion Go S.
Everything in [Chapter 3](03-navigating-the-shell.md) applies here — this
page just maps those buttons onto your device's actual layout.

*(For developers: this device's quirks - including its raw-HID auxiliary
button channel for the Legion-logo and Share buttons below - are defined
in
[`shell/profiles/legion-go-s.toml`](../../shell/profiles/legion-go-s.toml);
see [`docs/adding-device-support.md`](../adding-device-support.md) if
you're adding support for another controller.)*

![a full front-facing photo or product shot of the Legion Go S, annotated with labels/callout lines pointing to: left stick, right stick, D-pad, A/B/X/Y face buttons, LB/RB, LT/RT, the ≡ (Start) and ⧉ (Select/View) buttons, the Legion-logo Guide button, the unlabeled Share button next to it, and the volume rocker/power button.](screenshots/25-legion-gos-front-labeled.png)

> 🖼️ **Screenshot needed:** `screenshots/25-legion-gos-front-labeled.png` —
> a full front-facing photo or product shot of the Legion Go S, annotated
> with labels/callout lines pointing to: left stick, right stick, D-pad,
> A/B/X/Y face buttons, LB/RB, LT/RT, the ≡ (Start) and ⧉ (Select/View)
> buttons, the Legion-logo Guide button, the unlabeled Share button next
> to it, and the volume rocker/power button.

## Button map

Unlike most handhelds, the Legion Go S has two extra buttons flanking
the screen on *each* side, not one shared Guide button - four buttons
total in that top row:

| Legion Go S button | Shell name | What it does |
| --- | --- | --- |
| Left stick | Left Stick | Move the highlight / analog navigation |
| D-pad | D-pad | Move the highlight (same as left stick) |
| **A** | A | Confirm / launch / select |
| **B** | B | Back / cancel |
| **X** | X | Close the highlighted app |
| **Y** | Y | Switch library view (tap) / pin app (hold) |
| **LB** | L1 | Step through rows or switcher entries |
| **RB** | R1 | Step through rows or switcher entries |
| **LT / RT** | L2 / R2 | Analog triggers — used in-game; Shift / Enter on the on-screen keyboard |
| **≡ (bottom-right, "3 lines" icon)** | Start | Left to the game (usually its own pause menu). To open the on-screen keyboard, **swipe up from the bottom edge** of the screen instead |
| **⧉ (bottom-left, overlapping-squares icon)** | Select | Step the switcher from the Home screen; switch pages on the on-screen keyboard |
| **Legion-logo button (top-left)** | Guide | Opens the **Ubuntu Store** directly (tap) — see [Installing Games](08-installing-games.md). Home, the Task Switcher, and the Quick Access Menu are reached with touchscreen edge-swipes on this device instead — see [Touchscreen edge swipes](03-navigating-the-shell.md#touchscreen-edge-swipes) |
| **Unlabeled button (top-right, above ≡)** | Share | Not currently used by the shell on this device — open the Quick Access Menu by **swiping in from the right edge** of the screen |
| **Y1 (rear paddle, left grip)** | Y1 | Not yet assigned an action - visible in [Controller Test](07-troubleshooting.md#testing-your-buttons-sticks-and-triggers) |
| **Y2 (rear paddle, right grip)** | Y2 | Not yet assigned an action - visible in [Controller Test](07-troubleshooting.md#testing-your-buttons-sticks-and-triggers) |

> ⚠️ **Known issue:** on this device, a quick **Guide + A** press reliably
> **reboots it**. This is a hardware quirk in the controller's own
> firmware, not something Ubuntu Gamepad causes or can fix in software -
> see [Troubleshooting](07-troubleshooting.md#guide--a-reboots-my-legion-go-s).
> Open the Quick Access Menu by **swiping in from the right edge** of
> the screen instead - Ubuntu Gamepad itself doesn't use Guide + A on
> this device, so there's never a reason to press it.

![a close-up of the Legion Go S's top button row - the Legion-logo Guide button on the left, the unlabeled Share button on the right - so a new user can find both at a glance.](screenshots/26-legion-gos-guide-button.png)

> 🖼️ **Screenshot needed:** `screenshots/26-legion-gos-guide-button.png` —
> a close-up of the Legion Go S's top button row - the Legion-logo Guide
> button on the left, the unlabeled Share button on the right - so a new
> user can find both at a glance.

Next: **[Bluetooth Controllers (Xbox & DS4) →](06-bluetooth-controllers.md)**
