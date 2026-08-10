// Gamepad Shell - Bluetooth controller reconnect daemon
//
// Copyright (C) 2026 Canonical Ltd.
// SPDX-License-Identifier: GPL-3.0-or-later

//! Thin `org.bluez` D-Bus proxy definitions and a helper to notice
//! `bluetoothd` (re)appearing on the system bus, so every subsystem can
//! re-arm itself after a `bluetoothd` restart rather than only working
//! once at daemon startup.

use tokio_stream::StreamExt;
use zbus::proxy;

pub const BLUEZ_SERVICE: &str = "org.bluez";

#[proxy(interface = "org.bluez.Adapter1", default_service = "org.bluez")]
pub trait Adapter1 {
    #[zbus(property)]
    fn powered(&self) -> zbus::Result<bool>;
    #[zbus(property)]
    fn set_powered(&self, value: bool) -> zbus::Result<()>;

    #[zbus(property)]
    fn connectable(&self) -> zbus::Result<bool>;
    #[zbus(property)]
    fn set_connectable(&self, value: bool) -> zbus::Result<()>;

    #[zbus(property)]
    fn discovering(&self) -> zbus::Result<bool>;

    fn start_discovery(&self) -> zbus::Result<()>;
    fn stop_discovery(&self) -> zbus::Result<()>;
    fn remove_device(&self, device: &zbus::zvariant::ObjectPath<'_>) -> zbus::Result<()>;
}

#[proxy(interface = "org.bluez.Device1", default_service = "org.bluez")]
pub trait Device1 {
    #[zbus(property)]
    fn paired(&self) -> zbus::Result<bool>;
    #[zbus(property)]
    fn connected(&self) -> zbus::Result<bool>;
    #[zbus(property)]
    fn alias(&self) -> zbus::Result<String>;
    #[zbus(property)]
    fn icon(&self) -> zbus::Result<String>;
    #[zbus(property)]
    fn trusted(&self) -> zbus::Result<bool>;
    #[zbus(property)]
    fn set_trusted(&self, value: bool) -> zbus::Result<()>;

    fn connect(&self) -> zbus::Result<()>;
    fn pair(&self) -> zbus::Result<()>;
}

#[proxy(
    interface = "org.bluez.AgentManager1",
    default_service = "org.bluez",
    default_path = "/org/bluez"
)]
pub trait AgentManager1 {
    fn register_agent(
        &self,
        agent: &zbus::zvariant::ObjectPath<'_>,
        capability: &str,
    ) -> zbus::Result<()>;
    fn request_default_agent(&self, agent: &zbus::zvariant::ObjectPath<'_>) -> zbus::Result<()>;
}

/// Resolves once `org.bluez` has an owner on the bus (immediately, if it
/// already does).
pub async fn wait_for_bluez(conn: &zbus::Connection) -> zbus::Result<()> {
    let dbus = zbus::fdo::DBusProxy::new(conn).await?;

    if dbus.name_has_owner(BLUEZ_SERVICE.try_into().unwrap()).await? {
        return Ok(());
    }

    let mut changes = dbus.receive_name_owner_changed().await?;
    while let Some(change) = changes.next().await {
        let args = change.args()?;
        if args.name() == BLUEZ_SERVICE && args.new_owner().is_some() {
            return Ok(());
        }
    }

    Err(zbus::Error::Failure(
        "org.bluez owner-changed stream ended unexpectedly".into(),
    ))
}

/// Resolves once `org.bluez` loses its owner (`bluetoothd` exiting or being
/// restarted) - used to notice a restart is happening so callers can
/// re-arm themselves via `wait_for_bluez` again afterwards.
pub async fn wait_for_bluez_gone(conn: &zbus::Connection) -> zbus::Result<()> {
    let dbus = zbus::fdo::DBusProxy::new(conn).await?;
    let mut changes = dbus.receive_name_owner_changed().await?;

    while let Some(change) = changes.next().await {
        let args = change.args()?;
        if args.name() == BLUEZ_SERVICE && args.new_owner().is_none() {
            return Ok(());
        }
    }

    Err(zbus::Error::Failure(
        "org.bluez owner-changed stream ended unexpectedly".into(),
    ))
}

/// The `org.bluez` object tree, for finding the adapter and watching for
/// devices being added.
pub async fn object_manager(conn: &zbus::Connection) -> zbus::Result<zbus::fdo::ObjectManagerProxy<'static>> {
    zbus::fdo::ObjectManagerProxy::builder(conn)
        .destination(BLUEZ_SERVICE)?
        .path("/")?
        .build()
        .await
}

/// First `org.bluez.Adapter1` object in the tree, matching the existing
/// shell's single-adapter assumption.
pub async fn find_adapter(
    manager: &zbus::fdo::ObjectManagerProxy<'static>,
) -> zbus::Result<Option<zbus::zvariant::OwnedObjectPath>> {
    let objects = manager.get_managed_objects().await?;

    Ok(objects
        .into_iter()
        .find(|(_, ifaces)| ifaces.contains_key("org.bluez.Adapter1"))
        .map(|(path, _)| path))
}
