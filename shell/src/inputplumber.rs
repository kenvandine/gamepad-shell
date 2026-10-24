// Copyright (C) 2026 Canonical Ltd.
// SPDX-License-Identifier: GPL-3.0-or-later

//! Opt-in coexistence with the real InputPlumber daemon, not a device emulator.
//! API verified against InputPlumber 0.83.0 (4ed1f50c7801e4f91fd17ce1a7b2b9d8d8b82e69).

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

type Interfaces = HashMap<String, HashMap<String, glib::Variant>>;
type Objects = HashMap<glib::variant::ObjectPath, Interfaces>;

const NAME: &str = "org.shadowblip.InputPlumber";
const PATH: &str = "/org/shadowblip/InputPlumber";

#[derive(Default, PartialEq, Eq)]
pub struct Snapshot {
    pub sources: HashSet<PathBuf>,
    pub target_names: HashSet<String>,
}

fn parse(objects: Objects) -> Result<Snapshot, String> {
    let mut result = Snapshot::default();
    for interfaces in objects.values() {
        if let Some(composite) = interfaces.get("org.shadowblip.Input.CompositeDevice") {
            let paths = composite
                .get("SourceDevicePaths")
                .and_then(|value| value.get::<Vec<String>>())
                .ok_or("InputPlumber omitted SourceDevicePaths (authorization or incompatible API)")?;
            for path in paths {
                if path.is_empty() {
                    continue;
                }
                let path = PathBuf::from(path);
                if !path.starts_with("/dev") || path.components().any(|c| c == std::path::Component::ParentDir) {
                    return Err("InputPlumber returned a non-device source path".into());
                }
                if path.starts_with("/dev/inputplumber/sources") {
                    if let Some(name) = path.file_name().and_then(|name| name.to_str()) {
                        if name.starts_with("event") || name.starts_with("js") {
                            result.sources.insert(Path::new("/dev/input").join(name));
                        } else if name.starts_with("hidraw") {
                            result.sources.insert(Path::new("/dev").join(name));
                        }
                    }
                }
                if let Ok(canonical) = std::fs::canonicalize(&path) {
                    result.sources.insert(canonical);
                }
                result.sources.insert(path);
            }
        }
        if let Some(target) = interfaces.get("org.shadowblip.Input.Target") {
            let kind = target
                .get("DeviceType")
                .and_then(|value| value.get::<String>())
                .ok_or("InputPlumber omitted target DeviceType")?;
            // Names come from target/xpad.rs, not the descriptive Target.Name:
            // upstream's xbox-elite Name omits "2" but the kernel name does not.
            let name = match kind.as_str() {
                "xb360" => Some("Microsoft X-Box 360 pad"),
                "xbox-elite" => Some("Microsoft X-Box One Elite 2 pad"),
                "xbox-series" => Some("Microsoft Xbox Series S|X Controller"),
                "dbus" | "null" | "touchscreen" | "touchpad" | "mouse" | "keyboard" | "debug" => None,
                _ => return Err(format!("InputPlumber target {kind:?} needs a verified shell mapping; use an xpad target for this initial integration")),
            };
            if let Some(name) = name {
                result.target_names.insert(name.into());
            }
        }
    }
    if result.sources.is_empty() || result.target_names.is_empty() {
        return Err(
            "InputPlumber has no ready supported composite gamepad; waiting for sources and xpad target".into(),
        );
    }
    Ok(result)
}

#[derive(Default)]
pub struct Ownership {
    pub snapshot: Snapshot,
    pub ready: bool,
    last_error: Option<String>,
}

impl Ownership {
    fn update(&mut self, result: Result<Snapshot, String>) -> bool {
        match result {
            Ok(snapshot) => {
                let changed = !self.ready || snapshot != self.snapshot;
                self.snapshot = snapshot;
                self.ready = true;
                self.last_error = None;
                changed
            }
            Err(error) => {
                if self.last_error.as_ref() != Some(&error) {
                    tracing::warn!(%error, "InputPlumber ownership unavailable; new device discovery suspended");
                }
                self.last_error = Some(error);
                self.ready = false;
                false
            }
        }
    }
}

pub struct Client {
    poll: crate::background_poll::BackgroundPoll<Snapshot>,
    pub ownership: Ownership,
    last_success: Option<Instant>,
}

impl Client {
    #[cfg(test)]
    pub(crate) fn test_host(connection: gio::DBusConnection) -> Self {
        Self {
            poll: crate::background_poll::BackgroundPoll::new(move || Self::read(&connection, true)),
            ownership: Ownership::default(),
            last_success: None,
        }
    }

    pub fn connect(host: bool) -> Result<Self, glib::Error> {
        Ok(Self {
            poll: crate::background_poll::BackgroundPoll::new(move || {
                let connection = gio::bus_get_sync(gio::BusType::System, gio::Cancellable::NONE)
                    .map_err(|error| error.to_string())?;
                Self::read(&connection, host)
            }),
            ownership: Ownership::default(),
            last_success: None,
        })
    }

