// Gamepad Shell - Settings: Performance page (GTK widget)
//
// Shows the compositor's own always-on frame-time capture (see
// compositor/frame_timing.h): a capture on/off toggle and a live
// histogram of the current ring buffer, redrawn periodically while this
// page is visible.
//
// Like settings_display_ui.rs, this page's data comes from the compositor
// over the shared control-socket IPC connection, not a D-Bus client of
// its own - main.rs owns the one ipc::spawn() receiver and forwards
// perf-*-prefixed commands here (and to the corner HUD, built the same
// way) explicitly; see settings_display_ui.rs's module doc comment for
// the full reasoning on why that fan-out is needed instead of an
// independent subscription.
//
// Copyright (C) 2026 Canonical Ltd.
// SPDX-License-Identifier: GPL-3.0-or-later

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Duration;

use gio::prelude::*;
use gtk4 as gtk;
use gtk::prelude::*;

use gp_shell::i18n::{fmt, gettext, ngettext, pgettext};
use gp_shell::ipc::IpcHandle;
use gp_shell::tdp_manager::TdpManagerClient;

/// How often the page re-requests a fresh histogram/report while visible -
/// independent of CHANNEL_POLL (which just drains whatever already
/// arrived); this is what actually triggers the compositor to compute and
/// send a new snapshot. A full second is plenty for something a human is
/// glancing at, not a real-time game HUD (see hud.rs for that one, which
/// polls faster).
const REFRESH_INTERVAL: Duration = Duration::from_secs(1);

/// TDP stepper's per-press increment - fine enough to matter (RAPL/
/// ryzenadj both operate in whole-watt-or-finer granularity) without
/// needing an impractical number of presses to cross a typical
/// handheld's ~5-30W range.
const TDP_STEP_WATTS: u32 = 1;

/// Battery charge-limit stepper's per-press increment - matches the
/// granularity adjustor's own UI offers (70/80/85/90/95%), fine enough
/// to reach any of those in one or two presses without needing a
/// separate discrete-choice picker.
const BATTERY_CHARGE_LIMIT_STEP_PERCENT: u8 = 5;

/// Clamp range for the stepper - not gamepadd/src/battery.rs's own
/// range (that module deliberately has none, letting the kernel driver
/// reject out-of-range values - see its own doc comment), just a sane
/// floor/ceiling for this UI control so it cannot be stepped down to a
/// nonsensical single-digit percentage. 100 means "no limit" on every
/// driver this was cross-checked against (adjustor's own "Unset" choice
/// is a UI convenience for the same underlying value, not a separate
/// kernel state).
const BATTERY_CHARGE_LIMIT_MIN_PERCENT: u8 = 50;
const BATTERY_CHARGE_LIMIT_MAX_PERCENT: u8 = 100;

/// Parsed straight out of a "perf-histogram <bucket_width_ms>
/// <count>,<count>,..." IPC line - see compositor/main.cpp's
/// format_histogram().
#[derive(Clone)]
pub struct Histogram {
    pub bucket_width_ms: f64,
    pub counts: Vec<u32>,
}

/// Which corner of the screen the HUD is anchored to - persisted as the
/// `hud-corner` GSetting (see data/com.ubuntu.Gamepad.gschema.xml).
/// Lives here, not in hud.rs, because both this page's corner picker and
/// hud.rs's own window need it, and hud.rs is bin-private - a lib module
/// cannot reach back into it, the same reason Histogram lives here too.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Corner {
    TopLeft,
    TopRight,
    BottomLeft,
    BottomRight,
}

impl Corner {
    pub const ALL: [Corner; 4] = [Corner::TopLeft, Corner::TopRight, Corner::BottomLeft, Corner::BottomRight];

    /// Matches the gschema's <choice> values. Anything unrecognized (a
    /// corrupted dconf value, an older/newer schema) falls back to
    /// top-left, the documented default, rather than failing to build the
    /// HUD at all.
    pub fn from_nick(nick: &str) -> Corner {
        match nick {
            "top-right" => Corner::TopRight,
            "bottom-left" => Corner::BottomLeft,
            "bottom-right" => Corner::BottomRight,
            _ => Corner::TopLeft,
        }
    }

