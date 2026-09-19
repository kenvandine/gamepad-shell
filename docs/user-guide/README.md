# Ubuntu Gamepad — Getting Started Guide

Welcome to your new handheld! This guide walks you through setting up your
device for the first time, connecting to Wi-Fi, signing into Steam, and
learning the controls — whether you're using the handheld's built-in
controller or a Bluetooth controller you've paired to it.

No mouse or keyboard needed — everything here can be done with the
controller in your hands.

## What's in this guide

0. **[Installing from USB](00-installing-from-usb.md)** — flash a new
   device from a USB installer stick before its first boot. Skip this if
   your device already came with Ubuntu Gamepad installed.
1. **[First Boot & Connecting to Wi-Fi](01-first-boot-and-wifi.md)** —
   power on your device for the first time and get it online.
2. **[Signing into Steam](02-signing-into-steam.md)** — log into your Steam
   account and land in Big Picture mode, ready to play.
3. **[Finding Your Way Around](03-navigating-the-shell.md)** — the Home
   screen, the App Library, the Task Switcher, the Quick Access Menu, and
   Settings.
4. **[MSI Claw Controls](04-msi-claw-controls.md)** — button layout for the
   MSI Claw's built-in controller.
5. **[Legion Go S Controls](05-legion-go-s-controls.md)** — button layout
   for the Legion Go S's built-in controller.
6. **[Bluetooth Controllers (Xbox & DS4)](06-bluetooth-controllers.md)** —
   pairing an Xbox Wireless Controller or a PS4 DualShock 4 over
   Bluetooth, and how their buttons map to the shell.
7. **[Troubleshooting](07-troubleshooting.md)** — quick fixes for the most
   common first-day hiccups, plus **Controller Test** for verifying every
   button, stick, and trigger works as expected.
8. **[Installing Games](08-installing-games.md)** — browsing, searching,
   and installing games from the curated **Ubuntu Store**, and pinning
   them to your library.

Every page in this guide is meant to work equally well printed out, read on
a phone, or read on a second monitor while you set the device up next to
you.

## Building a PDF

`render-docs` renders any number of these chapters into a single PDF:

```sh
./render-docs --out user-guide.pdf 00-installing-from-usb.md 01-first-boot-and-wifi.md
```

Run with no file arguments to render every numbered chapter (00-08) in
order into `user-guide.pdf`. It needs Chrome/Chromium on `$PATH` (used
headless for the Markdown→PDF step) and sets up its own Python venv
on first run. See `./render-docs --help` for options.

---

### Notes

Some screenshots in this guide are placeholders. Look for a line like this:

> 🖼️ **Screenshot needed:** *description of exactly what to capture*

Each placeholder image tag points at a file under `screenshots/` — drop
your real screenshot in with the exact same filename and it will show up
in place automatically. See **[screenshots/MANIFEST.md](screenshots/MANIFEST.md)**
for the full shot list in one place, including suggested device state and
resolution for each one.
