# Ubuntu Handheld Shell - test suite
#
# Organized by how close each test sits to a stable contract (wire
# protocol, file format, D-Bus interface) rather than by which source file
# it happens to exercise today, so the same tests carry over largely
# unchanged as modules are rewritten in Rust.
#
# Tier 2 (pure-logic unit tests) is gone: every C module it covered
# (hh-app-catalog.c, hh-gamepad.c, hh-toplevels.c, hh-osk.c,
# hh-settings-display.c, hh-status.c, hh-vkbd.c) has a Rust port whose
# `#[test]`s mirror the same cases 1:1 (run via `cargo test --lib` in
# shell/) - see each module's git history for the C test this superseded.

glib_dep = dependency('glib-2.0')
gobject_dep = dependency('gobject-2.0')

# cargo/cargo_build_bin/cargo_target_dir are declared in the root
# meson.build - tools/meson.build needs them too, for hh-shot.
shell_cargo_manifest = meson.project_source_root() / 'shell' / 'Cargo.toml'

subdir('protocol')
subdir('dbus')
subdir('visual')
