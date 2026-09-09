# 0. Installing from USB

If your device already came with Ubuntu Gamepad installed, skip ahead to
**[First Boot & Connecting to Wi-Fi →](01-first-boot-and-wifi.md)**.

This chapter is for flashing a brand-new device (or re-flashing one) from
a USB installer stick before it has ever run Ubuntu Gamepad.

> **You'll need a USB keyboard for this chapter.** Unlike the rest of this
> guide, the installer is a plain text-mode screen — it runs before Ubuntu
> Gamepad itself is on the device, so there's no controller support yet.
> Once the install finishes and the device reboots into Ubuntu Gamepad,
> you can put the keyboard away.

> **About the screenshots in this chapter:** these are text-mode screens
> that run before Ubuntu Gamepad's own screenshot tool (`gp-shot`) is
> available, so they're reconstructed rather than captured from a device.
> The four installer dialogs (36-40) are pixel-accurate — actual
> `whiptail` output rendered offscreen with the same colors `install.sh`
> uses. The boot menu and GRUB menu (34-35) are illustrative mockups;
> your firmware's boot menu in particular will look different by vendor,
> though the GRUB entry itself will read "Install Ubuntu Gamepad" as
> shown.

## Before you begin

You'll need:

- A USB drive (8 GB or larger) with the installer ISO written to it. The
  ISO is built with `gamepad-installer/build-iso.sh` and is a standard
  bootable image — write it to the drive with a tool like
  [balenaEtcher](https://etcher.balena.io/) or `dd`.
- A USB keyboard plugged into the device.
- The device connected to power for the duration of the install.

> ⚠️ **This erases the device's internal drive.** The installer writes a
> complete disk image and does not preserve anything already on the
> internal disk. Don't run this on a device with data you need.

## Booting from the USB drive

1. Plug the USB drive into the device and power it on (or restart it).
2. Enter the device's boot menu before Ubuntu Gamepad or any existing OS
   starts loading — the exact key varies by device (commonly **Esc**,
   **F7**, **F11**, or **F12**; check the manufacturer's documentation if
   none of those work).
3. Select the USB drive from the boot menu.

![the firmware's one-time boot menu with the USB installer drive listed as an option.](screenshots/34-boot-menu-usb-drive.png)

4. A GRUB menu appears with **Install Ubuntu Gamepad** as the default,
   highlighted entry. Just wait — it boots automatically after a few
   seconds, or press **Enter** to skip the wait.

![the GRUB boot menu with "Install Ubuntu Gamepad" highlighted as the default entry.](screenshots/35-grub-install-entry.png)

There's no login screen and no desktop to click through — the device
boots straight into the installer.

## Running the installer

The installer is a simple text-mode wizard. Use the **Tab** key to move
between buttons/fields, the **Arrow keys** to move within a list, and
**Enter** or **Space** to select.

1. A welcome dialog explains that the installer will write the Ubuntu
   Gamepad appliance image to the device's internal disk, erasing
   everything on it. Press **Enter** to continue.

![the "Gamepad Shell Installer" welcome dialog, warning that the internal disk will be erased.](screenshots/36-installer-welcome.png)

2. The installer scans for a target disk automatically — it looks for the
   single internal (non-USB) drive on the device. You don't pick a disk
   yourself.
   - If it finds **no** internal disk, or **more than one**, it stops and
     tells you so instead of guessing. Remove any extra drives and
     restart the installer.
3. A confirmation dialog shows exactly what it found — the device path,
   size, and model — and asks you to confirm before writing anything.
   **The default answer is No**, so you have to deliberately move the
   highlight to **Yes** and press **Enter** to proceed.

![the disk confirmation dialog showing device path, size, and model, with "No" highlighted by default.](screenshots/37-installer-disk-confirm.png)

4. Once confirmed, a progress gauge shows the image being written to the
   disk. This takes several minutes — the exact time depends on the
   drive's write speed.

![the "Installing" progress gauge while the appliance image is written to the disk.](screenshots/38-installer-progress.png)

5. When it finishes, a completion dialog reports the total bytes written
   and tells you it's safe to remove the installation media.

![the "Installation Complete" dialog reporting bytes written.](screenshots/39-installer-complete.png)

6. **Remove the USB drive now**, before continuing — otherwise the device
   may boot back into the installer instead of Ubuntu Gamepad.
7. Choose **Reboot** from the final menu and press **Enter**.

![the final "reboot or power off" menu.](screenshots/40-installer-reboot-menu.png)

If the install fails partway through, the installer reports the exit
code, how many bytes were written versus expected, and the last output
from the underlying copy — and still offers you the reboot/power-off
menu so you can retry after checking the USB drive and target disk.

## What happens next

With the USB drive removed, the device boots into Ubuntu Gamepad for the
first time, landing on the Home screen — no further keyboard needed from
here on, everything is controller-driven.

Next: **[First Boot & Connecting to Wi-Fi →](01-first-boot-and-wifi.md)**
