# Development helpers. Not installed: these exist to make the shell easy to
# inspect and debug, not to ship on a device.

screencopy_xml = files('wlr-screencopy-unstable-v1.xml')

screencopy_code = custom_target('screencopy-code',
  input: screencopy_xml,
  output: 'wlr-screencopy-unstable-v1-protocol.c',
  command: [wayland_scanner, 'private-code', '@INPUT@', '@OUTPUT@'],
)

screencopy_header = custom_target('screencopy-header',
  input: screencopy_xml,
  output: 'wlr-screencopy-unstable-v1-client-protocol.h',
  command: [wayland_scanner, 'client-header', '@INPUT@', '@OUTPUT@'],
)

executable('hh-shot',
  files('hh-shot.c'),
  screencopy_code,
  screencopy_header,
  dependencies: [
    dependency('wayland-client'),
    dependency('gdk-pixbuf-2.0'),
    dependency('glib-2.0'),
  ],
  install: false,
)

# Runtime dependency on ffmpeg (spawned as a subprocess, not linked) -
# not checked here, hh-record itself gives a clear error if it is missing.
executable('hh-record',
  files('hh-record.c'),
  screencopy_code,
  screencopy_header,
  dependencies: [
    dependency('wayland-client'),
    dependency('glib-2.0'),
  ],
  install: false,
)
