# 8. Installing Games

The **Ubuntu Store** is a curated list of games that have actually been
tested and verified to work well on your device — not a search box into
the entire Snap Store. If it's in the Store, it's meant to just work:
controller input, screen legibility, and Wayland output have all been
checked.

## Opening the Store

Press **Guide + X** at any time to open it (on the MSI Claw and Legion
Go S, a plain tap of the Guide/Legion button opens it instead — see
[Finding Your Way Around](03-navigating-the-shell.md#the-guide-button)).
It slides in over whatever you're doing, the same way Home or the Quick
Access Menu does.

The top of the screen reads **"Ubuntu Store"** while you're in it (instead
of "Ubuntu Library"), so it's always clear which view you're looking at.

## Browsing and searching

The Store opens on a **browse view**: every game in the catalog, sorted
alphabetically, shown as a grid of cards — the same look as your Home
library.

![the Ubuntu Store's browse view — an alphabetical grid of game cards with a search box above it, styled like the Home library.](screenshots/42-store-browse-grid.png)

A search box sits above the grid. Highlight it and press **A** (or tap
it) to bring up the on-screen keyboard, then type to filter — the grid
updates as you type, so press **RT** (Enter) or **B** to put the keyboard
away when you've found it. Search checks the game's
name first, then its short summary, then its full description — so
typing part of a game's title always finds it fastest.

![the Store's search box filled in with a partial game name, with the grid below narrowed down to matching cards.](screenshots/43-store-search-filtered.png)

> 🖼️ **Screenshot needed:** `screenshots/43-store-search-filtered.png` —
> re-shoot with the redesigned on-screen keyboard; the current image shows
> the old one.

| Button | Action |
| --- | --- |
| **D-pad / Left Stick** | Move the highlight around the grid, or into the search box |
| **A** | Open the highlighted game's details, or the keyboard if the search box is highlighted |
| **B** | Close the Store and return to whatever you were doing |

## Game details

Selecting a card opens its details: a larger icon, screenshots, the full
description, publisher, and an **Install** (or **Remove**) button.

![a game's details page in the Store, showing its icon, title, publisher, screenshot carousel, description, and Install button.](screenshots/44-store-game-details.png)

If a game has more than one screenshot, they show one at a time in a
carousel — step through them with **LB**/**RB**, or select the **‹**/**›**
arrows over the image. A small "n / N" counter under the image shows
where you are; it loops around at either end.

Select the screenshot itself (**A**, or click/tap it) to view it full
size in a centered popover that fills most of the screen — handy for
reading in-game text or checking detail that's hard to see at the small
inline size. **LB**/**RB** (or **‹**/**›**) still step between
screenshots while it's open; **B** closes it and returns you to the
details page.

![a screenshot open full size in a centered popover filling most of the screen, with the "n / N" indicator and prev/next arrows still visible.](screenshots/45-store-screenshot-popover.png)

| Button | Action |
| --- | --- |
| **A** | Install (or Remove) the highlighted game, or open the focused screenshot full size |
| **B** | Back to the browse grid (or, if a screenshot is open full size, back to the details page) |
| **LB** / **RB** | Previous / next screenshot |

## Installing a game

Press **A** on **Install** and a progress bar appears immediately —
downloading, then installing. This can take anywhere from a few seconds to
a couple of minutes depending on the game's size and your connection.
Nothing else needs to happen on your end: no password prompt ever
appears, since your device already trusts you to install and remove games
on it directly.

![the game details page mid-install, showing the progress bar and status label under the Install button.](screenshots/46-store-install-progress.png)

Once installed, the game shows up in your Home library right away — hold
**Y** on it to pin it to your curated list the same way you would any
other app (see [Finding Your Way Around](03-navigating-the-shell.md#the-home-screen)).
Its controller and screen output are connected automatically, so it's
ready to play the moment install finishes.

## Removing a game

Most games can be removed the same way — open its details from the Store
and press **A** on **Remove**.

A few games that came pre-installed as part of your device's original
setup are not removable, and show a note explaining that instead of a
Remove button. This is intentional — they're part of the tested,
supported baseline for your device.

![a details page for a non-removable base-system game, showing the "Part of the base system" note in place of a Remove button.](screenshots/47-store-not-removable-note.png)

## If the Store won't install anything

- Check that you have an internet connection — the Store needs one both
  to browse the catalog and to actually download a game.
- If every Install button reads "Store unavailable", the on-device
  helper service (`gamepadd`) isn't reachable — this is unusual on a
  normal setup and usually clears up after a restart.
- If Install fails immediately with **"could not reach gamepadd"**, the
  helper service that actually talks to `snapd` on your behalf isn't
  running. Check it from a terminal on the device (or over `ssh`):

  ```
  systemctl status snap.gamepad-shell.gamepadd
  ```

  Restarting it (or the device) usually clears this up.
- If Install fails immediately with **"access denied"**, the one-time
  device setup step that lets `gamepadd` talk to `snapd` hasn't been
  done yet. From a terminal on the device (or over `ssh`), run:

  ```
  snap connect gamepad-shell:snapd-control
  ```

  This only needs to be run once per device — it's what lets the Store
  install and remove games without ever needing a password prompt (there
  is nowhere on a gamepad-only screen to type one). Try Install again
  afterward.

