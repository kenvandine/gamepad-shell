// Gamepad Shell - Controller Test diagnostic view
//
// A live visualization of every button/dpad/stick/trigger this shell's
// own gamepad HAL (gamepad.rs/device_profile.rs/aux_hid.rs) reports,
// plus a per-session coverage checklist - built to close the loop this
// session's controller work (the Legion Go S's Guide/Share raw-HID
// channel, the X/Y swap quirk, the D-pad-lag fix) kept going through:
// SSH in, add temporary tracing, rebuild, retest. This is that tracing,
// permanently, with a UI.
//
// Deliberately *not* reachable through ordinary Settings navigation:
// reachability can't depend on menu navigation working, since the exact
// bug being chased might be "the D-pad doesn't navigate correctly."
// Reached instead via a Guide+Select hold chord, checked unconditionally
// near the top of main.rs's button dispatch, the same shape as the
// existing MSI Claw L1+R1+L2+R2 reset chord
// (`track_controller_fix_chord()`) - independent of view/overlay state
// entirely.
//
// While this view is showing, `handle_gamepad_event()` in main.rs
// short-circuits *before* any of the shell's own Guide/QAM/switcher/OSK
// dispatch - every button press here is otherwise real input the shell
// would normally act on (Guide opens Home, Guide+A opens the QAM, Y
// toggles "all apps"...), which would make this tool actively unusable
// for its own purpose (watching raw button feedback) if left to also
// drive navigation underneath it.
//
// Bin-private (`mod controller_test_ui;` in main.rs), not part of the
// gp_shell lib crate - same reasoning as qam_ui.rs's own doc comment:
// no standalone visual-regression harness need, and it has no reason to
// be reachable outside this one binary.
//
// Copyright (C) 2026 Canonical Ltd.
// SPDX-License-Identifier: GPL-3.0-or-later

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::time::{Duration, SystemTime};

use gtk4 as gtk;
use gtk::prelude::*;

use gp_shell::gamepad::{GamepadEvent, GamepadHandle, PadButton};
use gp_shell::i18n::{fmt, gettext, N_};

/// Every control this view tracks for the coverage checklist - dpad and
/// buttons are one entry each; each stick direction and each trigger's
/// full pull are their own entry, since "the stick moves" and "the
/// stick reaches its full range in every direction" are different
/// things to have actually verified.
const CHECKLIST_ITEMS: &[&str] = &[
    N_("A"), N_("B"), N_("X"), N_("Y"), N_("L1"), N_("R1"), N_("Start"), N_("Select"), N_("Guide"), N_("Share"),
    N_("M1"), N_("M2"),
    N_("D-pad Up"), N_("D-pad Down"), N_("D-pad Left"), N_("D-pad Right"),
    N_("L-Stick Click"), N_("R-Stick Click"),
    N_("L-Stick Up"), N_("L-Stick Down"), N_("L-Stick Left"), N_("L-Stick Right"),
    N_("R-Stick Up"), N_("R-Stick Down"), N_("R-Stick Left"), N_("R-Stick Right"),
    N_("L2 Full Pull"), N_("R2 Full Pull"),
];

/// How far a stick has to move (fraction of its full range) before its
/// cardinal-direction checklist entries count as exercised - matches
/// `axis_analog()`'s own deadzone-corrected output, so a light nudge
/// inside the deadzone (already reported as exactly 0.0) never ticks a
/// direction that was not really reached.
const STICK_CHECKLIST_THRESHOLD: f64 = 0.85;
/// How close to full pull a trigger needs to read before its own
/// checklist entry counts.
const TRIGGER_CHECKLIST_THRESHOLD: f64 = 0.9;
/// Longest the event log keeps around - a raw trace across a whole
/// session would otherwise grow without bound.
const MAX_LOG_ROWS: usize = 200;

