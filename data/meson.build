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
install_data('keyboard-passthrough.list', install_dir: pkgdatadir)
install_data('native-gamepad.list', install_dir: pkgdatadir)

# Loaded at runtime by shell/src/main.rs's load_style() - see that
# function's comment for the installed-vs-source-tree fallback.
install_data('../shell/style.css', install_dir: pkgdatadir)

install_data(
  'ubuntu-handheld-install-snaps.sh',
  install_dir: pkgdatadir,
  install_mode: 'rwxr-xr-x',
)

install_data(
  'ubuntu-handheld-install-snaps.service',
  install_dir: '/usr/lib/systemd/system',
)

install_data(
  'ubuntu-handheld-remove-unwanted-snaps.sh',
  install_dir: pkgdatadir,
  install_mode: 'rwxr-xr-x',
)

install_data(
  'ubuntu-handheld-remove-unwanted-snaps.service',
  install_dir: '/usr/lib/systemd/system',
)

# The binary itself is built separately via cargo (see btinputd/ and
# debian/rules) - this unit file is a plain data file like the others
# above, so it goes through the same meson install path even though its
# ExecStart is not built by this meson project.
install_data(
  'ubuntu-handheld-btinputd.service',
  install_dir: '/usr/lib/systemd/system',
)

install_data(
  'ubuntu-handheld-portals.conf',
  install_dir: datadir / 'xdg-desktop-portal',
)

install_data(
  'com.ubuntu.HandheldShell.gschema.xml',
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
  'ubuntu-handheld-compositor.display',
  install_dir: sysconfdir / 'xdg',
)

# Lets Settings > Time and Settings > Network (static IP) act without a
# polkit authentication agent, which this session does not run - see the
# comment in the rules file itself.
install_data(
  '50-ubuntu-handheld-settings.rules',
  install_dir: datadir / 'polkit-1/rules.d',
)
