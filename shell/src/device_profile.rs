// Gamepad Shell - controller hardware abstraction layer
//
// A `DeviceProfile` bundles everything about one physical controller
// model that used to be a hardcoded `match` arm scattered across
// gamepad.rs and main.rs: how to recognise it (vendor/product, or a DMI
// fallback for a built-in pad that doesn't identify itself), what button
// remaps its evdev interface needs, whether it needs the FF-effect-clear
// quirk, and - for hardware whose evdev joystick interface simply never
// reports some of its buttons at all - an optional second raw-HID
// channel to read them from instead (see `crate::aux_hid`).
//
// Adding a new device should mean adding one TOML file under
// `shell/profiles/` (plus, only for the raw-HID case, one line in
// `BUNDLED` below and a matching snap plug - see
// docs/adding-device-support.md) rather than touching this file or
// gamepad.rs at all.
//
// Copyright (C) 2026 Canonical Ltd.
// SPDX-License-Identifier: GPL-3.0-or-later

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;

use evdev::KeyCode;
use serde::Deserialize;

use crate::gamepad::PadButton;
use crate::i18n::gettext;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum LayoutFamily {
    Xbox,
    Playstation,
}

#[derive(Debug, Clone, Copy, Default, Deserialize)]
pub struct Quirks {
    /// Retry `clear_stuck_ff_effects()` when the FF/SYN-noise streak
    /// crosses its threshold, not just once at open time - see
    /// `gamepad.rs`'s `garbage_streak` doc comment.
    #[serde(default)]
    pub clear_stuck_ff_effects: bool,
    /// Arms `main.rs`'s 20-second four-shoulder-buttons-held reset chord.
    #[serde(default)]
    pub controller_fix_chord: bool,
    /// Feeds `update_direction()`'s (currently disabled/no-op) drift
    /// signal tracking - see `record_msi_claw_drift_signal()`.
    #[serde(default)]
    pub msi_drift_signal: bool,
    /// Suppresses every button shortcut that would otherwise summon a
    /// shell overlay on this device's own built-in pad: Guide's tap-to-
    /// Home and hold-to-switcher, and Guide+A/Share-opens-QAM (see `main.rs`'s `handle_guide_button()`/
    /// `handle_gamepad_event()`). Every one of those buttons is left
    /// alone for the game (or Steam's own guide-button menu) to see
    /// instead, with nothing here racing it. Set on every known handheld
    /// chassis (MSI Claw, Legion Go S, ROG Ally) now that their
    /// touchscreens have edge-swipe gestures reaching all four of
    /// Home/Switcher/QAM/OSK (see compositor/window_manager.cpp's
    /// handle_edge_gesture_touch()): confirmed live that a bare Guide
    /// press raced Steam's own guide-button menu (our switcher popped up
    /// in front of it before Steam ever got to respond), confirmed live
    /// on a Legion Go S that a plain Guide tap still popped the Home
    /// overlay the same way even with switcher/QAM suppressed, and Start
    /// (the "hamburger"/three-bars button) is one plenty of games bind for
    /// their own in-game menu - same problem, same fix. Left false for an
    /// external pad (a generic Xbox controller or a DualShock/DualSense -
    /// see `fallback_xbox()`/`playstation.toml`), which has no
    /// touchscreen of its own to fall back on and so keeps the full
    /// button path, just gated by a longer in-game hold for Guide - see
    /// `GUIDE_HOLD_IN_GAME`.
    #[serde(default)]
    pub disable_button_overlay_shortcuts: bool,
}