/// How long Select must be held alone (Guide *not* also down - that
/// combination exits the view entirely, see main.rs's own chord check)
/// before it resets the checklist. The on-screen "Reset checklist"
/// button (mouse/touch only - nothing in this view is otherwise
/// GTK-focus-navigable, on purpose, since D-pad/A/etc. are all raw
/// diagnostic input here rather than UI navigation) has no controller
/// equivalent without this.
const RESET_HOLD: Duration = Duration::from_millis(900);

pub struct ControllerTestPageState {
    root: gtk::Widget,
    header: gtk::Label,
    tiles: HashMap<PadButton, gtk::Label>,
    left_stick: gtk::DrawingArea,
    right_stick: gtk::DrawingArea,
    left_stick_pos: Rc<Cell<(f64, f64)>>,
    right_stick_pos: Rc<Cell<(f64, f64)>>,
    left_trigger: gtk::ProgressBar,
    right_trigger: gtk::ProgressBar,
    log: gtk::Box,
    log_scroller: gtk::ScrolledWindow,
    checklist_labels: HashMap<&'static str, gtk::Label>,
    exercised: RefCell<HashSet<&'static str>>,
    /// Current on-screen labels for the "M1"/"M2" checklist entries and
    /// tiles - refreshed in `on_show()` from `PadKind::m1_glyph()`/
    /// `m2_glyph()`, since the checklist/tiles are built once up front,
    /// before any controller is necessarily even known yet. The
    /// checklist's own `HashMap` keys stay the canonical "M1"/"M2"
    /// strings regardless (see `checklist_button_name()`) - only the
    /// displayed text changes.
    m1_label: RefCell<String>,
    m2_label: RefCell<String>,
    /// Pending "reset the checklist" timer - see `RESET_HOLD`. Cancelled
    /// on early release so a plain tap of Select (which still needs to
    /// mark its own checklist entry and get logged, same as any other
    /// button) never also resets everything else.
    reset_hold_source: RefCell<Option<glib::SourceId>>,
}

fn make_tile(label: &str) -> gtk::Label {
    let tile = gtk::Label::new(Some(label));
    tile.add_css_class("ctest-tile");
    tile.set_width_chars(4);
    tile.set_justify(gtk::Justification::Center);
    tile
}

fn set_active(tile: &gtk::Label, active: bool) {
    if active {
        tile.add_css_class("active");
    } else {
        tile.remove_css_class("active");
    }
}

fn draw_stick(area: &gtk::DrawingArea, pos: Rc<Cell<(f64, f64)>>) {
    area.set_content_width(120);
    area.set_content_height(120);
    area.set_draw_func(move |_, cr, width, height| {
        let (cx, cy) = (width as f64 / 2.0, height as f64 / 2.0);
        let radius = (width.min(height) as f64 / 2.0) - 4.0;

        cr.set_source_rgba(1.0, 1.0, 1.0, 0.12);
        cr.arc(cx, cy, radius, 0.0, std::f64::consts::TAU);
        let _ = cr.fill();

        cr.set_source_rgba(1.0, 1.0, 1.0, 0.35);
        cr.set_line_width(1.5);
        cr.move_to(cx - radius, cy);
        cr.line_to(cx + radius, cy);
        cr.move_to(cx, cy - radius);
        cr.line_to(cx, cy + radius);
        let _ = cr.stroke();

        let (x, y) = pos.get();
        cr.set_source_rgb(0.914, 0.329, 0.125); // @ubuntu_orange
        cr.arc(cx + x * radius, cy + y * radius, 7.0, 0.0, std::f64::consts::TAU);
        let _ = cr.fill();
    });
}

fn build_dpad_grid(tiles: &mut HashMap<PadButton, gtk::Label>) -> gtk::Grid {
    let grid = gtk::Grid::new();
    grid.set_row_spacing(4);
    grid.set_column_spacing(4);
    grid.set_halign(gtk::Align::Center);

    let up = make_tile("Up");
    let down = make_tile("Down");
    let left = make_tile("Left");
    let right = make_tile("Right");
    grid.attach(&up, 1, 0, 1, 1);
    grid.attach(&left, 0, 1, 1, 1);
    grid.attach(&right, 2, 1, 1, 1);
    grid.attach(&down, 1, 2, 1, 1);
    tiles.insert(PadButton::Up, up);
    tiles.insert(PadButton::Down, down);
    tiles.insert(PadButton::Left, left);
    tiles.insert(PadButton::Right, right);
    grid
}

