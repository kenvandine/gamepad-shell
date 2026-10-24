# Ubuntu Gamepad: product review and path to a shippable handheld / console OS

Original review: 2026-09-13 (at `gamepad-shell` ba42ff1, `gamepad-model`
cd23590, `pc-gamepad-gadget` 35f8ad5, `gamepad-installer` 278487d).
**Status update: 2026-10-24**, against `gamepad-shell` `main` at
v2026.42.0 (9776b7e), plus `gamepad-model` and `pc-gamepad-gadget` as of
2026-10-23. The original findings below are kept as written; each carries a
status tag (**Done**, **Partial**, **Open**) where it has moved.

Target as stated by the product owner: a controller-first OS, factory
installed on consumer devices, distributed globally, on (a) MSI Claw and
Legion Go class handhelds and (b) small form factor desktop PCs used as
living-room consoles with no keyboard or mouse.

---

## 0. Status update (2026-10-24)

Six weeks after the first review, the product-experience and hardware
workstreams have moved a long way. The platform, factory and legal
workstreams have not moved, so the overall verdict is unchanged: a much
stronger prototype, still not a shippable product.

### 0.1 What changed

| Area | Then | Now |
| --- | --- | --- |
| First boot (C1) | Straight to Home, silent GeoIP | Thorough OOBE: language, keyboard layout, Wi-Fi, time zone, optional device PIN, quick tour. Lock screen with PIN pad, "Lock Device" in the power menu, PIN required after blank/sleep/shell start (`docs/device-pin.md`). `tools/reset-oobe.sh` replays it. |
| Verified devices (B1) | MSI Claw A1M only | **MSI Claw A1M and Claw 8 AI+ (Meteor Lake and Lunar Lake) and Lenovo Legion Go S, verified on device.** Controller profiles are data-driven (`shell/profiles/*.toml`, `docs/adding-device-support.md`); Controller Test view and M1/M2/Y1/Y2 paddles added. |
| Legion Go S (H1) | Code never run on the hardware | Boots and operates end to end: controller input (d-pad, Guide/Share/Legion button) and the Lenovo WMI TDP backend (below). |
| MSI Claw controller mode (B3) | Three live incidents, manual 20 s chord | Controller targeted at XInput mode (`msi_claw.rs`), with continuous drift detection and an `msi-mode-reset` helper. Root cause with MSI still unknown, so keep as a watch item rather than closed. |
| Internationalisation (C2) | None | `gettext` across the shell, session-wide locale, language picker, AI-drafted translations (de, es, fr, pt_BR, en_GB), 6 extra OSK layouts, i18n checks and plan (`I18N_PLAN.md`). No CJK/RTL/Indic yet. |
| App management (C4) | None | "Ubuntu Store" view over snapd's REST API (via `gamepadd`), screenshot carousel, auto-surfacing of installed store games. |
| Input (B7) | Touch unaddressed | Touch edge gestures (Home, Switcher, QAM, OSK) with an on-screen guide; button-triggered gestures disabled on built-in handheld pads. |
| Display/UX | 150 % scale unverified | Live Display Scale picker, shell-side CSS scaling, opaque Home/Settings/Store over running games with soft-pause of the game behind them. |
| CI (E1) | PPA publish only | Adds a snap-build workflow. Still no `cargo test`, `meson test`, image or hardware CI. |
| Packaging (E2) | `.deb` broken after rename | `debian/` caught up with the `gamepadd` rename (not rebuilt in CI). |
| Docs (A11) | Stale | README, user guide (first boot, Claw and Legion controls, Store, USB install), PDF tooling and screenshots refreshed. |
| Versioning (E5) | 0.1.0 | Date-based `vYYYY.WW.MINOR` (currently 2026.42.0). |
| Image (A5) | SOF firmware only | Lunar Lake: iwlwifi BE201 firmware bundled, SOF re-probe on any Intel platform, kernel 26.10 track for 7.3, extra `core22`/`gnome-42-2204`/`mesa-core22` bases added to the model (which makes A6 worse). |

### 0.2 TDP and power: significant progress, not complete

Done since the review:
- **Backend dispatch** (`gamepadd/src/backend.rs`) picks Lenovo WMI, Intel
  RAPL or `ryzenadj` at start-up behind one API.
- **Lenovo WMI backend** (`lenovo_wmi.rs`) drives the
  `lenovo-wmi-other` firmware-attributes (PL1/SPL, PL2/SPPT, PL3/FPPT),
  switching `platform_profile` to `custom`. Confirmed live on a Legion Go S
  (5-33 W SPL/SPPT, 5-35 W FPPT, defaults 33/33/35 W). This is the
  vendor-blessed path and **replaces raw SMU writes on Lenovo hardware**,
  which largely retires the safety half of B2.
- **Intel RAPL backend** (`rapl.rs`) now writes every package zone (MSR and
  MMIO), because the lower of the two wins and Claw firmware programs MMIO.
  PL2 headroom is preserved relative to PL1.
- Shell side: TDP stepper and profile caching fixed, effective value
  re-read on start, battery charge-limit and `platform_profile` controls,
  performance HUD fixes.

Still open:
- **Claw RAPL fix is not yet confirmed on device**: which zones the kernel
  exposes, their ranges, whether the EC rewrites MMIO on AC change or
  resume, and whether PkgWatt really follows the setting. The test plan is
  in the untracked `CLAW_TDP_TESTING.md`; commit it under `docs/` once run.
