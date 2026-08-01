# Ubuntu Handheld Shell - test suite
#
# Organized by how close each test sits to a stable contract (wire
# protocol, file format, D-Bus interface) rather than by which source file
# it happens to exercise today, so the same tests carry over largely
# unchanged as modules are rewritten in Rust. See RUST-MIGRATION.md.

glib_dep = dependency('glib-2.0')
gobject_dep = dependency('gobject-2.0')

subdir('protocol')
subdir('unit')
subdir('dbus')
subdir('visual')
