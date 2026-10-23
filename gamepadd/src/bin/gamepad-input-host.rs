// Copyright (C) 2026 Canonical Ltd.
// SPDX-License-Identifier: GPL-3.0-or-later

use gamepadd::{input_control, input_host};
use input_control::{Reply, Request, Result, CONTROL, RELEASE};
use input_host::{Host, Store, STATE};
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

async fn publish_snapshot(connection: &zbus::Connection, enabled: bool) -> Result<()> {
    let mut snapshot = input_control::HostSnapshot {
        version: 1,
        boot_id: std::fs::read_to_string("/proc/sys/kernel/random/boot_id")?
            .trim()
            .into(),
        sources: Vec::new(),
        target_types: Vec::new(),
        error: None,
    };
    if enabled {
        let result = tokio::time::timeout(Duration::from_secs(1), async {
            let proxy = zbus::fdo::ObjectManagerProxy::builder(connection)
                .destination("org.shadowblip.InputPlumber")?
                .path("/org/shadowblip/InputPlumber")?
                .build()
                .await?;
            let objects = proxy.get_managed_objects().await?;
            for interfaces in objects.values() {
                if let Some(composite) = interfaces.get("org.shadowblip.Input.CompositeDevice") {
                    let paths: Vec<String> = composite
                        .get("SourceDevicePaths")
                        .ok_or("InputPlumber omitted source ownership")?
                        .try_clone()?
                        .try_into()?;
                    snapshot.sources.extend(paths);
                }
                if let Some(target) = interfaces.get("org.shadowblip.Input.Target") {
                    let kind: String = target
                        .get("DeviceType")
                        .ok_or("InputPlumber omitted target type")?
                        .try_clone()?
                        .try_into()?;
                    snapshot.target_types.push(kind);
                }
            }
            Ok::<(), Box<dyn std::error::Error + Send + Sync>>(())
        })
        .await;
        match result {
            Ok(Ok(())) => {}
            Ok(Err(error)) => snapshot.error = Some(error.to_string()),
            Err(error) => snapshot.error = Some(format!("InputPlumber ownership read timed out: {error}")),
        }
    } else {
        snapshot.error = Some("host provider is disabled".into());
    }
    input_control::atomic(&Path::new(CONTROL).join("snapshot.json"), &snapshot)
}

fn recover() -> Result<()> {
    Store::open(Host, Path::new(STATE))?.recover()
}

fn reply(id: String, enabled: bool, error: Option<String>) -> Result<()> {
    input_control::atomic(
        &Path::new(CONTROL).join("reply.json"),
        &Reply {
            version: 1,
            id,
            enabled,
            error,
        },
    )
}

fn start() -> Result<Child> {
    // Policy is deliberately absent on a fresh image. An empty allowlist is
    // not permission to let a provider grab every visible physical device.
    input_host::validate_policy()?;
    recover()?;
    input_control::atomic(&Path::new(STATE).join("active.json"), &true)?;
    let result = Command::new(format!("{RELEASE}/usr/bin/inputplumber"))
        .env_clear()
        .env("PATH", format!("{RELEASE}/usr/bin:/usr/sbin:/usr/bin:/sbin:/bin"))
        .env("LD_LIBRARY_PATH", format!("{RELEASE}/usr/lib"))
        .env("XDG_DATA_DIRS", format!("{RELEASE}/usr/share"))
        .env("XDG_DATA_HOME", format!("{RELEASE}/usr/share"))
        .env("RUST_LOG", "info")
        .stdin(Stdio::null())
        .stdout(Stdio::inherit())
        .stderr(Stdio::inherit())
        .spawn();
    if result.is_err() {
        input_control::atomic(&Path::new(STATE).join("active.json"), &false)?;
    }
    Ok(result?)
}

fn stop(child: &mut Option<Child>) -> Result<()> {
    input_control::atomic(&Path::new(STATE).join("active.json"), &false)?;
    if let Some(process) = child.as_mut() {
        if process.try_wait()?.is_none() {
            if unsafe { libc::kill(process.id() as i32, libc::SIGTERM) } != 0 {
                return Err(std::io::Error::last_os_error().into());
            }
            let deadline = Instant::now() + Duration::from_secs(10);
            while process.try_wait()?.is_none() {
                if Instant::now() >= deadline {
                    process.kill()?;
                    process.wait()?;
                    break;
                }
                std::thread::sleep(Duration::from_millis(25));
            }
        }
    }
    *child = None;
    recover()
}