- Limits are not restored after reboot or resume, and there is no per-SKU
  clamp table keyed by DMI.
- `ryzenadj` remains in the tree, still unverified, and is the fallback for
  any AMD device that is not Lenovo (Claw A8, ROG Ally). Keep it off the
  product image or gate it behind a verified DMI allow-list.
- GPU clock control is still `xe` only; no per-game TDP/GPU profile as
  default behaviour (none by default); no fan control.
- Suspend/resume interaction with TDP and the 15-minute auto-suspend is
  still not signed off (B5).

### 0.3 What has not moved (the critical path)

Everything in Phase 1 (identity, store, `grade: signed`, FDE, killing the
injected script, upstream snapd and Steam, boot/update/recovery), the
console form factor (B4/H3), the developer SSH key and passwordless sudo
(D1), `btinputd` auto-pairing (D3), notifications, accessibility,
telemetry, SBOM and licensing, factory flashing, and the Valve agreement.
`gamepad-model` and `pc-gamepad-gadget` have only gained device firmware
and base-snap changes, and the injected `gamepad-connect-setup.sh` has
grown (A2). The three blockers that decide whether this can ship are
unchanged: **A1/A2 platform provisioning, A3 forks, and D1 the backdoor.**

### 0.4 Revised recommendation

1. Treat the hardware matrix as **MSI Claw A1M, Claw 8 AI+, Legion Go S: v1
   launch devices verified**. Next device targets are Claw A8 and ROG Ally,
   which need an AMD TDP path other than raw `ryzenadj`.
2. Finish TDP: run `CLAW_TDP_TESTING.md`, add reapply-on-resume and
   AC-change handling, add per-SKU limits keyed by DMI, then fold the
   result into `PHASE4_QA_CHECKLIST.md` (0 of 24 items checked at present).
3. Redirect effort from shell features to **Phase 1 and the console
   reference platform**: the shell is now ahead of the platform it runs on.
4. Next product-experience items by value: notifications, Software Update
   UX with refresh holds, Controller and Storage settings, accessibility
   baseline, CJK/RTL fonts and OSK, factory reset reachable from Settings.
5. Timeline: the 9 to 12 month estimate stands. The OOBE, i18n baseline
   and two extra verified devices reduce Phase 2 and 3 work by roughly a
   month; nothing yet reduces Phase 1.

---

## 1. Verdict in one page

**What exists is a strong technical prototype, not yet a product.** In roughly
six weeks of history (2026-07-29 to 2026-09-09) the project has produced a
working Ubuntu Core 26 appliance that boots an MSI Claw A1M straight into a
controller-driven Mir/GTK4 shell, launches Steam in Big Picture mode, pairs
Bluetooth controllers hands-off, and has a Quick Access Menu with TDP, GPU
clock, brightness and audio control. The engineering quality is high: strict
snap confinement, real privilege separation (`btinputd`, `gamepadd`),
privileged Wayland protocols gated on the shell's executable path, 206 Rust
unit tests plus protocol/D-Bus/visual tiers, and unusually candid
documentation of what has and has not been verified on hardware.

**The distance to "factory installed, globally distributed consumer product"
is large, and most of it is not shell code.** The biggest blockers, in order:

1. **The Core image is built on developer-only foundations.** `grade:
   dangerous`, a personal signing key as brand, side-loaded unasserted snaps
   with no snap-id, no device serial/registration, and therefore no full-disk
   encryption, no store auto-connections, no gadget `connections:` and no
   system-user provisioning. Everything those mechanisms should do is done
   instead by a ~500-line root shell script injected into the preseed
   tarball at build time (`gamepad-model/build.sh:143-912`), duplicated in
   the gadget's `install-device` hook, and unupdatable after the device ships.
2. **It depends on two unmerged forks.** A patched snapd (`desktop-launch`
   and `steam-support` implicit on Core, a custom `raw-input` interface, an
   x11 AppArmor rule, seccomp additions) and a patched Steam snap
   (`gamepadui` option). A store refresh of snapd on a shipped device would
   silently break app launching. These must be upstreamed and released before
   any device leaves a factory.
3. **The device ships with a root-equivalent backdoor.** The `player` account
   gets `NOPASSWD: ALL` sudo, a hard-coded developer SSH public key
   (`pc-gamepad-gadget/snap/hooks/install-device`, `gamepad-model/user.json`)
   and sshd listening on all interfaces (`gadget-amd64.yaml` defaults).
   Appropriate for bring-up, disqualifying for a consumer product.
4. **One device is verified.** Only the MSI Claw A1M (Intel Meteor Lake) has
   run this OS. Legion Go S (AMD) support is code that has never executed on
   the hardware: the AMD TDP backend is explicitly marked unverified, GPU
   clock control is Intel `xe` only, AMD audio firmware is unknown, and the
   Claw's own controller-mode fix has failed three times and is currently a
   manual 20-second button chord. The console form factor (TV output,
   multiple controllers, no battery, controller-only first boot) has not been
   designed for at all.
5. **No first-boot experience, no localisation, no accessibility, no update
   UX.** Zero `gettext` calls in the shell; the device boots straight to Home
   with a silent GeoIP call to pick a timezone; a snap refresh of
   `gamepad-shell` restarts the compositor and kills the running game.
