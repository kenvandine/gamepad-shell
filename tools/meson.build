# hh-shot is a development helper, not installed: it exists to make the
# shell easy to inspect and debug, not to ship on a device. Built through
# meson (rather than left to a bare `cargo build`, like
# ubuntu-handheld-record - see debian/rules) purely so `meson test`'s
# visual-regression suite (tests/visual/meson.build) can depend on a
# freshly built copy landing at a predictable path.
#
# ubuntu-handheld-record is not built here: it is installed, so
# debian/rules builds it directly via cargo, the same way it does the
# shell binary - see that file's comment.
if not cargo.found()
  message('cargo not found; hh-shot (dev tool, used by the visual regression suite) is skipped')
else
  hh_shot = custom_target('cargo-hh-shot',
    output: 'hh-shot',
    command: [cargo_build_bin, tools_cargo_manifest, cargo_target_dir, 'hh-shot', '@OUTPUT@'],
    build_always_stale: true,
    build_by_default: true,
  )
endif
