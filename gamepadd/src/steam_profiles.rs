// Copyright (C) 2026 Canonical Ltd.
// SPDX-License-Identifier: GPL-3.0-or-later

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::steam_bridge::DaemonProxy;

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    #[serde(default)]
    profiles: BTreeMap<String, Profile>,
}

#[derive(Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct Profile {
    tdp_watts: Option<u32>,
    gpu_profile: Option<String>,
    platform_profile: Option<String>,
}

impl Config {
    pub fn load(path: &Path) -> Result<Self> {
        let config: Self = serde_json::from_slice(&fs::read(path)?)?;
        config.validate()?;
        Ok(config)
    }

    fn validate(&self) -> Result<()> {
        for (id, profile) in &self.profiles {
            if app_id(id).is_none() {
                return Err(format!("invalid Steam AppID {id:?}").into());
            }
            if profile.tdp_watts == Some(0) {
                return Err(format!("zero TDP for AppID {id}").into());
            }
            if let Some(gpu) = &profile.gpu_profile {
                if !["battery-saver", "balanced", "performance"].contains(&gpu.as_str()) {
                    return Err(format!("invalid GPU profile {gpu:?} for AppID {id}").into());
                }
            }
            if profile.platform_profile.as_ref().is_some_and(|p| p.is_empty()) {
                return Err(format!("empty platform profile for AppID {id}").into());
            }
        }
        Ok(())
    }
}

fn app_id(value: &str) -> Option<u32> {
    if value.is_empty() || !value.bytes().all(|b| b.is_ascii_digit()) || value.starts_with('0') {
        return None;
    }
    value.parse().ok()
}

fn reaper_app_id(cmdline: &[u8]) -> Option<u32> {
    let args: Vec<_> = cmdline.split(|b| *b == 0).filter(|arg| !arg.is_empty()).collect();
    if args.len() < 5
        || Path::new(std::str::from_utf8(args[0]).ok()?).file_name()?.to_str()? != "reaper"
        || args[1] != b"SteamLaunch"
        || args[3] != b"--"
    {
        return None;
    }
    app_id(std::str::from_utf8(args[2].strip_prefix(b"AppId=")?).ok()?)
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq, PartialOrd, Ord)]
struct Game {
    pid: u32,
    start_time: u64,
    app_id: u32,
}

fn process_start(stat: &str) -> Option<u64> {
    // comm may contain spaces and parentheses. Fields after the final ')' start
    // at field 3 (state); field 22 is the kernel process birth timestamp.
    let (_, tail) = stat.rsplit_once(')')?;
    let fields: Vec<_> = tail.split_whitespace().collect();
    if fields.first() == Some(&"Z") {
        return None;
    }
    fields.get(19)?.parse().ok()
}

fn vanished(error: &std::io::Error) -> bool {
    error.kind() == std::io::ErrorKind::NotFound
}

fn games(proc: &Path) -> Result<BTreeSet<Game>> {
    let uid = fs::metadata(proc.join("self"))?.uid();
    let mut found = BTreeSet::new();
    for entry in fs::read_dir(proc)? {
        let entry = entry?;
        let Some(pid) = entry.file_name().to_str().and_then(|p| p.parse::<u32>().ok()) else {
            continue;
        };
        let path = entry.path();
        let metadata = match fs::metadata(&path) {
            Ok(value) => value,
            Err(error) if vanished(&error) => continue,
            Err(error) => return Err(error.into()),
        };
        if metadata.uid() != uid {
            continue;
        }
        let before = match fs::read_to_string(path.join("stat")) {
            Ok(value) => value,
            Err(error) if vanished(&error) => continue,
            Err(error) => return Err(error.into()),
        };
        let Some(before) = process_start(&before) else { continue };
        let cmdline = match fs::read(path.join("cmdline")) {
            Ok(value) => value,
            Err(error) if vanished(&error) => continue,
            Err(error) => return Err(error.into()),
        };
        let Some(app_id) = reaper_app_id(&cmdline) else {
            continue;
        };
        let exe = match fs::read_link(path.join("exe")) {
            Ok(value) => value,
            Err(error) if vanished(&error) => continue,
            Err(error) => return Err(error.into()),
        };
        if exe.file_name().and_then(|v| v.to_str()) != Some("reaper") {
            continue;
        }
        let stat = match fs::read_to_string(path.join("stat")) {
            Ok(value) => value,
            Err(error) if vanished(&error) => continue,
            Err(error) => return Err(error.into()),
        };
        if let Some(start_time) = process_start(&stat) {
            if start_time == before {
                found.insert(Game {
                    pid,
                    start_time,
                    app_id,
                });
            }
        }
    }
    Ok(found)
}

