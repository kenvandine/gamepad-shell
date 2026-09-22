// Gamepad Shell - screen-edge gesture guide (layer-shell overlay)
//
// A fullscreen, click-through overlay that gives the edge-swipe gestures
// (compositor/window_manager.cpp's handle_edge_gesture_touch()) a visible
// hint of what they detected, the same way real platforms' own edge
// gestures show a peek of what's about to happen rather than asking the
// user to just trust a bare threshold:
//
//  - A small marker stays at the point the touch started from - "this is
//    where we caught it". A real bezel swipe starts off the glass, so that
//    point is usually right at the screen edge; the marker is nudged just
//    far enough inward to be fully visible rather than drawn half off it.
//  - A larger halo follows the touch every frame - "this is the touch
//    we're reading" - sized to show around a thumb rather than vanish
//    underneath it.
//  - A guide line grows from the gesture's start point out to a fixed target -
//    where the touch needs to reach for the gesture to fire - so it reads
//    as a finish line, not a value that shrinks out from under the finger
//    as the touch approaches it. The line's direction still follows the
//    touch's actual drag (falling back to the gesture's canonical
//    direction before the drag is long enough to read one from), and the
//    portion already covered is drawn brighter than the portion still
//    ahead, so it also doubles as a progress indicator.
//
// The shell has no way to see these touches itself (a fullscreen game
// always holds focus - see handle_edge_gesture_touch()'s own doc comment
// in window_manager.h), so every bit of this is driven by
// "edge-gesture-start"/"edge-gesture-update"/"edge-gesture-end" commands
// the compositor sends over the same control socket as everything else in
// ipc.rs - see handle_edge_gesture_touch()'s doc comment in
// window_manager.cpp for the exact wire format.
//
// Architecture mirrors hud.rs: `build()` returns an `Rc<EdgeGestureOverlay>`
// stored in `ShellState`; `handle_ipc_command()` is main.rs's direct
// fan-out target, called for every "edge-gesture-*" command.
//
// Copyright (C) 2026 Canonical Ltd.
// SPDX-License-Identifier: GPL-3.0-or-later

use std::cell::RefCell;
use std::rc::Rc;

use gtk4 as gtk;
use gtk::prelude::*;
use gtk4_layer_shell::{Edge, KeyboardMode, Layer, LayerShell};
use libadwaita as adw;

/// Which screen edge a tracked gesture started from - mirrors
/// EdgeGesture::Edge in compositor/window_manager.h, but this end only
/// ever learns about one over the wire (as the text this module parses),
/// never shares the type itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TouchEdge {
    Left,
    Right,
    Top,
    Bottom,
}

impl TouchEdge {
    /// Named apart from `FromStr::from_str` (clippy::should_implement_trait
    /// otherwise) - same reasoning as hud.rs's `HudLevel::from_nick()`.
    fn parse(s: &str) -> Option<TouchEdge> {
        match s {
            "left" => Some(TouchEdge::Left),
            "right" => Some(TouchEdge::Right),
            "top" => Some(TouchEdge::Top),
            "bottom" => Some(TouchEdge::Bottom),
            _ => None,
        }
    }

    /// The direction the guide arrow points before the touch has moved far
    /// enough to read an actual direction from (see draw_gesture_guide()'s
    /// MIN_DRAG_FOR_DIRECTION_PX check) - what a gesture "means" before any
    /// drag has happened at all.
    fn canonical_direction(self) -> (f64, f64) {
        match self {
            TouchEdge::Left => (1.0, 0.0),
            TouchEdge::Right => (-1.0, 0.0),
            TouchEdge::Top => (0.0, 1.0),
            TouchEdge::Bottom => (0.0, -1.0),
        }
    }

    /// Left/right gestures measure their target distance against the
    /// output's width, top/bottom against its height - matches
    /// primary_dimension in window_manager.cpp's handle_edge_gesture_touch(),
    /// which is what computed `GestureState::target_fraction`.
    fn is_horizontal(self) -> bool {
        matches!(self, TouchEdge::Left | TouchEdge::Right)
    }
}

/// One in-progress gesture, in 0..1 fractions of the output's width/height -
/// exactly what the compositor sends, so the draw function is the only
/// place that ever multiplies back out to pixels (using the DrawingArea's
/// own live width/height, rather than a size cached at some other time).
struct GestureState {
    edge: TouchEdge,
    start_x: f64,
    start_y: f64,
    cur_x: f64,
    cur_y: f64,
    /// 0..1 fraction of the gesture's primary dimension the touch needs to
    /// travel to fire - captured once from "edge-gesture-start"'s own
    /// <remaining> (always the full commit distance at that point - see
    /// handle_edge_gesture_touch()'s doc comment in window_manager.cpp)
    /// and never revised from a later "edge-gesture-update", so the guide
    /// line's target end stays a stable finish line instead of shrinking
    /// in from under the touch as it approaches.
    target_fraction: f64,
}