    /// Errors retain the last source exclusion set. Never reopen sources just
    /// because their owner's bus disappeared or its property read was denied.
    pub fn refresh(&mut self) -> bool {
        let mut changed = false;
        if let Some(result) = self.poll.take() {
            if result.is_ok() {
                self.last_success = Some(Instant::now());
            }
            changed = self.ownership.update(result);
        }
        if self
            .last_success
            .is_some_and(|last| last.elapsed() > Duration::from_secs(3))
        {
            self.ownership
                .update(Err("ownership cache expired; keyboard/touch fallback required".into()));
        }
        self.poll.start();
        changed
    }

    fn read(connection: &gio::DBusConnection, host: bool) -> Result<Snapshot, String> {
        if host {
            connection
                .call_sync(
                    Some("com.ubuntu.Gamepad.Daemon"),
                    "/com/ubuntu/Gamepad/Daemon",
                    "com.ubuntu.Gamepad.Daemon1",
                    "CompositeSnapshot",
                    None,
                    None,
                    gio::DBusCallFlags::NO_AUTO_START,
                    1000,
                    gio::Cancellable::NONE,
                )
                .map_err(|error| error.to_string())
                .and_then(|reply| {
                    let (json,) = reply.get::<(String,)>().ok_or("invalid gamepadd ownership reply")?;
                    Self::parse_host(&json)
                })
        } else {
            connection
                .call_sync(
                    Some(NAME),
                    PATH,
                    "org.freedesktop.DBus.ObjectManager",
                    "GetManagedObjects",
                    None,
                    None,
                    gio::DBusCallFlags::NO_AUTO_START,
                    1000,
                    gio::Cancellable::NONE,
                )
                .map_err(|error| error.to_string())
                .and_then(|reply| {
                    let (objects,) = reply
                        .get::<(Objects,)>()
                        .ok_or("invalid InputPlumber object-manager reply")?;
                    parse(objects)
                })
        }
    }

    fn parse_host(json: &str) -> Result<Snapshot, String> {
        use glib::variant::ToVariant;
        #[derive(serde::Deserialize)]
        #[serde(deny_unknown_fields)]
        struct HostSnapshot {
            version: u32,
            boot_id: String,
            sources: Vec<String>,
            target_types: Vec<String>,
            error: Option<String>,
        }
        let snapshot: HostSnapshot = serde_json::from_str(json).map_err(|error| error.to_string())?;
        if snapshot.version != 1 || snapshot.boot_id.is_empty() {
            return Err("incompatible host ownership snapshot".into());
        }
        if let Some(error) = snapshot.error {
            return Err(error);
        }
        let mut objects = Objects::new();
        objects.insert(
            glib::variant::ObjectPath::try_from("/org/shadowblip/InputPlumber/CompositeDeviceHost").unwrap(),
            HashMap::from([(
                "org.shadowblip.Input.CompositeDevice".into(),
                HashMap::from([("SourceDevicePaths".into(), snapshot.sources.to_variant())]),
            )]),
        );
        for (index, kind) in snapshot.target_types.into_iter().enumerate() {
            objects.insert(
                glib::variant::ObjectPath::try_from(format!("/org/shadowblip/InputPlumber/target{index}")).unwrap(),
                HashMap::from([(
                    "org.shadowblip.Input.Target".into(),
                    HashMap::from([("DeviceType".into(), kind.to_variant())]),
                )]),
            );
        }
        parse(objects)
    }
}