#[derive(Default, Deserialize, Serialize)]
struct Values {
    watts: Option<u32>,
    gpu: Option<String>,
    platform: Option<String>,
}

#[derive(Default, Deserialize, Serialize)]
struct Lease {
    baseline: Values,
    applied: Values,
}

pub struct Worker {
    daemon: DaemonProxy<'static>,
    config: Config,
    active: Option<Game>,
    lease: Lease,
    pending_restore: bool,
    journal: Option<PathBuf>,
}

#[derive(Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Journal {
    active: Option<Game>,
    lease: Lease,
    pending_restore: bool,
}

impl Worker {
    pub fn new(daemon: DaemonProxy<'static>, config: Config, journal: Option<PathBuf>) -> Result<Self> {
        let state = match &journal {
            Some(path) => match fs::read(path) {
                Ok(bytes) => serde_json::from_slice(&bytes)?,
                Err(error) if vanished(&error) => Journal::default(),
                Err(error) => return Err(error.into()),
            },
            None => Journal::default(),
        };
        Ok(Self {
            daemon,
            config,
            active: state.active,
            lease: state.lease,
            pending_restore: state.pending_restore,
            journal,
        })
    }

    fn persist(&self) -> Result<()> {
        #[derive(Serialize)]
        struct State<'a> {
            active: &'a Option<Game>,
            lease: &'a Lease,
            pending_restore: bool,
        }
        if let Some(path) = &self.journal {
            let bytes = serde_json::to_vec(&State {
                active: &self.active,
                lease: &self.lease,
                pending_restore: self.pending_restore,
            })?;
            gamepadd::durable_file::replace(path, &bytes, unsafe { libc::geteuid() })?;
        }
        Ok(())
    }

    pub async fn tick(&mut self, proc: &Path) -> Result<()> {
        if self.pending_restore {
            self.restore().await?;
        }
        if self.config.profiles.is_empty() {
            return self.restore().await;
        }
        // An unreadable /proc is not an empty game list: preserve ownership
        // until a complete observation is possible.
        let running = games(proc)?;
        if self.active.as_ref().is_some_and(|game| running.contains(game)) {
            return Ok(());
        }
        self.restore().await?;
        self.active = None;
        // Never select arbitrarily between concurrent games (including games
        // without configured profiles).
        let ids: BTreeSet<_> = running.iter().map(|game| game.app_id).collect();
        if ids.len() != 1 {
            return Ok(());
        }
        let Some(game) = running.first().cloned() else {
            return Ok(());
        };
        let profile = self.config.profiles.get(&game.app_id.to_string()).cloned();
        self.active = Some(game.clone());
        if let Some(profile) = profile {
            self.pending_restore = true;
            self.persist()?;
            if let Err(error) = self.apply(profile).await {
                tracing::error!(app_id = game.app_id, %error, "profile application failed; restoring partial changes");
                self.restore().await?;
                return Err(error);
            }
            self.pending_restore = false;
            self.persist()?;
            tracing::info!(app_id = game.app_id, pid = game.pid, "applied Steam game profile");
        }
        Ok(())
    }

    async fn apply(&mut self, profile: Profile) -> Result<()> {
        // Validate and snapshot every requested field before the first write.
        if let Some(watts) = profile.tdp_watts {
            if !self.daemon.available().await? {
                return Err("TDP backend unavailable".into());
            }
            let min = self.daemon.min_watts().await?;
            let max = self.daemon.max_watts().await?;
            if watts < min || watts > max {
                return Err(format!("TDP {watts} outside hardware bounds {min}..={max}").into());
            }
            let baseline = self.daemon.tdp_watts().await?;
            if baseline == 0 {
                return Err("cannot restore unreadable TDP baseline".into());
            }
            self.lease.baseline.watts = Some(baseline);
        }
        if let Some(gpu) = &profile.gpu_profile {
            if !self.daemon.gpu_available().await? {
                return Err("GPU profile backend unavailable".into());
            }
            let baseline = self.daemon.gpu_profile().await?;
            if !["battery-saver", "balanced", "performance"].contains(&baseline.as_str()) {
                return Err("cannot restore unreadable GPU baseline".into());
            }
            self.lease.baseline.gpu = Some(baseline);
            self.lease.applied.gpu = None;
            tracing::debug!(gpu, "validated GPU profile");
        }
        // Lenovo TDP implicitly selects custom; snapshot that profile even if
        // the configuration did not explicitly request a platform profile.
        let coupled = profile.tdp_watts.is_some() && self.daemon.tdp_backend().await? == "lenovo-wmi";
        if profile.platform_profile.is_some() || coupled {
            if !self.daemon.platform_profile_available().await? {
                return Err("platform profile backend unavailable".into());
            }
            let choices = self.daemon.platform_profile_choices().await?;
            let baseline = self.daemon.platform_profile().await?;
            if !choices.contains(&baseline) {
                return Err("cannot restore unreadable platform baseline".into());
            }
            if profile
                .platform_profile
                .as_ref()
                .is_some_and(|value| !choices.contains(value))
            {
                return Err("unsupported platform profile".into());
            }
            if coupled && profile.platform_profile.as_deref().is_some_and(|p| p != "custom") {
                return Err("Lenovo TDP requires platform_profile custom".into());
            }
            self.lease.baseline.platform = Some(baseline);
        }
        if let Some(platform) = profile.platform_profile {
            self.lease.applied.platform = Some(platform.clone());
            self.persist()?;
            self.daemon.set_platform_profile(&platform).await?;
        }
        if let Some(watts) = profile.tdp_watts {
            self.lease.applied.watts = Some(watts);
            if coupled {
                self.lease.applied.platform = Some("custom".into());
            }
            self.persist()?;
            self.daemon.set_tdp_watts(watts).await?;
        }
        if let Some(gpu) = profile.gpu_profile {
            self.lease.applied.gpu = Some(gpu.clone());
            self.persist()?;
            self.daemon.set_gpu_profile(&gpu).await?;
        }
        Ok(())
    }

    pub async fn restore(&mut self) -> Result<()> {
        // Restore only values still equal to our last successful writes. A
        // manual/QAM override wins. Failures retain ownership for a later retry.
        let mut platform_owned = if let Some(applied) = &self.lease.applied.platform {
            self.daemon.platform_profile().await? == *applied
        } else {
            true
        };
        if !platform_owned {
            self.lease.applied.platform = None;
            self.persist()?;
        }
        if let Some(applied) = self.lease.applied.watts {
            let coupled = self.daemon.tdp_backend().await? == "lenovo-wmi";
            let current = self.daemon.tdp_watts().await?;
            // A failed Lenovo write may have selected custom before failing
            // to change the limit. Its unchanged baseline is not an override.
            let watts_owned =
                current == applied || (self.pending_restore && Some(current) == self.lease.baseline.watts);
            if !watts_owned && coupled {
                platform_owned = false;
                self.lease.applied.platform = None;
            }
            if (!coupled || platform_owned) && watts_owned {
                if let Some(watts) = self.lease.baseline.watts {
                    self.daemon.set_tdp_watts(watts).await?;
                }
            }
            self.lease.applied.watts = None;
            self.persist()?;
        }
        if let Some(applied) = &self.lease.applied.gpu {
            if self.daemon.gpu_profile().await? == *applied {
                if let Some(gpu) = &self.lease.baseline.gpu {
                    self.daemon.set_gpu_profile(gpu).await?;
                }
            }
            self.lease.applied.gpu = None;
            self.persist()?;
        }
        if self.lease.applied.platform.is_some() {
            if platform_owned {
                if let Some(platform) = &self.lease.baseline.platform {
                    self.daemon.set_platform_profile(platform).await?;
                }
            }
            self.lease.applied.platform = None;
            self.persist()?;
        }
        self.lease = Lease::default();
        self.pending_restore = false;
        self.persist()?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};

    struct Model {
        lenovo: bool,
        watts: u32,
        gpu: String,
        platform: String,
        fail_gpu: bool,
        fail_restore: bool,
    }

    struct MockDaemon(Arc<Mutex<Model>>);

    #[zbus::interface(name = "com.ubuntu.Gamepad.Daemon1")]
    impl MockDaemon {
        #[zbus(property)]
        fn available(&self) -> bool {
            true
        }
        #[zbus(property)]
        fn tdp_watts(&self) -> u32 {
            self.0.lock().unwrap().watts
        }
        #[zbus(property)]
        fn min_watts(&self) -> u32 {
            5
        }
        #[zbus(property)]
        fn max_watts(&self) -> u32 {
            30
        }
        #[zbus(property)]
        fn tdp_backend(&self) -> &str {
            if self.0.lock().unwrap().lenovo {
                "lenovo-wmi"
            } else {
                "rapl"
            }
        }
        #[zbus(property)]
        fn gpu_available(&self) -> bool {
            true
        }
        #[zbus(property)]
        fn gpu_profile(&self) -> String {
            self.0.lock().unwrap().gpu.clone()
        }
        #[zbus(property)]
        fn platform_profile_available(&self) -> bool {
            true
        }
        #[zbus(property)]
        fn platform_profile(&self) -> String {
            self.0.lock().unwrap().platform.clone()
        }
        #[zbus(property)]
        fn platform_profile_choices(&self) -> Vec<String> {
            vec!["balanced".into(), "custom".into()]
        }
        fn set_tdp_watts(&self, watts: u32) -> zbus::fdo::Result<()> {
            let mut state = self.0.lock().unwrap();
            if watts == 15 && state.fail_restore {
                state.fail_restore = false;
                return Err(zbus::fdo::Error::LimitsExceeded("retry restoration".into()));
            }
            if !(5..=30).contains(&watts) {
                return Err(zbus::fdo::Error::InvalidArgs("outside range".into()));
            }
            state.watts = watts;
            if state.lenovo {
                state.platform = "custom".into();
            }
            Ok(())
        }
        fn set_gpu_profile(&self, profile: &str) -> zbus::fdo::Result<()> {
            let mut state = self.0.lock().unwrap();
            if state.fail_gpu {
                return Err(zbus::fdo::Error::Failed("GPU write failed".into()));
            }
            state.gpu = profile.into();
            Ok(())
        }
        fn set_platform_profile(&self, profile: &str) {
            self.0.lock().unwrap().platform = profile.into();
        }
    }

    #[test]
    fn identifies_actual_reaper_not_client_or_uri() {
        assert_eq!(
            reaper_app_id(b"/steam/ubuntu12_32/reaper\0SteamLaunch\0AppId=730\0--\0/game\0"),
            Some(730)
        );
        assert_eq!(
            reaper_app_id(b"/steam/steam\0SteamLaunch\0AppId=730\0--\0/game\0"),
            None
        );
        assert_eq!(reaper_app_id(b"steam\0steam://rungameid/730\0"), None);
        assert_eq!(reaper_app_id(b"reaper\0SteamLaunch\0AppId=7300oops\0--\0/game\0"), None);
        assert_eq!(reaper_app_id(b"reaper\0SteamLaunch\0AppId=0\0--\0/game\0"), None);
        assert_eq!(reaper_app_id(b"reaper\0SteamLaunch\0AppId=730\0--\0"), None);
    }

    #[test]
    fn process_birth_handles_parenthesized_comm_and_zombies() {
        let tail = "1 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 1234";
        assert_eq!(process_start(&format!("42 (a tricky ) name) S {tail}")), Some(1234));
        assert_eq!(process_start(&format!("42 (reaper) Z {tail}")), None);
        assert_eq!(process_start("invalid"), None);
    }

    #[test]
    fn refresh_and_unknown_fields_are_not_silently_accepted() {
        assert!(serde_json::from_str::<Config>(r#"{"profiles":{"730":{"refresh_hz":60}}}"#).is_err());
        assert!(serde_json::from_str::<Config>(r#"{"profilse":{}}"#).is_err());
        for invalid in [
            r#"{"profiles":{"0":{"tdp_watts":15}}}"#,
            r#"{"profiles":{"0730":{"tdp_watts":15}}}"#,
            r#"{"profiles":{"4294967296":{"tdp_watts":15}}}"#,
            r#"{"profiles":{"730":{"tdp_watts":0}}}"#,
            r#"{"profiles":{"730":{"gpu_profile":"auto"}}}"#,
            r#"{"profiles":{"730":{"platform_profile":""}}}"#,
        ] {
            assert!(serde_json::from_str::<Config>(invalid).unwrap().validate().is_err());
        }
    }

    #[tokio::test]
    #[ignore = "run inside dbus-run-session; exercises a real private D-Bus"]
    async fn bus_profiles_restore_recover_and_respect_manual_overrides() -> Result<()> {
        let model = Arc::new(Mutex::new(Model {
            lenovo: true,
            watts: 15,
            gpu: "balanced".into(),
            platform: "balanced".into(),
            fail_gpu: false,
            fail_restore: false,
        }));
        let server = zbus::Connection::session().await?;
        server
            .object_server()
            .at("/com/ubuntu/Gamepad/Daemon", MockDaemon(model.clone()))
            .await?;
        server.request_name("com.ubuntu.Gamepad.Daemon").await?;
        let client = zbus::Connection::session().await?;
        let daemon = crate::steam_bridge::daemon(&client).await?;
        crate::steam_bridge::register(&server, daemon.clone()).await?;
        let props = zbus::fdo::PropertiesProxy::builder(&client)
            .destination(crate::steam_bridge::BUS_NAME)?
            .path(crate::steam_bridge::MANAGER_PATH)?
            .build()
            .await?;
        let interface: zbus::names::InterfaceName<'_> = "com.steampowered.SteamOSManager1.TdpLimit1".try_into()?;
        let min = props.get(interface.clone(), "TdpLimitMin").await?;
        assert_eq!(u32::try_from(min)?, 5);
        // Exercise the actual Properties.Set route consumed by clients.
        props
            .set(interface.clone(), "TdpLimit", zbus::zvariant::Value::U32(18))
            .await?;
        assert_eq!(model.lock().unwrap().watts, 18);
        assert!(props
            .set(interface, "TdpLimit", zbus::zvariant::Value::U32(100))
            .await
            .is_err());
        model.lock().unwrap().watts = 15;
        model.lock().unwrap().platform = "balanced".into();

        let root = std::env::temp_dir().join(format!("gp-steam-profiles-{}", std::process::id()));
        fs::create_dir(&root)?;
        let proc = root.join("proc");
        fs::create_dir(&proc)?;
        fs::create_dir(proc.join("self"))?;
        let game = proc.join("42");
        fs::create_dir(&game)?;
        fs::write(
            game.join("cmdline"),
            b"/steam/reaper\0SteamLaunch\0AppId=730\0--\0/game\0",
        )?;
        fs::write(
            game.join("stat"),
            "42 (reaper) S 1 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 1234",
        )?;
        std::os::unix::fs::symlink("/steam/reaper", game.join("exe"))?;
        let config = || {
            serde_json::from_str::<Config>(r#"{"profiles":{"730":{"tdp_watts":20,"gpu_profile":"performance"}}}"#)
                .unwrap()
        };
        let journal = root.join("state.json");
        let mut worker = Worker::new(daemon.clone(), config(), Some(journal.clone()))?;
        worker.tick(&proc).await?;
        assert_eq!(model.lock().unwrap().watts, 20);
        assert_eq!(model.lock().unwrap().platform, "custom");
        assert_eq!(model.lock().unwrap().gpu, "performance");
        // Restart while the game is running: do not overwrite the baseline.
        drop(worker);
        let mut worker = Worker::new(daemon.clone(), config(), Some(journal.clone()))?;
        worker.tick(&proc).await?;
        assert_eq!(worker.lease.baseline.watts, Some(15));
        // An observation failure does not mean the game exited.
        assert!(worker.tick(&root.join("missing-proc")).await.is_err());
        assert_eq!(model.lock().unwrap().watts, 20);
        fs::rename(&game, root.join("exited-game"))?;
        worker.tick(&proc).await?;
        assert_eq!(model.lock().unwrap().watts, 15);
        assert_eq!(model.lock().unwrap().platform, "balanced");
        assert_eq!(model.lock().unwrap().gpu, "balanced");

        // The same PID with a new birth timestamp is a new game lifetime.
        fs::rename(root.join("exited-game"), &game)?;
        worker.tick(&proc).await?;
        fs::write(
            game.join("stat"),
            "42 (reaper) S 1 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 4321",
        )?;
        worker.tick(&proc).await?;
        assert_eq!(worker.active.as_ref().unwrap().start_time, 4321);
        assert_eq!(worker.lease.baseline.watts, Some(15));
        // A manual TDP write must also retain Lenovo's coupled custom mode.
        model.lock().unwrap().watts = 22;
        fs::rename(&game, root.join("exited-game"))?;
        worker.tick(&proc).await?;
        assert_eq!(model.lock().unwrap().watts, 22);
        assert_eq!(model.lock().unwrap().platform, "custom");

        model.lock().unwrap().watts = 15;
        model.lock().unwrap().platform = "balanced".into();
        model.lock().unwrap().fail_gpu = true;
        model.lock().unwrap().fail_restore = true;
        fs::rename(root.join("exited-game"), &game)?;
        assert!(worker.tick(&proc).await.is_err());
        assert!(worker.pending_restore);
        model.lock().unwrap().fail_gpu = false;
        drop(worker);
        let mut worker = Worker::new(daemon.clone(), config(), Some(journal.clone()))?;
        assert!(worker.pending_restore);
        worker.tick(&proc).await?;
        assert_eq!(model.lock().unwrap().watts, 15);
        assert_eq!(model.lock().unwrap().platform, "balanced");
        assert!(!worker.pending_restore);
        // A second actual reaper for a different AppID blocks new selection.
        worker.active = None;
        let second = proc.join("43");
        fs::create_dir(&second)?;
        fs::write(
            second.join("cmdline"),
            b"/steam/reaper\0SteamLaunch\0AppId=220\0--\0/game\0",
        )?;
        fs::write(
            second.join("stat"),
            "43 (reaper) S 1 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 0 5432",
        )?;
        std::os::unix::fs::symlink("/steam/reaper", second.join("exe"))?;
        worker.tick(&proc).await?;
        assert!(worker.active.is_none());
        assert_eq!(model.lock().unwrap().watts, 15);
        fs::rename(&second, root.join("second-exited"))?;
        worker.tick(&proc).await?;
        assert_eq!(model.lock().unwrap().watts, 20);
        fs::rename(root.join("second-exited"), &second)?;
        worker.tick(&proc).await?;
        assert_eq!(worker.active.as_ref().unwrap().app_id, 730);
        assert_eq!(model.lock().unwrap().watts, 20);
        // A later concurrent game does not displace the lease. Manual GPU
        // and platform overrides also survive that lease's eventual exit.
        model.lock().unwrap().gpu = "battery-saver".into();
        model.lock().unwrap().platform = "performance".into();
        fs::rename(&game, root.join("exited-game"))?;
        worker.tick(&proc).await?;
        assert_eq!(worker.active.as_ref().unwrap().app_id, 220);
        assert_eq!(model.lock().unwrap().platform, "performance");
        assert_eq!(model.lock().unwrap().gpu, "battery-saver");
        assert_eq!(model.lock().unwrap().watts, 20);
        fs::rename(root.join("exited-game"), &game)?;
        // On an independent backend a platform override must not suppress
        // restoration of the TDP lease; Lenovo remains coupled above.
        worker.restore().await?;
        model.lock().unwrap().lenovo = false;
        model.lock().unwrap().watts = 15;
        model.lock().unwrap().platform = "balanced".into();
        let mut independent = Worker::new(daemon.clone(), Config::default(), None)?;
        independent
            .apply(Profile {
                tdp_watts: Some(20),
                platform_profile: Some("custom".into()),
                ..Profile::default()
            })
            .await?;
        model.lock().unwrap().platform = "performance".into();
        independent.restore().await?;
        assert_eq!(model.lock().unwrap().watts, 15);
        assert_eq!(model.lock().unwrap().platform, "performance");
        // Only remove this test's own explicitly-created fixture.
        fs::remove_file(game.join("cmdline"))?;
        fs::remove_file(game.join("stat"))?;
        fs::remove_file(game.join("exe"))?;
        fs::remove_dir(game)?;
        fs::remove_file(second.join("cmdline"))?;
        fs::remove_file(second.join("stat"))?;
        fs::remove_file(second.join("exe"))?;
        fs::remove_dir(second)?;
        fs::remove_dir(proc.join("self"))?;
        fs::remove_dir(proc)?;
        fs::remove_file(journal)?;
        fs::remove_dir(root)?;
        Ok(())
    }
}
