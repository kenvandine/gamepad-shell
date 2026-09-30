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
     `lang`, as today),
  4. **the locale environment (`LANG`, `LANGUAGE`, `LC_*`) of every game and
     app launched afterwards**, on both launch paths (snapd `systemd-run`
     and classic direct spawn), and for Xwayland and the compositor at the
     next session start.
* Every user-visible shell string is translatable, including OSK
  special-key labels and `const` tables.
* Ship complete `es`, `fr`, `de`, `pt_BR` and `en_GB` catalogs,
  AI-translated for now (§4.7), with human review once the feature is
  productized.
* All keyboard layouts that speakers of these languages commonly use (§4.4).
* Documented steps for adding the next language.

**Non-goals (v1)**
* A separate "Region/Formats" setting (for example Spanish UI with Mexican
  formats). In v1 the language determines one full locale (§3.4); a
  separate region setting is a follow-up.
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
Español?"), the shell calls `gamepadd.SetSessionLocale` (§3.4), updates its
own `LANG`/`LANGUAGE`/`LC_*`, and calls `execv("/proc/self/exe", argv)`. The
shell already re-execs itself this way at startup to set `LD_PRELOAD` (see
`main.rs`, `REEXEC_MARKER`), so this is an existing pattern.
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

### 3.4 Locale for launched games and apps
The two launch paths in `shell/src/main.rs` `launch_app()` get their
environment from different places:

| Path | Used when | Environment source |
| --- | --- | --- |
| `open_desktop_entry()` / `open_url()` → snapd userd → `systemd-run --user` | snap (`$SNAP` set), all games including Steam `steam://` | **the systemd user manager's environment**, not the shell's |
| `launch_app_direct()` (`launch_uris_as_manager_with_fds`) | classic `.deb` | the shell process's environment |

Changing only the shell's own environment therefore misses every snap
launch. The shell also cannot change the user manager's environment itself,
because `systemctl` is AppArmor-denied (see `data/gamepad-session.in`). The
change goes through **`gamepadd`**, which runs as root and already serves
privileged requests from the shell over its private D-Bus API
(`gamepadd/src/api.rs`).

**Variables that are set**, from the `language.rs` table:

| Language | `LANG` | `LANGUAGE` |
| --- | --- | --- |
| en_US | `en_US.UTF-8` | `en_US:en` |
| en_GB | `en_GB.UTF-8` | `en_GB:en` |
| de | `de_DE.UTF-8` | `de_DE:de` |
| es | `es_ES.UTF-8` | `es_ES:es` |
| fr | `fr_FR.UTF-8` | `fr_FR:fr` |
| pt_BR | `pt_BR.UTF-8` | `pt_BR:pt` |

* `LC_ALL` and the other `LC_*` variables are **unset**, so they follow
  `LANG` and a stale value cannot override the choice.
* "System default" removes the override and restores the image's default.
* SDL (`SDL_GetPreferredLocales`), Wine/Proton, GTK, Qt and Unity all read
  `LANGUAGE`/`LANG`, so games that follow the system language pick it up.

**New `gamepadd` method** `SetSessionLocale(lang: s, language: s)`, where an
empty value means reset. It applies the locale in three layers:
1. **Persistent, system-wide:** call `org.freedesktop.locale1.SetLocale`
   (systemd-localed), which writes `/etc/default/locale` or
   `/etc/locale.conf`. The systemd user manager imports it when it starts,
   so the compositor, shell, Xwayland and every later launch get it on
   every boot. On Ubuntu Core this needs the snap's **`locale-control`**
   plug (add it to `snap/snapcraft.yaml` with a comment in the existing
   style).
2. **Immediate, running session:** call
   `org.freedesktop.systemd1.Manager.SetEnvironment`/`UnsetEnvironment` on
   the player's running user manager (`/run/user/<uid>/bus`, as that uid).
   The next `systemd-run --user` launch then gets the new locale without a
   reboot.
3. **Classic `.deb`:** the shell also sets `LANG`/`LANGUAGE` in its own
   environment before re-exec (§3.3), which covers `launch_app_direct()`.
   Under GDM, it also calls AccountsService `User.SetLanguage` so the next
   login matches. `data/50-gamepad-settings.rules` grants the polkit action,
   the same way it does for the Time and Network settings.

