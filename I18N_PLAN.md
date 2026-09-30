# Gamepad Shell — internationalization and language selection plan

Today the shell has **no i18n layer at all**: every user-facing string in
`shell/src/*.rs` is a hardcoded English `&'static str`, and "keyboard layout"
(`shell/src/osk/layout.rs`) is the only thing that varies by language.

This plan adds a real language setting that drives UI translation, keyboard
layouts, and on-screen-keyboard word prediction together, and ships the first
set of locales: **Spanish (es), French (fr), German (de), Brazilian
Portuguese (pt_BR), British English (en_GB) and American English (en_US)**.

`en_US` is the shell's existing source-string language (no translation work,
just a formal locale entry so it's selectable like any other); `en_GB` is a
genuine translation (spelling only: colour/favourite/etc.) of the same
strings, and already has its own keyboard layout (`id: "gb"`). `pt_BR` is one
language, not two — the request's separate "pt_BR" and "BR" both refer to
Brazilian Portuguese.

---

## 1. Current state (what exists today)

| Piece | State | Where |
| --- | --- | --- |
| Keyboard layouts | 9 built in: `us, gb, de, fr, es, it, pt, sv, fi` | `shell/src/osk/layout.rs` `LAYOUTS` |
| Word-suggestion dictionaries | 8 shipped: `en, de, fr, es, it, pt, sv, fi` | `data/osk/dict/<lang>.txt` |
| Layout auto-pick from locale | `layout::for_locale()`, used once at first run | `shell/src/osk/prefs.rs:63` |
| UI string translation | **None** — no gettext/fluent, no `.pot`, no `tr()`/`gettext()` calls anywhere | whole of `shell/src/` |
| Language selector in Settings | **None** | `shell/src/settings_ui.rs` (7 categories: about, network, bluetooth, display, time, keyboard, perf/audio/app-store) |
| Build/packaging i18n | **None** — no `po/` dir, no `i18n.merge_file()`/`i18n.gettext()` in any `meson.build`, desktop file not marked translatable | `meson.build`, `data/meson.build`, `debian/` |

So this is greenfield work on the translation side, and an extension on the
layout/dictionary side (which already has the right shape — just needs more
entries and de-duplication against the new language setting).

---

## 2. Goals and non-goals

**Goals**
* One GSettings-backed "Language" the user picks in Settings, that drives:
  1. which `.mo` catalog GTK/gettext loads for every shell string,
  2. the default keyboard layout offered (without forcing it — layouts stay
     independently toggleable, as today),
  3. which dictionary `osk/predict.rs` loads for suggestions/swipe.
* Every user-visible string in `shell/src/` wrapped for extraction and
  translation.
* Ship complete `es`, `fr`, `de`, `pt_BR` and `en_GB` translations (`en_US`
  is the source language already, see above), and the keyboard
  layouts/dictionaries each needs.
* A documented, low-friction path for adding language N+1 later (the request
  says "we can add more later" — this must not be a one-off hack).

**Non-goals (this round)**
* Translating game/app content, snap store catalog copy, or third-party app
  names — out of the shell's control.
* Right-to-left layout support — none of the requested locales need it; tracked
  as a follow-up if Arabic/Hebrew are ever requested.
* Per-app keyboard-layout memory — out of scope, unrelated to language
  selection.

---

## 3. Architecture decision: gettext

Use **GNU gettext** via the `gettext-rs` crate (bindings to the system
`gettext()`/`ngettext()`), not a Rust-native framework (Fluent, `rust-i18n`,
etc.). Rationale, specific to this project:

* It's already a GTK4/libadwaita/Wayland Linux desktop shell built with
  **meson** (`compositor/meson.build`, `data/meson.build`) and packaged with
  **debian/rules** + **snapcraft.yaml** — meson's `i18n` module
  (`i18n.gettext()`) and Debian's `debhelper` both have first-class,
  zero-extra-tooling gettext support. This is what every GNOME/Ubuntu shell
  component does.
