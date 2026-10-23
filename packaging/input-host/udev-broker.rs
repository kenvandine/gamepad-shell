// Copyright (C) 2026 Canonical Ltd.
// SPDX-License-Identifier: GPL-3.0-or-later
// Included only in the pinned host-provider build, not upstream InputPlumber.

#[derive(Debug, PartialEq, Eq)]
pub enum HideFlag {
    ChangePermissions,
    MoveSourceDevice,
}

const BROKER: &str = "/writable/system-data/gamepad-input/releases/1/usr/libexec/gamepad-input-host";

async fn broker(command: &str, path: Option<&str>) -> Result<(), Box<dyn Error>> {
    let mut process = Command::new(BROKER);
    process.arg(command).kill_on_drop(true);
    if let Some(path) = path {
        let name = std::path::Path::new(path)
            .file_name()
            .and_then(|name| name.to_str())
            .ok_or("invalid source node")?;
        let directory = if name.starts_with("event") || name.starts_with("js") {
            "/dev/input"
        } else {
            "/dev"
        };
        if std::path::Path::new(directory).join(name) != std::path::Path::new(path) {
            return Err("broker requires original canonical source path".into());
        }
        process.arg(name);
    }
    let status = tokio::time::timeout(std::time::Duration::from_secs(20), process.status()).await??;
    if !status.success() {
        return Err(format!("host input broker {command} failed: {status}").into());
    }
    Ok(())
}

pub async fn hide_device(path: &str, flags: &[HideFlag]) -> Result<(), Box<dyn Error>> {
    let result = if flags.contains(&HideFlag::MoveSourceDevice) {
        Err("host broker ABI 1 does not move source nodes; HIDE_DEVICES_FROM_ROOT must be disabled".into())
    } else if !flags.contains(&HideFlag::ChangePermissions) {
        Err("host broker requires permission-based source hiding".into())
    } else {
        broker("hide", Some(path)).await
    };
    if let Err(error) = result {
        // Upstream logs hide errors and continues. The managed host build must
        // not run a virtual target alongside an unauthorized/unhidden source.
        // The supervising host helper recovers every journaled source on exit.
        log::error!("Fatal host source ownership failure for {path}: {error}");
        std::process::exit(78);
    }
    Ok(())
}

pub async fn unhide_device(path: String) -> Result<(), Box<dyn Error>> {
    broker("unhide", Some(&path)).await
}

pub async fn unhide_all() -> Result<(), Box<dyn Error>> {
    broker("unhide-all", None).await
}