6. **No CI, no hardware lab, one maintainer.** The only workflow publishes to
   a PPA. Every hardware check is a manual checklist. The classic `.deb`
   packaging is currently broken (it still references the renamed
   `powerd/` crate).

None of this is a reason to change direction. The architecture is right for
the product and the prototype has answered the hard "can Mir + snaps + Core
do this at all" question. Section 4 lays out a phased plan to close the gaps;
realistic elapsed time to a GA-quality release on two handhelds and one
console reference platform is 9 to 12 months with a dedicated team of about
eight, provided the OEM and Valve relationships land in the first quarter.

---

## 2. What exists today

### 2.1 Repositories

| Repo | Role | State |
| --- | --- | --- |
| `gamepad-shell` | Mir/MirAL compositor (C++), GTK4/libadwaita shell (Rust), `btinputd`, `gamepadd`, snap + deb packaging, QEMU emulator, user guide | Active, ~15k lines of Rust, 1.5k C++ |
| `gamepad-model` | Ubuntu Core 26 model assertion and `ubuntu-image` build script with preseed injection | Works end to end on a dev machine with a local key |
| `pc-gamepad-gadget` | Gadget snap: partition layout, boot assets, kernel cmdline, `install-device` hook, SOF firmware | amd64 only, no splash artwork |
| `gamepad-installer` | Ubuntu Server ISO remix that `dd`s `pc.img.xz` to the internal disk via a whiptail TUI | Needs a USB keyboard |
| `kenvandine/snapd` (fork) | `desktop-launch-core` branch with the interface changes the shell needs on Core | Not upstream |
| `canonical/steam-snap` (local patch) | `gamepadui` snap option | Not in the store build |
| `gamepad-2048` | Test game snap | Demo only |

### 2.2 Image composition (`gamepad-model.json`)

core26 base, stock `pc-kernel` 26/stable, `snapd`, `network-manager` and
`bluez` 26/stable, `pipewire`, `mesa-2404`, `gnome-46-2404`,
`gaming-graphics-core24`, `steam`, `gtk-common-themes`, plus `core`, `core24`
and `bare` bases pulled in transitively. Three unasserted local snaps
(`pc-gamepad`, `gamepad-shell`, `gamepad-2048`). Image size is forced to 18G
with a 12G `ubuntu-seed` partition to hold the preseeded Steam and graphics
stacks.

### 2.3 Runtime shape on a device

```
snapd (forked) ── seeds ──▶ gamepad-connect.service (root, every boot, injected script)
                              ├─ ~55 `snap connect` calls
                              ├─ writes /etc/dbus-1/system.d/*.conf, polkit rule
                              ├─ installs SOF firmware into /usr/lib/firmware/updates
                              ├─ pulse-socket bridge .path unit
                              └─ useradd player (+sudo, +ssh key, +groups, linger, env)
                                        │
                        user@1000 ──▶ snap.gamepad-shell.gamepad-shell (daemon-scope: user)
                                        └─ gamepad-session ─▶ gamepad-compositor (Mir)
                                                                 └─ gamepad-shell (GTK4 layer-shell)
system daemons: snap.gamepad-shell.btinputd (BlueZ agent + autopair, snap_daemon)
                snap.gamepad-shell.gamepadd (root: RAPL/MSR/hidraw/backlight/battery)
```

### 2.4 Feature inventory (shell)

Launcher grid with curated list and Steam game auto-surfacing; MRU task
switcher; Settings (About, Network, Bluetooth, Display, Time, Performance,
Audio); Quick Access Menu (brightness, volume/output, Wi-Fi/BT/airplane,
TDP, GPU profile, HUD); on-screen keyboard; performance HUD and frame-time
histogram; power popover (reboot/suspend/power off), power-key handling,
15-minute auto-suspend; hands-off Bluetooth controller pairing; MSI Claw
X/Y swap and Guide remap, drift detection, manual mode-reset chord;
snapd-seeding gate at first boot; GeoIP timezone; screenshot and recording
tools over wlr-screencopy.

---

## 3. Review findings

Each finding has a severity for the stated product goal: **Blocker** (cannot
ship), **Major** (ships with unacceptable risk or obvious gaps), **Minor**.

### A. Ubuntu Core platform and image