fn build_face_grid(tiles: &mut HashMap<PadButton, gtk::Label>) -> gtk::Grid {
    let grid = gtk::Grid::new();
    grid.set_row_spacing(4);
    grid.set_column_spacing(4);
    grid.set_halign(gtk::Align::Center);

    let y = make_tile("Y");
    let x = make_tile("X");
    let b = make_tile("B");
    let a = make_tile("A");
    grid.attach(&y, 1, 0, 1, 1);
    grid.attach(&x, 0, 1, 1, 1);
    grid.attach(&b, 2, 1, 1, 1);
    grid.attach(&a, 1, 2, 1, 1);
    tiles.insert(PadButton::Y, y);
    tiles.insert(PadButton::X, x);
    tiles.insert(PadButton::B, b);
    tiles.insert(PadButton::A, a);
    grid
}

pub fn build_page() -> Rc<ControllerTestPageState> {
    let mut tiles = HashMap::new();

    let root = gtk::Box::new(gtk::Orientation::Vertical, 12);
    root.add_css_class("ctest-page");
    root.set_margin_top(16);
    root.set_margin_bottom(16);
    root.set_margin_start(16);
    root.set_margin_end(16);

    let header = gtk::Label::new(Some(&gettext("Controller Test")));
    header.add_css_class("ctest-header");
    root.append(&header);

    let columns = gtk::Box::new(gtk::Orientation::Horizontal, 24);
    columns.set_vexpand(true);
    root.append(&columns);

    // ---- left stick / L1 / L2 --------------------------------------
    let left_col = gtk::Box::new(gtk::Orientation::Vertical, 8);
    left_col.set_halign(gtk::Align::Center);
    let left_stick = gtk::DrawingArea::new();
    let left_stick_pos = Rc::new(Cell::new((0.0, 0.0)));
    draw_stick(&left_stick, left_stick_pos.clone());
    left_col.append(&left_stick);
    let l_click = make_tile("L-Click");
    left_col.append(&l_click);
    tiles.insert(PadButton::StickClickLeft, l_click);
    let l1 = make_tile("L1");
    left_col.append(&l1);
    tiles.insert(PadButton::L1, l1);
    let left_trigger = gtk::ProgressBar::new();
    left_trigger.set_show_text(true);
    left_trigger.set_text(Some("L2"));
    left_trigger.set_width_request(90);
    left_col.append(&left_trigger);
    let m1 = make_tile("M1");
    left_col.append(&m1);
    tiles.insert(PadButton::M1, m1);
    columns.append(&left_col);

    // ---- d-pad -------------------------------------------------------
    let dpad_col = gtk::Box::new(gtk::Orientation::Vertical, 8);
    dpad_col.set_valign(gtk::Align::Center);
    dpad_col.append(&build_dpad_grid(&mut tiles));
    columns.append(&dpad_col);

    // ---- center: start/select/guide/share ----------------------------
    let center_col = gtk::Box::new(gtk::Orientation::Vertical, 8);
    center_col.set_valign(gtk::Align::Center);
    for (button, label) in [
        (PadButton::Select, "Select"),
        (PadButton::Start, "Start"),
        (PadButton::Guide, "Guide"),
        (PadButton::Share, "Share"),
    ] {
        let tile = make_tile(label);
        tile.set_width_chars(8);
        center_col.append(&tile);
        tiles.insert(button, tile);
    }
    columns.append(&center_col);

    // ---- face buttons --------------------------------------------------
    let face_col = gtk::Box::new(gtk::Orientation::Vertical, 8);
    face_col.set_valign(gtk::Align::Center);
    face_col.append(&build_face_grid(&mut tiles));
    columns.append(&face_col);

    // ---- right stick / R1 / R2 -----------------------------------------
    let right_col = gtk::Box::new(gtk::Orientation::Vertical, 8);
    right_col.set_halign(gtk::Align::Center);
    let right_stick = gtk::DrawingArea::new();
    let right_stick_pos = Rc::new(Cell::new((0.0, 0.0)));
    draw_stick(&right_stick, right_stick_pos.clone());
    right_col.append(&right_stick);
    let r_click = make_tile("R-Click");
    right_col.append(&r_click);
    tiles.insert(PadButton::StickClickRight, r_click);
    let r1 = make_tile("R1");
    right_col.append(&r1);
    tiles.insert(PadButton::R1, r1);
    let right_trigger = gtk::ProgressBar::new();
    right_trigger.set_show_text(true);
    right_trigger.set_text(Some("R2"));
    right_trigger.set_width_request(90);
    right_col.append(&right_trigger);
    let m2 = make_tile("M2");
    right_col.append(&m2);
    tiles.insert(PadButton::M2, m2);
    columns.append(&right_col);

    // ---- checklist + event log ------------------------------------------
    let side = gtk::Box::new(gtk::Orientation::Vertical, 8);
    side.set_hexpand(true);
    side.set_vexpand(true);

    let checklist_heading = gtk::Label::new(Some(&gettext("Coverage checklist")));
    checklist_heading.add_css_class("ctest-heading");
    checklist_heading.set_halign(gtk::Align::Start);
    side.append(&checklist_heading);

    let checklist_box = gtk::Box::new(gtk::Orientation::Vertical, 2);
    let mut checklist_labels = HashMap::new();
    for item in CHECKLIST_ITEMS {
        let row = gtk::Label::new(Some(&fmt(&gettext("\u{2610} {item}"), &[("item", &gettext(item))])));
        row.set_halign(gtk::Align::Start);
        row.add_css_class("ctest-checklist-item");
        checklist_box.append(&row);
        checklist_labels.insert(*item, row);
    }
    let checklist_scroller = gtk::ScrolledWindow::new();
    checklist_scroller.set_child(Some(&checklist_box));
    checklist_scroller.set_vexpand(true);
    checklist_scroller.set_min_content_height(160);
    side.append(&checklist_scroller);

    let reset_button = gtk::Button::with_label(&gettext("Reset checklist"));
    side.append(&reset_button);

    let log_heading = gtk::Label::new(Some(&gettext("Raw event log")));
    log_heading.add_css_class("ctest-heading");
    log_heading.set_halign(gtk::Align::Start);
    side.append(&log_heading);

    let log = gtk::Box::new(gtk::Orientation::Vertical, 0);
    let log_scroller = gtk::ScrolledWindow::new();
    log_scroller.set_child(Some(&log));
    log_scroller.set_vexpand(true);
    side.append(&log_scroller);

    columns.append(&side);

    let footer = gtk::Label::new(Some(&gettext("Hold Guide + Select to exit  \u{2022}  Hold Select alone to reset checklist")));
    footer.add_css_class("ctest-footer");
    root.append(&footer);

    let state = Rc::new(ControllerTestPageState {
        root: root.into(),
        header,
        tiles,
        left_stick,
        right_stick,
        left_stick_pos,
        right_stick_pos,
        left_trigger,
        right_trigger,
        log,
        log_scroller,
        checklist_labels,
        exercised: RefCell::new(HashSet::new()),
        reset_hold_source: RefCell::new(None),
        m1_label: RefCell::new("M1".to_string()),
        m2_label: RefCell::new("M2".to_string()),
    });

    let reset_state = state.clone();
    reset_button.connect_clicked(move |_| reset_checklist(&reset_state));

    state
}

