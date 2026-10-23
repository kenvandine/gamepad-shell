// Copyright (C) 2026 Canonical Ltd.
// SPDX-License-Identifier: GPL-3.0-or-later

#[path = "../steam_bridge.rs"]
mod steam_bridge;
#[path = "../steam_profiles.rs"]
mod steam_profiles;

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    tracing_subscriber::fmt()
        .with_env_filter(tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into()))
        .init();

    let mut compatibility = false;
    let mut profiles = None;
    let mut journal = None;
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--compat" => compatibility = true,
            "--profiles" => profiles = Some(args.next().ok_or("--profiles requires a path")?),
            "--state" => journal = Some(std::path::PathBuf::from(args.next().ok_or("--state requires a path")?)),
            _ => {
                return Err(format!(
                    "unknown argument {arg:?}; usage: steam-bridge [--compat] [--profiles FILE --state FILE]"
                )
                .into())
            }
        }
    }
    if !compatibility && profiles.is_none() {
        return Err("enable --compat and/or --profiles FILE explicitly".into());
    }
    if profiles.is_some() != journal.is_some() {
        return Err("--profiles and --state must be supplied together (state parent directory must exist)".into());
    }
    let config = profiles
        .map(|path| steam_profiles::Config::load(std::path::Path::new(&path)))
        .transpose()?;
    let system = zbus::Connection::system().await?;
    let daemon = steam_bridge::daemon(&system).await?;
    // A single worker per session prevents overlapping profile ownership.
    let session = zbus::Connection::session().await?;
    session.request_name("com.ubuntu.Gamepad.SteamBridge").await?;
    if compatibility {
        steam_bridge::register(&session, daemon.clone()).await?;
        tracing::info!("registered experimental SteamOS power interfaces; Steam client support is not established");
    }
    let mut worker = steam_profiles::Worker::new(daemon, config.unwrap_or_default(), journal)?;
    let mut sigterm = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())?;
    let mut interval = tokio::time::interval(std::time::Duration::from_secs(1));
    loop {
        tokio::select! {
            _ = interval.tick() => {
                if let Err(error) = worker.tick(std::path::Path::new("/proc")).await {
                    tracing::warn!(%error, "Steam profile observation/apply failed");
                }
            }
            _ = sigterm.recv() => break,
            _ = tokio::signal::ctrl_c() => break,
        }
    }
    worker.restore().await?;
    Ok(())
}
