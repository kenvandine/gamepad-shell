# Gamepad Shell — internationalization and language selection plan

Today the shell has **no i18n layer**: every user-facing string in
`shell/src/` is hardcoded English, and the keyboard layout
(`shell/src/osk/layout.rs`) is the only thing that varies by language.

This plan adds a **Language** setting that drives UI translation, the default
on-screen-keyboard layout, and word prediction. The first locales shipped are
**Spanish (es), French (fr), German (de), Brazilian Portuguese (pt_BR),
British English (en_GB) and American English (en_US)**.

* `en_US` is the source language. It needs no `.po` file, but it is listed
  as a selectable locale.
* `en_GB` is a real (spelling-only) translation of the source strings. It
  already has its own layout (`id: "gb"`).
* `pt_BR` is one locale. "pt_BR" and "BR" in the original request both mean
  Brazilian Portuguese.

---

## 1. Current state (verified against the tree)

| Piece | State | Where |
| --- | --- | --- |
| Keyboard layouts | 9: `us, gb, de, fr, es, it, pt, sv, fi` | `shell/src/osk/layout.rs` `LAYOUTS` |
| Dictionaries | 8: `en, de, fr, es, it, pt, sv, fi` (15k words each, FrequencyWords/OpenSubtitles 2018) | `data/osk/dict/` |
| `pt.txt` variant | **Already Brazilian**: `você` is #6; `ônibus`, `trem` and `tela` are present; `ecrã` and `autocarro` are absent | `data/osk/dict/pt.txt` |
| Layout from locale | `layout::for_locale()`, used only to seed the first enabled layout | `shell/src/osk/prefs.rs` `locale_layout()` |
| UI translation | None. There are ~150 direct literal widget-text call sites plus `format!` strings and `const` tables such as `CATEGORIES` and `CONTROLLER_HELP` | `shell/src/**` |
| OSK special-key labels | Hardcoded English: `Esc Ctrl Alt Tab Caps Enter Del Ins Home PgUp ABC` | `osk/layout.rs` (built once in a `OnceLock`) |
| Settings categories | 8: about, network, bluetooth, display, audio, time, keyboard, performance | `settings_ui.rs` `CATEGORIES` |
| Build/packaging i18n | None: no `po/`, no meson `i18n` use | `meson.build`, `data/meson.build`, `debian/`, `snap/` |

### Constraints that shape the design
* **Cargo builds are fully offline** from `vendor/` (`.cargo/config.toml`,
  needed for Launchpad). New crates must be vendored, and `gettext-sys` in
  particular carries a bundled gettext source tarball.
* **The snap is strict and uses `base: core26`**. The session runs as a
  `daemon-scope: user` service with `restart-condition: on-failure`.
  `systemctl` exec is AppArmor-denied inside it (see `data/gamepad-session.in`).
  File paths must be `$SNAP`-relative, and only minimal locale data can be
  assumed to exist.
* **The compositor launches the shell exactly once** with
  `miral::ExternalClientLauncher` (`compositor/main.cpp`) and never respawns
  it. Privileged protocols are granted by matching `/proc/PID/exe` against
  the shell binary.
* The shell's Rust crate is **built by cargo, not meson** (`debian/rules`,
  snap part). Meson `configure_data` values never reach Rust code. That is
  why `PKGDATADIR` is a hardcoded `const` with an env-var override.

---

## 2. Goals and non-goals

**Goals**
* One GSettings `language` key, chosen in Settings, that controls:
  1. which gettext catalog the shell uses,
  2. which keyboard layout is suggested and enabled when the language
     changes (the layout list itself stays user-controlled),
  3. which dictionary is used for prediction and swipe (through the layout's
     `lang`, as today).
* Every user-visible shell string is translatable, including OSK
  special-key labels and `const` tables.
* Ship complete `es`, `fr`, `de`, `pt_BR` and `en_GB` catalogs.
* Documented steps for adding the next language.

**Non-goals (v1)**
* **System-wide locale.** The setting applies to the shell only. Apps
  launched through `PrivilegedDesktopLauncher` go through `systemd-run
  --user` with the user manager's environment, so they would not inherit it
  anyway. Writing `/etc/default/locale` (snap `locale-control` interface) is a
  possible follow-up.