#[derive(Debug, Clone, Deserialize)]
pub struct UsbMatch {
    pub vendor: u16,
    /// Omitted = match any product from this vendor (e.g. Sony/PlayStation,
    /// where the exact model doesn't affect anything this shell does).
    #[serde(default)]
    pub product: Option<u16>,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct DmiMatch {
    /// Case-insensitive substring match against `/sys/class/dmi/id/sys_vendor`.
    #[serde(default)]
    pub sys_vendor_contains: Option<String>,
    /// Case-insensitive prefix match against `/sys/class/dmi/id/product_name` -
    /// matches if the product name starts with any of these.
    #[serde(default)]
    pub product_name_prefixes: Vec<String>,
    /// By default a DMI fallback is only consulted for a controller on a
    /// non-USB/Bluetooth bus (protects against mislabeling a real
    /// external pad plugged into a handheld as its built-in one). Some
    /// built-in pads genuinely report over USB anyway (see the Legion Go
    /// S's WCH-based revision) - set this to still allow the DMI fallback
    /// for those.
    #[serde(default)]
    pub allow_usb_bus: bool,
    /// Also require this DMI match for the profile's `[[match.usb]]`
    /// entries, so one USB ID shared across hardware generations (the MSI
    /// Claw family) can resolve to different profiles by model.
    #[serde(default)]
    pub require_with_usb: bool,
}

#[derive(Debug, Clone, Default, Deserialize)]
struct RawMatch {
    #[serde(default)]
    usb: Vec<UsbMatch>,
    #[serde(default)]
    dmi: Option<DmiMatch>,
}

#[derive(Debug, Clone, Deserialize)]
struct RawAuxHidButton {
    name: String,
    #[serde(default)]
    bit_loc: u16,
    /// ID-coded frames (ONEXPLAYER 3 paddles): the button is the frame
    /// whose byte `id_byte` equals `id`, and byte `state_byte` is 1 on
    /// press / 2 on release - `bit_loc` is ignored.
    #[serde(default)]
    id_byte: Option<u16>,
    #[serde(default)]
    id: Option<u8>,
    #[serde(default)]
    state_byte: Option<u16>,
}

#[derive(Debug, Clone, Deserialize)]
struct RawKeyButton {
    key: String,
    button: String,
    #[serde(default)]
    device: Option<String>,
    #[serde(default)]
    while_held: Option<String>,
}

#[derive(Debug, Clone, Deserialize)]
struct RawAuxHidSpec {
    vendor: u16,
    product: Vec<u16>,
    usage_page: u16,
    usage: u16,
    interface: u32,
    report_size: usize,
    #[serde(default)]
    buttons: Vec<RawAuxHidButton>,
}

#[derive(Debug, Clone, Deserialize)]
struct RawDeviceProfile {
    id: String,
    display_name: String,
    layout_family: LayoutFamily,
    #[serde(default)]
    guide_glyph: Option<String>,
    /// On-screen label overrides for `PadButton::M1`/`M2` - same idea as
    /// `guide_glyph`, since those two are internally canonical names
    /// (see `PadButton::M1`'s own doc comment) but some devices label
    /// the physical buttons differently (the Legion Go S's "Y1"/"Y2").
    #[serde(default)]
    m1_glyph: Option<String>,
    #[serde(default)]
    m2_glyph: Option<String>,
    #[serde(default, rename = "match")]
    r#match: RawMatch,
    #[serde(default)]
    quirks: Quirks,
    #[serde(default)]
    button_remap: HashMap<String, String>,
    #[serde(default)]
    aux_hid: Option<RawAuxHidSpec>,
    #[serde(default)]
    key_buttons: Vec<RawKeyButton>,
}

/// A raw-HID auxiliary button, resolved from its TOML `name` into a real
/// `PadButton` - see `RawAuxHidButton`/`AuxHidSpec`'s own doc comments for
/// the `bit_loc` convention.
#[derive(Debug, Clone, Copy)]
pub struct AuxHidButton {
    pub button: PadButton,
    pub bit_loc: u16,
    pub frame: Option<AuxHidFrame>,
}

/// An ID-coded press/release frame - see `RawAuxHidButton::id_byte`.
#[derive(Debug, Clone, Copy)]
pub struct AuxHidFrame {
    pub id_byte: u16,
    pub id: u8,
    pub state_byte: u16,
}

#[derive(Debug, Clone)]
pub struct AuxHidSpec {
    pub vendor: u16,
    pub product: Vec<u16>,
    pub usage_page: u16,
    pub usage: u16,
    pub interface: u32,
    pub report_size: usize,
    pub buttons: Vec<AuxHidButton>,
}

#[derive(Debug, Clone)]
pub struct DeviceProfile {
    pub id: String,
    pub display_name: String,
    pub layout_family: LayoutFamily,
    pub guide_glyph: Option<String>,
    pub m1_glyph: Option<String>,
    pub m2_glyph: Option<String>,
    pub usb_matches: Vec<UsbMatch>,
    pub dmi_match: Option<DmiMatch>,
    pub quirks: Quirks,
    pub button_remap: HashMap<PadButton, PadButton>,
    pub aux_hid: Option<AuxHidSpec>,
    /// Buttons this device reports as keys on its own keyboard-style evdev
    /// interface (matched by `usb_matches`) rather than on the gamepad
    /// node - e.g. the MSI Claw's M1/M2, which hid-msi emits as bracket keys.
    pub key_buttons: Vec<KeyButton>,
}

/// A button reported as a key - see `DeviceProfile::key_buttons`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeyButton {
    pub key: KeyCode,
    pub button: PadButton,
    /// Exact evdev device name to read the key from, for keys that come from
    /// a non-USB node (e.g. "MSI WMI hotkeys"). Such entries only apply when
    /// the profile's DMI match fits the host; unset means the profile's USB
    /// IDs identify the device.
    pub device: Option<String>,
    /// Only counts while this other key is already down - for buttons the
    /// firmware sends as a chord (the Claw 8's Share is F15+G).
    pub while_held: Option<KeyCode>,
}