| # | Finding | Sev |
| --- | --- | --- |
| A1 | `grade: dangerous`, brand/authority is a personal key (`EH9A6Xg1…`), three snaps side-loaded without snap-ids. No brand account, no brand store, no serial vault. Consequences cascade: device registration never succeeds, so gadget `connections:` never apply, system-user assertions are never imported, FDE is never enabled, remodel/recovery flows are untested. | Blocker |
| A2 | Runtime provisioning lives in `gamepad-connect-setup.sh`, injected by rewriting `preseed.tgz` and re-signing the preseed assertion (`build.sh:915-975`). It runs unconfined as root on every boot, sits outside every snap (`/writable/system-data`), and cannot be updated by any refresh. Its twin in `install-device` has already drifted (`gaming-graphics-core24` in `build.sh:680` and the model vs `core26` in the hook at line 446). | Blocker |
| A3 | Forked snapd and forked Steam snap are hard dependencies (`build.sh:66-97`). Store refresh of either on a device breaks launching or Big Picture mode. | Blocker |
| A4 | `experimental.user-daemons: true` is required (`gadget-amd64.yaml:181`). Experimental snapd features have no stability guarantee. | Blocker |
| A5 | Stock `pc-kernel`. Handheld enablement is done with `i915.force_probe=!…`/`xe.force_probe=…` cmdline lists and SOF firmware fetched from a GitHub release at gadget build time and copied into `/usr/lib/firmware/updates` on every boot because the gadget content placement does not reach snapd's kernel drivers tree. AMD (Legion Go S, Claw A8) audio firmware has not been investigated. No handheld-specific drivers are guaranteed (msi-wmi-platform fan/RGB, lenovo-wmi-gamezone, asus-wmi, Claw HID). | Major |
| A6 | Image is 18G with a 12G seed because Steam plus two Mesa stacks (`mesa-2404` via gnome-46-2404 and `gaming-graphics-core24`) and four bases (`core`, `core24`, `core26`, `bare`) are all preseeded. This breaks the installer's ISO 4 GiB single-file ceiling (noted in `build.sh:1063`) and doubles GPU driver maintenance. | Major |
| A7 | Boot has no splash (gadget `splash/` is empty, `splash` on the cmdline does nothing on Core), the login getty is masked by symlink at build time, and boot time has never been measured on a fresh flash. | Major |
| A8 | Updates: `gamepad-shell` refresh restarts the compositor (kills the running game); kernel/base refresh reboots. No refresh scheduling, no `refresh-app-awareness`, no hold window, no user-facing update UI, no staged rollout channels. | Major |
| A9 | No recovery or factory-reset path reachable by controller; Core's recovery chooser is keyboard/grub driven. | Major |
| A10 | Reproducibility: kernel/base revisions float on channels; no validation sets; no image manifest kept with releases. | Minor |
| A11 | **Partial:** README and user guide refreshed. Was: `PLAN.md` §6 non-goals ("No OSK", "No audio/brightness UI") and the user guide's "row of tiles" Settings description are stale. `DPAD_DEBUG_NOTES.md` (1,300 lines) is a lab notebook at repo root. | Minor |

### B. Hardware enablement

| # | Finding | Sev |
| --- | --- | --- |
| B1 | **Done (2026-10-24): Claw A1M, Claw 8 AI+ and Legion Go S verified.** Was: verified matrix is one device: MSI Claw A1M. Legion Go S, ROG Ally, Claw 8 AI+ and Claw A8 have DMI/VID:PID entries only (`shell/src/handheld.rs`, `gamepad.rs:30-47`). | Blocker |
| B2 | **Partial:** Lenovo WMI backend replaces ryzenadj on Legion hardware; ryzenadj still unverified for other AMD. Was: AMD TDP backend shells out to `ryzenadj` with hand-typed flags and a 7-25 W clamp, explicitly "UNVERIFIED" (`gamepadd/src/ryzenadj.rs:11-26`), via raw `/dev/cpu/*/msr` writes with no firmware backstop. Shipping this on Lenovo hardware without Lenovo-approved limits is a warranty and safety issue. | Blocker |
| B3 | **Partial:** XInput targeting plus drift detection; root cause still unknown. Was: MSI Claw controller mode: three live incidents, automatic fixup removed, now a 20-second LB+RB+LT+RT chord plus an SSH escape hatch (`gamepadd/src/msi_claw.rs`). A consumer cannot be asked to do this. Root cause is still unknown. | Blocker |
| B4 | Console form factor is undesigned: HDMI/DP hotplug and TV modes (1080p/4K, overscan, HDMI audio), multiple simultaneous controllers, no-battery status handling, controller-only Bluetooth pairing on a machine with no input device at all, wake-from-controller, always-plugged power policy. | Blocker |
| B5 | Suspend/resume has never been exercised (`PHASE4_QA_CHECKLIST.md` "Wake/suspend"), yet the shell auto-suspends after 15 minutes idle (`main.rs:105`). | Major |
| B6 | GPU clock control is `xe` only; `amdgpu`/`i915` return "unavailable". Fan control is impossible with current drivers. Charge-limit and platform-profile modules are unverified on any device. Brightness control is unverified. | Major |
| B7 | **Partial:** edge-swipe gestures added; touch-in-shell policy still open. Was: touchscreens (present on Claw and Legion Go) are neither supported nor deliberately disabled in the shell; Mir will deliver touch to apps. | Major |
| B8 | Controller features beyond navigation are out of scope today: rumble (a stuck-FF busy loop was found and patched), gyro, back paddles, RGB, deadzone/calibration, per-controller remapping. Needs an explicit yes/no (see HHD discussion in `DPAD_DEBUG_NOTES.md:894`). | Major |
| B9 | Display: 150 % scale seeding on first boot unverified on hardware; no VRR; panel orientation quirks (portrait-native panels on some handhelds) unhandled; 120 Hz on the Claw untested through Settings. | Minor |
| B10 | Audio: Bluetooth A2DP untested; HDMI audio untested; mic/chat untested; the pulse-socket bridge is a workaround for a snapd gap (`build.sh:559-650`). | Minor |

### C. Product UX

