#!/usr/bin/env python3
"""Ubuntu Handheld Shell - D-Bus integration tests for hh-bluetooth-manager.c.

Runs the real hh-bluetooth-manager.c (compiled into
tests/dbus/hh-bluetooth-manager-probe.c, see that file) against dbusmock's
official "bluez5" template on a private system bus - the exact bus name,
root object-manager path ("/"), and org.bluez.Adapter1/Device1 interfaces
hh-bluetooth-manager.c targets, with real StartDiscovery/StopDiscovery
methods that mutate the mock's own properties via a real PropertiesChanged
round trip.

Requires python3-dbusmock (apt install python3-dbusmock) - skipped by
tests/dbus/meson.build otherwise, see that file.

Copyright (C) 2026 Canonical Ltd.
SPDX-License-Identifier: GPL-3.0-or-later
"""

import os
import subprocess
import unittest

import dbus
from dbusmock import DBusTestCase

PROBE_KEY = "HH_BLUETOOTH_MANAGER_PROBE"


def run_probe(*args):
    probe = os.environ[PROBE_KEY]
    result = subprocess.run([probe, *args], capture_output=True, text=True, timeout=20, check=True)
    return dict(line.split("=", 1) for line in result.stdout.splitlines() if "=" in line)


class TestHhBluetoothManagerDBus(DBusTestCase):
    @classmethod
    def setUpClass(cls):
        cls.start_system_bus()

    def tearDown(self):
        if hasattr(self, "mock_process"):
            self.mock_process.terminate()
            self.mock_process.wait()

    def spawn_bluez(self):
        self.mock_process, self.mock_obj = self.spawn_server_template(
            "bluez5", {}, stdout=subprocess.PIPE, system_bus=True
        )
        return self.mock_obj

    def add_adapter(self, obj, device_name="hci0"):
        path = obj.AddAdapter(device_name, "test-adapter")
        # The bluez5 template's StartDiscovery reads this property
        # unconditionally and KeyErrors if it was never set - real
        # bluetoothd always has it populated by the time anything calls
        # StartDiscovery, so this is a template quirk to route around, not
        # something hh-bluetooth-manager.c itself needs to guard against.
        bus = self.get_dbus(system_bus=True)
        adapter = bus.get_object("org.bluez", path)
        dbus.Interface(adapter, "org.bluez.Adapter1").SetDiscoveryFilter({})
        return path

    def test_powered_and_discovering_reflect_the_adapter(self):
        obj = self.spawn_bluez()
        self.add_adapter(obj)

        status = run_probe()

        self.assertEqual(status["available"], "true")
        self.assertEqual(status["powered"], "true")  # AddAdapter()'s default
        self.assertEqual(status["discovering"], "false")

    def test_no_adapter_degrades_powered_and_discovering_to_false(self):
        # bluez5 spawned, but with no adapter object at all - the manager
        # itself still constructs (see the "unavailable" test below for
        # the sharper distinction), it just has nothing to read from.
        self.spawn_bluez()

        status = run_probe()

        self.assertEqual(status["available"], "true")
        self.assertEqual(status["powered"], "false")
        self.assertEqual(status["discovering"], "false")

    def test_no_bluez_service_at_all_still_reports_available(self):
        # Pinning actual behavior, which is easy to get backwards (same
        # shape as the NetworkManager/timedate1 findings in the other
        # dbus tests): g_dbus_object_manager_client_new_for_bus_sync()
        # succeeds even with nothing owning org.bluez yet - self->objects
        # ends up non-NULL, so hh_bluetooth_manager_is_available() is
        # *not* a reliable "is bluetoothd actually running" check by
        # itself. get_powered()/get_discovering() are what actually
        # degrade to FALSE, via get_adapter_proxy() finding no adapter.
        status = run_probe()

        self.assertEqual(status["available"], "true")
        self.assertEqual(status["powered"], "false")
        self.assertEqual(status["discovering"], "false")

    def test_start_discovery_round_trips_through_the_adapter(self):
        obj = self.spawn_bluez()
        self.add_adapter(obj)

        status = run_probe("start-discovery")

        self.assertEqual(status["discovering_after_start"], "true")

    def test_set_powered_off_round_trips_through_the_adapter(self):
        obj = self.spawn_bluez()
        self.add_adapter(obj)

        status = run_probe("set-powered-off")

        self.assertEqual(status["powered_after_set"], "false")


if __name__ == "__main__":
    unittest.main()
