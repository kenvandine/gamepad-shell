// Copyright (C) 2026 Canonical Ltd.
// SPDX-License-Identifier: GPL-3.0-or-later

#[zbus::proxy(
    interface = "com.ubuntu.Gamepad.Daemon1",
    default_service = "com.ubuntu.Gamepad.Daemon",
    default_path = "/com/ubuntu/Gamepad/Daemon"
)]
trait Provider {
    fn set_composite_enabled(&self, enabled: bool) -> zbus::Result<()>;
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    if unsafe { libc::geteuid() } != 0 {
        return Err("run with sudo: snap run gamepad-shell.input-provider enable|disable".into());
    }
    let args: Vec<_> = std::env::args().skip(1).collect();
    let enabled = match args.as_slice() {
        [arg] if arg == "enable" => true,
        [arg] if arg == "disable" => false,
        _ => return Err("usage: input-provider enable|disable".into()),
    };
    let connection = zbus::Connection::system().await?;
    ProviderProxy::new(&connection)
        .await?
        .set_composite_enabled(enabled)
        .await?;
    println!(
        "Host provider {} acknowledged; check composite readiness before using controller input.",
        if enabled { "start" } else { "stop and recovery" }
    );
    Ok(())
}