async fn serve() -> Result<()> {
    let _supervisor = input_host::lock(&Path::new(STATE).join("provider.lock"))?;
    input_host::private_dir(Path::new(CONTROL))?;
    let connection = zbus::Connection::system().await?;
    publish_snapshot(&connection, false).await?;
    input_control::atomic(&Path::new(STATE).join("active.json"), &false)?;
    recover()?;
    // Never replay a persisted enable after a host/helper restart.
    let previous = match input_control::read::<Request>(&Path::new(CONTROL).join("request.json")) {
        Ok(request) => Some(request),
        Err(error) if !Path::new(CONTROL).join("request.json").try_exists()? => {
            tracing::debug!(%error, "no previous control request");
            None
        }
        Err(error) => return Err(error),
    };
    let initial = input_control::startup_reply(previous);
    let mut last_id = initial.id.clone();
    input_control::atomic(&Path::new(CONTROL).join("reply.json"), &initial)?;
    let mut child: Option<Child> = None;
    let mut term = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())?;
    let mut interval = tokio::time::interval(Duration::from_millis(250));
    let mut last_snapshot = Instant::now();
    loop {
        tokio::select! {
            _ = term.recv() => break,
            _ = tokio::signal::ctrl_c() => break,
            _ = interval.tick() => {
                if last_snapshot.elapsed() >= Duration::from_secs(1) {
                    publish_snapshot(&connection, child.is_some()).await?;
                    last_snapshot = Instant::now();
                }
                if let Some(process) = child.as_mut() {
                    if let Some(status) = process.try_wait()? {
                        let cleanup = stop(&mut child);
                        reply(last_id.clone(), false, Some(format!("InputPlumber exited {status}; cleanup: {:?}", cleanup.as_ref().err())))?;
                        cleanup?;
                    }
                }
                let request = match input_control::read::<Request>(&Path::new(CONTROL).join("request.json")) {
                    Ok(request) => request,
                    Err(_error) if !Path::new(CONTROL).join("request.json").try_exists()? => continue,
                    Err(error) => {
                        stop(&mut child)?;
                        return Err(error);
                    }
                };
                if request.id == last_id { continue; }
                if request.version != 1 || request.id.is_empty() || request.id.len() > 128 {
                    stop(&mut child)?;
                    return Err("invalid input control request/version".into());
                }
                last_id = request.id;
                let result = if request.enabled {
                    if child.is_none() {
                        match start() {
                            Ok(process) => { child = Some(process); Ok(()) }
                            Err(error) => Err(error),
                        }
                    } else { Ok(()) }
                } else {
                    stop(&mut child)
                };
                reply(last_id.clone(), child.is_some(), result.as_ref().err().map(ToString::to_string))?;
                if let Err(error) = result {
                    tracing::error!(%error, "input provider request failed");
                }
            }
        }
    }
    stop(&mut child)
}

#[tokio::main]
async fn main() -> Result<()> {
    tracing_subscriber::fmt().with_env_filter("info").init();
    if unsafe { libc::geteuid() } != 0 {
        return Err("gamepad-input-host is host-root-only".into());
    }
    input_host::private_dir(Path::new(STATE))?;
    let args: Vec<_> = std::env::args().skip(1).collect();
    match args.as_slice() {
        [command] if command == "serve" => serve().await,
        [command] if command == "recover" => {
            let _supervisor = input_host::lock(&Path::new(STATE).join("provider.lock"))?;
            recover()
        }
        [command] if command == "unhide-all" => recover(),
        [command, name] if ["hide", "unhide", "enforce"].contains(&command.as_str()) => {
            input_host::node_path(name)?;
            let mut store = Store::open(Host, Path::new(STATE))?;
            match command.as_str() {
                "hide" => {
                    if !input_control::read::<bool>(&Path::new(STATE).join("active.json"))? {
                        return Err("provider is not explicitly enabled".into());
                    }
                    store.hide(name)
                }
                "unhide" => store.restore(name),
                _ => {
                    let node = store
                        .journal
                        .nodes
                        .iter()
                        .find(|node| node.name == *name)
                        .ok_or("node is not journaled")?;
                    Host::enforce(node)
                }
            }
        }
        _ => Err("usage: gamepad-input-host serve|recover|hide NODE|unhide NODE|enforce NODE".into()),
    }
}