| # | Finding | Sev |
| --- | --- | --- |
| C1 | **Done (core flow):** language, keyboard, Wi-Fi, time zone, PIN, tour; EULA/privacy, controller check, update check and Steam hand-off still missing. Was: no out-of-box experience. First boot lands on Home. Needed: language, region, Wi-Fi, time zone consent, EULA/privacy, controller check, update check, Steam sign-in hand-off. | Blocker |
| C2 | **Partial:** gettext, 5 locales, language picker, more OSK layouts; no CJK/RTL/Indic. Was: no internationalisation at all (no `gettext`, no locale-aware formats, no CJK/Arabic/Indic fonts, Latin-only OSK). "Global distribution" is impossible without this. | Blocker |
| C3 | No accessibility: no screen reader, high contrast, text scaling, reduced motion, colour-blind modes. The EU Accessibility Act applies to consumer electronics sold from 2025. | Major |
| C4 | **Partial:** Ubuntu Store view added; no curated per-region list. Was: no app management: `snap-store` is removed, the curated `apps.list` is static. Users cannot install Heroic, RetroArch, a browser or media apps without SSH. | Major |
| C5 | Settings missing for a product: Storage (SD card, game space), Controller, Software Update, Language & Region, Accessibility, Privacy, Parental controls, Legal/Licences, Factory reset. | Major |
| C6 | No notification surface (low battery, controller connected/disconnected, update ready, download complete). No `xdg-desktop-portal` Settings backend, so apps cannot read dark mode via portal. | Major |
| C7 | Performance features SteamOS users expect: frame limiter, VRR, per-game TDP/GPU profiles remembered per title, FSR/upscaling. Only measurement exists. | Major |
| C8 | Branding is inconsistent ("Gamepad Shell", "Ubuntu Gamepad", default Ubuntu wallpaper, no icon, no boot splash). | Minor |
| C9 | Power UX: no critical-battery shutdown, no charging animation, no per-profile sleep timers. | Minor |

### D. Security and privacy

| # | Finding | Sev |
| --- | --- | --- |
| D1 | `player ALL=(ALL) NOPASSWD:ALL`, developer SSH key baked into the image, sshd on `0.0.0.0` (`install-device`, `user.json`, `gadget-amd64.yaml:180`). | Blocker |
| D2 | No full-disk encryption (needs grade `signed`/`secured` + TPM). Handhelds are lost and stolen; Steam credentials live on disk. | Blocker |
| D3 | `btinputd` auto-pairs any unpaired device with icon `input-gaming` using Just Works with no user confirmation (`btinputd/src/api.rs:340-395`, `agent.rs`). A nearby attacker can pair a HID device to a console in a shared space. Needs a pairing window opened by the user, or confirmation for the first pairing. | Major |
| D4 | Broad `system-files` grants (`/sys/class/power_supply`, `/dev/cpu`, `/sys/class/powercap`, `/sys/class/backlight`) instead of purpose-built interfaces; the store will not auto-connect these without review. | Major |
| D5 | Polkit rule trusts `subject.user == "player"` regardless of session (`data/50-gamepad-settings.rules`). | Minor |
| D6 | **Partial:** OOBE now has an explicit time zone step; confirm GeoIP is consent-gated. Was: GeoIP lookup at every first boot with no consent (`geoip_manager.rs`). Privacy notice required in OOBE. | Minor |
| D7 | No crash reporting, no opt-in telemetry, no journald retention policy. A fleet in the field is blind. | Major |
| D8 | Licence compliance: 213 vendored crates, GPL-3 shell, proprietary Steam, Mesa, SOF firmware. No SBOM, no third-party notices screen, no written GPL source offer. | Major |

### E. Engineering process and quality

| # | Finding | Sev |
| --- | --- | --- |
| E1 | **Partial:** snap-build workflow added. Was: CI is a single manual PPA-publish workflow. No PR build, no `cargo test`, no `meson test`, no snapcraft build, no image build. | Major |
| E2 | **Done:** `debian/` updated for the rename. Was: classic packaging is broken: `debian/rules:30,38`, `debian/control:33,81` and `debian/gamepad-powerd.install` reference `powerd/` and `gamepad-powerd`; the crate is now `gamepadd/`. `dpkg-buildpackage` fails. | Major (or drop the classic path) |
| E3 | Two product paths (classic `.deb`/ISO with GDM, and Core snap) double the test matrix. | Major |
| E4 | No hardware lab or automated device tests; `PHASE4_QA_CHECKLIST.md` is entirely manual and mostly unchecked. | Major |
| E5 | Bus factor of one; eight repos across two GitHub orgs; everything is version 0.1.0; no release process, changelog, or issue triage. | Major |
| E6 | `shell/src/main.rs` is 4,065 lines; the connect script and hook are ~1,000 lines of duplicated shell. | Minor |
| E7 | Visual regression tests need a physical display; D-Bus tests need `python3-dbusmock`; neither runs anywhere automatically. | Minor |

### F. Factory, OEM and distribution