    pub fn nick(self) -> &'static str {
        match self {
            Corner::TopLeft => "top-left",
            Corner::TopRight => "top-right",
            Corner::BottomLeft => "bottom-left",
            Corner::BottomRight => "bottom-right",
        }
    }

    pub fn label(self) -> String {
        match self {
            Corner::TopLeft => gettext("Top Left"),
            Corner::TopRight => gettext("Top Right"),
            Corner::BottomLeft => gettext("Bottom Left"),
            Corner::BottomRight => gettext("Bottom Right"),
        }
    }
}

/// Off hides the HUD entirely. Simple shows FPS only. Detailed adds the
/// frame-time histogram, CPU/GPU load, and battery discharge rate.
/// Persisted as `hud-level` in com.ubuntu.Gamepad schema.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HudLevel {
    Off,
    Simple,
    Detailed,
}

impl HudLevel {
    pub fn from_nick(nick: &str) -> HudLevel {
        match nick {
            "simple" => HudLevel::Simple,
            "detailed" => HudLevel::Detailed,
            _ => HudLevel::Off,
        }
    }

    pub fn nick(self) -> &'static str {
        match self {
            HudLevel::Off => "off",
            HudLevel::Simple => "simple",
            HudLevel::Detailed => "detailed",
        }
    }

    pub fn label(self) -> String {
        match self {
            HudLevel::Off => pgettext("hud level", "Off"),
            HudLevel::Simple => gettext("Simple"),
            HudLevel::Detailed => gettext("Detailed"),
        }
    }

    pub fn next(self) -> HudLevel {
        match self {
            HudLevel::Off => HudLevel::Simple,
            HudLevel::Simple => HudLevel::Detailed,
            HudLevel::Detailed => HudLevel::Off,
        }
    }
}

pub struct PerfPageState {
    ipc: IpcHandle,

    capture_button: gtk::Button,
    hud_level_button: gtk::Button,
    summary_label: gtk::Label,
    histogram_area: gtk::DrawingArea,
    /// One button per Corner::ALL, same order.
    corner_buttons: Vec<gtk::Button>,
    /// The mini on-screen-position preview's marker chip - see
    /// `position_preview_marker()`.
    preview_marker: gtk::Widget,

    tdp: TdpManagerClient,
    tdp_status_label: gtk::Label,
    tdp_level_label: gtk::Label,
    tdp_down_button: gtk::Button,
    tdp_up_button: gtk::Button,

    /// No separate client - battery.rs/platform_profile.rs are exposed
    /// on the same Daemon1 API as TDP/GPU, so `tdp` above already covers
    /// this; kept as a distinct UI section purely because it is a
    /// separate, unrelated piece of hardware state.
    battery_status_label: gtk::Label,
    battery_level_label: gtk::Label,
    battery_down_button: gtk::Button,
    battery_up_button: gtk::Button,

    capture_enabled: Cell<bool>,
    histogram: RefCell<Option<Histogram>>,
    refresh_source: RefCell<Option<glib::SourceId>>,
    /// `None` when com.ubuntu.Gamepad's schema is not installed - the
    /// corner picker still renders (top-left highlighted, matching
    /// Corner::from_nick()'s fallback) but clicking a button is a no-op,
    /// since there is nowhere to persist the choice. Kept alive for the
    /// process lifetime so its "changed::hud-corner" subscription keeps
    /// firing.
    settings: Option<gio::Settings>,
}

/// The fields of a "perf-report" line this UI cares about - shared by the
/// Settings page's own summary text and hud.rs's compact FPS readout, so
/// there is exactly one parser for the wire format between them.
pub struct ReportFields {
    pub count: u64,
    pub mean_ms: f64,
    pub p99_ms: f64,
}

/// Direct parse of "count=N mean_ms=N min_ms=N max_ms=N p99_ms=N
/// p999_ms=N" - the tail of a "perf-report" line after the leading
/// "perf-report " has already been stripped.
pub fn parse_report_fields(rest: &str) -> Option<ReportFields> {
    let mut count = None;
    let mut mean_ms = None;
    let mut p99_ms = None;

    for field in rest.split_whitespace() {
        let (key, value) = field.split_once('=')?;
        match key {
            "count" => count = value.parse::<u64>().ok(),
            "mean_ms" => mean_ms = value.parse::<f64>().ok(),
            "p99_ms" => p99_ms = value.parse::<f64>().ok(),
            _ => {}
        }
    }

    Some(ReportFields { count: count?, mean_ms: mean_ms?, p99_ms: p99_ms? })
}

