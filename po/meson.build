# Translations for the gamepad-shell binary (shell/). Only the catalogs
# are built here - the Rust code itself is cargo-built (see the root
# meson.build) and finds them through shell/src/i18n.rs's locale_dir().
#
#   ninja -C build gamepad-shell-pot         # regenerate po/gamepad-shell.pot
#   ninja -C build gamepad-shell-update-po   # merge it into every .po
#
# See po/README.md before touching a translation.
i18n = import('i18n')

i18n.gettext('gamepad-shell',
  preset: 'glib',
  args: [
    '--language=Rust',
    '--from-code=UTF-8',
    '--add-comments=TRANSLATORS',
    '--keyword=gettext',
    '--keyword=ngettext:1,2',
    '--keyword=pgettext:1c,2',
    '--keyword=N_',
    '--package-name=gamepad-shell',
  ],
)

# `meson test` fails on a stale template, an incomplete or invalid
# catalog, an over-long keycap, or an unmarked user-visible literal.
check_i18n_deps = [
  find_program('python3', required: false),
  find_program('xgettext', required: false),
  find_program('msgfmt', required: false),
]
check_i18n_found = true
foreach dep : check_i18n_deps
  check_i18n_found = check_i18n_found and dep.found()
endforeach
if check_i18n_found
  test('check-i18n',
    check_i18n_deps[0],
    args: [meson.project_source_root() / 'tools' / 'check-i18n.py'],
    suite: 'i18n',
    timeout: 120,
  )
endif
