// Ubuntu Handheld Shell - Bluetooth controller reconnect daemon
//
// Copyright (C) 2026 Canonical Ltd.
// SPDX-License-Identifier: GPL-3.0-or-later

//! The system's Bluetooth pairing agent - moved here from the shell's
//! `hh-bluetooth-manager.c` (`register_agent()`/`AGENT_XML`) so it is owned
//! by one long-running process instead of being re-registered by every
//! shell launch. `NoInputNoOutput`: every pairing request is accepted
//! without prompting, since none of the controllers this targets (Xbox
//! One, PS5 DualSense, Steam Controller) need anything beyond Just Works /
//! Secure Simple Pairing. RequestPinCode/RequestPasskey return a fallback
//! value defensively, never expected to actually be hit, so a device that
//! insists on the legacy PIN flow fails pairing cleanly instead of leaving
//! bluetoothd waiting on a method call this agent silently dropped.

use crate::bluez;

const AGENT_PATH: &str = "/com/ubuntu/HandheldShell/BtInputAgent";

struct Agent;

#[zbus::interface(name = "org.bluez.Agent1")]
impl Agent {
    fn release(&self) {}

    fn request_pin_code(&self, _device: zbus::zvariant::ObjectPath<'_>) -> String {
        "0000".to_string()
    }

    fn display_pin_code(&self, _device: zbus::zvariant::ObjectPath<'_>, _pincode: &str) {}

    fn request_passkey(&self, _device: zbus::zvariant::ObjectPath<'_>) -> u32 {
        0
    }

    fn display_passkey(
        &self,
        _device: zbus::zvariant::ObjectPath<'_>,
        _passkey: u32,
        _entered: u16,
    ) {
    }

    fn request_confirmation(&self, _device: zbus::zvariant::ObjectPath<'_>, _passkey: u32) {}

    fn request_authorization(&self, _device: zbus::zvariant::ObjectPath<'_>) {}

    fn authorize_service(&self, _device: zbus::zvariant::ObjectPath<'_>, _uuid: &str) {}

    fn cancel(&self) {}
}

async fn register(conn: &zbus::Connection) -> zbus::Result<()> {
    // Re-registering at the same path on a restart is fine - the object
    // server just replaces the previous interface instance.
    let _ = conn.object_server().remove::<Agent, _>(AGENT_PATH).await;
    conn.object_server().at(AGENT_PATH, Agent).await?;

    let agent_manager = bluez::AgentManager1Proxy::new(conn).await?;
    let path = zbus::zvariant::ObjectPath::try_from(AGENT_PATH).expect("valid object path");

    agent_manager.register_agent(&path, "NoInputNoOutput").await?;
    agent_manager.request_default_agent(&path).await?;

    tracing::info!("registered as the default Bluetooth pairing agent");
    Ok(())
}

/// Registers the agent, and re-registers every time `bluetoothd` restarts -
/// a fresh `bluetoothd` process has no memory of the previous registration.
pub async fn run(conn: zbus::Connection) {
    loop {
        if let Err(error) = bluez::wait_for_bluez(&conn).await {
            tracing::warn!(%error, "lost track of org.bluez, retrying");
            continue;
        }

        if let Err(error) = register(&conn).await {
            tracing::warn!(%error, "failed to register Bluetooth agent, will retry on next org.bluez restart");
        }

        if let Err(error) = bluez::wait_for_bluez_gone(&conn).await {
            tracing::warn!(%error, "lost track of org.bluez, retrying");
        }
    }
}