pub fn widget(state: &Rc<ControllerTestPageState>) -> gtk::Widget {
    state.root.clone()
}

/// Called once when the view is shown - refreshes the header with the
/// currently-detected controller, same "read it fresh on open" idiom
/// qam_ui.rs's own `on_show()` already uses.
pub fn on_show(state: &Rc<ControllerTestPageState>, gamepad: &GamepadHandle) {
    let kind = gamepad.kind();
    let guide = kind.guide_glyph().map(str::to_string).unwrap_or_else(|| gettext("Xbox-compatible"));
    let id = kind.id();
    state.header.set_text(&fmt(&gettext("Controller Test - {guide} ({id})"), &[("guide", &guide), ("id", &id)]));

    *state.m1_label.borrow_mut() = kind.m1_glyph().to_string();
    *state.m2_label.borrow_mut() = kind.m2_glyph().to_string();
    if let Some(tile) = state.tiles.get(&PadButton::M1) {
        tile.set_text(&state.m1_label.borrow());
    }
    if let Some(tile) = state.tiles.get(&PadButton::M2) {
        tile.set_text(&state.m2_label.borrow());
    }
    refresh_checklist_row(state, "M1");
    refresh_checklist_row(state, "M2");
}

/// Redraws one checklist row's text from its current checked state plus
/// (for "M1"/"M2") its current device-specific label - see
/// `m1_label`/`m2_label`'s own doc comment.
fn refresh_checklist_row(state: &Rc<ControllerTestPageState>, item: &'static str) {
    let Some(label) = state.checklist_labels.get(item) else { return };
    let checked = state.exercised.borrow().contains(item);
    let template = if checked { gettext("\u{2611} {item}") } else { gettext("\u{2610} {item}") };
    label.set_text(&fmt(&template, &[("item", &checklist_display(state, item))]));
}