It returns `(b live, as locale)`: whether the running session picked the
change up, and the `VAR=value` assignments now in effect system-wide. For
a reset, the shell re-execs with that restored locale as its "system
default" rather than its own inherited snapshot, which after a reboot is
the previously persisted explicit locale. The shell sends its stored
choice again at every start, so a partly applied change is retried.

**Spike (in §6 step 0):** under strict confinement, confirm that (a)
`locale-control` lets `gamepadd` reach localed, and (b) `gamepadd` can reach
the user manager's bus. If (b) is blocked, the fallback is to apply layer 1
and then restart the whole session (`gamepadd` restarts `user@<uid>`),
behind a clear "This will close running games" confirmation. A language
change is rare, so this is acceptable.

**Locale data on Ubuntu Core.** Core images ship only `C.UTF-8`, and
`setlocale()` for `es_ES.UTF-8` fails if its data is missing.
* For the shell itself, stage the compiled locales for the six languages in
  the snap and set `LOCPATH` in `gamepad-session`. This also resolves the
  §3.2 `LANGUAGE`-ignored-under-`C` risk.
* Other snaps bring their own locale handling (the desktop extensions'
  launchers). We can't fix that, but the spike records how Steam, an SDL
  game and a GTK game actually behave with `LANG=es_ES.UTF-8` on Core.

**Steam.** Working assumption: Steam honours `LANG` when it starts, so the
session-wide locale above covers it with no Steam-specific code (to be
verified later by the maintainer). Steam only reads it at startup, so
after a language change it follows the new language on its next launch.
If the check shows Steam keeps its own client language instead, fall
back to launching it with `-language <name>` (spanish, french, german,
brazilian, english) through the gamepadui launch override, or to setting
its `Language` registry value through the `steam-shortcuts` access.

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
  3. show the restart confirmation (§3.3). On confirm, call
     `SetSessionLocale` (§3.4) and re-exec.
* At every shell startup, if the stored key and the environment the shell
  inherited disagree (for example after a failed call or a restored
  backup), call `SetSessionLocale` again so the key stays authoritative.
* The table in `language.rs` stores, for each language: tag, native name,
  badge, default layout, `LANG`, `LANGUAGE`, and Steam language name.
* Missing-schema fallback: follow the pattern in `osk/prefs.rs`, where an
  older installed schema without the key falls back to in-memory values.

### 4.4 Keyboard layouts
The existing layouts deliberately simplify real hardware layouts: they use
a US-style number row unless the real one is useful, and accents are
reachable through long-press. New layouts follow the same `LettersSpec`
conventions (see the `LAYOUTS` comments in `osk/layout.rs`).

| id | Name (native) | For | lang (dictionary) | Status |
| --- | --- | --- | --- | --- |
| `us` | English (US) | en_US | en | exists |
| `gb` | English (UK) | en_GB, en_IE | en | exists |
| `de` | Deutsch | de_DE, de_AT | de | exists |
| `ch` | Deutsch (Schweiz) | de_CH | de | **new**: QWERTZ, `ü ö ä` plus `è é à` on shifted keys, no `ß` key |
| `fr` | Français | fr_FR | fr | exists |
| `be` | Français (Belgique) | fr_BE | fr | **new**: AZERTY variant (`µ`, `³`, different punctuation) |
| `ch-fr` | Français (Suisse) | fr_CH | fr | **new**: the `ch` QWERTZ layout with `è é à` unshifted |
| `ca-fr` | Français (Canada) | fr_CA | fr | **new**: Canadian Multilingual Standard, QWERTY with `é è à ç ù` on keys |
| `es` | Español | es_ES | es | exists (see the audit below) |
| `latam` | Español (Latinoamérica) | es_MX, es_AR, es_CO, es_CL, es_* ≠ es_ES | es | **new**: `ñ`, `¿¡`, `{[ }]` on row 2 |
| `br` | Português (Brasil) | pt_BR | pt | **new**: ABNT2 |
| `pt` | Português (Portugal) | pt_PT | pt | **rework**: today it is US plus `ç`; make it the real PT layout |