impl DeviceProfile {
    /// Whether this profile's `[match.dmi]` fits the host machine.
    pub fn host_matches(&self, dmi_vendor: Option<&str>, dmi_product: Option<&str>) -> bool {
        let Some(dmi) = &self.dmi_match else { return false };
        dmi_matches(dmi, dmi_vendor.unwrap_or(""), dmi_product.unwrap_or(""))
    }
}

fn dmi_matches(dmi: &DmiMatch, vendor: &str, product: &str) -> bool {
    let vendor = vendor.to_ascii_lowercase();
    let product = product.to_ascii_lowercase();
    let vendor_ok = dmi
        .sys_vendor_contains
        .as_deref()
        .map(|want| vendor.contains(&want.to_ascii_lowercase()))
        .unwrap_or(true);
    let product_ok = dmi.product_name_prefixes.is_empty()
        || dmi.product_name_prefixes.iter().any(|prefix| product.starts_with(&prefix.to_ascii_lowercase()));
    vendor_ok && product_ok
}

impl DeviceProfile {
    /// What every controller this shell has never seen before (or a
    /// generic Xbox-compatible pad) gets - same defaults `PadKind::Xbox`
    /// used to be before this module existed.
    pub fn fallback_xbox() -> Arc<DeviceProfile> {
        Arc::new(DeviceProfile {
            id: "xbox-generic".to_string(),
            display_name: gettext("Generic Xbox-compatible controller"),
            layout_family: LayoutFamily::Xbox,
            guide_glyph: None,
            m1_glyph: None,
            m2_glyph: None,
            usb_matches: Vec::new(),
            dmi_match: None,
            quirks: Quirks::default(),
            button_remap: HashMap::new(),
            aux_hid: None,
            key_buttons: Vec::new(),
        })
    }

    pub fn correct(&self, button: PadButton) -> PadButton {
        self.button_remap.get(&button).copied().unwrap_or(button)
    }
}

