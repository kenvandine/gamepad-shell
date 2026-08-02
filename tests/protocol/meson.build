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

# hh-ipc.c's Rust port (shell/src/ipc.rs) has the same five tests,
# byte-identical wire format, mirrored 1:1 - see `cargo test --lib ipc::`
# in shell/. hh-ipc.c itself stays for now: tests/visual's harness still
# links it directly (see tests/visual/meson.build).