| # | Finding | Sev |
| --- | --- | --- |
| F1 | Factory flashing is a keyboard-driven interactive TUI writing 18 GB over `dd`. Factories need an unattended, verifiable, fast flash (network or USB), a post-flash line test, and a unit that ships in an OOBE-ready state. | Blocker |
| F2 | No per-device serial/provisioning. Serial vault or Model Service registration is what enables brand store, device identity, remote diagnostics and FDE recovery keys. | Blocker |
| F3 | Preinstalling Steam on retail hardware needs an agreement with Valve; Steam's snap is Canonical-published but the `gamepadui` build is a local patch. | Blocker |
| F4 | No OEM customisation kit: per-SKU gadget (cmdline, splash, panel quirks), TDP/thermal limits keyed by DMI, `apps.list`, wallpaper, About-page branding. | Major |
| F5 | Regional: Wi-Fi regulatory domain, WPA3, Bluetooth, codecs/patents (H.264, AAC), Widevine for streaming apps, China-specific store considerations, RTL languages. | Major |
| F6 | Support lifecycle undefined: Core 26 gives 10+ years of base support, but the shell's support window, security SLA and update cadence are not stated. | Minor |

---

## 4. Plan

### 4.1 Decisions to make first (week 0)

1. **Core only.** Retire the classic `.deb`/GDM/ISO path as a product target;
   keep the `.deb` only if it is needed for nested development, otherwise fix
   E2 by deleting it. One platform, one test matrix.
2. **Launch device list for v1.** Recommended: MSI Claw A1M and Claw 8 AI+
   (Intel), Lenovo Legion Go S (AMD), and one reference mini-PC console
   (a Ryzen APU box with HDMI). ROG Ally as "best effort" only.
3. **Steam is the store.** v1 app model is Steam plus a small curated set of
   controller-friendly snaps (RetroArch, Heroic, a browser, a media player).
   Open the Valve conversation now; it gates the whole product.
4. **Controller scope.** Navigation-grade only for v1 (no remapping, gyro or
   RGB in the shell); Steam Input owns in-game features. Rumble must work.
5. **Brand.** Pick the name ("Ubuntu Gamepad" is used in docs) and get design
   resources for splash, wallpaper, icon and a small design system.
6. **Ownership.** Move the repos into one organisation with code owners,
   issue tracker, and a release captain. Add the snapd and steam-snap changes
   as tracked upstream PRs.

### 4.2 Phase 1: Platform foundations (months 1 to 3)

Goal: an image that is built, signed, provisioned and updated the way a
shipping Ubuntu Core device is, with no injected scripts and no forks.

Workstream P1 – Identity and store
- Create the brand account and a brand store; register `gamepad-shell`,
  `pc-gamepad`, and any first-party app snaps; publish to private channels.
- Rewrite the model as `grade: signed` with real snap-ids; add a
  `validation-set` per release pinning kernel, gadget, shell and Steam
  revisions.
- Stand up serial provisioning (Model Service / serial vault) and implement
  `prepare-device` for real, so `Initialize Device` succeeds and gadget
  `connections:` apply.
- Enable FDE with TPM; verify recovery-key flow on all launch devices.
- Exit: a device registers, receives a serial assertion, boots encrypted, and
  refreshes from the brand store.

Workstream P2 – Kill the injected script
- Move every `snap connect` into store snap-declarations (auto-connect rules
  reviewed by the store team) plus gadget `connections:` for snap-to-snap.
- Replace the four `system-files` plugs with proposed dedicated snapd
  interfaces (backlight-control, powercap-control, power-supply-control) or
  fold the sysfs writes into a gadget-provided helper; keep `msr-control` off
  the product image until B2 is resolved.
- Ship D-Bus policy and polkit rules through the gadget's `system-data`
  content (already partly done for polkit) and verify they are honoured
  without runtime writes.
- Create the player session account via a system-user assertion (now
  possible once P1 lands) or via a first-boot service inside a snap, with
  no sudo and no SSH keys; `service.ssh` disabled by default with a hidden
  developer-mode toggle behind a physical chord plus confirmation.
- Move the pulse-socket bridge upstream: propose a `pipewire`-side fix in
  snapd's `audio-playback` interface, or ship the bridge as a system service
  inside the pipewire snap rather than a root path unit.
- Exit: `gamepad-connect.service` and `install-device`'s duplicate are
  deleted; a fresh preseeded image boots to the shell with zero manual
  connects.

Workstream P3 – snapd and Steam upstreaming
- Land in snapd: `desktop-launch` and `steam-support` implicit on Core,
  `raw-input` (or replace with the existing `joystick` + `uinput`), the x11
  `.xkm` rule, the `bare` seccomd additions, and stabilise `user-daemons`.
- Land `gamepadui` in `canonical/steam-snap`.
- Exit: the image builds with store snapd and store Steam.

Workstream P4 – Kernel and firmware
- Work with the kernel team on a `pc-kernel` track or flavour for handhelds:
  `xe` by default for Meteor/Lunar Lake, SOF IPC4 firmware in
  linux-firmware, AMD ACP/SOF firmware, `hid-msi-claw`/`xpad` IDs,
  `msi-wmi-platform`, `lenovo-wmi-gamezone`, `asus-wmi`, panel orientation
  quirks, VRR.
- Remove the GitHub-fetched `sof-bin` part and the every-boot firmware copy.
- Exit: audio and GPU work on every launch device from the kernel snap alone.

Workstream P5 – Boot, update and recovery
- Add a real boot splash (gadget `splash/` plus grub/kernel quiet settings)
  and measure cold-boot-to-Home; target under 15 s on NVMe.
