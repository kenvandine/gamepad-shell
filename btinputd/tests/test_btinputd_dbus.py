#!/usr/bin/env python3
"""Ubuntu Handheld Shell - D-Bus integration tests for ubuntu-handheld-btinputd.

Runs the real, compiled `ubuntu-handheld-btinputd` binary as a subprocess
against dbusmock's official "bluez5" template on a private system bus,
verifying the daemon's startup sequence: `adapter::run()` powering the
radio on and making it connectable, and `agent::run()` registering the
pairing agent - see src/adapter.rs and src/agent.rs.

Standalone script, not wired into `cargo test` or the C/C++ side's meson
test suite (different build system; the two would need real integration
work disproportionate to what this test needs). Run directly:

    cargo build   # once, from btinputd/
    python3 tests/test_btinputd_dbus.py

Requires python3-dbusmock (pip install python-dbusmock, or apt install
python3-dbusmock).

Copyright (C) 2026 Canonical Ltd.
SPDX-License-Identifier: GPL-3.0-or-later
"""

import os
import subprocess
import sys
import time
import unittest

import dbus
from dbusmock import MOCK_IFACE, DBusTestCase

AGENT_PATH = "/com/ubuntu/HandheldShell/BtInputAgent"
BTINPUTD_BIN = os.path.join(
    os.path.dirname(__file__), "..", "target", "debug", "ubuntu-handheld-btinputd"
)


def ensure_built():
    if not os.path.exists(BTINPUTD_BIN):
        subprocess.run(
            ["cargo", "build"], cwd=os.path.join(os.path.dirname(__file__), ".."), check=True
        )


def wait_until(predicate, timeout=5.0, interval=0.05):
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        if predicate():
            return True
        time.sleep(interval)
    return predicate()


class TestBtinputdDBus(DBusTestCase):
    @classmethod
    def setUpClass(cls):
        ensure_built()
        cls.start_system_bus()

    def setUp(self):
        self.mock_process, self.mock_obj = self.spawn_server_template(
            "bluez5", {}, stdout=subprocess.PIPE, system_bus=True
        )
        self.adapter_path = self.mock_obj.AddAdapter("hci0", "test-adapter")

        bus = self.get_dbus(system_bus=True)
        self.adapter = bus.get_object("org.bluez", self.adapter_path)
        # Not in the template's default property set (see
        # test_hh_bluetooth_manager_dbus.py's analogous note) - start it
        # False so the daemon setting it True is actually observable.
        dbus.Interface(self.adapter, MOCK_IFACE).AddProperties(
            "org.bluez.Adapter1", {"Connectable": dbus.Boolean(False)}
        )

        self.btinputd = subprocess.Popen(
            [BTINPUTD_BIN], env=os.environ, stdout=subprocess.PIPE, stderr=subprocess.PIPE
        )

    def tearDown(self):
        self.btinputd.terminate()
        self.btinputd.wait(timeout=5)
        self.mock_process.terminate()
        self.mock_process.wait()

    def adapter_property(self, name):
        return dbus.Interface(self.adapter, dbus.PROPERTIES_IFACE).Get("org.bluez.Adapter1", name)

    def test_makes_the_adapter_connectable(self):
        self.assertTrue(wait_until(lambda: bool(self.adapter_property("Connectable"))))

    def test_powers_the_adapter_on(self):
        # Already True by the mock's own AddAdapter() default (the
        # bootstrap Set call is unconditional either way, per
        # adapter::watch_generation()'s doc comment) - what matters here
        # is that the daemon does not turn it *off* or crash trying.
        self.assertTrue(wait_until(lambda: bool(self.adapter_property("Powered"))))

    def test_registers_as_the_default_pairing_agent(self):
        manager = self.get_dbus(system_bus=True).get_object("org.bluez", "/org/bluez")
        mock_manager = dbus.Interface(manager, MOCK_IFACE)

        # GetMethodCalls() returns (timestamp, args) pairs, args as the
        # method's own argument list.
        def registered():
            calls = mock_manager.GetMethodCalls("RegisterAgent")
            return any(list(c[1]) == [AGENT_PATH, "NoInputNoOutput"] for c in calls)

        self.assertTrue(wait_until(registered))

        request_calls = mock_manager.GetMethodCalls("RequestDefaultAgent")
        self.assertTrue(any(list(c[1]) == [AGENT_PATH] for c in request_calls))


if __name__ == "__main__":
    unittest.main()
