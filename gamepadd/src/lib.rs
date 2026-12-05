// Gamepad Shell - gamepadd's shared library surface
//
// Copyright (C) 2026 Canonical Ltd.
// SPDX-License-Identifier: GPL-3.0-or-later

//! Exists only so `src/bin/msi-mode-reset.rs` - a separate binary crate
//! root under Cargo's own `src/bin/` convention, with no access to
//! `src/main.rs`'s private `mod` declarations - can reuse `msi_claw.rs`'s
//! hidraw-write logic instead of duplicating it. `gamepadd` itself
//! (`main.rs`/`api.rs`) also goes through this same library target now
//! (`gamepadd::msi_claw::...`) rather than keeping its own
//! separate private copy, so there is exactly one `msi_claw` module, not
//! two that could drift.

pub mod msi_claw;

/// Player PINs (pins.rs): also used by main.rs's `--reset-pin`.
pub mod pins;

/// Device-wide settings every player's shell shares (device_settings.rs).
pub mod device_settings;
pub mod profiles;
pub mod phone_setup;