- Update policy: `refresh.timer` outside typical play hours, refresh holds
  while a game is running (`refresh-app-awareness`/`snap refresh --hold`
  driven by the shell's `apps_running` state), reboot-required prompting in
  the shell, staged rollouts via `stable`/`candidate` channels and
  validation-set progressive updates.
- Controller-reachable recovery: a "Reset this device" flow in Settings that
  triggers Core's factory reset, and documentation for USB recovery.
- Exit: an update installs while idle, never mid-game, and a user can reset
  to OOBE from Settings.

### 4.3 Phase 2: Hardware matrix (months 2 to 5, overlaps Phase 1)

Workstream H1 – Legion Go S (AMD)
- Bring-up: amdgpu, audio, Wi-Fi/BT, panel, controller enumeration and
  Legion mode-switch quirk, suspend/resume, brightness.
- TDP: replace `ryzenadj` with a Lenovo-agreed mechanism. Prefer
  `platform_profile`/`amd-pmf` (kernel-backed) with SKU limits keyed by DMI;
  if raw SMU writes remain, ship a vetted `ryzenadj` build with per-SKU
  clamps signed off by Lenovo.
- GPU clocks via `amdgpu` `pp_dpm_sclk`/`power_dpm_force_performance_level`.

Workstream H2 – MSI Claw family
- Root-cause the controller-mode failure with MSI (HID report semantics,
  firmware versions). Ship an automatic, safe fix or a kernel driver; delete
  the 20-second chord from the user guide.
- Claw 8 AI+ (Lunar Lake) and Claw A8 (AMD) bring-up on the same checklist.
- Fan/thermal via `msi-wmi-platform` once write paths exist upstream.

Workstream H3 – Console reference platform
- Output management: HDMI/DP hotplug, 1080p/1440p/4K mode list, overscan
  compensation, HDMI audio routing, HDR deferred.
- Multi-controller: player slots, per-controller glyphs, disconnect handling.
- Controller-only first boot: BT pairing must work with no input device
  attached (wired controller fallback, or an OOBE "hold pairing button"
  flow); wake-on-controller.
- Power: no battery in the status bar, "never sleep while docked" default,
  power-button semantics for a console.

Workstream H4 – Cross-device
- Suspend/resume across all devices, including RAPL/MSR re-init, controller
  reconnect and Wi-Fi/BT recovery.
- Touch: decide support vs disable; at minimum route touch to apps and
  ignore it in the shell consistently.
- Rumble end to end through Steam Input; gyro deferred.
- Bluetooth A2DP, HDMI audio, mic.
- Per-SKU hardware profile file (DMI-keyed) carrying TDP bounds, panel
  scale/refresh defaults, controller quirks, glyph set.
- Exit: `PHASE4_QA_CHECKLIST.md` fully green on every launch device, run by
  the lab, not the developer.

### 4.4 Phase 3: Product experience (months 3 to 7)

Workstream X1 – Out-of-box experience
- OOBE flow: language, region/time zone (explicit consent for GeoIP or a
  manual picker), Wi-Fi, controller check/calibration, EULA and privacy
  notice, update check, optional Ubuntu account, hand-off to Steam sign-in.
- Ship devices in OOBE state; factory reset returns to it.

Workstream X2 – Internationalisation
- `gettext` across shell, `btinputd` and `gamepadd` strings; Weblate/
  Launchpad translations; locale-aware time/number formats; Noto font
  coverage for CJK, Arabic, Devanagari, Thai; RTL layout audit; OSK
  layouts per locale with at least Latin, Cyrillic, JP kana, zh pinyin via
  an IME. Launch with the top 12 Steam locales.

Workstream X3 – Settings and system UI completion
- Storage (SD card, per-app usage), Controller, Software Update, Language &
  Region, Accessibility, Privacy, Parental controls (PIN, playtime),
  Legal/Licences, Reset. A notification layer (layer-shell toasts) for
  battery, controller, updates.
- Portal Settings backend so apps get dark mode and accent colour.

Workstream X4 – App management
- Controller-driven store view for a curated snap catalogue (install,
  remove, update) built on snapd's REST API; curated list maintained
  server-side per region.

Workstream X5 – Performance features
- Frame limiter and VRR in the compositor (Mir presentation pacing).
- Per-game profiles: TDP, GPU profile, HUD level, remembered by Steam app id.
- Benchmark against SteamOS/gamescope on identical hardware and publish the
  numbers; fix the top three deltas.

Workstream X6 – Accessibility
- Text scaling, high contrast, reduced motion, colour-blind palettes, and a
  screen-reader baseline (Orca via AT-SPI works with GTK4) for shell and
  OOBE.

Workstream X7 – Brand and polish
- Splash, wallpaper, icon, motion/design system, controller glyph sets,
  sound design. Finish `UI_UX_POLISH_PLAN.md` phases 1 and 2.

### 4.5 Phase 4: Factory, OEM and legal readiness (months 5 to 9)

Workstream F1 – Factory tooling
- Unattended flash tool: PXE/USB, image verification (sha), auto disk
  selection with safety checks, sub-5-minute flash (image trimmed per A6,
  compressed with zstd), post-flash line test that exercises controller,
  display, audio, Wi-Fi, BT and writes a QR/log for the station.
- Serial provisioning at the station or on first network boot.
- "Ship state" script: OOBE-ready, no logs, no Wi-Fi profiles, Steam signed
  out.

Workstream F2 – OEM kit
- A documented gadget-per-SKU template, hardware profile format (from H4),
  branding hooks, and a conformance checklist an OEM can run.

Workstream F3 – Legal and compliance
- SBOM generation in CI; third-party notices in Settings; GPL source offer;
  Valve agreement for preinstall; codec strategy (what ships, what is
  downloaded on first use); regional review for the initial launch markets.

Workstream F4 – Fleet observability
- Opt-in crash reports and health metrics (boot time, resume failures, GPU
  driver, thermal events) with a privacy review; journald retention limits;
  "export diagnostics to USB" in Settings for support.

### 4.6 Phase 5: Beta to GA (months 8 to 12)

- Two OEM field trials (minimum 50 units each) with weekly builds on
  `candidate`.
- Security review and penetration test of the image and update path.
- Performance and battery-life sign-off vs Windows and SteamOS on the same
  hardware.
- 90 days of zero-blocker stability on `candidate` before `stable`.
- Publish the support lifecycle (recommend 5 years of shell updates on top
  of Core 26) and the security response process.

### 4.7 Engineering process (starts week 1, runs throughout)

- CI on every PR: `cargo fmt/clippy/test`, `meson test`, snapcraft build in
  Launchpad, gadget build, and a nightly full image build with the manifest
  archived. Visual tests on a headless GPU runner.
- Device lab: at least two of each launch device plus the console box, with
  power meters, wired to a runner that flashes nightly images and runs a
  smoke suite over SSH (boot to Home, launch a game, screenshot compare,
  suspend/resume, update).
- Repo hygiene: one org, `CODEOWNERS`, conventional commits, semantic
  versions starting at 0.2.0, changelog per release, move debug notes to
  `docs/engineering/`.
- Refactor budget: split `main.rs`, delete the classic packaging if retired,
  delete duplicated shell in gadget/model once P2 lands.

### 4.8 v1 definition of done

- Boots encrypted from a `grade: signed` model with store snapd, store
  Steam, no forks, no injected scripts, no SSH, no sudo.
- Cold boot to Home under 15 s; resume under 3 s; shell idle CPU under 1 %;
  compositor overhead under 0.5 ms per frame at 1080p.
- OOBE, 12 languages, accessibility baseline, notifications, update UX,
  factory reset.
- All items in `PHASE4_QA_CHECKLIST.md` green on every launch device.
- Controller-only operation verified from factory state on the console box.
- Updates never interrupt a running game; staged rollout proven on beta.
- SBOM, notices, Valve agreement, privacy policy, support lifecycle
  published.

### 4.9 Staffing and timeline

| Role | Count | Focus |
| --- | --- | --- |
| Shell/compositor engineers | 3 | X1–X7, frame pacing, notifications |
| Platform engineers (snapd, Core, gadget) | 2 | P1–P5, F1 |
| Kernel/hardware enablement | 2 | P4, H1–H4 |
| QA / lab automation | 1.5 | 4.7, checklist automation |
| Design (UX + visual) | 1 | OOBE, design system, brand |
| Product manager | 1 | OEM, Valve, legal, launch markets |
| Localisation, legal, security | shared | X2, F3, Phase 5 review |

Elapsed: 9 months to release candidate, 12 months to GA, assuming OEM
hardware and the Valve agreement are in hand by month 3. Without a second
verified device by month 5 the schedule should be re-planned.

### 4.10 Top risks

1. **Valve.** Without a preinstall agreement the product is a curated-snap
   console; plan a "Steam installed on first run by the user" fallback.
2. **snapd upstream timing.** Interface changes have review and release
   cycles measured in months; start now and carry a temporary brand-store
   snapd only if the store team agrees.
3. **AMD TDP without vendor backing.** Do not ship raw SMU writes without an
   OEM-approved limits table.
4. **MSI Claw controller firmware.** If MSI cannot help, consider the HHD
   approach (software mode watch plus uinput) or drop Desktop-Mode reliance
   entirely, as `msi_claw.rs` already argues.
5. **Single maintainer knowledge.** The "confirmed live" history exists only
   in one person's notes and memory; the lab and CI in 4.7 are the
   mitigation.

---

## 5. Immediate fixes (can land this week)

1. `debian/rules`, `debian/control`, `debian/gamepad-powerd.install`,
   `data/meson.build:67`: rename `powerd`/`gamepad-powerd` to `gamepadd`, or
   remove the classic packaging (decision 1).
2. `gamepad-model/build.sh:680` and `gamepad-model.json:94` vs
   `pc-gamepad-gadget/snap/hooks/install-device:446`: pick one graphics
   content snap (`gaming-graphics-core26` to match the base) everywhere.
3. Remove the hard-coded SSH key from `install-device` and read it from a
   build-time argument only when a developer image is requested; default
   `service.ssh` to disabled in `gadget-amd64.yaml`.
4. Gate `btinputd` auto-pair behind a "pairing mode" flag that Settings >
   Bluetooth or the OOBE turns on for a bounded window.
5. Add a GitHub Actions workflow that runs `cargo test` for `shell/`,
   `btinputd/`, `gamepadd/` and `meson test` on every PR.
6. Update `PLAN.md` §6 non-goals and the user guide's Settings description
   to match the shipped UI; move `DPAD_DEBUG_NOTES.md` under
   `docs/engineering/`.
