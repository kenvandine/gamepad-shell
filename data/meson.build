session_script = configure_file(
  input: 'ubuntu-handheld-session.in',
  output: 'ubuntu-handheld-session',
  configuration: conf,
  install: true,
  install_dir: bindir,
  install_mode: 'rwxr-xr-x',
)

configure_file(
  input: 'ubuntu-handheld.desktop.in',
  output: 'ubuntu-handheld.desktop',
  configuration: conf,
  install: true,
  install_dir: datadir / 'wayland-sessions',
)

install_data('apps.list', install_dir: pkgdatadir)

install_data(
  'com.ubuntu.HandheldShell.gschema.xml',
  install_dir: datadir / 'glib-2.0/schemas',
)

install_data(
  'examples/autologin.conf',
  'examples/session.conf',
  install_dir: pkgdatadir / 'examples',
)
