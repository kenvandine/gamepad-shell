# Tier 1: wire-protocol contract tests. These drive real production code
# (not reimplementations) through the actual socket / framing it uses in
# production, so the same tests would apply unchanged if the compositor
# side (still C++) were ever rewritten too - the shell side already was,
# see below.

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

# shell/src/ipc.rs has the same five tests, byte-identical wire format,
# mirrored 1:1 - see `cargo test --lib ipc::` in shell/. tests/visual's
# harness is Rust too (see tests/visual/meson.build).