pub struct EdgeGestureOverlay {
    window: gtk::Window,
    area: gtk::DrawingArea,
    state: RefCell<Option<GestureState>>,
}

/// Radius of the start-point marker's filled dot, as a fraction of the
/// shorter output dimension - there is no real touch-contact size on the
/// wire (see window_manager.cpp's own comment on why), so this is a fixed
/// stand-in. It marks a point the finger has already left, so it only
/// needs to be visible, not to frame anything.
const START_MARKER_RADIUS_FRACTION: f64 = 0.014;
/// "About 15% larger than the dot" - the start marker's outer ring radius
/// as a multiple of START_MARKER_RADIUS_FRACTION.
const RING_SCALE: f64 = 1.15;
/// Radius of the halo that follows the live touch, as a fraction of the
/// shorter output dimension - about 5mm on a 7" panel, so it reads as a
/// ring around a thumb rather than a dot hidden underneath one (the
/// start marker's own size was, which is why this is separate).
const TOUCH_HALO_RADIUS_FRACTION: f64 = 0.06;
/// Below this many pixels of actual movement, the arrow falls back to
/// `TouchEdge::canonical_direction()` rather than normalizing near-zero
/// noise into a direction that means nothing yet.
const MIN_DRAG_FOR_DIRECTION_PX: f64 = 3.0;
const ARROW_STROKE_WIDTH: f64 = 5.0;
const ARROWHEAD_LENGTH: f64 = 16.0;
const ARROWHEAD_SPREAD_RADIANS: f64 = 0.5;

/// Ubuntu orange (`@ubuntu_orange` in style.css) - cairo draw functions
/// paint outside CSS, so this is the same accent spelled out as RGB rather
/// than looked up, matching settings_perf_ui.rs's own histogram colors.
const ACCENT: (f64, f64, f64) = (233.0 / 255.0, 84.0 / 255.0, 32.0 / 255.0);

/// Direct fan-out target for main.rs's IPC dispatch, alongside
/// hud::handle_ipc_command() - see handle_edge_gesture_touch()'s doc
/// comment in window_manager.cpp for the wire format each arm parses.
pub fn handle_ipc_command(overlay: &Rc<EdgeGestureOverlay>, command: &str) {
    if let Some(rest) = command.strip_prefix("edge-gesture-start ") {
        let mut fields = rest.split_whitespace();
        // The compositor sends its own initial <remaining> (== the full
        // commit distance, nothing covered yet) rather than leaving this
        // end to assume one for the gap before the first
        // "edge-gesture-update" arrives - a real swipe can fire before a
        // second message ever does (see handle_edge_gesture_touch()'s own
        // doc comment in window_manager.cpp), so the very first frame
        // drawn has to already show the real target, not a placeholder.
        let (Some(edge), Some(x), Some(y), Some(target_fraction)) = (
            fields.next().and_then(TouchEdge::parse),
            fields.next().and_then(|v| v.parse::<f64>().ok()),
            fields.next().and_then(|v| v.parse::<f64>().ok()),
            fields.next().and_then(|v| v.parse::<f64>().ok()),
        ) else {
            return;
        };

        *overlay.state.borrow_mut() =
            Some(GestureState { edge, start_x: x, start_y: y, cur_x: x, cur_y: y, target_fraction });
        overlay.window.set_visible(true);
        overlay.area.queue_draw();
    } else if let Some(rest) = command.strip_prefix("edge-gesture-update ") {
        let mut fields = rest.split_whitespace();
        // The third field (how much of the target distance is left) is
        // part of the wire format but unused here - the guide line's
        // target end is fixed from "start" (see `target_fraction`'s own
        // doc comment above), and its progress split is instead computed
        // straight from cur_x/cur_y in draw_gesture_guide().
        let (Some(x), Some(y), Some(_remaining)) = (
            fields.next().and_then(|v| v.parse::<f64>().ok()),
            fields.next().and_then(|v| v.parse::<f64>().ok()),
            fields.next().and_then(|v| v.parse::<f64>().ok()),
        ) else {
            return;
        };

        // Ignored, not started fresh, if "start" was somehow missed (e.g.
        // a shell restart mid-gesture) - there is no edge/start position
        // to draw a sensible guide around without it, and the next "end"
        // will arrive regardless once the touch lifts.
        if let Some(state) = overlay.state.borrow_mut().as_mut() {
            state.cur_x = x;
            state.cur_y = y;
        } else {
            return;
        }
        overlay.area.queue_draw();
    } else if command == "edge-gesture-end" {
        *overlay.state.borrow_mut() = None;
        overlay.window.set_visible(false);
    }
}

