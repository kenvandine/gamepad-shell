// Gamepad Shell - Settings: About page (GTK widget)
//
// A launcher-style tile grid: three live usage tiles (CPU/GPU/RAM) with a
// scrolling sparkline each, redrawn on a 1s timer while the page is
// visible (started/stopped on map/unmap, same pattern as
// settings_perf_ui.rs's histogram refresh - see that module's doc
// comment for why polling stops off-screen), followed by a grid of
// static device/OS tiles plus two live Wi-Fi/Ethernet tiles backed by
// gp_shell::network_manager (its own NetworkManagerClient, running for
// the page's whole lifetime rather than map/unmap-gated - see
// refresh_network()'s call site for why). None of this page's widgets
// are focusable, matching the old read-only row list it replaces - which
// means settings_ui.rs's usual "move focus with the d-pad" routing has
// nothing to land on here, so it falls back to driving this page's own
// `ScrolledWindow` vadjustment (returned alongside the widget) by hand
// on Up/Down instead.
//
// Copyright (C) 2026 Canonical Ltd.
// SPDX-License-Identifier: GPL-3.0-or-later

use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::rc::Rc;
use std::time::Duration;

use gtk4 as gtk;
use gtk::prelude::*;

use gp_shell::i18n::{fmt, gettext};
use gp_shell::network_manager::{DeviceState, NetworkManagerClient, NetworkSnapshot};
use gp_shell::system_info;
use gp_shell::CHANNEL_POLL;

/// The snap's version (`git describe`, set by snapd as $SNAP_VERSION),
/// falling back to the crate version outside a snap.
fn shell_version() -> String {
    std::env::var("SNAP_VERSION").ok().filter(|v| !v.is_empty()).unwrap_or_else(|| env!("CARGO_PKG_VERSION").to_string())
}

/// Matches settings_perf_ui.rs's REFRESH_INTERVAL - a full second is
/// plenty for a glanceable usage gauge, not a real-time profiler.
const REFRESH_INTERVAL: Duration = Duration::from_secs(1);

/// Samples kept per chart - 40s of history at REFRESH_INTERVAL, wide
/// enough to show a trend without the sparkline going stale-looking flat
/// on a card this small.
const HISTORY_LEN: usize = 40;

const CPU_COLOR: (f64, f64, f64) = (0.914, 0.329, 0.125); // @ubuntu_orange
const GPU_COLOR: (f64, f64, f64) = (0.35, 0.62, 0.60); // matches the perf histogram's teal
const RAM_COLOR: (f64, f64, f64) = (0.56, 0.47, 0.85);

/// One live usage tile's widgets plus the sample history its chart draws
/// from. `history` is its own `Rc` (rather than living on the page-level
/// state) purely so `build_live_tile` can hand a clone straight to the
/// `DrawingArea`'s draw closure before the page state - which owns
/// several of these - exists yet.
struct LiveTile {
    chart: gtk::DrawingArea,
    percent_label: gtk::Label,
    subtitle_label: gtk::Label,
    history: Rc<RefCell<VecDeque<f64>>>,
}

/// Appends a new reading (or none, e.g. no amdgpu sysfs counter on this
/// GPU) and redraws. Percentages are shown rounded to whole numbers - a
/// glanceable gauge, not a precise instrument.
fn push_sample(tile: &LiveTile, value: Option<f64>) {
    match value {
        Some(percent) => {
            let mut history = tile.history.borrow_mut();
            if history.len() == HISTORY_LEN {
                history.pop_front();
            }
            history.push_back(percent);
            let percent = format!("{percent:.0}");
            tile.percent_label.set_text(&fmt(&gettext("{percent}%"), &[("percent", &percent)]));
        }
        None => tile.percent_label.set_text(&gettext("N/A")),
    }
    tile.chart.queue_draw();
}

