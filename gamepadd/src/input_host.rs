// Copyright (C) 2026 Canonical Ltd.
// SPDX-License-Identifier: GPL-3.0-or-later

//! Host-only, root-only InputPlumber device ownership. Never run inside a snap.
use crate::input_control::{self, Result};
use serde::{Deserialize, Serialize};
use std::fs::{self, File, OpenOptions};
use std::os::fd::AsRawFd;
use std::os::unix::fs::{DirBuilderExt, FileTypeExt, MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

pub const STATE: &str = "/writable/system-data/gamepad-input/state";
pub const CONFIG: &str = "/etc/gamepad-input/devices.json";
pub const HELPER: &str = "/writable/system-data/gamepad-input/releases/1/usr/libexec/gamepad-input-host";
const ACL: &[u8] = b"system.posix_acl_access\0";

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Node {
    pub name: String,
    pub boot_id: String,
    pub sysfs: String,
    pub inode: u64,
    pub rdev: u64,
    pub mode: u32,
    pub acl: Option<Vec<u8>>,
}

#[derive(Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Journal {
    pub nodes: Vec<Node>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Policy {
    devices: Vec<DeviceId>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct DeviceId {
    vendor: u16,
    product: u16,
}

pub fn node_path(name: &str) -> Result<PathBuf> {
    let (prefix, directory) = if name.starts_with("event") {
        ("event", "/dev/input")
    } else if name.starts_with("js") {
        ("js", "/dev/input")
    } else if name.starts_with("hidraw") {
        ("hidraw", "/dev")
    } else {
        return Err("only eventN, jsN and hidrawN source nodes are supported".into());
    };
    let number = &name[prefix.len()..];
    if number.is_empty() || !number.bytes().all(|b| b.is_ascii_digit()) || number.parse::<u32>().is_err() {
        return Err("invalid input node identifier".into());
    }
    Ok(Path::new(directory).join(name))
}

pub fn lock(path: &Path) -> Result<File> {
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
        .open(path)?;
    let metadata = file.metadata()?;
    if metadata.uid() != input_control::owner_uid()
        || !metadata.is_file()
        || metadata.mode() & 0o077 != 0
        || metadata.nlink() != 1
    {
        return Err("unsafe broker lock".into());
    }
    if unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } != 0 {
        return Err("input host is busy; retry after its current operation".into());
    }
    Ok(file)
}

pub fn private_dir(path: &Path) -> Result<()> {
    fs::DirBuilder::new().recursive(true).mode(0o700).create(path)?;
    let metadata = fs::symlink_metadata(path)?;
    if !metadata.is_dir() || metadata.uid() != input_control::owner_uid() || metadata.mode() & 0o022 != 0 {
        return Err(format!("unsafe root-owned directory: {}", path.display()).into());
    }
    fs::set_permissions(path, fs::Permissions::from_mode(0o700))?;
    Ok(())
}

pub fn command(program: &str, args: &[&str]) -> Result<()> {
    let mut child = Command::new(program)
        .args(args)
        .env_clear()
        .env("PATH", "/usr/sbin:/usr/bin:/sbin:/bin")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::inherit())
        .spawn()?;
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        if let Some(status) = child.try_wait()? {
            return if status.success() {
                Ok(())
            } else {
                Err(format!("{program} exited {status}").into())
            };
        }
        if Instant::now() >= deadline {
            child.kill()?;
            child.wait()?;
            return Err(format!("{program} timed out").into());
        }
        std::thread::sleep(Duration::from_millis(25));
    }
}

fn sysfs(name: &str) -> Result<PathBuf> {
    node_path(name)?;
    let class = if name.starts_with("hidraw") { "hidraw" } else { "input" };
    let path = fs::canonicalize(Path::new("/sys/class").join(class).join(name))?;
    if !path.starts_with("/sys/devices") || path.starts_with("/sys/devices/virtual") {
        return Err("only physical input source nodes may be hidden".into());
    }
    Ok(path)
}

pub fn validate_policy() -> Result<()> {
    let policy: Policy = input_control::read(Path::new(CONFIG))?;
    if policy.devices.is_empty() {
        return Err("no input devices authorized by root policy".into());
    }
    Ok(())
}