/// Settings-page-specific wording built on parse_report_fields() above.
/// Returns None on anything unparseable rather than partially updating the
/// label with stale data.
fn parse_report_summary(rest: &str) -> Option<String> {
    let fields = parse_report_fields(rest)?;
    if fields.count == 0 || fields.mean_ms <= 0.0 {
        return Some(gettext("No frames captured yet."));
    }

    let fps_average = format!("{:.1}", 1000.0 / fields.mean_ms);
    let one_percent_low = format!("{:.1}", 1000.0 / fields.p99_ms.max(0.001));
    // TRANSLATORS: {n} is a frame count, {fps_average} and {one_percent_low} are frame rates.
    Some(fmt(
        &ngettext("{n} frame \u{b7} {fps_average} fps average \u{b7} 1% low {one_percent_low} fps", "{n} frames \u{b7} {fps_average} fps average \u{b7} 1% low {one_percent_low} fps", fields.count),
        &[("n", &fields.count), ("fps_average", &fps_average), ("one_percent_low", &one_percent_low)],
    ))
}

/// Parses "<bucket_width_ms> <count>,<count>,..." - the tail of a
/// "perf-histogram" line after "perf-histogram " has been stripped. Public
/// so hud.rs's own compact histogram can share the same parser.
pub fn parse_histogram(rest: &str) -> Option<Histogram> {
    let (width_str, counts_str) = rest.split_once(' ')?;
    let bucket_width_ms = width_str.parse().ok()?;
    let counts = counts_str.split(',').map(str::parse).collect::<Result<Vec<u32>, _>>().ok()?;
    Some(Histogram { bucket_width_ms, counts })
}

/// Direct fan-out target for main.rs's IPC dispatch, mirroring
/// settings_display_ui::handle_ipc_command() - see this module's doc
/// comment for why.
pub fn handle_ipc_command(state: &Rc<PerfPageState>, command: &str) {
    if let Some(rest) = command.strip_prefix("perf-report ") {
        if let Some(summary) = parse_report_summary(rest) {
            state.summary_label.set_text(&summary);
        }
    } else if let Some(rest) = command.strip_prefix("perf-histogram ") {
        if let Some(histogram) = parse_histogram(rest) {
            *state.histogram.borrow_mut() = Some(histogram);
            state.histogram_area.queue_draw();
        }
    } else if let Some(rest) = command.strip_prefix("perf-capture-state ") {
        state.capture_enabled.set(rest.trim() == "on");
        refresh_capture_button(state);
    }
}

fn refresh_capture_button(state: &Rc<PerfPageState>) {
    let enabled = state.capture_enabled.get();
    state.capture_button.set_label(&fmt(
        &gettext("Capture: {state}"),
        &[("state", &if enabled { pgettext("switch state", "On") } else { pgettext("switch state", "Off") })],
    ));
    if enabled {
        state.capture_button.add_css_class("current");
    } else {
        state.capture_button.remove_css_class("current");
    }
}

fn current_corner(state: &Rc<PerfPageState>) -> Corner {
    state
        .settings
        .as_ref()
        .map(|s| Corner::from_nick(&s.string("hud-corner")))
        .unwrap_or(Corner::TopLeft)
}

fn refresh_corner_buttons(state: &Rc<PerfPageState>, selected: Corner) {
    for (corner, button) in Corner::ALL.into_iter().zip(state.corner_buttons.iter()) {
        if corner == selected {
            button.add_css_class("current");
        } else {
            button.remove_css_class("current");
        }
    }
    position_preview_marker(&state.preview_marker, selected);
}

fn refresh_hud_level_button(button: &gtk::Button, level: HudLevel) {
    let label = match level {
        HudLevel::Off => gettext("HUD Level: Off"),
        HudLevel::Simple => gettext("HUD Level: Simple (FPS only)"),
        HudLevel::Detailed => gettext("HUD Level: Detailed (FPS, frame times, CPU/GPU, battery)"),
    };
    button.set_label(&label);
    if level == HudLevel::Off {
        button.remove_css_class("current");
    } else {
        button.add_css_class("current");
    }
}

