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
elif not cargo.found()
  message('cargo not found; visual regression tests are skipped')
else
  # See shell/src/bin/visual_harness.rs's doc comment - Rust port of the
  # former hh-visual-harness.c, built via Cargo like the dbus tier's probes
  # rather than compiled here directly against the (now largely deleted)
  # C settings/manager sources.
  hh_visual_harness = custom_target('cargo-hh-visual-harness',
    output: 'hh-visual-harness',
    command: [cargo_build_bin, shell_cargo_manifest, cargo_target_dir, 'hh-visual-harness', '@OUTPUT@'],
    build_always_stale: true,
  )

  test('visual-regression', python3,
    args: [files('run-visual-tests.py'), hh_visual_harness.full_path()],
    depends: [hh_visual_harness, hh_shot],
    suite: 'visual',
    timeout: 300,
  )
endif
