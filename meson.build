project('ubuntu-handheld-shell', ['c', 'cpp'],
  version: '0.1.0',
  license: 'GPL-3.0-or-later',
  meson_version: '>= 1.0.0',
  default_options: [
    'c_std=gnu11',
    'cpp_std=c++20',
    'warning_level=2',
    'buildtype=debugoptimized',
  ],
)

gnome = import('gnome')

cc = meson.get_compiler('c')
cxx = meson.get_compiler('cpp')

# GObject signal handlers and Wayland listeners have fixed signatures, so
# unused parameters are the norm rather than a smell.
add_project_arguments(
  cc.get_supported_arguments(['-Wno-unused-parameter', '-D_GNU_SOURCE']),
  language: 'c',
)
add_project_arguments(
  cxx.get_supported_arguments(['-Wno-unused-parameter']),
  language: 'cpp',
)

prefix = get_option('prefix')
bindir = get_option('bindir')
datadir = get_option('datadir')
sysconfdir = get_option('sysconfdir')

pkgdatadir = datadir / 'ubuntu-handheld-shell'

conf = configuration_data()
conf.set('VERSION', meson.project_version())
conf.set('BINDIR', prefix / bindir)
conf.set('PKGDATADIR', prefix / pkgdatadir)
conf.set('SYSCONFDIR', prefix / sysconfdir)

# shell/ is a pure Cargo crate (shell/Cargo.toml) built and installed by
# debian/rules directly, the same way btinputd/ is - see that file's
# comment. Nothing under this meson project builds or installs it.
#
# tools/hh-shot and tools/ubuntu-handheld-record are Cargo binaries too
# (tools/Cargo.toml) - hh-shot is dev/test-only and still built through
# meson (see tools/meson.build) so `meson test`'s visual suite can depend
# on a freshly built copy; ubuntu-handheld-record is installed, so
# debian/rules builds and installs it directly, the same as the shell
# binary.
#
# Shared by tools/meson.build and tests/dbus,visual/meson.build: builds
# one Cargo binary and copies it to @OUTPUT@, so Rust test probes/
# harnesses/dev-tools can be meson custom_targets without meson owning
# their actual compilation. See tests/build-cargo-bin.sh. Cargo's own
# incremental build cache makes re-running this on every `ninja`/
# `meson test` cheap when nothing actually changed.
cargo = find_program('cargo', required: false)
cargo_build_bin = find_program('tests/build-cargo-bin.sh')
cargo_target_dir = meson.project_build_root() / 'cargo-target'
tools_cargo_manifest = meson.project_source_root() / 'tools' / 'Cargo.toml'

subdir('compositor')
subdir('data')
subdir('tools')
subdir('tests')

install_data(
  'emulator/handheld-emu',
  'emulator/handheld-emu-build-image',
  'emulator/handheld-emu-update',
  install_dir: bindir,
  install_mode: 'rwxr-xr-x',
)

# Not a user-facing command, so it does not belong in bindir: kept out of
# $PATH and out of shell completion, next to the emulator's other private
# data. The scripts fall back to this path when they are not run from a
# source checkout (see SELF_DIR in each of them).
install_data(
  'emulator/handheld-emu-common.sh',
  install_dir: datadir / 'ubuntu-handheld-emulator',
  install_mode: 'rwxr-xr-x',
)

gnome.post_install(
  glib_compile_schemas: true,
  gtk_update_icon_cache: false,
)

summary({
    'prefix': prefix,
    'compositor': prefix / bindir / 'ubuntu-handheld-compositor',
    'shell': prefix / bindir / 'ubuntu-handheld-shell',
    'session': prefix / datadir / 'wayland-sessions/ubuntu-handheld.desktop',
  },
  section: 'Ubuntu Handheld Shell',
)