fn finalize(raw: RawDeviceProfile) -> Result<DeviceProfile, String> {
    let mut button_remap = HashMap::new();
    for (from, to) in raw.button_remap {
        let from_button = PadButton::from_name(&from)
            .ok_or_else(|| format!("unknown button name '{from}' in button_remap"))?;
        let to_button = PadButton::from_name(&to)
            .ok_or_else(|| format!("unknown button name '{to}' in button_remap"))?;
        button_remap.insert(from_button, to_button);
    }

    let mut key_buttons = Vec::new();
    for kb in raw.key_buttons {
        let key = kb
            .key
            .parse::<KeyCode>()
            .map_err(|_| format!("unknown key name '{}' in key_buttons", kb.key))?;
        let button = PadButton::from_name(&kb.button)
            .ok_or_else(|| format!("unknown button name '{}' in key_buttons", kb.button))?;
        let while_held = kb
            .while_held
            .as_deref()
            .map(|name| name.parse::<KeyCode>().map_err(|_| format!("unknown key name '{name}' in key_buttons")))
            .transpose()?;
        key_buttons.push(KeyButton { key, button, device: kb.device, while_held });
    }

    let aux_hid = raw
        .aux_hid
        .map(|raw_aux| -> Result<AuxHidSpec, String> {
            let mut buttons = Vec::new();
            for b in raw_aux.buttons {
                let button = PadButton::from_name(&b.name)
                    .ok_or_else(|| format!("unknown button name '{}' in aux_hid.buttons", b.name))?;
                let frame = match (b.id_byte, b.id, b.state_byte) {
                    (Some(id_byte), Some(id), Some(state_byte)) => Some(AuxHidFrame { id_byte, id, state_byte }),
                    (None, None, None) => None,
                    _ => return Err(format!("aux_hid button '{}' needs id_byte, id and state_byte together", b.name)),
                };
                buttons.push(AuxHidButton { button, bit_loc: b.bit_loc, frame });
            }
            Ok(AuxHidSpec {
                vendor: raw_aux.vendor,
                product: raw_aux.product,
                usage_page: raw_aux.usage_page,
                usage: raw_aux.usage,
                interface: raw_aux.interface,
                report_size: raw_aux.report_size,
                buttons,
            })
        })
        .transpose()?;

    Ok(DeviceProfile {
        id: raw.id,
        display_name: raw.display_name,
        layout_family: raw.layout_family,
        guide_glyph: raw.guide_glyph,
        m1_glyph: raw.m1_glyph,
        m2_glyph: raw.m2_glyph,
        usb_matches: raw.r#match.usb,
        dmi_match: raw.r#match.dmi,
        quirks: raw.quirks,
        button_remap,
        aux_hid,
        key_buttons,
    })
}

/// Reads `/sys/class/dmi/id/<leaf>` (e.g. `sys_vendor`, `product_name`),
/// trimmed - `None` when the file is absent (a VM, or a test host that
/// has not stubbed it). Used once at gamepad-thread startup to feed
/// every profile's `[match.dmi]` fallback (see `resolve()`).
pub fn read_dmi(leaf: &str) -> Option<String> {
    std::fs::read_to_string(format!("/sys/class/dmi/id/{leaf}")).ok().map(|s| s.trim().to_string())
}

fn parse_profile(contents: &str) -> Result<DeviceProfile, String> {
    let raw: RawDeviceProfile = toml::from_str(contents).map_err(|e| e.to_string())?;
    finalize(raw)
}

/// Profiles shipped in the source tree, embedded at compile time - see
/// this module's own doc comment for why (guarantees the bundled set
/// always loads regardless of how/whether the snap's packaging installs
/// `shell/profiles/` anywhere at runtime). Add a device by adding a file
/// here and one line below - see docs/adding-device-support.md.
const BUNDLED: &[(&str, &str)] = &[
    ("msi-claw.toml", include_str!("../profiles/msi-claw.toml")),
    ("msi-claw-8.toml", include_str!("../profiles/msi-claw-8.toml")),
    ("legion-go-s.toml", include_str!("../profiles/legion-go-s.toml")),
    ("onexplayer-3.toml", include_str!("../profiles/onexplayer-3.toml")),
    ("rog-ally.toml", include_str!("../profiles/rog-ally.toml")),
    ("playstation.toml", include_str!("../profiles/playstation.toml")),
    ("xbox.toml", include_str!("../profiles/xbox.toml")),
];

