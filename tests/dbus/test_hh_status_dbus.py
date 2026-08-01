#!/usr/bin/env python3
"""Ubuntu Handheld Shell - D-Bus integration tests for hh-status.c.

Runs the real hh-status.c (compiled into tests/dbus/hh-status-probe.c, see
that file) against mock org.freedesktop.UPower / org.freedesktop.NetworkManager
services on a private system bus, verifying the exact bus names, object
paths, and interfaces hh-status.c targets, in addition to the
compute_battery_display()/compute_network_display() logic already covered
directly (no D-Bus needed) by tests/unit/test-hh-status-display.c.

Requires python3-dbusmock (apt install python3-dbusmock) - skipped by
tests/dbus/meson.build otherwise, see that file.

Copyright (C) 2026 Canonical Ltd.
SPDX-License-Identifier: GPL-3.0-or-later
"""

import os
import subprocess
import sys
import unittest

import dbus
from dbusmock import MOCK_IFACE, BusType, DBusTestCase, SpawnedMock

UPOWER_BUS_NAME = "org.freedesktop.UPower"
UPOWER_DISPLAY_DEVICE_PATH = "/org/freedesktop/UPower/devices/DisplayDevice"
UPOWER_DEVICE_IFACE = "org.freedesktop.UPower.Device"

NM_BUS_NAME = "org.freedesktop.NetworkManager"
NM_OBJECT_PATH = "/org/freedesktop/NetworkManager"
NM_IFACE = "org.freedesktop.NetworkManager"

NM_STATE_CONNECTED_GLOBAL = 70


def run_probe():
    probe = os.environ["HH_STATUS_PROBE"]
    result = subprocess.run([probe], capture_output=True, text=True, timeout=20, check=True)
    return dict(line.split("=", 1) for line in result.stdout.splitlines() if "=" in line)


class TestHhStatusDBus(DBusTestCase):
    @classmethod
    def setUpClass(cls):
        cls.start_system_bus()

    def setUp(self):
        self.mocks = []

    def tearDown(self):
        for proc in self.mocks:
            proc.terminate()
            proc.wait()

    def spawn_upower(self, *, is_present, device_type, percentage, state):
        mock = SpawnedMock.spawn_for_name(
            UPOWER_BUS_NAME,
            UPOWER_DISPLAY_DEVICE_PATH,
            UPOWER_DEVICE_IFACE,
            BusType.SYSTEM,
            stdout=subprocess.PIPE,
        )
        self.mocks.append(mock.process)
        dbus.Interface(mock.obj, MOCK_IFACE).AddProperties(
            UPOWER_DEVICE_IFACE,
            {
                "IsPresent": dbus.Boolean(is_present),
                "Type": dbus.UInt32(device_type),
                "Percentage": dbus.Double(percentage),
                "State": dbus.UInt32(state),
            },
        )
        return mock.obj

    def spawn_network_manager(self, *, state, primary_connection_type):
        mock = SpawnedMock.spawn_for_name(
            NM_BUS_NAME,
            NM_OBJECT_PATH,
            NM_IFACE,
            BusType.SYSTEM,
            stdout=subprocess.PIPE,
        )
        self.mocks.append(mock.process)
        props = {"State": dbus.UInt32(state)}
        if primary_connection_type is not None:
            props["PrimaryConnectionType"] = dbus.String(primary_connection_type)
        dbus.Interface(mock.obj, MOCK_IFACE).AddProperties(NM_IFACE, props)
        return mock.obj

    def test_battery_shown_with_correct_icon_and_text(self):
        # UPOWER_STATE_DISCHARGING = 2, well above the "critical" threshold.
        self.spawn_upower(is_present=True, device_type=2, percentage=62.0, state=2)

        status = run_probe()

        self.assertEqual(status["battery_visible"], "true")
        self.assertEqual(status["battery_icon_name"], "battery-good-symbolic")
        self.assertEqual(status["battery_text"], "62%")
        self.assertEqual(status["battery_critical"], "false")

    def test_battery_hidden_when_not_present(self):
        self.spawn_upower(is_present=False, device_type=2, percentage=0.0, state=0)

        status = run_probe()

        self.assertEqual(status["battery_visible"], "false")

    def test_network_offline_without_a_service(self):
        # No NetworkManager mock spawned at all. Pinning actual behavior
        # here, which is easy to get backwards: G_DBUS_PROXY_FLAGS_DO_NOT_
        # AUTO_START still lets g_dbus_proxy_new_for_bus_sync() succeed
        # against a name with no current owner (it just won't activate
        # one) - self->network_manager ends up non-NULL with no cached
        # properties, so update_network() takes the "have a proxy" branch:
        # the icon stays visible, showing "offline" rather than hidden
        # outright. Compare test_battery_hidden_when_not_present, which
        # hides via a *present-but-not-a-battery* proxy instead - neither
        # test actually exercises proxy construction itself failing.
        status = run_probe()

        self.assertEqual(status["network_visible"], "true")
        self.assertEqual(status["network_icon_name"], "network-offline-symbolic")

    def test_network_wifi_icon_when_connected(self):
        self.spawn_network_manager(
            state=NM_STATE_CONNECTED_GLOBAL, primary_connection_type="802-11-wireless"
        )

        status = run_probe()

        self.assertEqual(status["network_visible"], "true")
        self.assertEqual(status["network_icon_name"], "network-wireless-signal-excellent-symbolic")

    def test_network_offline_when_disconnected(self):
        self.spawn_network_manager(state=20, primary_connection_type=None)

        status = run_probe()

        self.assertEqual(status["network_visible"], "true")
        self.assertEqual(status["network_icon_name"], "network-offline-symbolic")


if __name__ == "__main__":
    unittest.main()
