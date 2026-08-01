# Visual regression baselines: nested-compositor screenshots compared
# against committed PNGs. Needs a real display to drive the nested
# session and python-xlib for input injection - not part of the default
# `meson test` run (same reasoning as the dbus tier needing
# python3-dbusmock), skipped with a message at configure time otherwise.
#
# Manual/CI-with-a-display use:
#   python3 tests/visual/capture.py && python3 tests/visual/compare.py

have_display = run_command(python3, '-c',
  'import os, sys; sys.exit(0 if os.environ.get("DISPLAY") else 1)',
  check: false,
).returncode() == 0

xlib_available = run_command(python3, '-c', 'import Xlib', check: false).returncode() == 0
pil_available = run_command(python3, '-c', 'import PIL, numpy', check: false).returncode() == 0

visual_deps_available = have_display and xlib_available and pil_available

if not visual_deps_available
  message(
    'visual regression tests skipped: needs $DISPLAY (@0@), python3-xlib (@1@), and python3-pil + numpy (@2@)'.format(
      have_display, xlib_available, pil_available,
    )
  )
else
  hh_visual_harness = executable('hh-visual-harness',
    files(
      'hh-visual-harness.c',
      '../../shell/hh-settings-about.c',
      '../../shell/hh-settings-network.c',
      '../../shell/hh-network-manager.c',
      '../../shell/hh-settings-display.c',
      '../../shell/hh-ipc.c',
      '../../shell/hh-settings-bluetooth.c',
      '../../shell/hh-bluetooth-manager.c',
      '../../shell/hh-settings-time.c',
      '../../shell/hh-osk.c',
      '../../shell/hh-vkbd.c',
    ),
    virtual_keyboard_code,
    virtual_keyboard_header,
    shell_resources,
    include_directories: include_directories('../../shell'),
    dependencies: [gtk_dep, adw_dep, gio_unix_dep, xkbcommon_dep, wayland_client_dep, libnm_dep],
    c_args: [
      '-DG_LOG_DOMAIN="handheld-shell-visual"',
      '-DHH_VERSION="' + meson.project_version() + '"',
      '-DHH_PKGDATADIR="' + prefix / pkgdatadir + '"',
      '-DHH_SYSCONFDIR="' + prefix / sysconfdir + '"',
    ],
  )

  test('visual-regression', python3,
    args: [files('run-visual-tests.py'), hh_visual_harness.full_path()],
    suite: 'visual',
    timeout: 300,
  )
endif
