// Copyright (C) 2026 Canonical Ltd.
// SPDX-License-Identifier: GPL-3.0-or-later

use gamepadd::{input_control, input_host};
use input_control::{Inbox, Incoming, Reply, Result, CONTROL, RELEASE};
use input_host::{Host, Store, STATE};
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

async fn collect_snapshot(connection: &zbus::Connection, enabled: bool) -> Result<input_control::HostSnapshot> {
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
    Ok(snapshot)
}

async fn publish_snapshot(snapshot: input_control::HostSnapshot) -> Result<()> {
    tokio::task::spawn_blocking(move || input_control::atomic(&Path::new(CONTROL).join("snapshot.json"), &snapshot))
        .await?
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

struct Transition {
    id: String,
    enabled: bool,
    reason: Option<String>,
}

type Operation = tokio::task::JoinHandle<(Option<Child>, Result<()>)>;

fn may_publish_ready(operation_pending: bool, queued: bool, blocked: bool) -> bool {
    !operation_pending && !queued && !blocked
}

fn transition(child: Option<Child>, enabled: bool, needs_cleanup: bool) -> Operation {
    // Exactly one lifecycle job owns the child/journal. The async control and
    // snapshot loop remains live even if SIGTERM/udevadm/recovery takes seconds.
    tokio::task::spawn_blocking(move || change(child, enabled, needs_cleanup, start, stop))
}

fn change<T>(
    child: Option<T>,
    enabled: bool,
    needs_cleanup: bool,
    start: impl FnOnce() -> Result<T>,
    mut stop: impl FnMut(&mut Option<T>) -> Result<()>,
) -> (Option<T>, Result<()>) {
    let mut child = child;
    let result = (|| {
        if enabled && needs_cleanup {
            stop(&mut child)?;
        }
        if enabled && child.is_none() {
            match start() {
                Ok(process) => {
                    child = Some(process);
                    Ok(())
                }
                Err(error) => Err(error),
            }
        } else if enabled {
            Ok(())
        } else {
            stop(&mut child)
        }
    })();
    (child, result)
}

async fn unavailable(connection: &zbus::Connection, reason: &str) -> Result<()> {
    let mut snapshot = collect_snapshot(connection, false).await?;
    snapshot.error = Some(reason.into());
    publish_snapshot(snapshot).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{
        atomic::{AtomicUsize, Ordering},
        mpsc, Arc,
    };

    #[tokio::test(flavor = "current_thread")]
    async fn stalled_lifecycle_leaves_event_loop_responsive_and_never_reports_ready() {
        let (release, wait) = mpsc::channel();
        let job = tokio::task::spawn_blocking(move || {
            change(
                None::<()>,
                true,
                true,
                || Ok(()),
                |_| {
                    wait.recv().unwrap();
                    Ok(())
                },
            )
        });
        for _ in 0..3 {
            tokio::time::sleep(Duration::from_millis(10)).await;
            assert!(!job.is_finished(), "worker should still be in cleanup");
            assert!(!may_publish_ready(true, false, false));
        }
        release.send(()).unwrap();
        assert!(job.await.unwrap().1.is_ok());
    }

    #[test]
    fn recovery_failure_blocks_activation_and_successful_retry_can_start() {
        let starts = Arc::new(AtomicUsize::new(0));
        let count = starts.clone();
        let (child, result) = change(
            Some(()),
            true,
            true,
            move || {
                count.fetch_add(1, Ordering::SeqCst);
                Ok(())
            },
            |_| Err("journal recovery still failed".into()),
        );
        assert!(result.is_err());
        assert_eq!(starts.load(Ordering::SeqCst), 0);
        assert!(!may_publish_ready(false, false, result.is_err()));
        let count = starts.clone();
        let (child, result) = change(
            child,
            true,
            true,
            move || {
                count.fetch_add(1, Ordering::SeqCst);
                Ok(())
            },
            |child| {
                *child = None;
                Ok(())
            },
        );
        assert!(result.is_ok());
        assert!(child.is_some());
        assert_eq!(starts.load(Ordering::SeqCst), 1);
        assert!(may_publish_ready(false, false, result.is_err()));
    }
}

async fn serve() -> Result<()> {
    let _supervisor = input_host::lock(&Path::new(STATE).join("provider.lock"))?;
    input_host::private_dir(Path::new(CONTROL))?;
    let connection = zbus::Connection::system().await?;
    unavailable(&connection, "startup recovery in progress; provider disabled").await?;
    let mut inbox = Inbox::default();
    let previous = inbox.poll(Path::new(CONTROL))?;
    let (id, reason) = match previous {
        Some(Incoming::Request(request)) => (request.id, "helper restarted disabled; issue a fresh request".into()),
        Some(Incoming::Rejected { id, error }) => (id, format!("rejected startup request: {error}")),
        None => (String::new(), "helper started disabled".into()),
    };
    let mut active = Transition {
        id,
        enabled: false,
        reason: Some(reason),
    };
    let mut operation = Some(transition(None, false, true));
    let mut queued: Option<Transition> = None;
    let mut child: Option<Child> = None;
    let mut blocked = Some("startup recovery in progress".to_string());
    let mut snapshot_task: Option<tokio::task::JoinHandle<Result<input_control::HostSnapshot>>> = None;
    let mut term = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())?;
    let mut interval = tokio::time::interval(Duration::from_millis(100));
    let mut last_snapshot = Instant::now() - Duration::from_secs(1);
    let mut shutting_down = false;
    loop {
        tokio::select! {
            _ = term.recv(), if !shutting_down => { shutting_down = true; },
            _ = tokio::signal::ctrl_c(), if !shutting_down => { shutting_down = true; },
            _ = interval.tick() => {}
        }
        if shutting_down {
            queued = Some(Transition {
                id: active.id.clone(),
                enabled: false,
                reason: Some("host shutting down".into()),
            });
        } else {
            let (returned, incoming) = tokio::task::spawn_blocking(move || {
                let incoming = inbox.poll(Path::new(CONTROL));
                (inbox, incoming)
            })
            .await?;
            inbox = returned;
            match incoming {
                Ok(Some(Incoming::Request(request))) => {
                    queued = Some(Transition {
                        id: request.id,
                        enabled: request.enabled,
                        reason: None,
                    });
                }
                Ok(Some(Incoming::Rejected { id, error })) => {
                    tracing::warn!(%error, "quarantined/rejected input control request");
                    let rejection = format!("rejected request: {error}; provider stop/recovery pending");
                    let reply_id = id.clone();
                    tokio::task::spawn_blocking(move || reply(reply_id, false, Some(rejection))).await??;
                    queued = Some(Transition {
                        id,
                        enabled: false,
                        reason: Some(format!("rejected request: {error}")),
                    });
                }
                Ok(None) => {}
                Err(error) => {
                    tracing::error!(%error, "input control directory unavailable");
                    queued = Some(Transition {
                        id: active.id.clone(),
                        enabled: false,
                        reason: Some(error.to_string()),
                    });
                }
            }
        }
        if operation.as_ref().is_some_and(|job| job.is_finished()) {
            let (returned_child, result) = operation.take().unwrap().await?;
            child = returned_child;
            blocked = result.as_ref().err().map(ToString::to_string);
            let error = match (&active.reason, &blocked) {
                (Some(reason), Some(error)) => Some(format!("{reason}; cleanup/activation failed: {error}")),
                (Some(reason), None) => Some(reason.clone()),
                (None, error) => error.clone(),
            };
            if let Some(error) = &error {
                tracing::warn!(%error, "input lifecycle result");
            }
            let id = active.id.clone();
            let enabled = child.is_some() && blocked.is_none();
            tokio::task::spawn_blocking(move || reply(id, enabled, error)).await??;
            if shutting_down && !active.enabled {
                return if let Some(error) = blocked {
                    Err(error.into())
                } else {
                    Ok(())
                };
            }
        }
        if operation.is_none() && queued.is_none() {
            if let Some(process) = child.as_mut() {
                if let Some(status) = process.try_wait()? {
                    queued = Some(Transition {
                        id: active.id.clone(),
                        enabled: false,
                        reason: Some(format!("InputPlumber exited {status}; recovering")),
                    });
                }
            }
        }
        if queued.is_some() {
            // Invalidate outstanding ready reads before any lifecycle change.
            if let Some(job) = snapshot_task.take() {
                job.abort();
            }
            unavailable(&connection, "provider transition/recovery pending").await?;
            if operation.is_none() {
                active = queued.take().unwrap();
                let needs_cleanup = blocked.is_some();
                blocked = Some("provider transition/recovery pending".into());
                operation = Some(transition(child.take(), active.enabled, needs_cleanup));
            }
        }
        if let Some(job) = snapshot_task.as_ref() {
            if job.is_finished() {
                let snapshot = snapshot_task.take().unwrap().await??;
                // No transition can have started since the task was retained.
                publish_snapshot(snapshot).await?;
            }
        }
        if last_snapshot.elapsed() >= Duration::from_secs(1) {
            if !may_publish_ready(operation.is_some(), queued.is_some(), blocked.is_some()) {
                unavailable(&connection, blocked.as_deref().unwrap_or("provider transition pending")).await?;
            } else if snapshot_task.is_none() {
                let connection = connection.clone();
                let enabled = child.is_some();
                snapshot_task = Some(tokio::spawn(
                    async move { collect_snapshot(&connection, enabled).await },
                ));
            }
            last_snapshot = Instant::now();
        }
    }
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