Proposed letter rows (verify each against the xkb symbols files, then adapt
to the shell's conventions):
* `br`: row1 ``… p ´` [{``, row2 `… l ç ~^ ]}`, row3 `\| z … m ,< .> ;: /?`
* `pt`: row1 ``… p +* ´` ``, row2 `… l ç ºª ~^`, row3 `<> z … m ,; .: -_`
* `latam`: row1 `… p ´¨ +*`, row2 `… l ñ {[ }]`, row3 `<> z … m ,; .: -_`
* `ch`: row1 `q w e r t z u i o p ü ¨!`, row2 `… l ö ä $£`, row3 `<> y … m ,; .: -_`
* `ch-fr`: like `ch`, with row1 ending `p è ¨!` and row2 ending `l é à`
* `be`: like `fr`, with row1 ending `^¨ $*` and row2 ending `m ù µ£`
* `ca-fr`: row1 `… p ^¨ çÇ`, row2 `… l ;: èÈ àÀ`, row3 `ùÙ z … m ,' ." éÉ`

Also:
* **Audit the existing `es` and `de` layouts** against real ES/DE hardware.
  For example, `es` currently puts `¡¿ ºª ç` on row 1, whereas real ES has
  `` `^ +* `` there and `´¨ ç` on row 2. Fix anything that would surprise a
  native typist.
* Update `for_locale`: `pt_BR` → `br`, `pt_PT` → `pt`, `de_CH` → `ch`,
  `fr_CH` → `ch-fr`, `fr_BE` → `be`, `fr_CA` → `ca-fr`, `es_ES` → `es`, any
  other `es_*` → `latam`. Add a test for each.
* Badges must be unique and at most 2–3 characters, for example `BR PT LA
  CH CF BE CA`. Check them against `osk-layout-badge` styling.
* Check every new layout against `all_typable_chars()`, so `vkbd.rs`'s
  generated keymap covers characters like `µ`, `³`, `¨` and `´`. Also check
  that `swipe.rs`/`nav.rs` geometry copes with 13-key rows.
* Picking a language enables its main layout only: `es` → `es`, `pt_BR` →
  `br`, `fr` → `fr`, and so on. Regional variants appear in Settings >
  Keyboard, so users can enable them.
* Follow-up (not in this group): `us-intl` (US International with dead
  keys), Dvorak and Colemak.

### 4.5 Dictionaries and prediction
* All six locales already have dictionaries: `en` covers en_US and en_GB,
  and `pt.txt` is already Brazilian. No regeneration is needed. Update
  `data/osk/dict/README.md` to say that the `pt` list is Brazilian-dominant.
* New layouts reuse existing dictionaries through `lang`: `br`/`pt` → `pt`,
  `latam` → `es`, `ch` → `de`, and `be`/`ch-fr`/`ca-fr` → `fr`. Swiss German
  writes `ss` instead of `ß`, which the `fold()` fix below handles.
* European Portuguese has no separate FrequencyWords list (the `pt` list is
  mostly Brazilian). This is acceptable for v1; a `pt_PT` list is a
  follow-up.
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

### 4.7 Translations (AI now, human review later)
* Generate `es`, `fr`, `de`, `pt_BR` and `en_GB` `.po` files with AI from
  the `.pot`. Supply each msgid's `TRANSLATORS:` comments and context, a
  short product description, and a **per-language glossary** in
  `po/glossary/<lang>.md`. The glossary uses existing GNOME/Ubuntu terms
  (for example Settings → Einstellungen/Configuración/Paramètres/
  Configurações), so wording matches the rest of the system.
* Header: `Last-Translator: AI draft (unreviewed)` plus an
  `X-Review-Status: machine` line. Do **not** mark entries `#, fuzzy`,
  because `msgfmt` drops fuzzy entries and they would not ship. A
  `po/README.md` records that every catalog is an unreviewed AI draft and
  describes the future human-review workflow.
