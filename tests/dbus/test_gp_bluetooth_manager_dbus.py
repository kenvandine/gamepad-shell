#!/usr/bin/env python3
"""Gamepad Shell - D-Bus integration tests for gp_shell::bluetooth_manager.

Runs the real gp_shell::bluetooth_manager (via the
shell/src/bin/bluetooth_manager_probe.rs probe, built as
gp-bluetooth-manager-probe) against a hand-built dbusmock mock of
btinputd's own private com.ubuntu.Gamepad.BtInput1 API
(btinputd/src/api.rs) on a private system bus - bluetooth_manager.rs no
longer talks to org.bluez directly (see that module's doc comment for
why: btinputd is now bluez's sole client), so this test's mock moved from
dbusmock's official "bluez5" template to a plain generic mock of our own
private interface. No template for this exists upstream (it is not a
public API), hence AddProperty/AddMethod calls instead of
spawn_server_template.

Requires python3-dbusmock (apt install python3-dbusmock) - skipped by
tests/dbus/meson.build otherwise, see that file.

Copyright (C) 2026 Canonical Ltd.
SPDX-License-Identifier: GPL-3.0-or-later
"""

import os
import subprocess
import unittest

from dbusmock import DBusTestCase

PROBE_KEY = "GP_BLUETOOTH_MANAGER_PROBE"

BUS_NAME = "com.ubuntu.Gamepad.BtInput"
OBJECT_PATH = "/com/ubuntu/Gamepad/BtInput"
IFACE = "com.ubuntu.Gamepad.BtInput1"


def run_probe(*args):
    probe = os.environ[PROBE_KEY]
    result = subprocess.run([probe, *args], capture_output=True, text=True, timeout=20, check=True)
    return dict(line.split("=", 1) for line in result.stdout.splitlines() if "=" in line)


class TestGpBluetoothManagerDBus(DBusTestCase):
    @classmethod
    def setUpClass(cls):
        cls.start_system_bus()

    def tearDown(self):
        if hasattr(self, "mock_process"):
            self.mock_process.terminate()
            self.mock_process.wait()

    def spawn_btinput(self, powered=True, discovering=False):
        self.mock_process, self.mock_obj = self.spawn_server(
            BUS_NAME, OBJECT_PATH, IFACE, system_bus=True, stdout=subprocess.PIPE
        )

        self.mock_obj.AddProperty(IFACE, "Available", True)
        self.mock_obj.AddProperty(IFACE, "Powered", powered)
        self.mock_obj.AddProperty(IFACE, "Discovering", discovering)

        # Mirrors btinputd's own StartDiscovery/StopDiscovery: mutate
        # Discovering and let dbusmock's standard Properties.Set path emit
        # the PropertiesChanged round trip the manager's cache picks up,
        # same as the real adapter does.
        self.mock_obj.AddMethod(IFACE, "StartDiscovery", "", "", "self.Set('%s', 'Discovering', True)" % IFACE)
        self.mock_obj.AddMethod(IFACE, "StopDiscovery", "", "", "self.Set('%s', 'Discovering', False)" % IFACE)
        self.mock_obj.AddMethod(IFACE, "ListDevices", "", "a(ssbbs)", "ret = []")
        self.mock_obj.AddMethod(IFACE, "Pair", "o", "", "")
        self.mock_obj.AddMethod(IFACE, "Connect", "o", "", "")
        self.mock_obj.AddMethod(IFACE, "Forget", "o", "", "")

        return self.mock_obj

    def test_powered_and_discovering_reflect_the_mock(self):
        self.spawn_btinput(powered=True, discovering=False)

        status = run_probe()

        self.assertEqual(status["available"], "true")
        self.assertEqual(status["powered"], "true")
        self.assertEqual(status["discovering"], "false")

    def test_no_btinputd_at_all_reports_unavailable(self):
        # No mock spawned at all: unlike the old direct-bluez client (see
        # git history), is_available() now degrades to false, not true -
        # it reflects btinputd's own `Available` D-Bus property directly,
        # which is simply never populated when nobody owns the bus name.
        status = run_probe()

        self.assertEqual(status["available"], "false")
        self.assertEqual(status["powered"], "false")
        self.assertEqual(status["discovering"], "false")

    def test_start_discovery_round_trips_through_the_mock(self):
        self.spawn_btinput(powered=True, discovering=False)

        status = run_probe("start-discovery")

        self.assertEqual(status["discovering_after_start"], "true")

    def test_set_powered_off_round_trips_through_the_mock(self):
        self.spawn_btinput(powered=True, discovering=False)

        status = run_probe("set-powered-off")

        self.assertEqual(status["powered_after_set"], "false")


if __name__ == "__main__":
    unittest.main()
