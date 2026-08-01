miral_dep = dependency('miral', version: '>= 5.0')

executable('ubuntu-handheld-compositor',
  files(
    'main.cpp',
    'handheld_window_manager.cpp',
    'shell_ipc.cpp',
    'shell_ipc_framing.cpp',
  ),
  dependencies: [miral_dep],
  cpp_args: [
    '-DUHS_VERSION="' + meson.project_version() + '"',
    '-DUHS_SHELL_BINARY="' + prefix / bindir / 'ubuntu-handheld-shell' + '"',
  ],
  install: true,
)