fn checklist_display(state: &Rc<ControllerTestPageState>, item: &str) -> String {
    match item {
        "M1" => state.m1_label.borrow().clone(),
        "M2" => state.m2_label.borrow().clone(),
        other => gettext(other),
    }
}

fn reset_checklist(state: &Rc<ControllerTestPageState>) {
    state.exercised.borrow_mut().clear();
    let items: Vec<&'static str> = state.checklist_labels.keys().copied().collect();
    for item in items {
        if let Some(label) = state.checklist_labels.get(item) {
            label.set_text(&fmt(&gettext("\u{2610} {item}"), &[("item", &checklist_display(state, item))]));
            label.remove_css_class("done");
        }
    }
}

fn mark_exercised(state: &Rc<ControllerTestPageState>, item: &'static str) {
    if !state.exercised.borrow_mut().insert(item) {
        return;
    }
    if let Some(label) = state.checklist_labels.get(item) {
        label.set_text(&fmt(&gettext("\u{2611} {item}"), &[("item", &checklist_display(state, item))]));
        label.add_css_class("done");
    }
}

fn append_log(state: &Rc<ControllerTestPageState>, line: String) {
    let now = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map(|d| format!("{:02}:{:02}.{:03}", (d.as_secs() / 60) % 60, d.as_secs() % 60, d.subsec_millis()))
        .unwrap_or_default();
    let row = gtk::Label::new(Some(&format!("{now}  {line}")));
    row.set_halign(gtk::Align::Start);
    row.add_css_class("ctest-log-row");
    state.log.append(&row);

    let mut child = state.log.first_child();
    let mut count = 0;
    while let Some(widget) = child {
        child = widget.next_sibling();
        count += 1;
        if count > MAX_LOG_ROWS {
            state.log.remove(&widget);
        }
    }

    // Scroll to the newest row - queued rather than immediate since the
    // ScrolledWindow's adjustment has not re-measured the just-appended
    // child yet at this exact point.
    let scroller = state.log_scroller.clone();
    glib::source::idle_add_local_once(move || {
        let adj = scroller.vadjustment();
        adj.set_value(adj.upper());
    });
}

