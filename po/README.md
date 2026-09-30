# Translations

The shell's user interface strings, in GNU gettext format (domain
`gamepad-shell`). Only `shell/` is translated; the compositor has no UI
text of its own.

| File | What it is |
| --- | --- |
| `LINGUAS` | Languages with a catalog (`en_US` is the source language) |
| `POTFILES` | Source files containing translatable strings (generated) |
| `gamepad-shell.pot` | Template: every translatable string (generated) |
| `<lang>.po` | One translation per language |
| `glossary/<lang>.md` | Terminology each translation must use consistently |

## Current status: machine drafts

Every `.po` here is an **AI-drafted, unreviewed** translation, marked in
its header with `X-Review-Status: machine` and `Last-Translator: AI draft
(unreviewed)`. They are good enough to ship behind the Settings >
Language page (which says so), but they need a native-speaker review
before this is productized. Reviewers: fix the strings, follow the
glossary (or update it), then change the header to
`X-Review-Status: reviewed` with your name as `Last-Translator`.

## Marking strings (developers)

Use `shell/src/i18n.rs`:

```rust
use crate::i18n::{fmt, gettext, ngettext, pgettext, N_};

label.set_text(&gettext("Battery"));
// Short or ambiguous words get a context:
button.set_label(&pgettext("switch state", "On"));
// Named placeholders, never string concatenation:
fmt(&gettext("Connected to {network}"), &[("network", &ssid)]);
// Plurals:
fmt(&ngettext("{n} device", "{n} devices", n as u64), &[("n", &n)]);
// In const tables mark with N_ and translate when rendering:
const ITEMS: &[&str] = &[N_("Restart"), N_("Power Off")];
gettext(ITEMS[0]);
```

Add a `// TRANSLATORS:` comment on the line before a call whenever the
meaning, a placeholder, or a length limit isn't obvious. Keys on the
on-screen keyboard use the `keycap` context and must stay very short.

Never translate log messages, IDs, icon names or settings keys. Language
names in Settings > Language are always shown in their own language.

## Workflow

```sh
tools/check-i18n.py --update   # refresh POTFILES + .pot, merge into .po files
tools/check-i18n.py            # CI check: coverage, msgfmt --check, lint
```

The check also runs as `meson test --suite i18n`. It needs an xgettext
that can parse Rust (gettext 0.24+); with an older one it skips the
template-freshness check and validates the committed `.pot` instead.

With a meson build directory, `ninja -C build gamepad-shell-pot` and
`ninja -C build gamepad-shell-update-po` do the same regeneration; the
catalogs are compiled and installed to `share/locale` by `meson install`.

To try a translation without changing the setting, run the shell with
`LANGUAGE=fr` (and `GAMEPAD_LOCALEDIR=<build>/po` to use freshly built
catalogs).

## Adding a language

1. Add a row to `LANGUAGES` in `shell/src/language.rs` (tag, native name,
   badge, keyboard layout, `LANG`, `LANGUAGE`).
2. Add the same `(LANG, LANGUAGE)` pair to `ALLOWED` in
   `gamepadd/src/locale.rs`.
3. Add the tag as a `<choice>` of the `language` key in
   `data/com.ubuntu.Gamepad.gschema.xml`.
4. Make sure a keyboard layout exists for it (`shell/src/osk/layout.rs`,
   plus `for_locale()`) and a prediction dictionary
   (`data/osk/dict/<lang>.txt`).
5. Add the tag to `LINGUAS`, create `<tag>.po` with
   `msginit -i gamepad-shell.pot -l <tag> --no-translator`, write
   `glossary/<tag>.md`, and translate.
6. `tools/check-i18n.py` and `cargo test -p gamepad-shell language` must
   pass; the tests there check that all of the above agree.