* GLib itself (already a dependency via `gio`/`glib` crates) resolves the
  running locale via `LANGUAGE`/`LC_ALL`/`LANG`, the same environment
  `glib::language_names()` already reads in `osk/prefs.rs:63` — no new
  locale-detection code needed, just reuse it.
* `.po` files are diffable, mergeable text, and translators (including
  volunteer/community ones) already know the format; a custom JSON/Fluent
  format would need new tooling for no benefit here.
* Desktop file translation (`data/gamepad.desktop.in`) is a solved problem
  with `i18n.merge_file()` using the same `po/` directory — one translation
  pipeline for both the compiled binary and the `.desktop` entry.

Crate: `gettext-rs` (with the `gettext-system` feature, binding to the
platform's `libintl`). Add to `shell/Cargo.toml`.

---

## 4. Work breakdown

### 4.1 Build/packaging plumbing
* Add `po/` at repo root: `po/POTFILES.in` (list of `shell/src/*.rs` and
  `data/gamepad.desktop.in`), `po/LINGUAS` (`es fr de pt_BR en_GB` — `en_US`
  is the untranslated source language and does not get a `.po` file), and a
  `po/meson.build` calling `i18n.gettext('gamepad-shell', preset: 'glib')`.
* `meson.build`: `subdir('po')` before `subdir('data')`, wire the textdomain
  name (`gamepad-shell`) and installed locale dir
  (`datadir / 'locale'`) into `conf` so `shell/src/main.rs` can
  `bindtextdomain()` against the same path whether installed or run from the
  source tree (mirroring the existing `GAMEPAD_PKGDATADIR` env-var fallback
  pattern in `osk/predict.rs`'s `dict_dirs()`).
* `data/gamepad.desktop.in`: mark `Name`/`Comment` translatable
  (`_Name=`/`_Comment=` is the classic intltool style, but with meson's
  `i18n.merge_file()` the `[Desktop Entry]` keys are auto-translated from
  `po/*.po` `Name`/`Comment` msgids — use that, it needs no `_` prefix).
* `debian/rules` / `debian/gamepad-shell.install`: install
  `usr/share/locale/*/LC_MESSAGES/gamepad-shell.mo` (standard debhelper
  gettext support via `dh_installpo`/meson's own install step — should be
  close to free once meson owns the `po/` target).
* `snap/snapcraft.yaml`: confirm the snap's `stage` includes
  `usr/share/locale` (check present `stage`/`prime` filters that might
  currently exclude locale data as dead weight).

### 4.2 String extraction in `shell/src/`
* Add a small `shell/src/i18n.rs`: calls `bindtextdomain`,
  `textdomain("gamepad-shell")`, `bind_textdomain_codeset(.., "UTF-8")` once
  at startup (from `main.rs`), and re-exports `gettextrs::gettext` as a short
  alias — likely `t()` or keep the conventional `gettext()`/macro `tr!()` —
  to keep call sites terse given how much string literal surface exists
  (`settings_*_ui.rs`, `hud.rs`, `qam_ui.rs`, `status_ui.rs`,
  `app_store_ui.rs`, `controller_test_ui.rs`, `edge_gesture_overlay.rs`,
  `volume_osd.rs`, the `CONTROLLER_HELP` tables in `settings_keyboard_ui.rs`
  and similar screens, etc. — essentially every `_ui.rs`/`.rs` file with
  `gtk::Label::new(Some("..."))`/`.set_label("...")`/`.set_tooltip_text(...)`
  calls).
* This is the single largest chunk of work by file count (not complexity):
  every hardcoded label, button text, tooltip, and error/status string needs
  wrapping. Do it file-by-file, verified against a `cargo build` that would
  otherwise be silent about a missed string (nothing checks this
  automatically — see §5 for a lint to add).
* Strings with runtime-interpolated data (`format!("{name}: {}", ...)` as in
  `settings_keyboard_ui.rs`'s `toggle_label()`) need gettext's positional
  reordering support — use `gettext!("{0}: {1}", name, state)`-style calls
  (the crate supports this) rather than raw `format!`, since word order
  varies by language.
* Plural forms (counts of apps, devices, etc., if any exist — audit
  `app_catalog.rs`/`bluetooth_manager.rs` output strings) use `ngettext`.
* Leave developer-facing `tracing::debug!`/`tracing::warn!` log lines and
  GSettings/D-Bus internal identifiers untranslated — only user-visible GTK
  widget text is in scope.

### 4.3 Language setting (GSettings + Settings UI)
* New gschema key in `data/com.ubuntu.Gamepad.gschema.xml`, next to the
  existing `osk-*` keys:
  ```xml
  <key name="language" type="s">
    <default>''</default>
    <summary>UI language</summary>
    <description>
      BCP-47/POSIX-style language tag (e.g. "es", "pt_BR", "en_GB").
      Empty string means "follow the system locale" - see
      shell/src/i18n.rs's resolve().
    </description>
  </key>
  ```
* New `shell/src/language.rs` (parallel to `osk/prefs.rs`): a small
  `Prefs`-like wrapper exposing `current()`, `set(tag)`, `available()` (the
  six shipped locales + "System default"), and a `connect_changed`
  callback — same shape as `osk::prefs::Prefs` so `settings_*_ui.rs` code
  that already knows that pattern reads naturally.
* New Settings page (or a section in an existing page — **recommend a new
  top-level "Language" category** in `settings_ui.rs`'s `Category` list,
  between "display" and "keyboard", since it's now a peer concern to both)
  listing the 6 locales + "System default" as tappable rows, same visual
  style as `settings_keyboard_ui.rs`'s layout rows (badge + name + checkmark).
* On change: call `textdomain`/re-bind and force a full-tree label refresh.
  GTK4 has no built-in "re-translate all labels" — the shell must either
  (a) restart the shell process (simplest, matches how e.g. GNOME Settings'
  "Region & Language" already tells you a logout is needed), or
  (b) keep every label's msgid alongside the built widget and re-set text on
  a language-changed signal (matches the existing `connect_changed`/`refresh`
  pattern already used for keyboard prefs, but is much more invasive across
  every `_ui.rs` file).
  **Recommend (a) for v1**: prompt "Restart the shell to apply <language>?"
  with an immediate `systemctl --user restart` of the shell service (already
  used as a session-managed unit, see `data/gamepad-shell@.service.in`), and
  revisit live-reload only if user feedback demands it.

### 4.4 Keyboard layouts — filling out the six locales
* `de`, `fr`, `es` layouts **already exist** and are correct/complete — no
  new layout work needed for those three.
* `en_US` (`id: "us"`) and `en_GB` (`id: "gb"`) **already exist** — no
  layout work needed for either.
* `pt_BR`: the existing `pt` layout (`id: "pt"`) is Portuguese-Portugal-ish
  QWERTY already usable for Brazil (Brazil's real hardware layout,
  ABNT2, differs mainly in a couple of extra keys `Ç`/`´`/`~` dead keys that
  the existing letters spec already covers via long-press alternates
  elsewhere in the file — verify against `all_typable_chars()`/the
  long-press alternate table, and add a distinct `pt-br` `LayoutSpec` only if
  a real difference is found; otherwise just point the `pt_BR` language
  setting at the existing `pt` layout + a new `pt_BR`-specific dictionary,
  see below).
* Net new layout work: **none expected**, pending the `pt_BR` ABNT2 check
  above. Update `for_locale()`'s doc comment/tests if a `pt-br` id is added.

### 4.5 Word-suggestion dictionaries
* `de`, `fr`, `es`, `pt` (as a `pt_BR` stand-in) dictionaries **already
  ship** (`data/osk/dict/{de,fr,es,pt}.txt`) and already pass
  `predict.rs`'s `shipped_dictionaries_load()` test (>10k words each).
* `en` already ships and covers both `en_US` and `en_GB`
  (`layout::for_locale` already maps `en_GB` to the `gb` *layout*, but
  dictionary lookup is by `Layout::lang`, which is `"en"` for both `us` and
  `gb` — no separate `en-gb` word list needed; British/American spelling
  differences are a nice-to-have, not required for this pass).
* **Action needed**: verify/refresh `data/osk/dict/pt.txt` is actually
  Brazilian-Portuguese-frequency-ranked (not European Portuguese) per
  `data/osk/dict/README.md`'s sourcing method, since `pt_BR` is explicitly
  requested; if the current list is European Portuguese frequency data,
  regenerate from a pt-BR corpus and consider renaming/adding `pt-br.txt`
  distinct from a future `pt-pt.txt`, updating `Layout::lang`/`for_locale`
  accordingly.
* No brand-new dictionary files required beyond that verification — this
  part of the feature is largely already done.

### 4.6 `for_locale` / language-setting interplay
* Currently `osk/prefs.rs:63` calls `layout::for_locale` directly off
  `glib::language_names()` once, to seed the initial enabled layout.
  Change this to prefer the **explicit `language` GSettings value** (§4.3)
  when set, falling back to system locale detection only when it's empty —
  so picking "Español" in Settings also nudges the default keyboard layout
  to `es`, while leaving the user free to still enable other layouts
  independently (unchanged behavior otherwise).

---

## 5. Tooling / guardrails to add alongside the feature

* A `cargo xtask i18n-lint` (or a short shell script under `tools/`) that
  greps `shell/src/**/*.rs` for `gtk::Label::new(Some("` /
  `.set_label("` / `.set_text("` / `.set_tooltip_text(Some("` literals **not**
  wrapped in the new translation call, so future PRs can't silently
  reintroduce untranslated strings. Wire it into `tests/meson.build` or CI
  the same way other quality gates run today.
* Extend `data/osk/dict/README.md` and `shell/src/osk/layout.rs`'s existing
  "drop a word list into data/osk/dict/" comment (line 14) with the actual
  steps once the language-setting indirection exists (adding a language now
  means: add dictionary, optionally add/verify layout, add to
  `po/LINGUAS`, add to the new `language.rs` list of offered languages).
* `po/` needs a `.pot` regeneration step (`ninja gamepad-shell-pot` via
  meson's i18n module) documented in `README.md`/`docs/` for translators.

---

## 6. Suggested sequencing (so it lands as reviewable increments)

1. **Plumbing**: `po/` + meson/debian wiring, `shell/src/i18n.rs`,
   `gettext-rs` dependency, empty `.pot` — no visible behavior change yet,
   but unblocks everything else and is easy to review in isolation.
2. **String extraction pass**, file by file (`settings_*_ui.rs` first since
   it's what the language selector itself lives in, then `hud.rs`,
   `qam_ui.rs`, `status_ui.rs`, `app_store_ui.rs`, the rest) — mechanical,
   high file-count, low risk; can be parallelized across files since each is
   independent.
3. **Language GSettings key + `language.rs` + Settings "Language" page**
   (§4.3), wired to the restart-to-apply flow.
4. **Layout/dictionary verification** (§4.4/§4.5) — mostly confirming
   existing assets are correct for `pt_BR`/`en_GB` rather than building new
   ones, plus wiring `for_locale` to the new setting (§4.6).
5. **Translate**: generate the `.pot`, produce/commission `es.po`, `fr.po`,
   `de.po`, `pt_BR.po`, `en_GB.po` (en_GB is mostly a thin diff of spelling
   from the source English strings; `en_US` needs no `.po` at all), build
   `.mo`s, verify each in the running shell.
6. **Guardrail lint** (§5) added last, once the extraction pass sets the
   pattern it should enforce.

---

## 7. Open questions before implementation starts

* Who produces/reviews the actual `.po` translations — machine-translated
  first draft acceptable, or do real speakers review before merge?
* Confirm the "restart the shell to apply a language change" UX (§4.3) is
  acceptable, versus investing in live-reload now.
