# Tier 2: pure-logic unit tests (GLib GTest), one executable per module
# under test, added incrementally.

fixtures_dir = meson.project_source_root() / 'tests' / 'fixtures'

test('hh-app-catalog',
  executable('test-hh-app-catalog',
    files(
      'test-hh-app-catalog.c',
      '../../shell/hh-app-catalog.c',
    ),
    include_directories: include_directories('../../shell'),
    dependencies: [gio_unix_dep],
    c_args: [
      '-DG_LOG_DOMAIN="handheld-shell-test"',
      '-DHH_PKGDATADIR="/nonexistent/ubuntu-handheld-shell-test-pkgdatadir"',
      '-DFIXTURES_DIR="' + fixtures_dir + '"',
    ],
  ),
  suite: 'unit',
)

test('hh-toplevels',
  executable('test-hh-toplevels',
    files(
      'test-hh-toplevels.c',
      '../../shell/hh-toplevels.c',
    ),
    foreign_toplevel_code,
    foreign_toplevel_header,
    include_directories: include_directories('../../shell'),
    dependencies: [gtk_dep, wayland_client_dep, gio_unix_dep],
    c_args: [
      '-DG_LOG_DOMAIN="handheld-shell-test"',
      '-DFIXTURES_DIR="' + fixtures_dir + '"',
    ],
  ),
  suite: 'unit',
)

test('hh-gamepad',
  executable('test-hh-gamepad',
    files(
      'test-hh-gamepad.c',
      '../../shell/hh-gamepad.c',
    ),
    include_directories: include_directories('../../shell'),
    dependencies: [gio_unix_dep],
    c_args: ['-DG_LOG_DOMAIN="handheld-shell-test"'],
  ),
  suite: 'unit',
)

test('hh-status-display',
  executable('test-hh-status-display',
    files(
      'test-hh-status-display.c',
      '../../shell/hh-status.c',
      '../fixtures/stub-hh-bluetooth-manager.c',
    ),
    include_directories: include_directories('../../shell'),
    dependencies: [gtk_dep, gio_unix_dep],
    c_args: ['-DG_LOG_DOMAIN="handheld-shell-test"'],
  ),
  suite: 'unit',
)

test('hh-settings-display',
  executable('test-hh-settings-display',
    files(
      'test-hh-settings-display.c',
      '../../shell/hh-settings-display.c',
      '../../shell/hh-ipc.c',
    ),
    include_directories: include_directories('../../shell'),
    dependencies: [gtk_dep, gio_unix_dep],
    c_args: [
      '-DG_LOG_DOMAIN="handheld-shell-test"',
      '-DDISPLAY_CONFIG_PATH="' + meson.project_source_root() / 'data/ubuntu-handheld-compositor.display' + '"',
    ],
  ),
  suite: 'unit',
)

test('hh-vkbd',
  executable('test-hh-vkbd',
    files(
      'test-hh-vkbd.c',
      '../../shell/hh-vkbd.c',
    ),
    virtual_keyboard_code,
    virtual_keyboard_header,
    include_directories: include_directories('../../shell'),
    dependencies: [gtk_dep, xkbcommon_dep, wayland_client_dep],
    c_args: ['-DG_LOG_DOMAIN="handheld-shell-test"'],
  ),
  suite: 'unit',
)

test('hh-osk',
  executable('test-hh-osk',
    files(
      'test-hh-osk.c',
      '../../shell/hh-osk.c',
      '../../shell/hh-vkbd.c',
    ),
    virtual_keyboard_code,
    virtual_keyboard_header,
    include_directories: include_directories('../../shell'),
    dependencies: [gtk_dep, xkbcommon_dep, wayland_client_dep],
    c_args: ['-DG_LOG_DOMAIN="handheld-shell-test"'],
  ),
  suite: 'unit',
)
