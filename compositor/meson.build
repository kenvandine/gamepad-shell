miral_dep = dependency('miral', version: '>= 5.0')
# frame_timing.cpp/timing_renderer.cpp reach one level below MirAL's stable
# surface (mir::renderer::Renderer, wrapped via miral::CustomRenderer - see
# timing_renderer.h's doc comment for why nothing shallower sees individual
# composited frames) into libmirplatform's renderer headers directly, which
# is where that layer actually lives; glm is what mir/renderer/renderer.h
# itself uses for the output transform matrix.
mirplatform_dep = dependency('mirplatform')
# mir/shell/idle_handler.h, to turn the display-off timeout off while a game
# is running (see main.cpp).
mirserver_dep = dependency('mirserver-internal')
glm_dep = dependency('glm')

executable('gamepad-compositor',
  files(
    'main.cpp',
    'frame_timing.cpp',
    'window_manager.cpp',
    'shell_ipc.cpp',
    'shell_ipc_framing.cpp',
    'timing_renderer.cpp',
  ),
  dependencies: [miral_dep, mirplatform_dep, mirserver_dep, glm_dep],
  cpp_args: [
    '-DGAMEPAD_VERSION="' + meson.project_version() + '"',
    '-DGAMEPAD_SHELL_BINARY="' + prefix / bindir / 'gamepad-shell' + '"',
  ],
  install: true,
)
