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
else
  hh_status_probe = executable('hh-status-probe',
    files(
      'hh-status-probe.c',
      '../../shell/hh-status.c',
      '../fixtures/stub-hh-bluetooth-manager.c',
    ),
    include_directories: include_directories('../../shell'),
    dependencies: [gtk_dep, gio_unix_dep],
    c_args: ['-DG_LOG_DOMAIN="handheld-shell-test"'],
  )

  test('hh-status-dbus', python3,
    args: [files('test_hh_status_dbus.py')],
    env: {'HH_STATUS_PROBE': hh_status_probe.full_path()},
    depends: hh_status_probe,
    suite: 'dbus',
    timeout: 60,
  )

  hh_settings_time_probe = executable('hh-settings-time-probe',
    files(
      'hh-settings-time-probe.c',
      '../../shell/hh-settings-time.c',
      '../../shell/hh-osk.c',
      '../../shell/hh-vkbd.c',
    ),
    virtual_keyboard_code,
    virtual_keyboard_header,
    include_directories: include_directories('../../shell'),
    dependencies: [gtk_dep, xkbcommon_dep, wayland_client_dep],
    c_args: ['-DG_LOG_DOMAIN="handheld-shell-test"'],
  )

  test('hh-settings-time-dbus', python3,
    args: [files('test_hh_settings_time_dbus.py')],
    env: {'HH_SETTINGS_TIME_PROBE': hh_settings_time_probe.full_path()},
    depends: hh_settings_time_probe,
    suite: 'dbus',
    timeout: 60,
  )

  hh_bluetooth_manager_probe = executable('hh-bluetooth-manager-probe',
    files(
      'hh-bluetooth-manager-probe.c',
      '../../shell/hh-bluetooth-manager.c',
    ),
    include_directories: include_directories('../../shell'),
    dependencies: [gio_unix_dep],
    c_args: ['-DG_LOG_DOMAIN="handheld-shell-test"'],
  )

  test('hh-bluetooth-manager-dbus', python3,
    args: [files('test_hh_bluetooth_manager_dbus.py')],
    env: {'HH_BLUETOOTH_MANAGER_PROBE': hh_bluetooth_manager_probe.full_path()},
    depends: hh_bluetooth_manager_probe,
    suite: 'dbus',
    timeout: 60,
  )
endif
