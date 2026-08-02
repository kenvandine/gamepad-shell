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

# The C `ubuntu-handheld-shell` executable() that used to live here is
# retired - shell/src/main.rs (built via `cargo build`, see the workspace
# Cargo.toml) is what ships now. The custom_targets and dependency
# variables above stay: the remaining C modules not yet fully superseded
# (hh-status.c, hh-osk.c, hh-vkbd.c, hh-ipc.c, hh-settings-*.c,
# hh-*-manager.c) are still compiled directly into tests/dbus and
# tests/visual's probe/harness binaries.