/// Builds the overlay window (hidden at first) and adds it to `app`. Anchored
/// to all four edges like build_background_window()'s wallpaper, but on the
/// Overlay layer so it draws over the running game, and click-through (see
/// `area.set_can_target(false)` below) so it never itself intercepts
/// anything - the compositor already swallows every touch while a gesture
/// is tracked (see handle_edge_gesture_touch()'s own doc comment), so this
/// window's only job is drawing.
pub fn build(app: &adw::Application) -> Rc<EdgeGestureOverlay> {
    let window = gtk::Window::new();
    window.init_layer_shell();
    window.set_namespace(Some("gamepad-shell-edge-gesture"));
    window.set_layer(Layer::Overlay);
    window.set_keyboard_mode(KeyboardMode::None);
    for edge in [Edge::Left, Edge::Right, Edge::Top, Edge::Bottom] {
        window.set_anchor(edge, true);
    }
    window.set_exclusive_zone(-1);
    window.add_css_class("edge-gesture-overlay");

    let area = gtk::DrawingArea::new();
    area.set_hexpand(true);
    area.set_vexpand(true);
    area.set_can_target(false);

    window.set_child(Some(&area));
    window.set_visible(false);
    app.add_window(&window);

    let overlay = Rc::new(EdgeGestureOverlay { window, area, state: RefCell::new(None) });

    let draw_overlay = overlay.clone();
    overlay.area.set_draw_func(move |_area, ctx, width, height| {
        ctx.set_source_rgba(0.0, 0.0, 0.0, 0.0);
        let _ = ctx.paint();

        if let Some(state) = draw_overlay.state.borrow().as_ref() {
            draw_gesture_guide(ctx, width as f64, height as f64, state);
        }
    });

    overlay
}

/// Draws the start marker, the touch-following halo and the start->target
/// guide line - see this module's own doc comment for what each
/// communicates. The halo tracks the touch's *current* position every
/// frame; the marker and the line's start and
/// end stay fixed for the lifetime of the gesture (the end is
/// `target_fraction` out from the start, along the current drag direction),
/// with only the brightness split between its covered and not-yet-covered
/// portions moving live, as a progress indicator.
fn draw_gesture_guide(ctx: &gtk::cairo::Context, width: f64, height: f64, state: &GestureState) {
    let short_side = width.min(height);
    let start_x = state.start_x * width;
    let start_y = state.start_y * height;
    let cur_x = state.cur_x * width;
    let cur_y = state.cur_y * height;
    let drag_x = cur_x - start_x;
    let drag_y = cur_y - start_y;
    let drag_len = drag_x.hypot(drag_y);

    // Start marker - only the marker itself is nudged on-screen (see
    // start_marker_center()); the guide line below still starts from the
    // real start point, so its length stays the true commit distance.
    let marker_radius = short_side * START_MARKER_RADIUS_FRACTION;
    let marker_ring_width = 3.0;
    let (marker_x, marker_y) = start_marker_center(
        start_x,
        start_y,
        width,
        height,
        marker_radius * RING_SCALE + marker_ring_width / 2.0,
    );

    ctx.set_source_rgba(ACCENT.0, ACCENT.1, ACCENT.2, 0.35);
    ctx.arc(marker_x, marker_y, marker_radius, 0.0, std::f64::consts::TAU);
    let _ = ctx.fill();

    ctx.set_line_width(marker_ring_width);
    ctx.set_source_rgba(ACCENT.0, ACCENT.1, ACCENT.2, 0.70);
    ctx.arc(marker_x, marker_y, marker_radius * RING_SCALE, 0.0, std::f64::consts::TAU);
    let _ = ctx.stroke();

    // Touch halo - stroked only, no fill, so it doesn't tint the game
    // under the thumb as it moves.
    ctx.set_line_width(3.0);
    ctx.set_source_rgba(ACCENT.0, ACCENT.1, ACCENT.2, 0.55);
    ctx.arc(cur_x, cur_y, short_side * TOUCH_HALO_RADIUS_FRACTION, 0.0, std::f64::consts::TAU);
    let _ = ctx.stroke();

    let (dir_x, dir_y) = if drag_len >= MIN_DRAG_FOR_DIRECTION_PX {
        (drag_x / drag_len, drag_y / drag_len)
    } else {
        state.edge.canonical_direction()
    };

    let primary_dimension = if state.edge.is_horizontal() { width } else { height };
    let target_len = state.target_fraction.clamp(0.0, 1.0) * primary_dimension;
    if target_len < 1.0 {
        return;
    }
    let tip_x = start_x + dir_x * target_len;
    let tip_y = start_y + dir_y * target_len;

    // How far along the fixed start->target line the touch has actually
    // gotten: the drag vector's own projection onto that line, not its raw
    // length, so drifting off-axis doesn't read as more progress than the
    // touch has really made toward the target.
    let progress_len = (drag_x * dir_x + drag_y * dir_y).clamp(0.0, target_len);
    let progress_x = start_x + dir_x * progress_len;
    let progress_y = start_y + dir_y * progress_len;

    ctx.set_line_width(ARROW_STROKE_WIDTH);
    ctx.set_line_cap(gtk::cairo::LineCap::Round);

    ctx.set_source_rgba(ACCENT.0, ACCENT.1, ACCENT.2, 0.85);
    ctx.move_to(start_x, start_y);
    ctx.line_to(progress_x, progress_y);
    let _ = ctx.stroke();

    ctx.set_source_rgba(ACCENT.0, ACCENT.1, ACCENT.2, 0.35);
    ctx.move_to(progress_x, progress_y);
    ctx.line_to(tip_x, tip_y);
    let _ = ctx.stroke();

    // Arrowhead at the fixed target - always shown, at the same dim
    // alpha as the not-yet-covered portion, so it reads as "aim here"
    // rather than "you have arrived".
    let heading = dir_y.atan2(dir_x);
    let head_length = ARROWHEAD_LENGTH.min(target_len * 0.6);
    ctx.set_source_rgba(ACCENT.0, ACCENT.1, ACCENT.2, 0.55);
    for sign in [-1.0, 1.0] {
        let wing_angle = heading + std::f64::consts::PI - sign * ARROWHEAD_SPREAD_RADIANS;
        ctx.move_to(tip_x, tip_y);
        ctx.line_to(tip_x + head_length * wing_angle.cos(), tip_y + head_length * wing_angle.sin());
    }
    let _ = ctx.stroke();
}