fn authorized_device(path: &Path) -> Result<()> {
    let policy: Policy = input_control::read(Path::new(CONFIG))?;
    // Walk only the actual canonical sysfs ancestry. USB IDs and input IDs
    // are independent of caller-supplied names or provider descriptions.
    for ancestor in path.ancestors().take_while(|path| *path != Path::new("/sys")) {
        for (vendor, product) in [("idVendor", "idProduct"), ("id/vendor", "id/product")] {
            let pair = fs::read_to_string(ancestor.join(vendor))
                .and_then(|v| fs::read_to_string(ancestor.join(product)).map(|p| (v, p)));
            if let Ok((vendor, product)) = pair {
                let vendor = u16::from_str_radix(vendor.trim(), 16)?;
                let product = u16::from_str_radix(product.trim(), 16)?;
                if policy
                    .devices
                    .iter()
                    .any(|id| id.vendor == vendor && id.product == product)
                {
                    return Ok(());
                }
            }
        }
    }
    Err("physical device is not in the root VID/PID allowlist".into())
}

fn open_node(name: &str) -> Result<File> {
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC | libc::O_NONBLOCK)
        .open(node_path(name)?)?;
    let metadata = file.metadata()?;
    if !metadata.file_type().is_char_device() {
        return Err("source is not a character device".into());
    }
    Ok(file)
}

fn acl(file: &File) -> Result<Option<Vec<u8>>> {
    let mut bytes = vec![0; 65536];
    let size = unsafe {
        libc::fgetxattr(
            file.as_raw_fd(),
            ACL.as_ptr().cast(),
            bytes.as_mut_ptr().cast(),
            bytes.len(),
        )
    };
    if size < 0 {
        let error = std::io::Error::last_os_error();
        if matches!(error.raw_os_error(), Some(libc::ENODATA) | Some(libc::EOPNOTSUPP)) {
            return Ok(None);
        }
        return Err(error.into());
    }
    bytes.truncate(size as usize);
    Ok(Some(bytes))
}

fn clear_acl(file: &File) -> Result<()> {
    if unsafe { libc::fremovexattr(file.as_raw_fd(), ACL.as_ptr().cast()) } < 0 {
        let error = std::io::Error::last_os_error();
        if !matches!(error.raw_os_error(), Some(libc::ENODATA) | Some(libc::EOPNOTSUPP)) {
            return Err(error.into());
        }
    }
    Ok(())
}

pub trait Devices {
    fn capture(&self, name: &str) -> Result<Node>;
    fn hide(&self, node: &Node) -> Result<()>;
    fn restore(&self, node: &Node) -> Result<()>;
}

pub struct Host;

impl Host {
    fn rule(node: &Node) -> Result<String> {
        node_path(&node.name)?;
        let devpath = node
            .sysfs
            .strip_prefix("/sys")
            .ok_or("invalid sysfs journal identity")?;
        if !devpath.starts_with("/devices/")
            || !devpath
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"/_:.+-".contains(&b))
        {
            return Err("unsafe sysfs identity for generated rule".into());
        }
        let subsystem = if node.name.starts_with("hidraw") {
            "hidraw"
        } else {
            "input"
        };
        Ok(format!("SUBSYSTEM==\"{subsystem}\", KERNEL==\"{}\", DEVPATH==\"{devpath}\", MODE:=\"0000\", TAG-=\"uaccess\", RUN+=\"{HELPER} enforce {}\"\n", node.name, node.name))
    }

    fn rule_path(node: &Node) -> PathBuf {
        Path::new("/run/udev/rules.d").join(format!("71-gamepad-input-{}.rules", node.name))
    }

    fn same(file: &File, node: &Node) -> Result<bool> {
        let metadata = file.metadata()?;
        Ok(metadata.ino() == node.inode
            && metadata.rdev() == node.rdev
            && fs::read_to_string("/proc/sys/kernel/random/boot_id")?.trim() == node.boot_id
            && sysfs(&node.name)?.to_str() == Some(&node.sysfs))
    }

    fn reload() -> Result<()> {
        command("/usr/bin/udevadm", &["control", "--reload-rules"])
    }

    pub fn enforce(node: &Node) -> Result<()> {
        let file = open_node(&node.name)?;
        if !Self::same(&file, node)? {
            return Err("source identity changed; refusing to hide replacement".into());
        }
        file.set_permissions(fs::Permissions::from_mode(0))?;
        clear_acl(&file)?;
        Ok(())
    }
}

