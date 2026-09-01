// Gamepad Shell - handheld PC detection
//
// Reads DMI sysfs files to detect whether the current machine is one of
// the supported handheld gaming PCs.  Used alongside evdev vendor/product
// matching in gamepad.rs: a USB/Bluetooth controller plugged into a ROG
// Ally is still just an Xbox-layout pad, but the Ally's *built-in*
// controller should show the "Armory" guide-button glyph, which is what
// the physical key on the device is labelled.
//
// Copyright (C) 2026 Canonical Ltd.
// SPDX-License-Identifier: GPL-3.0-or-later

/// Which supported handheld gaming PC this shell is running on, if any.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HandheldKind {
    /// MSI Claw series (MSI, "Claw …")
    MsiClaw,
    /// Lenovo Legion Go S (LENOVO, "83N6…" / "83E1…" or similar)
    LegionGoS,
    /// ASUS ROG Ally / Ally X (ASUSTeK COMPUTER INC., "RC71L…" / "RC72L…")
    RogAlly,
    /// Not a recognised handheld, or DMI data is unavailable.
    Unknown,
}

fn read_dmi(leaf: &str) -> Option<String> {
    std::fs::read_to_string(format!("/sys/class/dmi/id/{leaf}"))
        .ok()
        .map(|s| s.trim().to_string())
}

/// Reads `/sys/class/dmi/id/sys_vendor` and
/// `/sys/class/dmi/id/product_name` to detect the handheld model.
/// Returns [`HandheldKind::Unknown`] when the files are absent (e.g. on a
/// VM, or in unit tests that have not stubbed them) or when neither entry
/// matches a known handheld.
pub fn detect_handheld() -> HandheldKind {
    detect_from_strings(read_dmi("sys_vendor").as_deref(), read_dmi("product_name").as_deref())
}

/// Pure-logic half of [`detect_handheld`], testable without sysfs.
pub fn detect_from_strings(vendor: Option<&str>, product: Option<&str>) -> HandheldKind {
    let vendor = vendor.unwrap_or("").to_ascii_lowercase();
    let product = product.unwrap_or("").to_ascii_lowercase();

    // MSI Claw — vendor "Micro-Star International Co., Ltd." or "MSI",
    // product starts with "Claw".
    if (vendor.contains("micro-star") || vendor.contains("msi"))
        && product.starts_with("claw")
    {
        return HandheldKind::MsiClaw;
    }

    // Lenovo Legion Go S — vendor "LENOVO", product starts with "83N6"
    // (Legion Go S) or "83E1" (Legion Go, which shares the same layout).
    if vendor.contains("lenovo") && (product.starts_with("83n6") || product.starts_with("83e1")) {
        return HandheldKind::LegionGoS;
    }

    // ASUS ROG Ally / Ally X — vendor "ASUSTeK COMPUTER INC.", product
    // starts with "RC71L" (Ally) or "RC72L" (Ally X).
    if (vendor.contains("asustek") || vendor.contains("asus"))
        && (product.starts_with("rc71l") || product.starts_with("rc72l"))
    {
        return HandheldKind::RogAlly;
    }

    HandheldKind::Unknown
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn msi_claw_detected_full_vendor_name() {
        assert_eq!(
            detect_from_strings(
                Some("Micro-Star International Co., Ltd."),
                Some("Claw A1M")
            ),
            HandheldKind::MsiClaw
        );
    }

    #[test]
    fn msi_claw_detected_short_vendor_name() {
        assert_eq!(
            detect_from_strings(Some("MSI"), Some("Claw 8 AI+")),
            HandheldKind::MsiClaw
        );
    }

    #[test]
    fn legion_go_s_detected() {
        assert_eq!(
            detect_from_strings(Some("LENOVO"), Some("83N6 Legion Go S")),
            HandheldKind::LegionGoS
        );
    }

    #[test]
    fn legion_go_detected_via_83e1() {
        assert_eq!(
            detect_from_strings(Some("LENOVO"), Some("83E1 Legion Go")),
            HandheldKind::LegionGoS
        );
    }

    #[test]
    fn rog_ally_detected() {
        assert_eq!(
            detect_from_strings(Some("ASUSTeK COMPUTER INC."), Some("RC71L")),
            HandheldKind::RogAlly
        );
    }

    #[test]
    fn rog_ally_x_detected() {
        assert_eq!(
            detect_from_strings(Some("ASUSTeK COMPUTER INC."), Some("RC72LA")),
            HandheldKind::RogAlly
        );
    }

    #[test]
    fn desktop_pc_is_unknown() {
        assert_eq!(
            detect_from_strings(Some("Dell Inc."), Some("OptiPlex 7090")),
            HandheldKind::Unknown
        );
    }

    #[test]
    fn missing_dmi_is_unknown() {
        assert_eq!(detect_from_strings(None, None), HandheldKind::Unknown);
    }

    #[test]
    fn vendor_match_without_product_match_is_unknown() {
        assert_eq!(
            detect_from_strings(Some("LENOVO"), Some("ThinkPad X1 Carbon")),
            HandheldKind::Unknown
        );
    }
}