/// uinput controllers live here. Do not infer virtual ownership from VID/PID
/// (it can be identical to the physical controller) or DMI.
pub fn is_uinput(path: &Path) -> bool {
    let Some(event) = path.file_name() else { return false };
    std::fs::canonicalize(Path::new("/sys/class/input").join(event))
        .is_ok_and(|sysfs| sysfs.starts_with("/sys/devices/virtual/input"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use gio::prelude::*;

    #[test]
    fn collects_only_real_composite_sources() {
        let properties = HashMap::from([(
            "SourceDevicePaths".into(),
            vec!["/dev/input/event4".to_string(), "/dev/hidraw2".into(), "".into()].to_variant(),
        )]);
        let mut objects = HashMap::from([(
            glib::variant::ObjectPath::try_from("/org/shadowblip/InputPlumber/CompositeDevice0").unwrap(),
            HashMap::from([("org.shadowblip.Input.CompositeDevice".into(), properties)]),
        )]);
        add_xpad_target(&mut objects, "xb360");
        let snapshot = parse(objects).unwrap();
        assert_eq!(
            snapshot.sources,
            HashSet::from([PathBuf::from("/dev/input/event4"), PathBuf::from("/dev/hidraw2")])
        );
        assert!(!snapshot.sources.contains(Path::new("/dev/input/event5")));
    }

    #[test]
    fn missing_property_is_not_an_empty_source_list() {
        let objects = HashMap::from([(
            glib::variant::ObjectPath::try_from("/org/shadowblip/InputPlumber/CompositeDevice0").unwrap(),
            HashMap::from([("org.shadowblip.Input.CompositeDevice".into(), HashMap::new())]),
        )]);
        assert!(parse(objects).is_err());
    }

    #[test]
    fn mediated_host_snapshot_preserves_validation_and_provider_failure() {
        let mut snapshot = serde_json::json!({
            "version":1, "boot_id":"current-boot",
            "sources":["/dev/input/event4"], "target_types":["xbox-elite"], "error":null
        });
        assert!(Client::parse_host(&snapshot.to_string())
            .unwrap()
            .sources
            .contains(Path::new("/dev/input/event4")));
        snapshot["error"] = serde_json::json!("provider disappeared");
        assert!(Client::parse_host(&snapshot.to_string()).is_err());
        snapshot["error"] = serde_json::Value::Null;
        snapshot["sources"] = serde_json::json!([]);
        assert!(Client::parse_host(&snapshot.to_string()).is_err());
        snapshot["sources"] = serde_json::json!(["/dev/../etc/passwd"]);
        assert!(Client::parse_host(&snapshot.to_string()).is_err());
        snapshot["version"] = serde_json::json!(2);
        assert!(Client::parse_host(&snapshot.to_string()).is_err());
    }

    #[test]
    fn moved_sources_exclude_original_nodes_and_reject_non_device_paths() {
        let key = glib::variant::ObjectPath::try_from("/org/shadowblip/InputPlumber/CompositeDevice0").unwrap();
        let mut objects = HashMap::from([(
            key.clone(),
            HashMap::from([(
                "org.shadowblip.Input.CompositeDevice".into(),
                HashMap::from([(
                    "SourceDevicePaths".into(),
                    vec![
                        "/dev/inputplumber/sources/event61337",
                        "/dev/inputplumber/sources/hidraw61337",
                    ]
                    .to_variant(),
                )]),
            )]),
        )]);
        add_xpad_target(&mut objects, "xb360");
        let snapshot = parse(objects.clone()).unwrap();
        assert!(snapshot.sources.contains(Path::new("/dev/input/event61337")));
        assert!(snapshot.sources.contains(Path::new("/dev/hidraw61337")));
        objects
            .get_mut(&key)
            .unwrap()
            .get_mut("org.shadowblip.Input.CompositeDevice")
            .unwrap()
            .insert("SourceDevicePaths".into(), vec!["/dev/../etc/passwd"].to_variant());
        assert!(parse(objects).is_err());
    }

    #[test]
    fn target_identity_uses_verified_kernel_name_not_descriptive_name() {
        let key = glib::variant::ObjectPath::try_from("/org/shadowblip/InputPlumber/devices/target/gamepad0").unwrap();
        let properties = HashMap::from([
            ("Name".into(), "Microsoft X-Box One Elite pad".to_variant()),
            ("DeviceType".into(), "xbox-elite".to_variant()),
        ]);
        let mut objects = HashMap::from([(
            key.clone(),
            HashMap::from([("org.shadowblip.Input.Target".into(), properties)]),
        )]);
        objects.insert(
            glib::variant::ObjectPath::try_from("/org/shadowblip/InputPlumber/CompositeDevice0").unwrap(),
            HashMap::from([(
                "org.shadowblip.Input.CompositeDevice".into(),
                HashMap::from([("SourceDevicePaths".into(), vec!["/dev/input/event4"].to_variant())]),
            )]),
        );
        assert!(parse(objects.clone())
            .unwrap()
            .target_names
            .contains("Microsoft X-Box One Elite 2 pad"));
        objects
            .get_mut(&key)
            .unwrap()
            .get_mut("org.shadowblip.Input.Target")
            .unwrap()
            .insert("DeviceType".into(), "ds5".to_variant());
        assert!(parse(objects).is_err());
    }

    fn add_xpad_target(objects: &mut Objects, kind: &str) {
        objects.insert(
            glib::variant::ObjectPath::try_from("/org/shadowblip/InputPlumber/devices/target/gamepad0").unwrap(),
            HashMap::from([(
                "org.shadowblip.Input.Target".into(),
                HashMap::from([("DeviceType".into(), kind.to_variant())]),
            )]),
        );
    }

    #[test]
    fn provider_loss_and_incomplete_restart_keep_sources_excluded() {
        let mut state = Ownership::default();
        let sources = HashSet::from([PathBuf::from("/dev/input/event4")]);
        let snapshot = || Snapshot {
            sources: sources.clone(),
            target_names: HashSet::from(["Microsoft X-Box 360 pad".into()]),
        };
        assert!(state.update(Ok(snapshot())));
        assert!(state.ready);
        assert!(!state.update(Err("service disappeared".into())));
        assert!(!state.ready);
        assert_eq!(state.snapshot.sources, sources);
        assert!(!state.snapshot.sources.contains(Path::new("/dev/input/event5")));
        assert!(!state.update(parse(Objects::new())));
        assert_eq!(state.snapshot.sources, sources);
        assert!(state.update(Ok(snapshot())));
        assert!(state.ready);
        let mut incomplete = Objects::new();
        add_xpad_target(&mut incomplete, "xb360");
        assert!(parse(incomplete).is_err());
    }
}
