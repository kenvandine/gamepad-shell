session_script = configure_file(
  input: 'gamepad-session.in',
  output: 'gamepad-session',
  configuration: conf,
  install: true,
  install_dir: bindir,
  install_mode: 'rwxr-xr-x',
)

configure_file(
  input: 'gamepad.desktop.in',
  output: 'gamepad.desktop',
  configuration: conf,
  install: true,
  install_dir: datadir / 'wayland-sessions',
)

install_data('apps.list', install_dir: pkgdatadir)
install_data('keyboard-passthrough.list', install_dir: pkgdatadir)
install_data('native-gamepad.list', install_dir: pkgdatadir)

# A short 440Hz sine tone (0.6s, mono, 20ms fade in/out to avoid a click)
# played by Settings > Audio's "Test Audio Output" button
# (shell/src/settings_audio_ui.rs) via `paplay --device=<sink>` - see
# that module's own doc comment for why a bundled asset was chosen over
# generating a tone at runtime.
install_data('test-tone.wav', install_dir: pkgdatadir)

# Per-language word lists for the on-screen keyboard's suggestions and
# swipe typing (shell/src/osk/predict.rs) - see osk/dict/README.md for
# their source and license. Installed as a directory so adding a
# language is just dropping in another <lang>.txt.
install_subdir('osk/dict', install_dir: pkgdatadir / 'osk', exclude_files: ['README.md'])

# Loaded at runtime by shell/src/main.rs's load_style() - see that
# function's comment for the installed-vs-source-tree fallback.
install_data('../shell/style.css', install_dir: pkgdatadir)

# OEM themes (shell/src/theme.rs); the built-in default is "ubuntu"; others come
# from a content snap (snapcraft.yaml's `theme` plug) or GAMEPAD_THEME.
install_subdir('themes', install_dir: pkgdatadir)

install_data(
  'gamepad-install-snaps.sh',
  install_dir: pkgdatadir,
  install_mode: 'rwxr-xr-x',
)

install_data(
  'gamepad-install-snaps.service',
  install_dir: '/usr/lib/systemd/system',
)

install_data(
  'gamepad-remove-unwanted-snaps.sh',
  install_dir: pkgdatadir,
  install_mode: 'rwxr-xr-x',
)

install_data(
  'gamepad-remove-unwanted-snaps.service',
  install_dir: '/usr/lib/systemd/system',
)

# The binary itself is built separately via cargo (see btinputd/ and
# debian/rules) - this unit file is a plain data file like the others
# above, so it goes through the same meson install path even though its
# ExecStart is not built by this meson project.
install_data(
  'gamepad-btinputd.service',
  install_dir: '/usr/lib/systemd/system',
)

# Same reasoning as gamepad-btinputd.service just above - see gamepadd/
# and debian/rules for where the binary itself actually gets built.
install_data(
  'gamepadd.service',
  install_dir: '/usr/lib/systemd/system',
)

# GDM-free launch path for a device with no display manager - see this
# unit's own comment. Templated (not install_data like the unit above)
# because it needs @BINDIR@, the same as gamepad-session/gamepad.desktop.
configure_file(
  input: 'gamepad-shell@.service.in',
  output: 'gamepad-shell@.service',
  configuration: conf,
  install: true,
  install_dir: '/usr/lib/systemd/system',
)

install_data(
  'gamepad-portals.conf',
  install_dir: datadir / 'xdg-desktop-portal',
)

install_data(
  'com.ubuntu.Gamepad.gschema.xml',
  install_dir: datadir / 'glib-2.0/schemas',
)

# Gaming-optimized gsettings defaults (dark theme, no titlebar buttons,
# curated launcher sort order) - packaged separately as gamepad-settings
# (debian/gamepad-settings.install) since it is pure config, not code, but
# built from this same source tree since it is only useful with the shell.
# The `:gamepad` per-desktop override sections apply only when
# XDG_CURRENT_DESKTOP contains "gamepad" (see data/gamepad-session.in),
# resolved by GSettings at lookup time, not glib-compile-schemas time.
install_data(
  '20_gamepad-settings.gschema.override',
  install_dir: datadir / 'glib-2.0/schemas',
)

install_data(
  'examples/autologin.conf',
  'examples/session.conf',
  install_dir: pkgdatadir / 'examples',
)

# Read by miral::DisplayConfiguration (see compositor/main.cpp). Fixes a
# QEMU virtio-gpu quirk where the emulator's preferred mode defaults to
# 720x400 regardless of the panel size it was started with; harmless on
# real hardware, which reports its native mode as preferred correctly.
install_data(
  'gamepad-compositor.display',
  install_dir: sysconfdir / 'xdg',
)

# Lets Settings > Time and Settings > Network (static IP) act without a
# polkit authentication agent, which this session does not run - see the
# comment in the rules file itself.
install_data(
  '50-gamepad-settings.rules',
  install_dir: datadir / 'polkit-1/rules.d',
)