impl Devices for Host {
    fn capture(&self, name: &str) -> Result<Node> {
        let sysfs = sysfs(name)?;
        authorized_device(&sysfs)?;
        let file = open_node(name)?;
        let metadata = file.metadata()?;
        if self::sysfs(name)? != sysfs {
            return Err("source changed during baseline observation".into());
        }
        authorized_device(&sysfs)?;
        Ok(Node {
            name: name.into(),
            boot_id: fs::read_to_string("/proc/sys/kernel/random/boot_id")?.trim().into(),
            sysfs: sysfs.to_str().ok_or("non-UTF8 sysfs identity")?.into(),
            inode: metadata.ino(),
            rdev: metadata.rdev(),
            mode: metadata.mode() & 0o7777,
            acl: acl(&file)?,
        })
    }

    fn hide(&self, node: &Node) -> Result<()> {
        let content = Self::rule(node)?;
        fs::create_dir_all("/run/udev/rules.d")?;
        let path = Self::rule_path(node);
        match fs::read_to_string(&path) {
            Ok(existing) if existing != content => return Err("refusing to overwrite foreign udev rule".into()),
            Ok(_) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                input_control::atomic_bytes(&path, content.as_bytes())?;
            }
            Err(error) => return Err(error.into()),
        }
        Self::reload()?;
        Self::enforce(node)
    }

    fn restore(&self, node: &Node) -> Result<()> {
        node_path(&node.name)?;
        let path = Self::rule_path(node);
        match fs::read_to_string(&path) {
            Ok(existing) if existing == Self::rule(node)? => fs::remove_file(&path)?,
            Ok(_) => return Err("foreign udev rule replaced broker rule; recovery requires administrator".into()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.into()),
        }
        Self::reload()?;
        let file = match open_node(&node.name) {
            Ok(file) => file,
            Err(error)
                if error
                    .downcast_ref::<std::io::Error>()
                    .is_some_and(|e| e.kind() == std::io::ErrorKind::NotFound) =>
            {
                return Ok(())
            }
            Err(error) => return Err(error),
        };
        if !Self::same(&file, node)? {
            // Hotplug replacement does not inherit the old device's ACL/mode.
            let current = sysfs(&node.name)?;
            command(
                "/usr/bin/udevadm",
                &[
                    "trigger",
                    "--action=change",
                    "--settle",
                    current.to_str().ok_or("non-UTF8 replacement sysfs path")?,
                ],
            )?;
            return Ok(());
        }
        file.set_permissions(fs::Permissions::from_mode(node.mode))?;
        if let Some(acl) = &node.acl {
            if unsafe { libc::fsetxattr(file.as_raw_fd(), ACL.as_ptr().cast(), acl.as_ptr().cast(), acl.len(), 0) } < 0
            {
                return Err(std::io::Error::last_os_error().into());
            }
        } else {
            clear_acl(&file)?;
        }
        Ok(())
    }
}

pub struct Store<D> {
    pub devices: D,
    pub path: PathBuf,
    pub journal: Journal,
    _lock: File,
}

impl<D: Devices> Store<D> {
    pub fn open(devices: D, directory: &Path) -> Result<Self> {
        private_dir(directory)?;
        let lock = lock(&directory.join("journal.lock"))?;
        let path = directory.join("journal.json");
        let journal = match fs::symlink_metadata(&path) {
            Ok(_) => input_control::read(&path)?,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Journal::default(),
            Err(error) => return Err(error.into()),
        };
        Ok(Self {
            devices,
            path,
            journal,
            _lock: lock,
        })
    }

    fn persist(&self) -> Result<()> {
        input_control::atomic(&self.path, &self.journal)
    }

