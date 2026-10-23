// Copyright (C) 2026 Canonical Ltd.
// SPDX-License-Identifier: GPL-3.0-or-later

//! Optional, unprivileged session-bus adapter. Hardware access stays in gamepadd.
//! Signatures follow holo/steamos-manager v26.4.1 manager/user.rs.

use zbus::{fdo, interface, proxy, Connection};

pub const MANAGER_PATH: &str = "/com/steampowered/SteamOSManager1";
pub const BUS_NAME: &str = "com.steampowered.SteamOSManager1";

#[proxy(
    interface = "com.ubuntu.Gamepad.Daemon1",
    default_service = "com.ubuntu.Gamepad.Daemon",
    default_path = "/com/ubuntu/Gamepad/Daemon"
)]
pub trait Daemon {
    #[zbus(property)]
    fn available(&self) -> zbus::Result<bool>;
    #[zbus(property)]
    fn tdp_watts(&self) -> zbus::Result<u32>;
    #[zbus(property)]
    fn min_watts(&self) -> zbus::Result<u32>;
    #[zbus(property)]
    fn max_watts(&self) -> zbus::Result<u32>;
    #[zbus(property)]
    fn tdp_backend(&self) -> zbus::Result<String>;
    #[zbus(property)]
    fn gpu_available(&self) -> zbus::Result<bool>;
    #[zbus(property)]
    fn gpu_profile(&self) -> zbus::Result<String>;
    #[zbus(property)]
    fn platform_profile_available(&self) -> zbus::Result<bool>;
    #[zbus(property)]
    fn platform_profile(&self) -> zbus::Result<String>;
    #[zbus(property)]
    fn platform_profile_choices(&self) -> zbus::Result<Vec<String>>;
    fn set_tdp_watts(&self, watts: u32) -> zbus::Result<()>;
    fn set_gpu_profile(&self, profile: &str) -> zbus::Result<()>;
    fn set_platform_profile(&self, profile: &str) -> zbus::Result<()>;
}

fn failed(error: impl std::fmt::Display) -> fdo::Error {
    fdo::Error::Failed(error.to_string())
}

pub async fn daemon(connection: &Connection) -> zbus::Result<DaemonProxy<'static>> {
    DaemonProxy::builder(connection)
        .cache_properties(zbus::proxy::CacheProperties::No)
        .build()
        .await
}

struct TdpLimit {
    daemon: DaemonProxy<'static>,
}

#[interface(name = "com.steampowered.SteamOSManager1.TdpLimit1")]
impl TdpLimit {
    #[zbus(property)]
    async fn tdp_limit(&self) -> fdo::Result<u32> {
        let watts = self.daemon.tdp_watts().await.map_err(failed)?;
        if watts == 0 {
            return Err(failed("TDP readback unavailable"));
        }
        Ok(watts)
    }

    #[zbus(property)]
    async fn set_tdp_limit(&self, watts: u32) -> fdo::Result<()> {
        self.daemon.set_tdp_watts(watts).await.map_err(failed)
    }

    #[zbus(property(emits_changed_signal = "const"))]
    async fn tdp_limit_min(&self) -> fdo::Result<u32> {
        self.daemon.min_watts().await.map_err(failed)
    }

    #[zbus(property(emits_changed_signal = "const"))]
    async fn tdp_limit_max(&self) -> fdo::Result<u32> {
        self.daemon.max_watts().await.map_err(failed)
    }
}

struct PerformanceProfile {
    daemon: DaemonProxy<'static>,
    suggested_default: String,
}

#[interface(name = "com.steampowered.SteamOSManager1.PerformanceProfile1")]
impl PerformanceProfile {
    #[zbus(property(emits_changed_signal = "const"))]
    fn suggested_default_performance_profile(&self) -> &str {
        &self.suggested_default
    }

    #[zbus(property(emits_changed_signal = "const"))]
    async fn available_performance_profiles(&self) -> fdo::Result<Vec<String>> {
        self.daemon.platform_profile_choices().await.map_err(failed)
    }

    #[zbus(property)]
    async fn performance_profile(&self) -> fdo::Result<String> {
        self.daemon.platform_profile().await.map_err(failed)
    }

    #[zbus(property)]
    async fn set_performance_profile(&self, profile: &str) -> fdo::Result<()> {
        self.daemon.set_platform_profile(profile).await.map_err(failed)
    }
}

/// Only expose interfaces with real backends; notably xe presets are NOT the
/// AMD GPU power-profile API or manual GPU clock control.
pub async fn register(session: &Connection, daemon: DaemonProxy<'static>) -> zbus::Result<()> {
    if daemon.available().await? {
        session
            .object_server()
            .at(MANAGER_PATH, TdpLimit { daemon: daemon.clone() })
            .await?;
    }
    if daemon.platform_profile_available().await? {
        let suggested_default = daemon.platform_profile().await?;
        if daemon.platform_profile_choices().await?.contains(&suggested_default) {
            session
                .object_server()
                .at(
                    MANAGER_PATH,
                    PerformanceProfile {
                        daemon,
                        suggested_default,
                    },
                )
                .await?;
        }
    }
    session.request_name(BUS_NAME).await?;
    Ok(())
}
