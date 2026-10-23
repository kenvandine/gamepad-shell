// Copyright (C) 2026 Canonical Ltd.
// SPDX-License-Identifier: GPL-3.0-or-later

use serde::{Deserialize, Serialize};
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};

pub const CONTROL: &str = "/writable/system-data/gamepad-input/control";
pub const RELEASE: &str = "/writable/system-data/gamepad-input/releases/1";
pub type Result<T> = std::result::Result<T, Box<dyn std::error::Error + Send + Sync>>;

pub fn owner_uid() -> u32 {
    #[cfg(test)]
    {
        unsafe { libc::geteuid() }
    }
    #[cfg(not(test))]
    {
        0
    }
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Request {
    pub version: u32,
    pub id: String,
    pub enabled: bool,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Reply {
    pub version: u32,
    pub id: String,
    pub enabled: bool,
    pub error: Option<String>,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HostSnapshot {
    pub version: u32,
    pub boot_id: String,
    pub sources: Vec<String>,
    pub target_types: Vec<String>,
    pub error: Option<String>,
}

pub fn snapshot() -> Result<String> {
    let path = Path::new(CONTROL).join("snapshot.json");
    let file = private_file(&path, false)?;
    if file.metadata()?.modified()?.elapsed()? > std::time::Duration::from_secs(3) {
        return Err("input host ownership snapshot expired".into());
    }
    let state: HostSnapshot = read(&path)?;
    if state.version != 1 || fs::read_to_string("/proc/sys/kernel/random/boot_id")?.trim() != state.boot_id {
        return Err("input host ownership snapshot has incompatible version/boot identity".into());
    }
    Ok(serde_json::to_string(&state)?)
}

pub fn startup_reply(previous: Option<Request>) -> Reply {
    Reply {
        version: 1,
        id: previous.map(|request| request.id).unwrap_or_default(),
        enabled: false,
        error: Some("helper started disabled; issue a fresh explicit request".into()),
    }
}

pub fn private_file(path: &Path, write: bool) -> Result<File> {
    let file = OpenOptions::new()
        .read(true)
        .write(write)
        .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
        .open(path)?;
    let metadata = file.metadata()?;
    if !metadata.is_file() || metadata.uid() != owner_uid() || metadata.mode() & 0o077 != 0 || metadata.nlink() != 1 {
        return Err(format!("unsafe root control file: {}", path.display()).into());
    }
    Ok(file)
}

pub fn read<T: serde::de::DeserializeOwned>(path: &Path) -> Result<T> {
    let mut bytes = Vec::new();
    private_file(path, false)?.take(65537).read_to_end(&mut bytes)?;
    if bytes.len() > 65536 {
        return Err("oversized input control file".into());
    }
    Ok(serde_json::from_slice(&bytes)?)
}

pub fn atomic<T: Serialize>(path: &Path, value: &T) -> Result<()> {
    atomic_bytes(path, &serde_json::to_vec(value)?)
}

pub fn atomic_bytes(path: &Path, bytes: &[u8]) -> Result<()> {
    if bytes.len() > 65536 {
        return Err("input state exceeds bounded recovery format".into());
    }
    let temp = path.with_extension("new");
    let mut file = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
        .open(&temp)?;
    let metadata = file.metadata()?;
    if !metadata.is_file() || metadata.uid() != owner_uid() || metadata.nlink() != 1 || metadata.mode() & 0o077 != 0 {
        return Err("unsafe input state temporary file".into());
    }
    file.write_all(bytes)?;
    file.sync_all()?;
    fs::rename(&temp, path)?;
    File::open(path.parent().ok_or("state path lacks parent")?)?.sync_all()?;
    Ok(())
}

pub fn authorized(uid: Option<u32>, label: Option<&[u8]>) -> bool {
    let label = label.map(|label| label.strip_suffix(&[0]).unwrap_or(label));
    uid == Some(0)
        && matches!(
            label,
            Some(b"snap.gamepad-shell.input-provider") | Some(b"snap.gamepad-shell.input-provider (enforce)")
        )
}

pub async fn request(enabled: bool) -> Result<()> {
    static BUSY: AtomicBool = AtomicBool::new(false);
    if BUSY.swap(true, Ordering::AcqRel) {
        return Err("input provider control is busy".into());
    }
    struct BusyGuard;
    impl Drop for BusyGuard {
        fn drop(&mut self) {
            BUSY.store(false, Ordering::Release);
        }
    }
    let _guard = BusyGuard;
    let directory = Path::new(CONTROL);
    let metadata = fs::symlink_metadata(directory)?;
    if !metadata.is_dir() || metadata.uid() != 0 || metadata.mode() & 0o077 != 0 {
        return Err("unsafe or unprovisioned input host control directory".into());
    }
    let id = format!(
        "{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)?
            .as_nanos()
    );
    atomic(
        &directory.join("request.json"),
        &Request {
            version: 1,
            id: id.clone(),
            enabled,
        },
    )?;
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
    loop {
        match read::<Reply>(&directory.join("reply.json")) {
            Ok(reply) if reply.version == 1 && reply.id == id => {
                if let Some(error) = reply.error {
                    return Err(error.into());
                }
                if reply.enabled != enabled {
                    return Err("input host did not acknowledge requested state".into());
                }
                return Ok(());
            }
            Ok(_) => {}
            Err(error) if !directory.join("reply.json").try_exists()? => {
                tracing::debug!(%error, "waiting for input host reply");
            }
            Err(error) => return Err(error),
        }
        if std::time::Instant::now() >= deadline {
            // Cancel an unacknowledged enable rather than leave it queued for
            // a delayed host. This is not a success acknowledgement of cleanup.
            if enabled {
                atomic(
                    &directory.join("request.json"),
                    &Request {
                        version: 1,
                        id: format!("{id}-cancel"),
                        enabled: false,
                    },
                )?;
            }
            return Err("input host acknowledgement timed out; state is unconfirmed, inspect host service".into());
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn caller_needs_root_and_exact_enforced_app_label() {
        assert!(authorized(Some(0), Some(b"snap.gamepad-shell.input-provider\0")));
        assert!(authorized(
            Some(0),
            Some(b"snap.gamepad-shell.input-provider (enforce)\0")
        ));
        assert!(!authorized(Some(1000), Some(b"snap.gamepad-shell.input-provider")));
        assert!(!authorized(Some(0), Some(b"unconfined")));
        assert!(!authorized(Some(0), Some(b"snap.gamepad-shell.gamepad-shell")));
        assert!(!authorized(
            Some(0),
            Some(b"snap.gamepad-shell.input-provider (complain)")
        ));
        assert!(!authorized(Some(0), None));
    }

    #[test]
    fn persisted_enable_is_not_replayed_at_startup() {
        let reply = startup_reply(Some(Request {
            version: 1,
            id: "previous-boot".into(),
            enabled: true,
        }));
        assert_eq!(reply.id, "previous-boot");
        assert!(!reply.enabled);
        assert!(reply.error.is_some());
        assert!(!startup_reply(None).enabled);
    }

    #[test]
    fn control_schema_accepts_no_commands_paths_or_non_boolean_activation() {
        for invalid in [
            r#"{"version":1,"id":"x","enabled":"true"}"#,
            r#"{"version":1,"id":"x","enabled":true,"command":"reboot"}"#,
            r#"{"version":1,"id":"x","enabled":true,"path":"/etc/passwd"}"#,
        ] {
            assert!(serde_json::from_str::<Request>(invalid).is_err());
        }
    }
}