* Automated checks, which make AI drafts safe to ship:
  * `msgfmt --check --statistics` (format and plural-form correctness);
  * a script checking that every `{name}` placeholder in a msgid appears
    exactly once in its msgstr;
  * a keycap length limit for `pgettext("keycap", …)` entries;
  * 100% translated coverage for each shipped language.
* Visual pass in the nested session for each language (§5). Fix truncation
  by shortening the translation, or by letting the layout ellipsize/wrap.
* Refresh the AI drafts whenever the `.pot` changes (part of the
  string-freeze step before a release).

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
0. **Spikes** (decide before building on them):
   * (a) `LANGUAGE`/`LANG` translation in the strict core26 snap, with
     staged locales and `LOCPATH`;
   * (b) shell self re-exec with the compositor;
   * (c) `gamepadd` → localed (`locale-control`) and → the user manager's
     `SetEnvironment`, and how Steam, an SDL game and a GTK game behave
     with the new `LANG` on Core (Steam's check is deferred, §3.4).
1. **Plumbing**: `i18n.rs` (glib-sys and libc externs), `po/` and meson,
   `.deb`/snap install of the `.mo` files and staged locales, and an empty
   `.pot`. There is no visible change yet.
2. **Extraction**, one PR per group of files. This is mechanical and can
   run in parallel. It includes OSK keycaps and `const` tables.
3. **Language setting**: gschema key, `language.rs`, Settings page,
   `gamepadd` `SetSessionLocale`, snap plugs, polkit rule, and re-exec.
4. **Layouts**: new `br`, `latam`, `ch`, `ch-fr`, `be` and `ca-fr`,
   reworked `pt`, audited `es`/`de`, `for_locale` updates, and `fold()`
   fixes.
5. **Translations**: AI-drafted `es`, `fr`, `de`, `pt_BR` and `en_GB` with
   glossaries and automated checks (§4.7), verified in the nested session
   and on-device.
6. **Guardrails**: lint, visual runs, docs.

---


## 7. Decisions and remaining questions
**Decided**
* Translations are AI-drafted for now, with human review once the feature
  is productized (§4.7).
* The language applies to the whole session, not just the shell. Games and
  apps launched afterwards get matching `LANG`/`LANGUAGE`, and the locale
  persists system-wide (§3.4).
* Layouts: add `br`, `latam`, `ch`, `ch-fr`, `be` and `ca-fr`, and rework
  `pt` (§4.4).

**Still open (the spikes answer these)**
* Whether `gamepadd` can update the running user manager's environment
  under strict confinement, or whether a language change needs a full
  session restart.
* Whether Steam honours `LANG` at startup, as assumed (§3.4). The
  maintainer will check; the `-language`/registry fallback is only
  needed if it doesn't.

## 8. Implementation status

Implemented in the first i18n PR (everything below is in the tree):

* `shell/src/i18n.rs`, `shell/src/language.rs`, Settings > Language
  (`settings_language_ui.rs`), the `language` gschema key, and the
  startup/re-exec flow in `main.rs`.
* `gamepadd` `SetSessionLocale` (`gamepadd/src/locale.rs`): an allowlist,
  localed persistence (saving the original locale for "System default"),
  and a best-effort `UnsetAndSetEnvironment` on the caller's user manager
  over its private socket. Snap plugs `locale-control` and
  `user-systemd-private`.
* The new keyboard layouts, `for_locale()` mappings and prediction folding.
* String extraction across the shell, `po/` (meson, POTFILES, `.pot`),
  AI-drafted `de`, `es`, `fr`, `pt_BR` and `en_GB` catalogs with
  glossaries, `tools/check-i18n.py`, and English-pinned visual tests.

Not done, needs a device:

* Spike (a): the snap does not stage compiled locales yet. The shell's
  translations still work without them, because `set_locale_from_env()`
  falls back to `C.UTF-8` and gettext honours `LANGUAGE`. But number and
  date formatting stay in the C locale inside the snap until locales are
  staged (with `LOCPATH`).
* Spikes (b) and (c): re-exec under the compositor; whether AppArmor lets
  `gamepadd` reach `/run/user/<uid>/systemd/private`; and Steam
  following `LANG`.
* The `user-systemd-private` system-files plug needs a store declaration
  before it can be auto-connected.