* Translating daemon (`gamepadd`, NetworkManager, BlueZ) error text. The
  shell's wrapper sentence ("Failed: {error}") is translated, but the raw
  error is not.
* Device-profile product names and glyphs (`shell/profiles/*.toml`), app and
  game names, and store catalog copy.
* RTL and CJK input.

---

## 3. Architecture decisions

### 3.1 gettext, with no new crates
Use GNU gettext catalogs (`po/*.po` → `.mo`), because meson, debhelper and
translators all know the format, and `.desktop` files use the same pipeline.

**Do not add `gettext-rs`/`gettext-sys`.** Everything needed already exists:
* `glib-sys` (vendored) exposes `g_dgettext`, `g_dngettext` and
  `g_dpgettext2`.
* `bindtextdomain`, `bind_textdomain_codeset` and `textdomain` come from
  glibc's built-in libintl. Declare those three `extern "C"` functions in
  `shell/src/i18n.rs` (the `libc` crate does not bind them). No extra link
  flags are needed.

`shell/src/i18n.rs` provides:
* `gettext(&str) -> String`, `ngettext(s, p, n)`, `pgettext(ctx, s)`, and
  `N_(&'static str) -> &'static str`, a no-op marker for `const` tables that
  are translated at use time.
* `fmt(template, &[("name", value)])` for named `{name}` placeholders.
  Translators can reorder them, which positional `format!` does not allow.
* `init()`, which binds the text domain to a locale directory resolved the
  same way as `dict_dirs()`: `GAMEPAD_LOCALEDIR` env override →
  `$SNAP/usr/share/locale` → `/usr/share/locale` → the build tree's compiled
  catalogs for `cargo run`.

### 3.2 Choosing the language at runtime
* In `main()`, before `adw::Application` is built and before any thread is
  spawned, read the `language` key. If it is set, export `LANGUAGE=<tag>`,
  call `setlocale(LC_ALL, "")`, then call `i18n::init()`. An empty key means
  "System default", so the inherited environment is left as it is.
* **Risk to verify first (spike):** GNU gettext ignores `LANGUAGE` when
  `LC_MESSAGES` resolves to `C`. The snap's user daemon may start with no
  `LANG`, or with only `C.UTF-8`, and core26 may not contain
  `es_ES.UTF-8`-style locales. The spike should check whether `LANGUAGE`
  plus `C.UTF-8` translates under glibc on core26. If it does not, the
  fallback is either to stage the needed locales (`locales-all` subset,
  `LOCPATH`) or to load `.mo` files directly without the libc locale.
  This decides the approach, so it goes first (§6 step 0).
* `glib::language_names()` (already used by `osk/prefs.rs`) respects
  `LANGUAGE`, so layout auto-selection follows the chosen language for free.

### 3.3 Applying a change: shell self re-exec
The earlier plan proposed `systemctl --user restart`. That **cannot work**:
`systemctl` is denied in the snap, and the compositor does not respawn the
shell. Live re-translation of every widget is too invasive for v1.

