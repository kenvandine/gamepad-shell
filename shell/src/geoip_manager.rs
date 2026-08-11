// Gamepad Shell - network-based timezone auto-detect
//
// One-shot, best-effort: run once at startup (see main.rs) when
// com.ubuntu.Gamepad's timezone-set-manually key is still false, i.e.
// nobody has ever picked a timezone from Settings > Time. Asks
// https://geoip.ubuntu.com/lookup - the same IP-geolocation endpoint
// Ubiquity uses to preselect a timezone during install - and applies
// whatever it returns. Silently gives up on any failure (offline, DNS
// failure, unexpected response): the alternative is whatever
// systemd-timedated already defaults to, which is no worse than not
// having tried.
//
// Uses the soup3 crate (the libsoup3 GTK-rs binding, exposed as the
// `soup` extern crate) rather than a pure-Rust HTTP
// client: libsoup-3.0 and its TLS backend are already installed as part
// of the GTK stack this shell depends on regardless, so this adds no new
// system library and no new Rust TLS/crypto stack to the vendored
// dependency tree - just a thin binding crate, the same shape as every
// other *-sys/gtk-rs crate already vendored here.
//
// Copyright (C) 2026 Canonical Ltd.
// SPDX-License-Identifier: GPL-3.0-or-later

use soup::prelude::*;

use crate::timedate_manager::TimedateManagerClient;

const GEOIP_LOOKUP_URL: &str = "https://geoip.ubuntu.com/lookup";

/// Hand-rolled rather than pulling in a real XML parser for one field -
/// the response is a small, stable, Canonical-controlled format
/// (`<Response>...<TimeZone>Area/City</TimeZone>...</Response>`), and a
/// missing/malformed tag just means `autodetect_timezone()` gives up, the
/// same as any other failure here.
fn extract_timezone(body: &str) -> Option<&str> {
    let start_tag = "<TimeZone>";
    let end_tag = "</TimeZone>";

    let start = body.find(start_tag)? + start_tag.len();
    let end = start + body[start..].find(end_tag)?;
    let zone = body[start..end].trim();

    (!zone.is_empty()).then_some(zone)
}

/// Fire-and-forget: takes ownership of `timedate` purely so its D-Bus
/// proxy and event sender stay alive until the async GET completes -
/// nothing else ever touches this particular instance (see main.rs's
/// call site, which constructs a dedicated one for this).
pub fn autodetect_timezone(timedate: TimedateManagerClient) {
    let Ok(message) = soup::Message::new("GET", GEOIP_LOOKUP_URL) else {
        return;
    };

    let session = soup::Session::new();
    session.send_and_read_async(&message, glib::Priority::DEFAULT, gio::Cancellable::NONE, move |result| {
        let Ok(bytes) = result else { return };
        let Ok(body) = std::str::from_utf8(&bytes) else { return };
        let Some(zone) = extract_timezone(body) else { return };
        timedate.set_timezone(zone);

        // set_timezone() is fire-and-forget (see its own doc comment) and
        // this one-shot `timedate` gets dropped right after this closure
        // returns, so nothing here would otherwise ever apply the new
        // zone to this process's own clock - see
        // TimedateManagerClient::sync_process_tz()'s doc comment for why
        // that step is needed at all.
        std::env::set_var("TZ", zone);
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_timezone_from_geoip_response() {
        let body = "<Response><Ip>1.2.3.4</Ip><TimeZone>America/Denver</TimeZone><Latitude>0</Latitude></Response>";
        assert_eq!(extract_timezone(body), Some("America/Denver"));
    }

    #[test]
    fn missing_tag_returns_none() {
        assert_eq!(extract_timezone("<Response><Ip>1.2.3.4</Ip></Response>"), None);
    }

    #[test]
    fn empty_tag_returns_none() {
        assert_eq!(extract_timezone("<Response><TimeZone></TimeZone></Response>"), None);
    }

    #[test]
    fn malformed_response_returns_none() {
        assert_eq!(extract_timezone("not xml at all"), None);
    }
}