/// Runtime override directories, checked after the bundled set (a later
/// profile with the same `id` replaces an earlier one) - mirrors the
/// existing curated-app-list convention (XDG user config, then an OEM
/// `/etc` directory) so an OEM or a user testing a new device's profile
/// never needs to rebuild the snap.
fn override_dirs() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    if let Some(config_home) = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".config")))
    {
        dirs.push(config_home.join("gamepad-shell/device-profiles"));
    }
    dirs.push(PathBuf::from("/etc/gamepad-shell/device-profiles"));
    dirs
}

/// Loads every known device profile: the bundled set first, then any
/// `*.toml` file in the override directories (a later one with the same
/// `id` wins). A profile that fails to parse is skipped with a warning,
/// not fatal - one bad file should not take down every other device.
pub fn load_profiles() -> Vec<Arc<DeviceProfile>> {
    let mut by_id: HashMap<String, Arc<DeviceProfile>> = HashMap::new();

    for (name, contents) in BUNDLED {
        match parse_profile(contents) {
            Ok(profile) => {
                by_id.insert(profile.id.clone(), Arc::new(profile));
            }
            Err(error) => tracing::warn!(name, %error, "bundled device profile failed to parse"),
        }
    }

    for dir in override_dirs() {
        let Ok(entries) = std::fs::read_dir(&dir) else { continue };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().and_then(|e| e.to_str()) != Some("toml") {
                continue;
            }
            let Ok(contents) = std::fs::read_to_string(&path) else { continue };
            match parse_profile(&contents) {
                Ok(profile) => {
                    by_id.insert(profile.id.clone(), Arc::new(profile));
                }
                Err(error) => tracing::warn!(path = %path.display(), %error, "device profile failed to parse"),
            }
        }
    }

    by_id.into_values().collect()
}

