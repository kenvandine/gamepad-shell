# 1. First Boot & Connecting to Wi-Fi

## Powering on your device

Press and hold the **Power button** for about a second until the screen
lights up. The very first time, you may see **"Setting up your device…"**
for a minute or two while it finishes installing; then a short
**first-time setup** starts. There's no separate desktop to click
through.

Everything from here on can be done with the controller — you won't
need a mouse, keyboard, or touchscreen at any point in this guide. Use
the **D-pad** to move, **A** to select and **B** to go back a step. (A
touchscreen works too, if your device has one.)

## First-time setup

Setup runs only once. It walks you through these screens, in order:

1. **Welcome — choose your language.** Every language is listed in its
   own name. Pick yours and press **A**. If it isn't the language already
   on screen, the shell restarts in it (this takes a few seconds) and
   carries on from the next screen. Games and apps you start later use
   it too.

![the first setup screen, with every language listed in its own name.](screenshots/54-setup-language.png)

2. **Keyboard.** The on-screen keyboard starts with the layout for your
   language, already turned on. Turn on any other layouts you also type
   in, then select **Continue**. You can change these later in
   **Settings > Keyboard**.

![the Keyboard setup screen, with the current language's layout already turned on.](screenshots/61-setup-keyboard.png)

3. **Connect to Wi-Fi.** The same Wi-Fi list as in Settings: pick your
   network, type its password with the on-screen keyboard, and select
   **Continue** once you're connected. Select **Skip** to do it later
   (see [Connecting to Wi-Fi](#connecting-to-wi-fi) below). This screen
   is left out entirely if the device is already online — for example
   over a network cable.

![the Connect to Wi-Fi setup screen, the same Wi-Fi list as in Settings with Continue/Skip buttons around it.](screenshots/62-setup-wifi.png)

4. **Time Zone.** If the device connected to Wi-Fi above, its time zone
   is already guessed from your connection — double-check it's right, or
   type to filter the list and pick a different one, then select
   **Continue**.

> 🖼️ **Screenshot needed:** `screenshots/56-setup-timezone.png` — the
> Time Zone setup screen, showing the current-zone label and the
> filterable zone list.

5. **Protect this device.** Choose a 4–8 digit **PIN** using the number
   pad on screen, then enter it again to confirm. From then on the PIN
   is asked for whenever the screen wakes up — including from being idly
   blanked for a few minutes, not just a real suspend — or the device
   starts up. See [Your device PIN](#your-device-pin) below. Select
   **Skip** if you'd rather not use one.

![the PIN setup screen with its number pad.](screenshots/55-setup-pin.png)

6. **Quick Tour.** A few pages on the controls: moving around Home, the
   Guide button, touchscreen swipes, and installing games from the
   **Ubuntu Store**. Turn pages with **Next** (or **LB** / **RB**), or
   select **Skip Tour**. [Chapter 3](03-navigating-the-shell.md) and
   [Chapter 8](08-installing-games.md) cover the same ground in more
   detail.

![Quick Tour page 1: moving around Home.](screenshots/57-setup-tour-1.png)

![Quick Tour page 2: the Guide button.](screenshots/58-setup-tour-2.png)

![Quick Tour page 3: touchscreen swipes.](screenshots/59-setup-tour-3.png)

![Quick Tour page 4: installing games from the Ubuntu Store.](screenshots/60-setup-tour-4.png)

7. **You're All Set.** Select **Start Playing** to reach the Home screen.

If the device restarts or runs out of battery partway through, setup
picks up where it left off.

![the Home screen exactly as it appears right after first-time setup, before any apps have been installed.](screenshots/02-home-screen-first-boot.png)

## Your device PIN

If you set a PIN, a lock screen showing the time and a number pad appears
whenever the device goes to sleep, when the screen blanks itself after a
few idle minutes, and when it starts up. Enter your PIN
with the **D-pad** and **A** (or by tapping the numbers), then select
**OK** — press **X** to delete a digit. Nothing else, including the Guide button and touchscreen
swipes, works until the PIN is entered.

You get five tries. After that, each wrong PIN in a row makes the lock
screen wait before you can try again — 30 seconds at first, doubling each
time, up to an hour. Restarting the device doesn't reset the wait.

To lock the device yourself, for example before handing it to someone
else, open the power menu (the power icon in the status bar, or hold the
power button) and choose **Lock Device**. It only appears once a PIN is set.

To set, change or remove your PIN later, open **Settings > Security**
(changing or removing it asks for the current PIN first). Forgotten your
PIN? See [Troubleshooting](07-troubleshooting.md#i-forgot-my-device-pin).

> 🖼️ **Screenshot needed:** `screenshots/63-settings-security.png` — the
> Settings > Security page, showing the "A PIN is set" status and the
> Change/Remove PIN buttons.

## Opening Settings

1. Look at the top of the screen for the status bar (clock, battery,
   network icon).
2. Move the highlight to the **gear icon** in the top bar using the
   **D-pad** or **left stick**, and press **A** to select it.

![a close-up of the top status bar with the Settings gear icon highlighted/focused, so the reader can spot exactly what to aim for.](screenshots/03-top-bar-gear-icon.png)

This opens **Settings**. Its categories run down the left side of the
screen: **About**, **Network**, **Bluetooth**, **Display**, **Audio**,
**Time**, **Language**, **Keyboard**, **Security**, and **Performance**. Move up and down the list,
press **A** to open a category, then press **Right** to move into its
page (**B** takes you back out to the list). **LB** / **RB** jump straight
to the previous / next category from anywhere in Settings.

![the full Settings screen, with all ten categories in the list down the left side and the About page open beside it.](screenshots/04-settings-home.png)

> 🖼️ **Screenshot needed:** `screenshots/04-settings-home.png` — re-shoot
> so the category list includes the new **Language**, **Keyboard** and
> **Security** entries (between Time and Performance); the current image
> predates them.

> 💡 **Want another language?** You chose one during first-time setup;
> to change it, see
> [Changing the language](03-navigating-the-shell.md#changing-the-language)
> — it's a good idea to do it before signing into Steam, so Steam starts
> in your language too.

## Connecting to Wi-Fi

If you skipped Wi-Fi during first-time setup, or want to join another
network later, it's in Settings:

1. From Settings, highlight **Network** in the list and press **A**, then
   press **Right** to move into the page.
2. On the Network page, make sure you're on the **Wi-Fi** section (it's
   the default). You'll see a list of nearby networks.

![the Network settings page showing a scanned list of nearby Wi-Fi networks.](screenshots/05-network-wifi-list.png)

3. Highlight your home network's name (SSID) and press **A**.
4. If the network is password-protected, a password entry screen appears
   with a text field already focused.

![the "Password for (network name)" screen, with the on-screen keyboard visible and the password field focused.](screenshots/06-wifi-password-entry.png)

> 🖼️ **Screenshot needed:** `screenshots/06-wifi-password-entry.png` — the
> on-screen keyboard has been redesigned (full keyboard with Esc/Tab/Ctrl,
> controller-button badges on the keys); the current image shows the old
> one.

5. Press **A** on the password field (or tap it) to bring up the
   **on-screen keyboard**. Use the D-pad or left stick to move between
   keys and press **A** to "type" each one. The buttons for the most
   common keys are printed right on those keys:
   - **LT** (L2) is Shift — capital letters and the symbols above the
     number keys. Press it twice quickly for Caps Lock.
   - **X** is Backspace (hold it to keep deleting), and **Y** is Space.
   - **View** switches to the symbols page (**&123**), where every symbol
     is one press away — handy for passwords.
   - Hold **A** on a letter for accented versions of it (é, ñ, ü…).
   - Or just tap the keys on the touchscreen.
   - There's a small eye icon next to the password field — select it to
     reveal the characters you've typed, so you can double-check them
     before connecting.
6. Once the password looks right, press **RT** (Enter) to connect — or
   press **B** to close the keyboard, highlight **Connect**, and press
   **A**.

7. Once connected, the network will show a **Connected** label in the
   list, and a Wi-Fi signal icon appears in the top status bar.

![the Network page showing the joined network labeled "Connected", plus a close-up of the Wi-Fi icon now visible in the top bar.](screenshots/08-wifi-connected.png)

**To switch networks later:** selecting a network you're already connected
to will disconnect and forget it — useful if you typed the wrong password
or want to join a different network instead.

**To leave this page:** press **B** to go back to Settings, and **B**
again to return to the Home screen.

Next: **[Signing into Steam →](02-signing-into-steam.md)**