/// Filled sparkline of the last [`HISTORY_LEN`] samples, oldest-to-newest
/// left-to-right - new samples arrive at the right edge and the line
/// grows outward until it reaches full width, rather than jumping
/// straight to a full-width chart on the first sample.
fn draw_usage_chart(ctx: &gtk::cairo::Context, width: i32, height: i32, history: &VecDeque<f64>, color: (f64, f64, f64)) {
    let width = width as f64;
    let height = height as f64;

    ctx.set_source_rgba(0.0, 0.0, 0.0, 0.0);
    let _ = ctx.paint();

    if history.len() < 2 {
        return;
    }

    let step = width / (HISTORY_LEN - 1) as f64;
    let offset = (HISTORY_LEN - history.len()) as f64 * step;
    let points: Vec<(f64, f64)> = history
        .iter()
        .enumerate()
        .map(|(index, &value)| (offset + index as f64 * step, height - (value / 100.0).clamp(0.0, 1.0) * height))
        .collect();
    let (first_x, first_y) = points[0];
    let (last_x, _) = points[points.len() - 1];

    let (r, g, b) = color;

    ctx.set_source_rgba(r, g, b, 0.22);
    ctx.move_to(first_x, height);
    ctx.line_to(first_x, first_y);
    for &(x, y) in &points[1..] {
        ctx.line_to(x, y);
    }
    ctx.line_to(last_x, height);
    ctx.close_path();
    let _ = ctx.fill();

    ctx.set_source_rgba(r, g, b, 0.95);
    ctx.set_line_width(2.0);
    ctx.move_to(first_x, first_y);
    for &(x, y) in &points[1..] {
        ctx.line_to(x, y);
    }
    let _ = ctx.stroke();
}

fn build_live_tile(title: &str, subtitle: &str, color: (f64, f64, f64)) -> (gtk::Widget, LiveTile) {
    let tile = gtk::Box::new(gtk::Orientation::Vertical, 10);
    tile.add_css_class("about-live-tile");

    let header = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    let title_label = gtk::Label::new(Some(title));
    title_label.add_css_class("about-live-title");
    title_label.set_halign(gtk::Align::Start);
    title_label.set_hexpand(true);

    let percent_label = gtk::Label::new(Some("--"));
    percent_label.add_css_class("about-live-percent");
    percent_label.set_halign(gtk::Align::End);

    header.append(&title_label);
    header.append(&percent_label);
    tile.append(&header);

    let chart = gtk::DrawingArea::new();
    chart.set_content_width(160);
    chart.set_content_height(56);
    chart.set_hexpand(true);
    chart.add_css_class("about-usage-chart");
    tile.append(&chart);

    let subtitle_label = gtk::Label::new(Some(subtitle));
    subtitle_label.add_css_class("about-live-subtitle");
    subtitle_label.set_halign(gtk::Align::Start);
    subtitle_label.set_ellipsize(gtk::pango::EllipsizeMode::End);
    tile.append(&subtitle_label);

    let history = Rc::new(RefCell::new(VecDeque::with_capacity(HISTORY_LEN)));

    {
        let history = history.clone();
        chart.set_draw_func(move |_area, ctx, width, height| {
            draw_usage_chart(ctx, width, height, &history.borrow(), color);
        });
    }

    (tile.into(), LiveTile { chart, percent_label, subtitle_label, history })
}

/// Returns the value `Label` alongside the tile widget so callers that
/// need to update it live (network state) can - callers that don't
/// (static device/OS info) just ignore it.
fn build_info_tile(label_text: &str, value_text: &str) -> (gtk::Widget, gtk::Label) {
    let tile = gtk::Box::new(gtk::Orientation::Vertical, 6);
    tile.add_css_class("about-tile");

    let label = gtk::Label::new(Some(label_text));
    label.add_css_class("about-tile-label");
    label.set_halign(gtk::Align::Start);

    let value = gtk::Label::new(Some(value_text));
    value.add_css_class("about-tile-value");
    value.set_halign(gtk::Align::Start);
    value.set_wrap(true);
    value.set_lines(2);
    value.set_ellipsize(gtk::pango::EllipsizeMode::End);

    tile.append(&label);
    tile.append(&value);

    (tile.into(), value)
}

/// "SSID/Connected" on its own line when there's no address yet
/// (connecting, or NetworkManager hasn't populated Ip4Config), otherwise
/// paired with it on a second line - matches `build_info_tile`'s two-line
/// value label.
fn network_value_text(headline: &str, ip: Option<&str>) -> String {
    match ip {
        Some(ip) => format!("{headline}\n{ip}"),
        None => headline.to_string(),
    }
}

fn wifi_status_text(snapshot: &NetworkSnapshot) -> String {
    if !snapshot.wifi_available {
        return gettext("No Wi-Fi adapter");
    }
    match snapshot.wifi_state {
        Some(DeviceState::Activated) => {
            let headline = snapshot.wifi_ssid.clone().unwrap_or_else(|| gettext("Connected"));
            network_value_text(&headline, snapshot.wifi_ip.as_deref())
        }
        Some(DeviceState::Connecting) => gettext("Connecting\u{2026}"),
        _ => gettext("Not connected"),
    }
}

