# Tier 3: D-Bus integration tests via python-dbusmock. These start a
# private bus, populate it with a mock service (UPower, NetworkManager,
# org.bluez, timedate1), and run the real GDBusProxy/zbus code against it -
# no real hardware or system services required.
#
# Skipped at configure time (with a message, not an error) when
# python3-dbusmock is not installed, since it is a test-only dependency:
#   sudo apt install python3-dbusmock

python3 = find_program('python3', required: false)

dbusmock_available = false
if python3.found()
  dbusmock_check = run_command(python3, '-c', 'import dbusmock', check: false)
  dbusmock_available = dbusmock_check.returncode() == 0
endif

if not dbusmock_available
  message('python3-dbusmock not found; Tier 3 D-Bus integration tests are skipped (apt install python3-dbusmock to enable)')
elif not cargo.found()
  message('cargo not found; Tier 3 D-Bus integration tests are skipped')
else
  # hh-status.c and hh-bluetooth-manager.c are gone - hh_shell::status_client
  # and hh_shell::bluetooth_manager (shell/src/status_client.rs,
  # shell/src/bluetooth_manager.rs) are what these probes exercise now. See
  # shell/src/bin/status_probe.rs and bluetooth_manager_probe.rs.
  hh_status_probe = custom_target('cargo-hh-status-probe',
    output: 'hh-status-probe',
    command: [cargo_build_bin, shell_cargo_manifest, cargo_target_dir, 'hh-status-probe', '@OUTPUT@'],
    build_always_stale: true,
  )

  test('hh-status-dbus', python3,
    args: [files('test_hh_status_dbus.py')],
    env: {'HH_STATUS_PROBE': hh_status_probe.full_path()},
    depends: hh_status_probe,
    suite: 'dbus',
    timeout: 60,
  )

  hh_bluetooth_manager_probe = custom_target('cargo-hh-bluetooth-manager-probe',
    output: 'hh-bluetooth-manager-probe',
    command: [cargo_build_bin, shell_cargo_manifest, cargo_target_dir, 'hh-bluetooth-manager-probe', '@OUTPUT@'],
    build_always_stale: true,
  )

  test('hh-bluetooth-manager-dbus', python3,
    args: [files('test_hh_bluetooth_manager_dbus.py')],
    env: {'HH_BLUETOOTH_MANAGER_PROBE': hh_bluetooth_manager_probe.full_path()},
    depends: hh_bluetooth_manager_probe,
    suite: 'dbus',
    timeout: 60,
  )

  # settings_time_ui.rs (the GTK widget) is intentionally bin-private, so
  # this probe drives hh_shell::timedate_manager directly instead of
  # building the widget - see shell/src/bin/settings_time_probe.rs's doc
  # comment for why that is still an equivalent test of the same
  # displayed text/sensitivity.
  hh_settings_time_probe = custom_target('cargo-hh-settings-time-probe',
    output: 'hh-settings-time-probe',
    command: [cargo_build_bin, shell_cargo_manifest, cargo_target_dir, 'hh-settings-time-probe', '@OUTPUT@'],
    build_always_stale: true,
  )

  test('hh-settings-time-dbus', python3,
    args: [files('test_hh_settings_time_dbus.py')],
    env: {'HH_SETTINGS_TIME_PROBE': hh_settings_time_probe.full_path()},
    depends: hh_settings_time_probe,
    suite: 'dbus',
    timeout: 60,
  )
endif
