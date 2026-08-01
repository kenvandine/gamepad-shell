# Tier 1: wire-protocol contract tests. These drive real production code
# (not reimplementations) through the actual socket / framing it uses in
# production, so the same tests apply unchanged once either side is
# rewritten in Rust.

test('shell-ipc-framing',
  executable('test-shell-ipc-framing',
    files(
      'test-shell-ipc-framing.cpp',
      '../../compositor/shell_ipc_framing.cpp',
    ),
    include_directories: include_directories('../../compositor'),
    dependencies: [glib_dep],
  ),
  suite: 'protocol',
)

test('hh-ipc',
  executable('test-hh-ipc',
    files(
      'test-hh-ipc.c',
      '../../shell/hh-ipc.c',
    ),
    include_directories: include_directories('../../shell'),
    dependencies: [gio_unix_dep],
    c_args: ['-DG_LOG_DOMAIN="handheld-shell-test"'],
  ),
  suite: 'protocol',
)