fn ethernet_status_text(snapshot: &NetworkSnapshot) -> String {
    if !snapshot.ethernet_available {
        return gettext("No wired adapter");
    }
    match snapshot.ethernet_state {
        Some(DeviceState::Activated) => network_value_text(&gettext("Connected"), snapshot.ethernet_ip.as_deref()),
        Some(DeviceState::Connecting) => gettext("Connecting\u{2026}"),
        _ => gettext("Cable unplugged"),
    }
}

struct AboutPageState {
    cpu: LiveTile,
    gpu: LiveTile,
    ram: LiveTile,
    /// `None` right after (re)mapping, so the first tick post-map never
    /// computes a delta across however long the page was last hidden -
    /// see connect_unmap below.
    prev_cpu_ticks: Cell<Option<system_info::CpuTicks>>,
    refresh_source: RefCell<Option<glib::SourceId>>,
    nm: RefCell<NetworkManagerClient>,
    wifi_value: gtk::Label,
    ethernet_value: gtk::Label,
}

fn refresh_network(state: &Rc<AboutPageState>) {
    let snapshot = state.nm.borrow_mut().refresh();
    state.wifi_value.set_text(&wifi_status_text(&snapshot));
    state.ethernet_value.set_text(&ethernet_status_text(&snapshot));
}

fn refresh(state: &Rc<AboutPageState>) {
    let current_ticks = system_info::cpu_ticks_snapshot();
    let cpu_percent = match (state.prev_cpu_ticks.get(), current_ticks) {
        (Some(previous), Some(current)) => Some(system_info::cpu_usage_percent(previous, current)),
        _ => None,
    };
    state.prev_cpu_ticks.set(current_ticks);
    push_sample(&state.cpu, cpu_percent);

    match system_info::memory_usage() {
        Some(memory) => {
            push_sample(&state.ram, Some(memory.percent));
            state.ram.subtitle_label.set_text(&memory.summary);
        }
        None => push_sample(&state.ram, None),
    }

    push_sample(&state.gpu, system_info::gpu_usage_percent());

    // Ethernet's carrier/IP are read straight from the kernel (see
    // ethernet_link_state()'s doc comment) rather than from
    // NetworkManager, which never signals a "PropertiesChanged" for
    // them on this platform - piggybacking on this page's existing 1s
    // tick, rather than only the NM-signal-driven drain below, is what
    // notices a cable being plugged in while the page is actually open.
    refresh_network(state);
}