/// UI_UX_POLISH_PLAN.md §3.2 "Performance & Power Tuning": TDP wattage
/// control, backed by gamepadd's Daemon1 API (see tdp_manager.rs).
/// Called on page map and on every REFRESH_INTERVAL tick while visible,
/// same as request_refresh() - also doubles as the retry point for
/// gamepadd's own startup race (see TdpManagerClient::
/// try_reconnect()'s doc comment), the same way Settings > Bluetooth
/// retries btinputd on every tick.
fn refresh_tdp(state: &Rc<PerfPageState>) {
    state.tdp.try_reconnect();

    match state.tdp.state() {
        Some(tdp) => {
            let vendor = state.tdp.vendor().unwrap_or_else(|| "unknown".to_string());
            state.tdp_status_label.set_text(&fmt(
                &gettext("{vendor} \u{b7} {min}\u{2013}{max}W range"),
                &[("vendor", &vendor), ("min", &tdp.min_watts), ("max", &tdp.max_watts)],
            ));
            state.tdp_status_label.set_visible(true);
            state.tdp_level_label.set_text(&fmt(&gettext("{watts}W"), &[("watts", &tdp.watts)]));
            state.tdp_down_button.set_sensitive(tdp.watts > tdp.min_watts);
            state.tdp_up_button.set_sensitive(tdp.watts < tdp.max_watts);
        }
        None => {
            state.tdp_status_label.set_text(&gettext("TDP control is not available on this hardware."));
            state.tdp_status_label.set_visible(true);
            state.tdp_level_label.set_text("\u{2014}");
            state.tdp_down_button.set_sensitive(false);
            state.tdp_up_button.set_sensitive(false);
        }
    }
}

fn adjust_tdp(state: &Rc<PerfPageState>, delta: i32) {
    let Some(tdp) = state.tdp.state() else { return };
    let requested = (tdp.watts as i32 + delta).clamp(tdp.min_watts as i32, tdp.max_watts as i32) as u32;
    state.tdp.set_watts(requested);
    // Optimistic - reflects the just-sent request immediately rather than
    // waiting a full REFRESH_INTERVAL tick, the same "assume it landed,
    // let the next poll correct it if not" tradeoff request_refresh()'s
    // own perf-report/perf-histogram round trip already makes.
    state.tdp_level_label.set_text(&fmt(&gettext("{watts}W"), &[("watts", &requested)]));
    state.tdp_down_button.set_sensitive(requested > tdp.min_watts);
    state.tdp_up_button.set_sensitive(requested < tdp.max_watts);
}

/// Same shape as `refresh_tdp()` - see this page's own module doc
/// comment on why gamepadd reports itself unavailable rather than the
/// shell hiding the section outright.
fn refresh_battery(state: &Rc<PerfPageState>) {
    match state.tdp.battery_charge_limit_percent() {
        Some(percent) => {
            state.battery_status_label.set_text(&fmt(
                &gettext("{min}\u{2013}{max}% range \u{b7} 100% disables the limit"),
                &[("min", &BATTERY_CHARGE_LIMIT_MIN_PERCENT), ("max", &BATTERY_CHARGE_LIMIT_MAX_PERCENT)],
            ));
            state.battery_status_label.set_visible(true);
            state.battery_level_label.set_text(&fmt(&gettext("{percent}%"), &[("percent", &percent)]));
            state.battery_down_button.set_sensitive(percent > BATTERY_CHARGE_LIMIT_MIN_PERCENT);
            state.battery_up_button.set_sensitive(percent < BATTERY_CHARGE_LIMIT_MAX_PERCENT);
        }
        None => {
            state.battery_status_label.set_text(&gettext("Battery charge-limit control is not available on this hardware."));
            state.battery_status_label.set_visible(true);
            state.battery_level_label.set_text("\u{2014}");
            state.battery_down_button.set_sensitive(false);
            state.battery_up_button.set_sensitive(false);
        }
    }
}

fn adjust_battery_charge_limit(state: &Rc<PerfPageState>, delta: i32) {
    let Some(current) = state.tdp.battery_charge_limit_percent() else { return };
    let requested =
        (current as i32 + delta).clamp(BATTERY_CHARGE_LIMIT_MIN_PERCENT as i32, BATTERY_CHARGE_LIMIT_MAX_PERCENT as i32) as u8;
    state.tdp.set_battery_charge_limit_percent(requested);
    // Optimistic, same tradeoff adjust_tdp() makes.
    state.battery_level_label.set_text(&fmt(&gettext("{percent}%"), &[("percent", &requested)]));
    state.battery_down_button.set_sensitive(requested > BATTERY_CHARGE_LIMIT_MIN_PERCENT);
    state.battery_up_button.set_sensitive(requested < BATTERY_CHARGE_LIMIT_MAX_PERCENT);
}