fn checklist_button_name(button: PadButton) -> Option<&'static str> {
    Some(match button {
        PadButton::A => "A",
        PadButton::B => "B",
        PadButton::X => "X",
        PadButton::Y => "Y",
        PadButton::L1 => "L1",
        PadButton::R1 => "R1",
        PadButton::Start => "Start",
        PadButton::Select => "Select",
        PadButton::Guide => "Guide",
        PadButton::Share => "Share",
        PadButton::Up => "D-pad Up",
        PadButton::Down => "D-pad Down",
        PadButton::Left => "D-pad Left",
        PadButton::Right => "D-pad Right",
        PadButton::StickClickLeft => "L-Stick Click",
        PadButton::StickClickRight => "R-Stick Click",
        PadButton::M1 => "M1",
        PadButton::M2 => "M2",
        PadButton::L2 | PadButton::R2 => return None, // tracked via TriggerAxis's full-pull instead
    })
}

/// Routes one `GamepadEvent` into this view's own display state - the
/// *only* thing that happens with a button/stick/trigger event while
/// Controller Test is active (see this module's own doc comment for why
/// `handle_gamepad_event()` in main.rs short-circuits straight here
/// instead of also running its usual navigation dispatch).
pub fn handle_event(state: &Rc<ControllerTestPageState>, event: GamepadEvent) {
    match event {
        GamepadEvent::Button { button, pressed } => {
            if let Some(tile) = state.tiles.get(&button) {
                set_active(tile, pressed);
            }
            if pressed {
                if let Some(name) = checklist_button_name(button) {
                    mark_exercised(state, name);
                }
                let button_name = format!("{button:?}");
                append_log(state, fmt(&gettext("{button} pressed"), &[("button", &button_name)]));
            } else {
                let button_name = format!("{button:?}");
                append_log(state, fmt(&gettext("{button} released"), &[("button", &button_name)]));
            }

            if button == PadButton::Select {
                if let Some(source) = state.reset_hold_source.borrow_mut().take() {
                    source.remove();
                }
                if pressed {
                    let hold_state = state.clone();
                    let source = glib::source::timeout_add_local_once(RESET_HOLD, move || {
                        hold_state.reset_hold_source.borrow_mut().take();
                        reset_checklist(&hold_state);
                        append_log(&hold_state, gettext("Checklist reset"));
                    });
                    *state.reset_hold_source.borrow_mut() = Some(source);
                }
            }
        }
        GamepadEvent::StickAxis { left, x, y } => {
            let pos = if left { &state.left_stick_pos } else { &state.right_stick_pos };
            pos.set((x, y));
            if left {
                state.left_stick.queue_draw();
            } else {
                state.right_stick.queue_draw();
            }

            let prefix = if left { "L" } else { "R" };
            if y <= -STICK_CHECKLIST_THRESHOLD {
                mark_exercised(state, if left { "L-Stick Up" } else { "R-Stick Up" });
            }
            if y >= STICK_CHECKLIST_THRESHOLD {
                mark_exercised(state, if left { "L-Stick Down" } else { "R-Stick Down" });
            }
            if x <= -STICK_CHECKLIST_THRESHOLD {
                mark_exercised(state, if left { "L-Stick Left" } else { "R-Stick Left" });
            }
            if x >= STICK_CHECKLIST_THRESHOLD {
                mark_exercised(state, if left { "L-Stick Right" } else { "R-Stick Right" });
            }
            let x = format!("{x:.2}");
            let y = format!("{y:.2}");
            append_log(state, fmt(&gettext("{stick}-Stick ({x}, {y})"), &[("stick", &prefix), ("x", &x), ("y", &y)]));
        }
        GamepadEvent::TriggerAxis { left, raw, pressed } => {
            let bar = if left { &state.left_trigger } else { &state.right_trigger };
            bar.set_fraction(raw);
            let name = if left { "L2" } else { "R2" };
            let percent = format!("{:.0}", raw * 100.0);
            bar.set_text(Some(&fmt(&gettext("{name} {percent}%"), &[("name", &name), ("percent", &percent)])));
            if raw >= TRIGGER_CHECKLIST_THRESHOLD {
                mark_exercised(state, if left { "L2 Full Pull" } else { "R2 Full Pull" });
            }
            let _ = pressed;
        }
        _ => {}
    }
}