/// Returns the page widget alongside its own `ScrolledWindow` - see the
/// module doc comment for why settings_ui.rs needs direct access to it
/// (both as an explicit focus target and, via its `vadjustment()`, to
/// drive Up/Down scrolling by hand).
pub fn build_about_settings_page() -> (gtk::Widget, gtk::ScrolledWindow) {
    let page = gtk::Box::new(gtk::Orientation::Vertical, 24);
    page.add_css_class("about-page");

    let live_row = gtk::Box::new(gtk::Orientation::Horizontal, 18);
    live_row.set_homogeneous(true);
    live_row.add_css_class("about-live-row");

    let (cpu_widget, cpu_tile) = build_live_tile(&gettext("CPU"), &system_info::cpu_model(), CPU_COLOR);
    let (gpu_widget, gpu_tile) = build_live_tile(&gettext("GPU"), &system_info::gpu_driver(), GPU_COLOR);
    let (ram_widget, ram_tile) = build_live_tile(&gettext("Memory"), &system_info::memory_summary(), RAM_COLOR);

    live_row.append(&cpu_widget);
    live_row.append(&gpu_widget);
    live_row.append(&ram_widget);
    page.append(&live_row);

    let info_grid = gtk::FlowBox::new();
    info_grid.set_selection_mode(gtk::SelectionMode::None);
    info_grid.set_homogeneous(true);
    info_grid.set_row_spacing(14);
    info_grid.set_column_spacing(14);
    info_grid.set_min_children_per_line(1);
    info_grid.set_max_children_per_line(3);
    info_grid.add_css_class("about-tile-grid");

    for (label, value) in [
        (gettext("Device"), system_info::device_model()),
        (gettext("Operating System"), system_info::os_pretty_name()),
        (gettext("Kernel"), system_info::kernel_version()),
        (gettext("Storage"), system_info::storage_summary()),
        (gettext("Shell Version"), shell_version()),
    ] {
        let (widget, _value_label) = build_info_tile(&label, &value);
        info_grid.append(&widget);
        // FlowBox wraps each child in a focusable FlowBoxChild by default
        // (that's how it supports arrow-key navigation between cells) -
        // these tiles are inert text, so undo that rather than leave a
        // stray, do-nothing focus stop in a page that otherwise has none,
        // matching main.rs's build_app_grid() for the same reason.
        if let Some(wrapper) = info_grid.last_child() {
            wrapper.set_focusable(false);
        }
    }

    let (wifi_widget, wifi_value) = build_info_tile(&gettext("Wi-Fi"), "");
    info_grid.append(&wifi_widget);
    if let Some(wrapper) = info_grid.last_child() {
        wrapper.set_focusable(false);
    }
    let (ethernet_widget, ethernet_value) = build_info_tile(&gettext("Wired Network"), "");
    info_grid.append(&ethernet_widget);
    if let Some(wrapper) = info_grid.last_child() {
        wrapper.set_focusable(false);
    }

    page.append(&info_grid);

    let (nm, nm_changed_rx) = NetworkManagerClient::new();

    let state = Rc::new(AboutPageState {
        cpu: cpu_tile,
        gpu: gpu_tile,
        ram: ram_tile,
        prev_cpu_ticks: Cell::new(None),
        refresh_source: RefCell::new(None),
        nm: RefCell::new(nm),
        wifi_value,
        ethernet_value,
    });

    refresh_network(&state);

    // Kept running for the page's whole lifetime (not map/unmap-gated
    // like the CPU/GPU/RAM timer above) - idle unless NetworkManager
    // actually reports a device/AP change, so there is no off-screen
    // cost to avoid, and it means the tiles are already current
    // whenever this page is shown next, matching
    // settings_network_ui.rs's own NetworkManagerClient wiring.
    {
        let state = state.clone();
        glib::source::timeout_add_local(CHANNEL_POLL, move || {
            while nm_changed_rx.try_recv().is_ok() {
                refresh_network(&state);
            }
            glib::ControlFlow::Continue
        });
    }

    // Re-sample on every map (opening the page, or coming back to it) and
    // start a repeating refresh while it stays visible - stopped on
    // unmap so this page does not keep sampling /proc for nobody to see,
    // matching settings_perf_ui.rs's own map/unmap-gated timer.
    {
        let state = state.clone();
        page.connect_map(move |_| {
            refresh(&state);

            let timer_state = state.clone();
            let source = glib::source::timeout_add_local(REFRESH_INTERVAL, move || {
                refresh(&timer_state);
                glib::ControlFlow::Continue
            });
            *state.refresh_source.borrow_mut() = Some(source);
        });
    }
    {
        let state = state.clone();
        page.connect_unmap(move |_| {
            if let Some(source) = state.refresh_source.borrow_mut().take() {
                source.remove();
            }
            state.prev_cpu_ticks.set(None);
        });
    }

    let root = gtk::Box::new(gtk::Orientation::Vertical, 0);

    let scroller = gtk::ScrolledWindow::new();
    scroller.set_policy(gtk::PolicyType::Never, gtk::PolicyType::Automatic);
    scroller.set_child(Some(&page));
    scroller.set_vexpand(true);
    // This page's tiles are all non-focusable (see the module doc
    // comment), so without this the scroller itself is the *only*
    // candidate content.child_focus(TabForward) could ever land on when
    // the rail hands focus over - and it's not a focus stop by default.
    // Skipped otherwise, Right from the rail would silently fail to move
    // focus into this page at all, leaving settings_ui.rs's Up/Down
    // scroll fallback unreachable (it only fires once focus is actually
    // inside `content`).
    scroller.set_focusable(true);
    scroller.add_css_class("about-scroller");
    // See settings_perf_ui.rs's identical fix for why this needs pinning
    // to 0 - without it this page can refuse to shrink below its content's
    // natural height at higher compositor display scales, which is
    // exactly the case this page's own live tiles run into: three
    // sparkline charts plus a five-tile info grid is naturally taller
    // than some scaled viewports.
    scroller.set_min_content_height(0);
    root.append(&scroller);

    (root.into(), scroller)
}
