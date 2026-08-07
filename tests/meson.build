# Gamepad Shell - test suite
#
# Organized by how close each test sits to a stable contract (wire
# protocol, file format, D-Bus interface) rather than by which source file
# it happens to exercise.
#
# Tier 2 (pure-logic unit tests) is covered by each Rust module's own
# `#[test]`s instead, run via `cargo test --lib` in shell/.

glib_dep = dependency('glib-2.0')
gobject_dep = dependency('gobject-2.0')

# cargo/cargo_build_bin/cargo_target_dir are declared in the root
# meson.build - tools/meson.build needs them too, for gp-shot.
shell_cargo_manifest = meson.project_source_root() / 'shell' / 'Cargo.toml'

subdir('protocol')
subdir('dbus')
subdir('visual')