fn build_step_button(icon_name: &str, tooltip: &str) -> gtk::Button {
    let button = gtk::Button::from_icon_name(icon_name);
    button.add_css_class("volume-step-button");
    button.set_tooltip_text(Some(tooltip));
    if let Some(image) = button.child().and_downcast::<gtk::Image>() {
        image.set_pixel_size(28);
    }
    button
}

/// UI_UX_POLISH_PLAN.md §2 "Performance Tab": the four corner-tile labels
/// name a screen position but give no spatial feedback for it - moves
/// `marker` (an overlay child of the mini "screen" preview built in
/// `build_performance_settings_page()`) to the matching corner of that
/// preview by setting its halign/valign, the same way GtkOverlay expects
/// a floating child to be positioned.
fn position_preview_marker(marker: &gtk::Widget, corner: Corner) {
    let (halign, valign) = match corner {
        Corner::TopLeft => (gtk::Align::Start, gtk::Align::Start),
        Corner::TopRight => (gtk::Align::End, gtk::Align::Start),
        Corner::BottomLeft => (gtk::Align::Start, gtk::Align::End),
        Corner::BottomRight => (gtk::Align::End, gtk::Align::End),
    };
    marker.set_halign(halign);
    marker.set_valign(valign);
}

fn request_refresh(state: &Rc<PerfPageState>) {
    state.ipc.send("perf-report");
    state.ipc.send("perf-histogram");
}

/// Bars scaled to the tallest bucket currently in view, not a fixed
/// height - a histogram concentrated in one or two buckets (the common
/// case: a steady frame rate) should read as one or two tall bars next to
/// a flat baseline, not be squashed by a scale sized for a stutter that
/// may never come up in the current window.
///
/// `gap` is the pixel spacing between bars - callers with less width to
/// work with than this page's own 600px panel (see hud.rs's compact
/// version) should pass something smaller than the default 50-bucket
/// layout implicitly assumes, or the gaps alone can eat most of the
/// available width.
pub fn draw_histogram(ctx: &gtk::cairo::Context, width: i32, height: i32, histogram: &Histogram, gap: f64) {
    let width = width as f64;
    let height = height as f64;

    ctx.set_source_rgba(0.0, 0.0, 0.0, 0.0);
    let _ = ctx.paint();

    let Some(&max_count) = histogram.counts.iter().max() else { return };
    if max_count == 0 {
        return;
    }

    let bucket_count = histogram.counts.len();
    if bucket_count == 0 {
        return;
    }

    let bar_width = (width - gap * (bucket_count as f64 - 1.0)) / bucket_count as f64;

    for (i, &count) in histogram.counts.iter().enumerate() {
        if count == 0 {
            continue;
        }
        let bar_height = (count as f64 / max_count as f64) * height;
        let x = i as f64 * (bar_width + gap);
        let y = height - bar_height;

        // The last bucket is the overflow catch-all (see
        // compute_histogram()'s doc comment) - a different, warmer color
        // marks it as "everything past the edge", not just another bucket.
        if i + 1 == bucket_count {
            ctx.set_source_rgba(0.85, 0.45, 0.25, 0.95);
        } else {
            ctx.set_source_rgba(0.35, 0.62, 0.60, 0.95);
        }
        ctx.rectangle(x, y, bar_width.max(1.0), bar_height.max(1.0));
        let _ = ctx.fill();
    }
}

