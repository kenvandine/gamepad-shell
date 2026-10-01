# 6. Bluetooth Controllers (Xbox & DS4)

Ubuntu Gamepad also works great with a wireless Xbox controller or a
PlayStation DualShock 4 (DS4) controller paired over Bluetooth — handy if
you'd rather play on a TV with your device docked, or just prefer a
full-size controller in hand.

## Pairing is mostly automatic

Once Bluetooth is turned on, Ubuntu Gamepad watches for supported
controllers in pairing mode and pairs them **automatically** — there's no
pairing menu you have to open first, and no PIN code to type.

1. Turn Bluetooth on if it isn't already: open the Quick Access Menu
   (**Guide + A**) and toggle **Bluetooth** on in the **Quick Settings**
   tab, or go to **Settings > Bluetooth**.

![the Quick Access Menu's Quick Settings tab with the Bluetooth toggle visible.](screenshots/27-qam-bluetooth-toggle.png)

> 🖼️ **Screenshot needed:** `screenshots/27-qam-bluetooth-toggle.png` — the
> Quick Access Menu's Quick Settings tab with the Bluetooth toggle visible.

2. Put your controller into pairing mode:
   - **Xbox Wireless Controller**: press and hold the small **Pair**
     button on the top edge (next to the USB port) until the Xbox button
     in the center starts flashing rapidly.
   - **DS4 (PlayStation 4 controller)**: press and hold **Share** and the
     **PS button** together until the light bar on the front flashes
     rapidly.

![a close-up of the Xbox controller's top edge showing the small Pair button.](screenshots/28-xbox-pair-button.png)

> 🖼️ **Screenshot needed:** `screenshots/28-xbox-pair-button.png` — a
> close-up of the Xbox controller's top edge showing the small Pair button.

![a DS4 controller with the Share and PS buttons highlighted/labeled, light bar flashing.](screenshots/29-ds4-pairing-mode.png)

> 🖼️ **Screenshot needed:** `screenshots/29-ds4-pairing-mode.png` — a DS4
> controller with the Share and PS buttons highlighted/labeled, light bar
> flashing.

3. Within a few seconds, your device finds the controller and pairs it —
   no extra confirmation needed. The controller's light stops flashing and
   stays lit once connected.

![the on-screen notification/toast confirming a controller has connected.](screenshots/30-controller-paired-toast.png)

> 🖼️ **Screenshot needed:** `screenshots/30-controller-paired-toast.png` —
> the on-screen notification/toast confirming a controller has connected.

## Managing paired controllers by hand

If you'd rather pick a specific controller by name, reconnect one that
didn't auto-pair, or remove one you no longer use:

1. Go to **Settings > Bluetooth**.
2. **Saved & Paired Devices** lists controllers you've connected before;
   **Discovered Devices** lists anything nearby that isn't paired yet.

![the Bluetooth settings page with at least one entry in each of "Saved & Paired Devices" and "Discovered Devices", showing their status labels (Connected / Paired / Available).](screenshots/31-bluetooth-settings-lists.png)

> 🖼️ **Screenshot needed:** `screenshots/31-bluetooth-settings-lists.png` —
> the Bluetooth settings page with at least one entry in each of "Saved &
> Paired Devices" and "Discovered Devices", showing their status labels
> (Connected / Paired / Available).

3. Highlight a discovered controller and select **Pair** to connect it, or
   highlight a saved one and select **Forget** to remove it.

Only one controller needs to be connected at a time for the shell itself,
but you can pair more than one — the most recently active one drives the
shell's menus.

## Button map — Xbox Wireless Controller

| Xbox button | Shell name | What it does |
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
| **≡ (Menu, right of right stick)** | Start | Summon the on-screen keyboard while playing |
| **⧉ (View, left of left stick)** | Select | Step the switcher from the Home screen; switch pages on the on-screen keyboard |
| **Xbox button** (center) | Guide | Tap: toggle Home. Hold: Task Switcher. See [Chapter 3](03-navigating-the-shell.md#the-guide-button) for the Guide + A / Guide + Y combos |

![a full photo of the Xbox controller with A/B/X/Y, LB/RB, LT/RT, View, Menu, and the Xbox button all labeled.](screenshots/32-xbox-controller-labeled.png)

> 🖼️ **Screenshot needed:** `screenshots/32-xbox-controller-labeled.png` —
> a full photo of the Xbox controller with A/B/X/Y, LB/RB, LT/RT, View,
> Menu, and the Xbox button all labeled.

## Button map — DS4 (PlayStation 4 controller)

The DS4's face buttons and center button use PlayStation naming and icons,
but map onto exactly the same shell actions as everywhere else in this
guide:

| DS4 button | Shell name | What it does |
| --- | --- | --- |
| Left stick | Left Stick | Move the highlight / analog navigation |
| D-pad | D-pad | Move the highlight (same as left stick) |
| **✕ (Cross)** | A | Confirm / launch / select |
| **○ (Circle)** | B | Back / cancel |
| **□ (Square)** | X | Close the highlighted app |
| **△ (Triangle)** | Y | Switch library view (tap) / pin app (hold) |
| **L1** | L1 | Step through rows or switcher entries |
| **R1** | R1 | Step through rows or switcher entries |
| **L2 / R2** | L2 / R2 | Analog triggers — used in-game; Shift / Enter on the on-screen keyboard |
| **OPTIONS** | Start | Summon the on-screen keyboard while playing |
| **SHARE** | Select | Step the switcher from the Home screen; switch pages on the on-screen keyboard |
| **PS button** (center) | Guide | Tap: toggle Home. Hold: Task Switcher. See [Chapter 3](03-navigating-the-shell.md#the-guide-button) for the Guide + A / Guide + Y combos |

The touchpad and light bar are DS4-specific extras that Ubuntu Gamepad
doesn't currently use — everything you need is on the buttons above.

![a full photo of the DS4 with Cross/Circle/Square/Triangle, L1/R1, L2/R2, Share, Options, and the PS button all labeled.](screenshots/33-ds4-controller-labeled.png)

> 🖼️ **Screenshot needed:** `screenshots/33-ds4-controller-labeled.png` —
> a full photo of the DS4 with Cross/Circle/Square/Triangle, L1/R1,
> L2/R2, Share, Options, and the PS button all labeled.

Next: **[Installing Games →](07-installing-games.md)**