/// Where to draw the start marker: the real start point, clamped so a
/// circle of `extent` radius around it stays fully on-screen. A bezel
/// swipe's first touch sample is typically only a few pixels in from the
/// edge, which would otherwise leave most of the marker drawn off it.
fn start_marker_center(x: f64, y: f64, width: f64, height: f64, extent: f64) -> (f64, f64) {
    (x.clamp(extent, (width - extent).max(extent)), y.clamp(extent, (height - extent).max(extent)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_every_wire_edge() {
        assert_eq!(TouchEdge::parse("left"), Some(TouchEdge::Left));
        assert_eq!(TouchEdge::parse("right"), Some(TouchEdge::Right));
        assert_eq!(TouchEdge::parse("top"), Some(TouchEdge::Top));
        assert_eq!(TouchEdge::parse("bottom"), Some(TouchEdge::Bottom));
    }

    #[test]
    fn start_marker_is_pulled_fully_on_screen() {
        assert_eq!(start_marker_center(0.0, 500.0, 1920.0, 1080.0, 20.0), (20.0, 500.0));
        assert_eq!(start_marker_center(1919.0, 1079.0, 1920.0, 1080.0, 20.0), (1900.0, 1060.0));
    }

    #[test]
    fn start_marker_stays_put_when_already_on_screen() {
        assert_eq!(start_marker_center(300.0, 400.0, 1920.0, 1080.0, 20.0), (300.0, 400.0));
    }

    #[test]
    fn rejects_unknown_edge_text() {
        assert_eq!(TouchEdge::parse("none"), None);
        assert_eq!(TouchEdge::parse(""), None);
        assert_eq!(TouchEdge::parse("Left"), None);
    }

    #[test]
    fn horizontal_edges_are_left_and_right_only() {
        assert!(TouchEdge::Left.is_horizontal());
        assert!(TouchEdge::Right.is_horizontal());
        assert!(!TouchEdge::Top.is_horizontal());
        assert!(!TouchEdge::Bottom.is_horizontal());
    }

    #[test]
    fn canonical_directions_point_toward_screen_center() {
        assert_eq!(TouchEdge::Left.canonical_direction(), (1.0, 0.0));
        assert_eq!(TouchEdge::Right.canonical_direction(), (-1.0, 0.0));
        assert_eq!(TouchEdge::Top.canonical_direction(), (0.0, 1.0));
        assert_eq!(TouchEdge::Bottom.canonical_direction(), (0.0, -1.0));
    }
}