/// Resolves the profile for a controller reporting `vendor`/`product`
/// over evdev, given whether its bus is USB/Bluetooth (`is_external_bus`)
/// and the host machine's own DMI strings (for the built-in-handheld
/// fallback - see `DmiMatch`). Returns `None` when nothing matches -
/// callers fall back to `DeviceProfile::fallback_xbox()`.
///
/// Exact vendor+product matches (across every profile) are tried before
/// any vendor-only or DMI match, so a specific model always wins over a
/// generic fallback regardless of profile load order.
pub fn resolve(
    profiles: &[Arc<DeviceProfile>],
    vendor: u16,
    product: u16,
    is_external_bus: bool,
    dmi_vendor: Option<&str>,
    dmi_product: Option<&str>,
) -> Option<Arc<DeviceProfile>> {
    let dmi_ok = |dmi: &DmiMatch| dmi_matches(dmi, dmi_vendor.unwrap_or(""), dmi_product.unwrap_or(""));
    // A USB match on a profile that demands its DMI match too only counts
    // when the DMI agrees; DMI-gated profiles are tried before ungated ones.
    let usb_ok = |profile: &DeviceProfile, exact: bool| {
        profile.usb_matches.iter().any(|m| {
            m.vendor == vendor && if exact { m.product == Some(product) } else { m.product.is_none() }
        }) && profile.dmi_match.as_ref().is_none_or(|d| !d.require_with_usb || dmi_ok(d))
    };
    let gated = |profile: &DeviceProfile| profile.dmi_match.as_ref().is_some_and(|d| d.require_with_usb);

    for exact in [true, false] {
        for profile in profiles.iter().filter(|p| gated(p)) {
            if usb_ok(profile, exact) {
                return Some(profile.clone());
            }
        }
        for profile in profiles.iter().filter(|p| !gated(p)) {
            if usb_ok(profile, exact) {
                return Some(profile.clone());
            }
        }
    }

    for profile in profiles {
        let Some(dmi) = &profile.dmi_match else { continue };
        if dmi.require_with_usb || (is_external_bus && !dmi.allow_usb_bus) {
            continue;
        }
        if dmi_ok(dmi) {
            return Some(profile.clone());
        }
    }

    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bundled() -> Vec<Arc<DeviceProfile>> {
        BUNDLED
            .iter()
            .map(|(name, contents)| parse_profile(contents).unwrap_or_else(|e| panic!("{name}: {e}")))
            .map(Arc::new)
            .collect()
    }

    #[test]
    fn every_bundled_profile_parses() {
        let profiles = bundled();
        assert_eq!(profiles.len(), BUNDLED.len());
    }

    #[test]
    fn resolves_msi_claw_by_product() {
        let profiles = bundled();
        let resolved = resolve(&profiles, 0x0db0, 0x1901, true, None, None).unwrap();
        assert_eq!(resolved.id, "msi-claw");
        assert_eq!(resolved.correct(PadButton::X), PadButton::Y);
        assert_eq!(resolved.correct(PadButton::Start), PadButton::Guide);
        assert_eq!(resolved.correct(PadButton::A), PadButton::A);
        assert!(resolved.key_buttons.iter().any(|k| k.key == KeyCode::KEY_RIGHTBRACE && k.button == PadButton::M1));
        assert!(resolved.key_buttons.iter().any(|k| k.key == KeyCode::KEY_LEFTBRACE && k.button == PadButton::M2));
    }

    #[test]
    fn claw_8_ex_keeps_start_and_older_claws_remap_it() {
        let profiles = bundled();
        let claw8 = resolve(&profiles, 0x0db0, 0x1901, true, Some("Micro-Star International Co., Ltd."), Some("Claw 8 EX AI+ CG3EM")).unwrap();
        assert_eq!(claw8.id, "msi-claw-8");
        assert_eq!(claw8.correct(PadButton::Start), PadButton::Start);
        assert_eq!(claw8.correct(PadButton::X), PadButton::Y);
        assert!(claw8.host_matches(Some("Micro-Star International Co., Ltd."), Some("Claw 8 EX AI+ CG3EM")));
        assert!(claw8.key_buttons.iter().any(|k| k.key == KeyCode::KEY_G && k.button == PadButton::Share && k.while_held == Some(KeyCode::KEY_F15)));
        assert!(claw8.key_buttons.iter().any(|k| k.key == KeyCode::KEY_F15 && k.button == PadButton::Guide && k.device.as_deref() == Some("MSI WMI hotkeys")));
        let older = resolve(&profiles, 0x0db0, 0x1901, true, Some("Micro-Star International Co., Ltd."), Some("Claw A1M")).unwrap();
        assert_eq!(older.id, "msi-claw");
    }

    #[test]
    fn resolves_legion_go_s_by_lenovo_vid() {
        let profiles = bundled();
        let resolved = resolve(&profiles, 0x17ef, 0x6189, true, None, None).unwrap();
        assert_eq!(resolved.id, "legion-go-s");
    }

    #[test]
    fn resolves_legion_go_s_by_wch_vid() {
        let profiles = bundled();
        let resolved = resolve(&profiles, 0x1a86, 0xe310, true, None, None).unwrap();
        assert_eq!(resolved.id, "legion-go-s");
        let aux = resolved.aux_hid.as_ref().expect("legion-go-s has aux_hid");
        assert_eq!(aux.interface, 6);
        assert!(aux.buttons.iter().any(|b| b.button == PadButton::Guide));
        assert!(aux.buttons.iter().any(|b| b.button == PadButton::Share));
    }

    #[test]
    fn legion_go_s_swaps_x_and_y() {
        let profiles = bundled();
        let resolved = resolve(&profiles, 0x1a86, 0xe310, true, None, None).unwrap();
        assert_eq!(resolved.correct(PadButton::X), PadButton::Y);
        assert_eq!(resolved.correct(PadButton::Y), PadButton::X);
        assert_eq!(resolved.correct(PadButton::A), PadButton::A);
    }

    #[test]
    fn resolves_legion_go_s_by_dmi_fallback_over_usb() {
        let profiles = bundled();
        // Unknown vendor/product, but DMI says Legion Go S, over USB -
        // needs `allow_usb_bus` to still match.
        let resolved = resolve(&profiles, 0x9999, 0x9999, true, Some("LENOVO"), Some("83L3 Legion Go S")).unwrap();
        assert_eq!(resolved.id, "legion-go-s");
    }

    #[test]
    fn resolves_onexplayer_3_pad_by_dmi_over_usb() {
        let profiles = bundled();
        let resolved = resolve(&profiles, 0x045e, 0x028e, true, Some("ONE-NETBOOK"), Some("ONEXPLAYER 3")).unwrap();
        assert_eq!(resolved.id, "onexplayer-3");
        assert!(resolved.key_buttons.iter().any(|k| k.key == KeyCode::KEY_G && k.button == PadButton::Guide));
        let aux = resolved.aux_hid.as_ref().expect("onexplayer-3 has aux_hid");
        assert_eq!(aux.interface, 2);
        let m2 = aux.buttons.iter().find(|b| b.button == PadButton::M2).unwrap();
        assert_eq!(m2.frame.unwrap().id, 0x23);
        assert!(resolve(&profiles, 0x045e, 0x028e, true, Some("ONE-NETBOOK"), Some("ONEXPLAYER X1")).is_none());
    }

    #[test]
    fn resolves_playstation_by_vendor_only() {
        let profiles = bundled();
        let resolved = resolve(&profiles, 0x054c, 0x0ce6, true, None, None).unwrap();
        assert_eq!(resolved.id, "playstation");
        assert_eq!(resolved.layout_family, LayoutFamily::Playstation);
    }

    #[test]
    fn xbox_wireless_controller_swaps_x_and_y() {
        let profiles = bundled();
        let resolved = resolve(&profiles, 0x045e, 0x0b13, true, None, None).unwrap();
        assert_eq!(resolved.id, "xbox");
        assert_eq!(resolved.correct(PadButton::X), PadButton::Y);
        assert_eq!(resolved.correct(PadButton::Y), PadButton::X);
    }

    #[test]
    fn unknown_device_resolves_to_nothing_falls_back_to_generic_xbox() {
        let profiles = bundled();
        assert!(resolve(&profiles, 0x1234, 0x5678, true, None, None).is_none());
        let fallback = DeviceProfile::fallback_xbox();
        assert_eq!(fallback.layout_family, LayoutFamily::Xbox);
        assert!(fallback.button_remap.is_empty());
    }

    #[test]
    fn rog_ally_has_no_hardware_quirks_or_remaps() {
        let profiles = bundled();
        let resolved = resolve(&profiles, 0x0b05, 0x1abe, true, None, None).unwrap();
        assert_eq!(resolved.id, "rog-ally");
        assert!(resolved.button_remap.is_empty());
        assert!(resolved.aux_hid.is_none());
        assert!(!resolved.quirks.clear_stuck_ff_effects);
    }

    #[test]
    fn known_handhelds_disable_button_overlay_shortcuts() {
        let profiles = bundled();
        for (vendor, product) in [(0x0db0, 0x1901), (0x17ef, 0x6189), (0x0b05, 0x1abe)] {
            let resolved = resolve(&profiles, vendor, product, true, None, None).unwrap();
            assert!(
                resolved.quirks.disable_button_overlay_shortcuts,
                "{} should suppress button-triggered switcher/QAM",
                resolved.id
            );
        }
    }

    #[test]
    fn external_pads_keep_button_switcher_qam() {
        let profiles = bundled();
        let playstation = resolve(&profiles, 0x054c, 0x0ce6, true, None, None).unwrap();
        assert!(!playstation.quirks.disable_button_overlay_shortcuts);
        assert!(!DeviceProfile::fallback_xbox().quirks.disable_button_overlay_shortcuts);
    }
}
