# hh-shot is a development helper, not installed: it exists to make the
# shell easy to inspect and debug, not to ship on a device. hh-record is
# shipped (as ubuntu-handheld-record) since capturing a demo to share is
# something worth doing on a real device too, not just in development.

wayland_scanner = find_program('wayland-scanner')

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

# Runtime dependency on ffmpeg (spawned as a subprocess, not linked) - not
# checked here; ubuntu-handheld-shell.Recommends: ffmpeg in debian/control
# covers install, and the binary itself gives a clear error if it is
# missing anyway (e.g. installed from a .deb built without that Recommends
# being satisfied).
executable('ubuntu-handheld-record',
  files('hh-record.c'),
  screencopy_code,
  screencopy_header,
  dependencies: [
    dependency('wayland-client'),
    dependency('glib-2.0'),
  ],
  install: true,
)
