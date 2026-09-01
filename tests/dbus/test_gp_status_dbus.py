#!/usr/bin/env python3
"""Gamepad Shell - D-Bus integration tests for gp_shell::status_client.

Runs the real gp_shell::status_client (via the shell/src/bin/status_probe.rs
probe, built as gp-status-probe) against mock org.freedesktop.UPower /
org.freedesktop.NetworkManager services on a private system bus,
verifying the exact bus names, object paths, and interfaces it targets,
in addition to the compute_battery_display()/compute_network_display()
logic already covered directly (no D-Bus needed) by status.rs's own
`#[test]`s.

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
UPOWER_BAT0_PATH = "/org/freedesktop/UPower/devices/battery_BAT0"
UPOWER_BAT1_PATH = "/org/freedesktop/UPower/devices/battery_BAT1"
UPOWER_CMB0_PATH = "/org/freedesktop/UPower/devices/battery_CMB0"

NM_BUS_NAME = "org.freedesktop.NetworkManager"
NM_OBJECT_PATH = "/org/freedesktop/NetworkManager"
NM_IFACE = "org.freedesktop.NetworkManager"

NM_STATE_CONNECTED_GLOBAL = 70


def run_probe():
    probe = os.environ["GP_STATUS_PROBE"]
    result = subprocess.run([probe], capture_output=True, text=True, timeout=20, check=True)
    return dict(line.split("=", 1) for line in result.stdout.splitlines() if "=" in line)


class TestGpStatusDBus(DBusTestCase):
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

    def spawn_upower_no_percentage(self, *, is_present, device_type, state):
        """Spawns a UPower DisplayDevice mock without a Percentage property,
        triggering the fallback battery-device selection path."""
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
                "State": dbus.UInt32(state),
                # "Percentage" intentionally absent to trigger fallback.
            },
        )
        return mock.obj

    def add_upower_battery(self, mock_obj, *, path, is_present, device_type, percentage, state):
        """Adds a secondary battery object at *path* to an existing UPower mock."""
        dbus.Interface(mock_obj, MOCK_IFACE).AddObject(
            path,
            UPOWER_DEVICE_IFACE,
            {
                "IsPresent": dbus.Boolean(is_present),
                "Type": dbus.UInt32(device_type),
                "Percentage": dbus.Double(percentage),
                "State": dbus.UInt32(state),
            },
            [],
        )

    def add_upower_battery_no_percentage(self, mock_obj, *, path, is_present, device_type, state):
        """Adds a secondary battery object at *path* that has no Percentage
        property; used to verify that the loop skips it and continues."""
        dbus.Interface(mock_obj, MOCK_IFACE).AddObject(
            path,
            UPOWER_DEVICE_IFACE,
            {
                "IsPresent": dbus.Boolean(is_present),
                "Type": dbus.UInt32(device_type),
                "State": dbus.UInt32(state),
                # "Percentage" intentionally absent.
            },
            [],
        )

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
        # here, which is easy to get backwards: DO_NOT_AUTO_START still
        # lets proxy construction succeed against a name with no current
        # owner (it just won't activate one) - the client's
        # `network_manager` proxy ends up `Some` with no cached
        # properties, so `network()` takes the "have a proxy" branch: the
        # icon stays visible, showing "offline" rather than hidden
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

    # --- Fallback battery-device selection -----------------------------------
    # These tests exercise find_upower_device()'s loop that walks
    # UPOWER_BATTERY_PATHS when DisplayDevice has no Percentage property.

    def test_battery_fallback_to_bat1_when_display_device_has_no_percentage(self):
        # DisplayDevice is present but has no Percentage; BAT1 has it.
        # BAT0 is not registered in the mock, so its proxy has no cached
        # properties and the Percentage check fails; the loop advances to BAT1.
        mock_obj = self.spawn_upower_no_percentage(is_present=True, device_type=2, state=2)
        self.add_upower_battery(
            mock_obj,
            path=UPOWER_BAT1_PATH,
            is_present=True,
            device_type=2,
            percentage=45.0,
            state=2,
        )

        status = run_probe()

        self.assertEqual(status["battery_visible"], "true")
        self.assertEqual(status["battery_text"], "45%")
        self.assertEqual(status["battery_critical"], "false")

    def test_battery_fallback_to_cmb0_when_bat0_and_bat1_absent(self):
        # DisplayDevice has no Percentage; neither BAT0 nor BAT1 are
        # registered, but CMB0 is.  Verifies the loop reaches the third
        # fallback path.
        mock_obj = self.spawn_upower_no_percentage(is_present=True, device_type=2, state=2)
        self.add_upower_battery(
            mock_obj,
            path=UPOWER_CMB0_PATH,
            is_present=True,
            device_type=2,
            percentage=80.0,
            state=2,
        )

        status = run_probe()

        self.assertEqual(status["battery_visible"], "true")
        self.assertEqual(status["battery_text"], "80%")

    def test_battery_fallback_skips_device_without_percentage(self):
        # DisplayDevice has no Percentage; BAT0 is present but also has no
        # Percentage (an "earlier fallback without Percentage" case from the
        # review request); BAT1 has a real Percentage.  The loop must skip
        # BAT0 and return BAT1.
        mock_obj = self.spawn_upower_no_percentage(is_present=True, device_type=2, state=2)
        self.add_upower_battery_no_percentage(
            mock_obj,
            path=UPOWER_BAT0_PATH,
            is_present=True,
            device_type=2,
            state=2,
        )
        self.add_upower_battery(
            mock_obj,
            path=UPOWER_BAT1_PATH,
            is_present=True,
            device_type=2,
            percentage=33.0,
            state=2,
        )

        status = run_probe()

        self.assertEqual(status["battery_visible"], "true")
        self.assertEqual(status["battery_text"], "33%")


if __name__ == "__main__":
    unittest.main()
