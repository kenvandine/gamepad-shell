gtk_dep = dependency('gtk4', version: '>= 4.10')
adw_dep = dependency('libadwaita-1', version: '>= 1.4')
layer_shell_dep = dependency('gtk4-layer-shell-0', version: '>= 1.0')
wayland_client_dep = dependency('wayland-client')
gio_unix_dep = dependency('gio-unix-2.0')
xkbcommon_dep = dependency('xkbcommon')
libnm_dep = dependency('libnm')

wayland_scanner = find_program('wayland-scanner')

foreign_toplevel_xml = files('protocol/wlr-foreign-toplevel-management-unstable-v1.xml')

foreign_toplevel_code = custom_target('foreign-toplevel-code',
  input: foreign_toplevel_xml,
  output: 'wlr-foreign-toplevel-management-unstable-v1-protocol.c',
  command: [wayland_scanner, 'private-code', '@INPUT@', '@OUTPUT@'],
)

foreign_toplevel_header = custom_target('foreign-toplevel-header',
  input: foreign_toplevel_xml,
  output: 'wlr-foreign-toplevel-management-unstable-v1-client-protocol.h',
  command: [wayland_scanner, 'client-header', '@INPUT@', '@OUTPUT@'],
)

virtual_keyboard_xml = files('protocol/virtual-keyboard-unstable-v1.xml')

virtual_keyboard_code = custom_target('virtual-keyboard-code',
  input: virtual_keyboard_xml,
  output: 'virtual-keyboard-unstable-v1-protocol.c',
  command: [wayland_scanner, 'private-code', '@INPUT@', '@OUTPUT@'],
)

virtual_keyboard_header = custom_target('virtual-keyboard-header',
  input: virtual_keyboard_xml,
  output: 'virtual-keyboard-unstable-v1-client-protocol.h',
  command: [wayland_scanner, 'client-header', '@INPUT@', '@OUTPUT@'],
)

virtual_pointer_xml = files('protocol/wlr-virtual-pointer-unstable-v1.xml')

virtual_pointer_code = custom_target('virtual-pointer-code',
  input: virtual_pointer_xml,
  output: 'wlr-virtual-pointer-unstable-v1-protocol.c',
  command: [wayland_scanner, 'private-code', '@INPUT@', '@OUTPUT@'],
)

virtual_pointer_header = custom_target('virtual-pointer-header',
  input: virtual_pointer_xml,
  output: 'wlr-virtual-pointer-unstable-v1-client-protocol.h',
  command: [wayland_scanner, 'client-header', '@INPUT@', '@OUTPUT@'],
)

shell_resources = gnome.compile_resources('hh-resources',
  'hh-resources.gresource.xml',
  source_dir: '.',
  c_name: 'hh_resources',
)

executable('ubuntu-handheld-shell',
  files(
    'main.c',
    'hh-app-catalog.c',
    'hh-gamepad.c',
    'hh-toplevels.c',
    'hh-ipc.c',
    'hh-network-info.c',
    'hh-status.c',
    'hh-vkbd.c',
    'hh-vpointer.c',
    'hh-osk.c',
    'hh-settings.c',
    'hh-settings-about.c',
    'hh-settings-display.c',
    'hh-settings-network.c',
    'hh-network-manager.c',
    'hh-settings-time.c',
    'hh-settings-bluetooth.c',
    'hh-bluetooth-manager.c',
  ),
  foreign_toplevel_code,
  foreign_toplevel_header,
  virtual_keyboard_code,
  virtual_keyboard_header,
  virtual_pointer_code,
  virtual_pointer_header,
  shell_resources,
  dependencies: [gtk_dep, adw_dep, layer_shell_dep, wayland_client_dep, gio_unix_dep, xkbcommon_dep, libnm_dep],
  c_args: [
    '-DHH_VERSION="' + meson.project_version() + '"',
    '-DHH_PKGDATADIR="' + prefix / pkgdatadir + '"',
    '-DHH_SYSCONFDIR="' + prefix / sysconfdir + '"',
    '-DG_LOG_DOMAIN="handheld-shell"',
  ],
  install: true,
)
