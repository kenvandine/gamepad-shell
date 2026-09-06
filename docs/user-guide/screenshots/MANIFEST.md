# Screenshot Shot List

Drop each image into this `screenshots/` folder using the **exact
filename** below and it will appear automatically in the guide — no need
to edit any of the `.md` files. PNG is assumed; if you use a different
format, update the extension in the corresponding guide page too.

Suggested capture resolution: whatever the device's native screen
resolution is (e.g. 1920x1200 on the Legion Go S) for the shell UI shots;
regular photos are fine for the hardware/button close-ups.

| # | Filename | Used in | What to capture |
| - | --- | --- | --- |
| 1 | `01-boot-logo.png` | Ch. 1 | Boot/splash screen (Ubuntu logo) at power-on |
| 2 | `02-home-screen-first-boot.png` | Ch. 1 | Home screen immediately after first boot, before Wi-Fi/apps are set up |
| 3 | `03-top-bar-gear-icon.png` | Ch. 1 | Close-up of the top status bar with the Settings gear icon focused/highlighted |
| 4 | `04-settings-home.png` | Ch. 1 | Full Settings screen with all six category tiles |
| 5 | `05-network-wifi-list.png` | Ch. 1 | Network settings page with a scanned list of nearby Wi-Fi networks |
| 6 | `06-wifi-password-entry.png` | Ch. 1 | "Password for [network]" screen with on-screen keyboard visible |
| 7 | `07-wifi-connecting.png` | Ch. 1 | "Connecting…" status message |
| 8 | `08-wifi-connected.png` | Ch. 1 | Network page showing "Connected" label + Wi-Fi icon in top bar |
| 9 | `09-home-steam-tile.png` | Ch. 2 | Home screen app grid with the Steam tile highlighted |
| 10 | `10-steam-launching.png` | Ch. 2 | Steam splash/loading screen on first launch |
| 11 | `11-steam-signin-screen.png` | Ch. 2 | Steam Big Picture sign-in screen, username field focused |
| 12 | `12-steam-onscreen-keyboard.png` | Ch. 2 | On-screen keyboard open over a Steam text field |
| 13 | `13-steam-guard-code.png` | Ch. 2 | Steam Guard verification code entry screen |
| 14 | `14-steam-bigpicture-library.png` | Ch. 2 | Steam Big Picture library/home screen after signing in |
| 15 | `15-home-overview.png` | Ch. 3 | Full Home screen with app tiles + top bar (clock/battery/Wi-Fi/gear), annotated if possible |
| 16 | `16-home-all-apps.png` | Ch. 3 | Home screen after pressing Y to show all installed apps |
| 17 | `17-task-switcher.png` | Ch. 3 | Task switcher overlay with 2-3 recent apps |
| 18 | `18-quick-access-menu.png` | Ch. 3 | Quick Access Menu open over a running game, tabs visible |
| 19 | `19-performance-hud.png` | Ch. 3 | Game running with the corner Performance HUD visible |
| 20 | `20-settings-bluetooth.png` | Ch. 3 | Settings > Bluetooth page (Saved & Paired / Discovered sections) |
| 21 | `21-power-menu.png` | Ch. 3 | Power menu: Restart / Suspend / Power Off |
| 22 | `22-msi-claw-front-labeled.png` | Ch. 4 | Full front shot of MSI Claw, annotated with every button callout |
| 23 | `23-msi-claw-guide-button.png` | Ch. 4 | Close-up of the MSI Claw's center Guide button |
| 24 | `24-msi-claw-reset-confirmation.png` | Ch. 4 | On-screen confirmation after the 20-second LB+RB+LT+RT hold |
| 25 | `25-legion-gos-front-labeled.png` | Ch. 5 | Full front shot of Legion Go S, annotated with every button callout |
| 26 | `26-legion-gos-guide-button.png` | Ch. 5 | Close-up of the Legion Go S's center Guide button |
| 27 | `27-qam-bluetooth-toggle.png` | Ch. 6 | Quick Access Menu Quick Settings tab with Bluetooth toggle visible |
| 28 | `28-xbox-pair-button.png` | Ch. 6 | Close-up of Xbox controller's top-edge Pair button |
| 29 | `29-ds4-pairing-mode.png` | Ch. 6 | DS4 with Share + PS buttons labeled, light bar flashing |
| 30 | `30-controller-paired-toast.png` | Ch. 6 | On-screen notification confirming a controller connected |
| 31 | `31-bluetooth-settings-lists.png` | Ch. 6 | Bluetooth settings page with entries in both Saved/Paired and Discovered lists |
| 32 | `32-xbox-controller-labeled.svg` | Ch. 6 | ✅ **Done** — see [Credits](#credits) |
| 33 | `33-ds4-controller-labeled.svg` | Ch. 6 | ✅ **Done** — see [Credits](#credits) |

## Credits

Two images (32, 33) are already filled in, built from openly-licensed
Wikimedia Commons source material rather than photographed on our own
hardware — the other 31 are still placeholders for you to shoot on-device
or on your own controllers.

- **`32-xbox-controller-labeled.svg`** — button callouts added over
  "Xbox One Controller, Phantom Black" by Luzankia
  ([source](https://commons.wikimedia.org/wiki/File:Xbox_One_Controller,_Phantom_Black.jpg)),
  licensed CC BY-SA 4.0. Because the source is share-alike, this derived
  file is released under the same
  [CC BY-SA 4.0](https://creativecommons.org/licenses/by-sa/4.0/) license
  — if you replace it with your own photo, this requirement no longer
  applies.
- **`33-ds4-controller-labeled.svg`** — button callouts added over
  "Dualshock 4 plain Layout" by Tokyoship
  ([source](https://commons.wikimedia.org/wiki/File:Dualshock_4_Layout.svg)),
  licensed [CC BY 3.0](https://creativecommons.org/licenses/by/3.0/).

If either is ever replaced with an original photo, drop the corresponding
attribution note from the guide page too.

## Tips for consistent-looking shots

- Keep the same device/theme (dark Yaru) across all shell UI screenshots.
- For hardware photos (22, 23, 25, 26, 28, 29, 32, 33), even, diffuse
  lighting with no glare on the buttons will make callout labels much
  easier to read once annotated.
- The shell screenshots can be captured on-device with `gp-shot` (see the
  main [README.md](../../README.md#screenshots--screen-recording)):
  ```bash
  ssh player@handheld 'gp-shot shot.png'
  scp player@handheld:shot.png .
  ```