    pub fn hide(&mut self, name: &str) -> Result<()> {
        node_path(name)?;
        if let Some(node) = self.journal.nodes.iter().find(|node| node.name == name) {
            return self.devices.hide(node);
        }
        let node = self.devices.capture(name)?;
        self.journal.nodes.push(node.clone());
        if let Err(error) = self.persist() {
            self.journal.nodes.pop();
            return Err(error);
        }
        self.devices.hide(&node)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::{Cell, RefCell};
    use std::rc::Rc;

    #[derive(Default)]
    struct Fake {
        hidden: RefCell<Vec<String>>,
        restored: RefCell<Vec<String>>,
        captures: Cell<usize>,
        fail_hide: Cell<bool>,
        fail_restore: RefCell<Option<String>>,
    }

    impl Devices for Rc<Fake> {
        fn capture(&self, name: &str) -> Result<Node> {
            self.captures.set(self.captures.get() + 1);
            Ok(Node {
                name: name.into(),
                boot_id: "test-boot".into(),
                sysfs: "/sys/devices/pci0000:00/input/input4/event4".into(),
                inode: 42,
                rdev: 13,
                mode: 0o660,
                acl: Some(vec![2, 0, 0, 0]),
            })
        }
        fn hide(&self, node: &Node) -> Result<()> {
            self.hidden.borrow_mut().push(node.name.clone());
            if self.fail_hide.get() {
                Err("partial hide failed".into())
            } else {
                Ok(())
            }
        }
        fn restore(&self, node: &Node) -> Result<()> {
            if self.fail_restore.borrow().as_ref() == Some(&node.name) {
                return Err("restoration failed".into());
            }
            assert_eq!(node.mode, 0o660);
            assert_eq!(node.acl, Some(vec![2, 0, 0, 0]));
            self.restored.borrow_mut().push(node.name.clone());
            Ok(())
        }
    }

    fn temporary(test: &str) -> PathBuf {
        std::env::temp_dir().join(format!("gp-input-host-{test}-{}", std::process::id()))
    }

    fn clean(directory: &Path) {
        for entry in fs::read_dir(directory).unwrap() {
            fs::remove_file(entry.unwrap().path()).unwrap();
        }
        fs::remove_dir(directory).unwrap();
    }

    #[test]
    fn node_arguments_and_rule_content_are_not_arbitrary_paths_or_rules() {
        assert_eq!(node_path("event4").unwrap(), Path::new("/dev/input/event4"));
        assert_eq!(node_path("hidraw2").unwrap(), Path::new("/dev/hidraw2"));
        for invalid in [
            "",
            "event",
            "event../4",
            "/dev/input/event4",
            "event4\n",
            "event4;reboot",
            "mouse4",
            "iio:device0",
        ] {
            assert!(node_path(invalid).is_err(), "{invalid}");
        }
        let fake = Rc::new(Fake::default());
        let mut node = fake.capture("event4").unwrap();
        let rule = Host::rule(&node).unwrap();
        assert!(rule.contains("MODE:=\"0000\""));
        assert!(rule.contains("gamepad-input-host enforce event4"));
        node.sysfs = "/sys/devices/fake\", RUN+=\"reboot".into();
        assert!(Host::rule(&node).is_err());
    }

    #[test]
    fn partial_hide_and_process_restart_preserve_original_mode_acl_and_baseline() {
        let directory = temporary("restart");
        let fake = Rc::new(Fake::default());
        fake.fail_hide.set(true);
        let mut store = Store::open(fake.clone(), &directory).unwrap();
        assert!(store.hide("event4").is_err());
        assert_eq!(store.journal.nodes.len(), 1);
        let journal: Journal = input_control::read(&store.path).unwrap();
        assert_eq!(journal.nodes[0].mode, 0o660);
        drop(store);
        let mut restarted = Store::open(fake.clone(), &directory).unwrap();
        fake.fail_hide.set(false);
        restarted.hide("event4").unwrap();
        assert_eq!(fake.captures.get(), 1);
        restarted.recover().unwrap();
        assert!(restarted.journal.nodes.is_empty());
        assert_eq!(&*fake.restored.borrow(), &["event4"]);
        drop(restarted);
        clean(&directory);
    }

    #[test]
    fn restoration_failure_retains_journal_but_does_not_block_other_sources() {
        let directory = temporary("restore");
        let fake = Rc::new(Fake::default());
        let mut store = Store::open(fake.clone(), &directory).unwrap();
        store.hide("event4").unwrap();
        store.hide("hidraw2").unwrap();
        *fake.fail_restore.borrow_mut() = Some("event4".into());
        assert!(store.recover().is_err());
        assert_eq!(store.journal.nodes.len(), 1);
        assert_eq!(store.journal.nodes[0].name, "event4");
        assert_eq!(&*fake.restored.borrow(), &["hidraw2"]);
        drop(store);
        *fake.fail_restore.borrow_mut() = None;
        let mut restarted = Store::open(fake, &directory).unwrap();
        restarted.recover().unwrap();
        restarted.recover().unwrap();
        drop(restarted);
        clean(&directory);
    }

    #[test]
    fn journal_failure_prevents_host_mutation_and_concurrent_writer_is_refused() {
        let directory = temporary("persistence");
        let fake = Rc::new(Fake::default());
        let mut store = Store::open(fake.clone(), &directory).unwrap();
        assert!(Store::open(fake.clone(), &directory).is_err());
        store.path = directory.join("missing/state.json");
        assert!(store.hide("event4").is_err());
        assert!(fake.hidden.borrow().is_empty());
        assert!(store.journal.nodes.is_empty());
        drop(store);
        clean(&directory);
    }

    #[test]
    fn corrupt_or_symlink_journal_is_not_replaced_with_empty_ownership() {
        let directory = temporary("corrupt");
        private_dir(&directory).unwrap();
        let path = directory.join("journal.json");
        input_control::atomic_bytes(&path, b"not-json").unwrap();
        assert!(Store::open(Rc::new(Fake::default()), &directory).is_err());
        fs::remove_file(&path).unwrap();
        std::os::unix::fs::symlink("/etc/passwd", &path).unwrap();
        assert!(Store::open(Rc::new(Fake::default()), &directory).is_err());
        fs::remove_file(&path).unwrap();
        std::os::unix::fs::symlink(directory.join("missing"), &path).unwrap();
        assert!(Store::open(Rc::new(Fake::default()), &directory).is_err());
        clean(&directory);
    }

    #[test]
    fn access_acl_is_preserved_as_bytes_and_removed_without_host_acl_tools() {
        let directory = temporary("acl");
        private_dir(&directory).unwrap();
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(directory.join("node"))
            .unwrap();
        let mut bytes = 2u32.to_le_bytes().to_vec();
        for (tag, permissions, id) in [
            (1u16, 6u16, u32::MAX),
            (2, 4, 12345),
            (4, 0, u32::MAX),
            (16, 4, u32::MAX),
            (32, 0, u32::MAX),
        ] {
            bytes.extend(tag.to_le_bytes());
            bytes.extend(permissions.to_le_bytes());
            bytes.extend(id.to_le_bytes());
        }
        let result = unsafe {
            libc::fsetxattr(
                file.as_raw_fd(),
                ACL.as_ptr().cast(),
                bytes.as_ptr().cast(),
                bytes.len(),
                0,
            )
        };
        assert_eq!(
            result,
            0,
            "test filesystem must support POSIX ACLs: {}",
            std::io::Error::last_os_error()
        );
        assert_eq!(acl(&file).unwrap(), Some(bytes.clone()));
        clear_acl(&file).unwrap();
        assert_eq!(acl(&file).unwrap(), None);
        assert_eq!(
            unsafe {
                libc::fsetxattr(
                    file.as_raw_fd(),
                    ACL.as_ptr().cast(),
                    bytes.as_ptr().cast(),
                    bytes.len(),
                    0,
                )
            },
            0
        );
        assert_eq!(acl(&file).unwrap(), Some(bytes));
        drop(file);
        clean(&directory);
    }
}

impl<D: Devices> Store<D> {
    pub fn restore(&mut self, name: &str) -> Result<()> {
        node_path(name)?;
        if let Some(index) = self.journal.nodes.iter().position(|node| node.name == name) {
            self.devices.restore(&self.journal.nodes[index])?;
            self.journal.nodes.remove(index);
            self.persist()?;
        }
        Ok(())
    }

    pub fn recover(&mut self) -> Result<()> {
        let names: Vec<_> = self.journal.nodes.iter().map(|node| node.name.clone()).collect();
        let mut errors = Vec::new();
        for name in names {
            if let Err(error) = self.restore(&name) {
                errors.push(format!("{name}: {error}"));
            }
        }
        if errors.is_empty() {
            Ok(())
        } else {
            Err(errors.join("; ").into())
        }
    }
}