Plan: after a confirm dialog ("Restart the interface to switch to
Español?"), the shell calls `execv("/proc/self/exe", argv)`.
* The PID and executable stay the same, so the compositor's `is_our_shell`
  check keeps granting the privileged protocols.
* Running games keep running, because only the shell's own surfaces are
  recreated.
* This needs a **spike** as well. Confirm that Wayland/IPC file descriptors
  are `CLOEXEC`, that the compositor handles the old client disconnecting
  and a new one connecting from the same PID, and that the control socket
  (`shell_ipc`) reconnects cleanly. If this fails, the fallback is a small
  compositor change that relaunches the shell when it exits with a specific
  code.

---

## 4. Work breakdown

### 4.1 Build and packaging
* `po/POTFILES.in`, `po/LINGUAS` (`es fr de pt_BR en_GB`), and
  `po/meson.build` with `i18n.gettext('gamepad-shell', args: [...])`:
  * Keywords: `--keyword=gettext --keyword=ngettext:1,2
    --keyword=pgettext:1c,2 --keyword=N_ --keyword=fmt`, plus
    `--add-comments=TRANSLATORS` and `--from-code=UTF-8`.
  * Parse `.rs` as Rust (`--language=Rust`, gettext ≥ 0.24). The C fallback
    misreads lifetimes like `'static` as char literals. Add a minimum
    `gettext` version to `debian/control` Build-Depends and check the core26
    build environment.
* Root `meson.build`: add `subdir('po')`. `data/gamepad.desktop.in` →
  `i18n.merge_file(type: 'desktop')`.
* `.deb`: meson installs the `.mo` files under `usr/share/locale`. Add them
  to `debian/gamepad-shell.install`.
* Snap: the meson part installs into the snap, so confirm that
  `usr/share/locale/*/LC_MESSAGES/gamepad-shell.mo` survives `prime` and that
  `i18n.rs` resolves `$SNAP/usr/share/locale`.
* `cargo run` (e.g. `tools/run-nested.sh`): point `GAMEPAD_LOCALEDIR` at the
  meson build dir's compiled catalogs.

### 4.2 String extraction
* Wrap strings file by file: `settings_*_ui.rs`, `settings_ui.rs`, `hud.rs`,
  `qam_ui.rs`, `status_ui.rs`, `app_store_ui.rs`, `controller_test_ui.rs`,
  `network_info_ui.rs`, `volume_osd.rs`, `edge_gesture_overlay.rs`, and the
  osk UI in `osk/keyboard.rs` and `osk/embedded.rs`.
* **`const` tables** (`CATEGORIES`, `CONTROLLER_HELP`, and others): mark each
  label with `N_()` and call `gettext()` where the widget is built. Keep
  `Category.name` (the IPC/id) untranslated.
* **OSK special keys**: keep `Key.label` as the English msgid, and translate
  it where the keycap is rendered in `osk/keyboard.rs`, not in the
  `OnceLock`-built layout. Use `pgettext("keycap", …)` so "Enter" on a key
  and "Enter" in a sentence can be translated differently (German keycaps:
  `Strg`, `Entf`, `Einfg`, `Pos1`; French: `Entrée`, `Suppr`, `Verr Maj`).
  Localized keycaps follow the **UI language**, the same as phone keyboards.
* Layout `name` fields are already native names ("Deutsch", "Français").
  Leave them untranslated.
* Replace `format!` in user text with `i18n::fmt` named placeholders, for
  example `toggle_label()` in `settings_keyboard_ui.rs`. Use `ngettext` for
  counts.
* Clock: `status::clock_text` uses chrono `%p` (AM/PM). Translate AM/PM with
  `pgettext` or build the string by hand. Audit `settings_time_ui.rs` for
  English month or day names, and keep those formats numeric.
* Leave `tracing` logs, GSettings values and D-Bus identifiers untranslated.

### 4.3 Language setting and Settings page
* New gschema key `language` (`s`, default `''`, meaning System default).
  Use `<choices>` like `clock-format` does, so bad values are rejected.
* `shell/src/language.rs` contains:
  * the table of offered locales (tag, native name, badge, default layout
    id): `en_US/us`, `en_GB/gb`, `de/de`, `es/es`, `fr/fr`, `pt_BR/br`
    (see §4.4);
  * `current()`, `set()`, and `connect_changed()`, with the same shape as
    `osk::prefs`.
* A new **Language** category in `CATEGORIES`, placed before Keyboard. It
  lists "System default" plus the six locales in their native names (badge,
  name, checkmark, like the layout rows). On selection:
  1. store the key;
  2. enable that language's default layout in `osk-layouts` if it is not
     already enabled, and make it current, but never disable other layouts;
  3. show the restart confirmation (§3.3).
* Missing-schema fallback: follow the pattern in `osk/prefs.rs`, where an
  older installed schema without the key falls back to in-memory values.

### 4.4 Keyboard layouts
The request asked to fill out more layouts.
* **`br` — Português (Brasil), ABNT2.** This is new. The current `pt`
  layout is US-QWERTY plus `ç` and matches neither Portugal nor Brazil.
  * Row 1 ends `´\` [{`, row 2 ends `ç ~^ ]}`, row 3 starts `\|` and ends
    `;: /?`.
  * Dead keys become plain characters, and accented letters stay available
    through long-press.
  * `lang: "pt"` keeps using the existing (Brazilian) dictionary.
  * Map `pt_BR` to `br` in `for_locale`. Rename the existing `pt` entry to
    "Português (Portugal)" and give it a real PT layout (row 1 ends `+* ´``,
    row 2 ends `ç º~`).
* Additional layouts for the same languages, since they are cheap once the
  table exists:
  * `latam`: Español (Latinoamérica), `lang: "es"`;
  * `ch-de`: Deutsch (Schweiz), QWERTZ without `ß`, `lang: "de"`;
  * `ch-fr`, `be-fr` and `ca-fr` (French Canadian) are optional.
* Check every new layout against `all_typable_chars()`, so that
  `vkbd.rs`'s keymap covers every character. Also check that
  `swipe.rs`/`nav.rs` geometry does not assume a fixed key count per row.
* Update the `for_locale` tests: `pt_BR` → `br`, `pt_PT` → `pt`,
  `es_MX` → `latam`, `de_CH` → `ch-de`.

### 4.5 Dictionaries and prediction
* All six locales already have dictionaries: `en` covers en_US and en_GB,
  and `pt.txt` is already Brazilian. No regeneration is needed. Update
  `data/osk/dict/README.md` to say that the `pt` list is Brazilian-dominant.
* `predict::fold()` does not handle `ß` (it stays `ß`) or `œ`/`æ`. Typing
  "strasse" will not offer "straße", and "coeur" will not offer "cœur".
  Add multi-character folding for these, or accept the gap and document it.
* Extend the `shipped_dictionaries_load` test so that every language
  offered in `language.rs` and every layout's `lang` has a dictionary. This
  covers the request that prediction supports every included language.
* Optional: `en_GB` spelling preference (colour/favourite). This is not
  needed for v1.

### 4.6 Layout auto-selection
`locale_layout()` already reads `glib::language_names()`. Because §3.2
exports `LANGUAGE`, it follows the setting automatically. Explicit
enabling on language change is done in §4.3.

---

## 5. Quality and guardrails
* **Visual tests** (`tests/visual`): pin `LANGUAGE=en_US` in the harness so
  existing baselines stay stable. Add non-gating screenshot runs for `de`
  (longest strings) and `fr`.
* **Pseudo-locale**: generate an `en@pseudo` catalog in which every
  string is accented and about 40% longer, to find truncation and
  untranslated strings on the small handheld panels. Settings sidebar
  labels, QAM tiles and HUD corners are the likely trouble spots.
* **Lint**: add a script under `tools/` (hooked into meson `test`) that
  flags string literals passed to `Label::new`, `set_label`, `set_text`,
  `set_tooltip_text`, `with_label` and `set_placeholder_text` without
  `gettext`/`fmt`/`N_`.
* **Unit tests**: the `i18n::fmt` placeholder substitution, the
  `language.rs` table invariants (each default layout exists, each `lang`
  has a dictionary), and the `for_locale` mappings.
* Docs: an "Adding a language" section in `docs/`, covering `po/LINGUAS`,
  `language.rs`, the layout, the dictionary, and regenerating the `.pot`
  with `ninja gamepad-shell-pot`.

---

## 6. Sequencing
0. **Spikes** (decide before building on them): (a) `LANGUAGE` translation
   under the strict core26 snap with its real environment, and (b) shell
   self re-exec with the compositor.
1. **Plumbing**: `i18n.rs` (glib-sys and libc externs), `po/` and meson,
   `.deb`/snap install of the `.mo` files, and an empty `.pot`. There is no
   visible change yet.
2. **Extraction**, one PR per group of files. This is mechanical and can run
   in parallel. It includes OSK keycaps and `const` tables.
3. **Language setting**: gschema key, `language.rs`, Settings page, and
   re-exec.
4. **Layouts**: `br` (ABNT2), real `pt` (Portugal), `latam`, `ch-de`, the
   `for_locale` updates, and the `fold()` fixes.
5. **Translations**: `es`, `fr`, `de`, `pt_BR`, `en_GB`, verified on-device
   with the pseudo-locale and German truncation checks.
6. **Guardrails**: lint, visual runs, docs.

---

## 7. Open questions
* Translation source: are machine-drafted `.po` files with native-speaker
  review acceptable, or do we need a community/Launchpad Translations
  workflow?
* Is v1 shell-only, or should the Language page also set the system locale
  (snap `locale-control`) so apps follow it?
* Which extra layouts should ship now beyond `br` and a real `pt`
  (`latam`, `ch-de`, French variants)?