pub fn build_performance_settings_page(ipc: IpcHandle) -> (gtk::Widget, Rc<PerfPageState>) {
    let content = gtk::Box::new(gtk::Orientation::Vertical, 14);

    let capture_button = gtk::Button::with_label(&gettext("Capture: On"));
    capture_button.add_css_class("settings-option-row");
    capture_button.add_css_class("current");
    content.append(&capture_button);

    let summary_label = gtk::Label::new(Some(&gettext("Waiting for the compositor\u{2026}")));
    summary_label.add_css_class("settings-status-label");
    summary_label.set_halign(gtk::Align::Start);
    content.append(&summary_label);

    let axis_label = gtk::Label::new(Some(&gettext(
        "Frame-time distribution over the last ~60 seconds, 1ms buckets (rightmost bar: 49ms or slower)",
    )));
    axis_label.add_css_class("settings-option-description");
    axis_label.set_halign(gtk::Align::Start);
    content.append(&axis_label);

    let histogram_area = gtk::DrawingArea::new();
    histogram_area.set_content_width(600);
    histogram_area.set_content_height(220);
    histogram_area.set_hexpand(true);
    histogram_area.add_css_class("performance-histogram");
    content.append(&histogram_area);

    let hud_title = gtk::Label::new(Some(&gettext("Performance HUD")));
    hud_title.add_css_class("settings-section-title");
    hud_title.set_halign(gtk::Align::Start);
    content.append(&hud_title);

    let hud_level_button = gtk::Button::with_label(&gettext("HUD Level: Off"));
    hud_level_button.add_css_class("settings-option-row");
    content.append(&hud_level_button);

    let corner_title = gtk::Label::new(Some(&gettext("HUD Position")));
    corner_title.add_css_class("settings-section-title");
    corner_title.set_halign(gtk::Align::Start);
    content.append(&corner_title);

    let corner_row = gtk::Box::new(gtk::Orientation::Horizontal, 14);
    let mut corner_buttons = Vec::new();
    for corner in Corner::ALL {
        // Same "settings-choice-tile" shape as settings_display_ui.rs's
        // layout picker - both are small fixed-choice pickers (4 corners,
        // a handful of curated layouts), not an open-ended list, so both
        // get the launcher-style tile treatment rather than a plain row.
        // The checkmark image is always present but transparent
        // (button.settings-choice-tile image in style.css) and only the
        // "current" class reveals it - a plain label + "current" alone has
        // no visible effect, since the CSS has no border/background rule
        // for that class on this widget type.
        let button = gtk::Button::new();
        let tile = gtk::Box::new(gtk::Orientation::Vertical, 6);
        let header = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        let label_text = corner.label();
        let label = gtk::Label::new(Some(&label_text));
        label.set_hexpand(true);
        label.set_halign(gtk::Align::Start);
        header.append(&label);
        header.append(&gtk::Image::from_icon_name("object-select-symbolic"));
        tile.append(&header);
        button.set_child(Some(&tile));
        button.add_css_class("settings-choice-tile");
        button.set_hexpand(true);
        corner_row.append(&button);
        corner_buttons.push(button);
    }
    content.append(&corner_row);

    // Mini "screen" preview - a fixed-size rectangle standing in for the
    // display, with a small chip showing exactly where the HUD will sit.
    // A plain GtkOverlay rather than a DrawingArea: the marker only ever
    // needs to sit in one of 4 corners (position_preview_marker() moves
    // it via halign/valign), so real widgets are simpler than hand-drawn
    // cairo here, unlike the frame-time histogram above.
    let preview_screen = gtk::Box::new(gtk::Orientation::Vertical, 0);
    preview_screen.add_css_class("hud-preview-screen");
    let preview_overlay = gtk::Overlay::new();
    preview_overlay.set_child(Some(&preview_screen));
    preview_overlay.set_halign(gtk::Align::Start);

    let preview_marker = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    preview_marker.add_css_class("hud-preview-marker");
    preview_marker.set_margin_top(8);
    preview_marker.set_margin_bottom(8);
    preview_marker.set_margin_start(8);
    preview_marker.set_margin_end(8);
    preview_overlay.add_overlay(&preview_marker);
    let preview_marker: gtk::Widget = preview_marker.into();

    content.append(&preview_overlay);

    // UI_UX_POLISH_PLAN.md §3.2 "Performance & Power Tuning": TDP
    // wattage control. gamepadd reports itself unavailable rather
    // than the shell hiding this section outright - a status label
    // instead explains why the stepper is greyed out (no RAPL zone /
    // ryzenadj on this hardware, or the daemon is not reachable yet),
    // the same "show, don't hide, an unavailable control" idiom
    // Settings > Bluetooth already uses.
    let tdp_title = gtk::Label::new(Some(&gettext("TDP Limit")));
    tdp_title.add_css_class("settings-section-title");
    tdp_title.set_halign(gtk::Align::Start);
    content.append(&tdp_title);

    let tdp_status_label = gtk::Label::new(Some(""));
    tdp_status_label.add_css_class("settings-option-description");
    tdp_status_label.set_halign(gtk::Align::Start);
    content.append(&tdp_status_label);

    let tdp_row = gtk::Box::new(gtk::Orientation::Horizontal, 10);
    let tdp_down_tooltip = gettext("TDP Down");
    let tdp_down_button = build_step_button("value-decrease-symbolic", &tdp_down_tooltip);
    let tdp_level_label = gtk::Label::new(Some(""));
    tdp_level_label.add_css_class("volume-popover-level");
    tdp_level_label.set_hexpand(true);
    tdp_level_label.set_halign(gtk::Align::Center);
    let tdp_up_tooltip = gettext("TDP Up");
    let tdp_up_button = build_step_button("value-increase-symbolic", &tdp_up_tooltip);
    tdp_row.append(&tdp_down_button);
    tdp_row.append(&tdp_level_label);
    tdp_row.append(&tdp_up_button);
    content.append(&tdp_row);

    // Battery charge limit - same "gamepadd reports itself unavailable,
    // status label explains why" idiom as TDP just above.
    let battery_title = gtk::Label::new(Some(&gettext("Battery Charge Limit")));
    battery_title.add_css_class("settings-section-title");
    battery_title.set_halign(gtk::Align::Start);
    content.append(&battery_title);

    let battery_status_label = gtk::Label::new(Some(""));
    battery_status_label.add_css_class("settings-option-description");
    battery_status_label.set_halign(gtk::Align::Start);
    content.append(&battery_status_label);

    let battery_row = gtk::Box::new(gtk::Orientation::Horizontal, 10);
    let battery_down_tooltip = gettext("Charge Limit Down");
    let battery_down_button = build_step_button("value-decrease-symbolic", &battery_down_tooltip);
    let battery_level_label = gtk::Label::new(Some(""));
    battery_level_label.add_css_class("volume-popover-level");
    battery_level_label.set_hexpand(true);
    battery_level_label.set_halign(gtk::Align::Center);
    let battery_up_tooltip = gettext("Charge Limit Up");
    let battery_up_button = build_step_button("value-increase-symbolic", &battery_up_tooltip);
    battery_row.append(&battery_down_button);
    battery_row.append(&battery_level_label);
    battery_row.append(&battery_up_button);
    content.append(&battery_row);

    let root = gtk::Box::new(gtk::Orientation::Vertical, 0);
    root.add_css_class("performance-page");

    let scroller = gtk::ScrolledWindow::new();
    scroller.set_policy(gtk::PolicyType::Never, gtk::PolicyType::Automatic);
    scroller.set_child(Some(&content));
    scroller.set_vexpand(true);
    // Without a fixed-height histogram/preview/TDP/battery stack, a higher
    // compositor display scale (see settings_display.rs) shrinks the
    // logical space this page has to fit in - see settings_time_ui.rs's
    // identical fix for why set_min_content_height(0) is what lets this
    // scroller actually give ground instead of refusing to shrink below
    // its child's natural size.
    scroller.set_min_content_height(0);
    root.append(&scroller);

    let settings = crate::gamepad_settings::settings();

    let state = Rc::new(PerfPageState {
        ipc,
        capture_button,
        hud_level_button,
        summary_label,
        histogram_area,
        corner_buttons,
        preview_marker,
        tdp: TdpManagerClient::new(),
        tdp_status_label,
        tdp_level_label,
        tdp_down_button,
        tdp_up_button,
        battery_status_label,
        battery_level_label,
        battery_down_button,
        battery_up_button,
        capture_enabled: Cell::new(true),
        histogram: RefCell::new(None),
        refresh_source: RefCell::new(None),
        settings,
    });

    let initial_level = state
        .settings
        .as_ref()
        .map(|s| HudLevel::from_nick(&s.string("hud-level")))
        .unwrap_or(HudLevel::Off);
    refresh_hud_level_button(&state.hud_level_button, initial_level);

    {
        let button = state.hud_level_button.clone();
        let perf_settings = state.settings.clone();
        state.hud_level_button.connect_clicked(move |_| {
            if let Some(settings) = &perf_settings {
                let current = HudLevel::from_nick(&settings.string("hud-level"));
                let next = current.next();
                crate::gamepad_settings::logged(settings.set_string("hud-level", next.nick()));
                refresh_hud_level_button(&button, next);
            }
        });
    }

    if let Some(settings) = &state.settings {
        let button = state.hud_level_button.clone();
        settings.connect_changed(Some("hud-level"), move |settings, _key| {
            let level = HudLevel::from_nick(&settings.string("hud-level"));
            refresh_hud_level_button(&button, level);
        });
    }

    refresh_corner_buttons(&state, current_corner(&state));

    for (corner, button) in Corner::ALL.into_iter().zip(state.corner_buttons.iter()) {
        let state = state.clone();
        button.connect_clicked(move |_| {
            if let Some(settings) = &state.settings {
                crate::gamepad_settings::logged(settings.set_string("hud-corner", corner.nick()));
            }
        });
    }

    if let Some(settings) = &state.settings {
        let corner_state = state.clone();
        settings.connect_changed(Some("hud-corner"), move |_settings, _key| {
            refresh_corner_buttons(&corner_state, current_corner(&corner_state));
        });
    }

    {
        let draw_state = state.clone();
        state.histogram_area.set_draw_func(move |_area, ctx, width, height| {
            if let Some(histogram) = draw_state.histogram.borrow().as_ref() {
                draw_histogram(ctx, width, height, histogram, 1.5);
            }
        });
    }

    {
        let capture_button = state.capture_button.clone();
        let state = state.clone();
        capture_button.connect_clicked(move |_| {
            let next = !state.capture_enabled.get();
            state.ipc.send(if next { "perf-capture on" } else { "perf-capture off" });
        });
    }

    {
        let tdp_down_button = state.tdp_down_button.clone();
        let state = state.clone();
        tdp_down_button.connect_clicked(move |_| adjust_tdp(&state, -(TDP_STEP_WATTS as i32)));
    }
    {
        let tdp_up_button = state.tdp_up_button.clone();
        let state = state.clone();
        tdp_up_button.connect_clicked(move |_| adjust_tdp(&state, TDP_STEP_WATTS as i32));
    }
    {
        let battery_down_button = state.battery_down_button.clone();
        let state = state.clone();
        battery_down_button.connect_clicked(move |_| adjust_battery_charge_limit(&state, -(BATTERY_CHARGE_LIMIT_STEP_PERCENT as i32)));
    }
    {
        let battery_up_button = state.battery_up_button.clone();
        let state = state.clone();
        battery_up_button.connect_clicked(move |_| adjust_battery_charge_limit(&state, BATTERY_CHARGE_LIMIT_STEP_PERCENT as i32));
    }

    // Re-query on every map (opening the page, or coming back to it),
    // matching the Display/Network/Bluetooth pages' own re-query-on-map,
    // and start a repeating refresh while it stays visible - stopped on
    // unmap so this page does not keep asking the compositor for data
    // nobody is looking at.
    {
        let state = state.clone();
        root.connect_map(move |_| {
            state.ipc.send("perf-capture-status");
            request_refresh(&state);
            refresh_tdp(&state);
            refresh_battery(&state);

            let timer_state = state.clone();
            let source = glib::source::timeout_add_local(REFRESH_INTERVAL, move || {
                request_refresh(&timer_state);
                refresh_tdp(&timer_state);
                refresh_battery(&timer_state);
                glib::ControlFlow::Continue
            });
            *state.refresh_source.borrow_mut() = Some(source);
        });
    }
    {
        let state = state.clone();
        root.connect_unmap(move |_| {
            if let Some(source) = state.refresh_source.borrow_mut().take() {
                source.remove();
            }
        });
    }

    (root.into(), state)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hud_level_cycles_off_simple_detailed_off() {
        assert_eq!(HudLevel::Off.next(), HudLevel::Simple);
        assert_eq!(HudLevel::Simple.next(), HudLevel::Detailed);
        assert_eq!(HudLevel::Detailed.next(), HudLevel::Off);
    }

    #[test]
    fn hud_level_nick_round_trips() {
        for level in [HudLevel::Off, HudLevel::Simple, HudLevel::Detailed] {
            assert_eq!(HudLevel::from_nick(level.nick()), level);
        }
    }

    #[test]
    fn hud_level_unrecognized_nick_falls_back_to_off() {
        assert_eq!(HudLevel::from_nick("bogus"), HudLevel::Off);
    }

    #[test]
    fn corner_nick_round_trips() {
        for corner in Corner::ALL {
            assert_eq!(Corner::from_nick(corner.nick()), corner);
        }
    }

    #[test]
    fn corner_unrecognized_nick_falls_back_to_top_left() {
        assert_eq!(Corner::from_nick("bogus"), Corner::TopLeft);
    }
}
