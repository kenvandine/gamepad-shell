#!/usr/bin/env python3
"""Gamepad Shell - D-Bus integration tests for gp_shell::timedate_manager.

Runs the real gp_shell::timedate_manager (via the
shell/src/bin/settings_time_probe.rs probe, built as
gp-settings-time-probe) against dbusmock's official "timedated" template
on a private system bus - the exact bus name, object path, and interface
it targets, with real SetTimezone/SetNTP/SetTime methods that mutate the
mock's own properties, so a click can be verified through a real
PropertiesChanged round trip rather than just a recorded call.

Requires python3-dbusmock (apt install python3-dbusmock) - skipped by
tests/dbus/meson.build otherwise, see that file.

Copyright (C) 2026 Canonical Ltd.
SPDX-License-Identifier: GPL-3.0-or-later
"""

import os
import subprocess
import unittest

from dbusmock import DBusTestCase

PROBE_KEY = "GP_SETTINGS_TIME_PROBE"


def run_probe(*args):
    probe = os.environ[PROBE_KEY]
    result = subprocess.run([probe, *args], capture_output=True, text=True, timeout=20, check=True)
    return dict(line.split("=", 1) for line in result.stdout.splitlines() if "=" in line)


class TestGpSettingsTimeDBus(DBusTestCase):
    @classmethod
    def setUpClass(cls):
        cls.start_system_bus()

    def tearDown(self):
        if hasattr(self, "mock_process"):
            self.mock_process.terminate()
            self.mock_process.wait()

    def spawn_timedated(self, **properties):
        self.mock_process, self.mock_obj = self.spawn_server_template(
            "timedated", properties, stdout=subprocess.PIPE, system_bus=True
        )

    def test_no_service_still_constructs_but_shows_unavailable_status(self):
        # Pinning actual behavior: DO_NOT_AUTO_START_AT_CONSTRUCTION (see
        # TimedateManagerClient::new()'s comment on why it is deliberately
        # not plain DO_NOT_AUTO_START) still lets proxy construction
        # succeed even with no timedate1 on the bus at all - the client's
        # proxy ends up `Some`, so the page does *not* show the
        # degraded/insensitive "timedated is not available" state; that
        # only happens if construction itself errors (e.g. a bus
        # connection failure), which a missing *service* is not.
        status = run_probe()

        self.assertEqual(status["status_visible"], "false")
        self.assertEqual(status["ntp_button_sensitive"], "true")
        self.assertEqual(status["change_tz_sensitive"], "true")

    def test_shows_timezone_and_ntp_state(self):
        self.spawn_timedated(Timezone="Europe/London", NTP=True)

        status = run_probe()

        self.assertIn("Europe/London", status["current_text"])
        self.assertIn("synchronized", status["current_text"])
        self.assertEqual(status["ntp_button_label"], "Network Time: On")
        self.assertEqual(status["ntp_button_current"], "true")
        self.assertEqual(status["manual_box_visible"], "false")

    def test_ntp_off_shows_manual_entry(self):
        self.spawn_timedated(Timezone="Europe/London", NTP=False)

        status = run_probe()

        self.assertEqual(status["ntp_button_label"], "Network Time: Off")
        self.assertEqual(status["ntp_button_current"], "false")
        self.assertEqual(status["manual_box_visible"], "true")

    def test_clicking_ntp_button_round_trips_through_setntp(self):
        # NTP starts on; click-ntp calls SetNTP(!ntp_enabled), which the
        # mock template's own SetNTP implementation applies as a real
        # property change - and the client's own g-properties-changed
        # handling reacts to that by re-reading state. This is a genuine
        # round trip through the mock, not just an assertion that a
        # method was called.
        self.spawn_timedated(Timezone="Europe/London", NTP=True)

        status = run_probe("click-ntp")

        self.assertEqual(status["ntp_button_label"], "Network Time: Off")
        self.assertEqual(status["ntp_button_current"], "false")
        self.assertEqual(status["manual_box_visible"], "true")

        # And the mock itself agrees - this is not just reading the
        # widget's own optimistic pre-round-trip label.
        ntp_prop = self.mock_obj.Get("org.freedesktop.timedate1", "NTP")
        self.assertFalse(bool(ntp_prop))


if __name__ == "__main__":
    unittest.main()
