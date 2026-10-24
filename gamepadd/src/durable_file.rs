// Copyright (C) 2026 Canonical Ltd.
// SPDX-License-Identifier: GPL-3.0-or-later

use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};

/// Never open a predictable existing temporary file for writing: a rejected
/// hardlink must not have been truncated before its identity was checked.
pub fn replace(path: &Path, bytes: &[u8], owner: u32) -> std::io::Result<()> {
    static SEQUENCE: AtomicU64 = AtomicU64::new(0);
    let parent = path
        .parent()
        .filter(|path| !path.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let name = path
        .file_name()
        .ok_or_else(|| std::io::Error::other("state path has no filename"))?;
    let mut temp_name = name.to_os_string();
    temp_name.push(format!(
        ".{}-{}.tmp",
        std::process::id(),
        SEQUENCE.fetch_add(1, Ordering::Relaxed)
    ));
    let temp = parent.join(temp_name);
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
        .open(&temp)?;
    let result = (|| {
        let metadata = file.metadata()?;
        if !metadata.is_file() || metadata.uid() != owner || metadata.nlink() != 1 || metadata.mode() & 0o077 != 0 {
            return Err(std::io::Error::other("unsafe exclusive state temporary file"));
        }
        file.write_all(bytes)?;
        file.sync_all()?;
        fs::rename(&temp, path)?;
        File::open(parent)?.sync_all()
    })();
    if result.is_err() {
        // Only this call's exclusively created path is eligible for cleanup.
        match fs::remove_file(&temp) {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => tracing::warn!(%error, path = %temp.display(), "cannot remove failed state temporary file"),
        }
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn predictable_symlinks_and_hardlinks_are_never_truncated() {
        let root = std::env::temp_dir().join(format!("gp-durable-{}", std::process::id()));
        fs::create_dir(&root).unwrap();
        let victim = root.join("victim");
        fs::write(&victim, b"preserved").unwrap();
        fs::hard_link(&victim, root.join("journal.new")).unwrap();
        std::os::unix::fs::symlink(&victim, root.join("journal.tmp")).unwrap();
        let journal = root.join("journal.json");
        replace(&journal, b"new journal", unsafe { libc::geteuid() }).unwrap();
        assert_eq!(fs::read(&victim).unwrap(), b"preserved");
        assert_eq!(fs::read(&journal).unwrap(), b"new journal");
        assert_eq!(fs::metadata(&journal).unwrap().mode() & 0o777, 0o600);
        for name in ["journal.new", "journal.tmp", "journal.json", "victim"] {
            fs::remove_file(root.join(name)).unwrap();
        }
        fs::remove_dir(root).unwrap();
    }
}
