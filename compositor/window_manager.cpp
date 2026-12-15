/*
 * Gamepad Shell - window management policy
 *
 * Copyright (C) 2026 Canonical Ltd.
 * SPDX-License-Identifier: GPL-3.0-or-later
 */
#include "window_manager.h"
#include "shell_ipc.h"

#include <miral/application_info.h>
#include <miral/toolkit_event.h>
#include <miral/window_info.h>
#include <miral/window_specification.h>

#include <xkbcommon/xkbcommon-keysyms.h>

#include <algorithm>
#include <cctype>
#include <cmath>
#include <cstdlib>
#include <iostream>
#include <sstream>
#include <string>

using namespace miral;
using namespace miral::toolkit;

namespace
{
/// Lock keys and the left/right variants only add noise to shortcut matching.
auto constexpr modifier_mask =
    mir_input_event_modifier_alt |
    mir_input_event_modifier_shift |
    mir_input_event_modifier_ctrl |
    mir_input_event_modifier_meta |
    mir_input_event_modifier_sym |
    mir_input_event_modifier_function;

/// Mirrors shell/src/multi_app.rs's parse(): the usual boolean spellings
/// of GAMEPAD_MULTI_APP mean true, anything else (including unset) false.
bool multi_app_enabled()
{
    auto const value = getenv("GAMEPAD_MULTI_APP");
    if (!value)
        return false;

    std::string normalized{value};
    auto const is_space = [](unsigned char c) { return std::isspace(c) != 0; };
    normalized.erase(normalized.begin(), std::find_if_not(normalized.begin(), normalized.end(), is_space));
    normalized.erase(std::find_if_not(normalized.rbegin(), normalized.rend(), is_space).base(), normalized.end());
    std::transform(normalized.begin(), normalized.end(), normalized.begin(),
                   [](unsigned char c) { return static_cast<char>(std::tolower(c)); });
    return normalized == "true" || normalized == "1" || normalized == "yes" || normalized == "on";
}

/// Width of the screen-edge band a touch must start within to be considered
/// for an edge-swipe gesture, and the distance it must then travel before
/// being treated as a deliberate swipe rather than a stray tap - both as a
/// fraction of the relevant output dimension so they scale with panel
/// resolution. Tuned once already against real hardware (Legion Go S/MSI
/// Claw): the first pass (4%/8%, with a stricter 2:1 straightness ratio
/// below) needed too long and too straight a drag to reliably catch a real
/// thumb swiping off the bezel - widened the catch band and shortened the
/// commit distance here in response.
///
/// swipe_commit_fraction was tuned a second time once the shell grew a
/// live ring+arrow guide for this (edge_gesture_overlay.rs): at 0.05 a
/// real thumb swipe crossed it in one or two touch samples, so the whole
/// start/update/end sequence usually lands in a single main-loop poll on
/// the shell side (see wire_channels() in shell/src/main.rs) and the
/// guide never gets an on-screen frame to actually show - confirmed live,
/// it read as a single-frame flash rather than a guide. Lengthened here
/// so there is real travel distance for the guide to animate across
/// before the gesture fires; the straightness cone widened further below
/// (swipe_downward_ratio) is what keeps this longer drag from being
/// mistaken for a scroll/pan on the way in. GAMEPAD_DEBUG_TOUCH=1 logs
/// each stage live (see debug_touch below) if either needs another pass.
///
/// edge_band_fraction was then narrowed again, and changed to measure
/// against the output's *shorter* dimension on every edge, once touch
/// games came into play: every touch-down inside the band is swallowed
/// before it is known to be a swipe, so at 6% of each axis a game's own
/// buttons near an edge (up to ~9mm in on a 7" panel's sides) could not
/// be tapped at all. A real bezel swipe starts off the glass, so its
/// first touch sample lands within a few pixels of the edge anyway - a
/// thin band (~3mm on the MSI Claw's 7" panel, ~3.5mm on the Legion Go
/// S's 8") still catches those while leaving deliberate taps near an edge
/// to the game. The shorter dimension keeps the band the same physical
/// width on every edge, rather than top/bottom being ~40% thinner than
/// left/right the way a per-axis fraction of a 16:9 panel made them.
///
/// swipe_commit_fraction moved to the shorter dimension for the same
/// reason: at 15% of each axis a top/bottom swipe fired after ~13mm on a
/// 16:9 panel but a left/right one needed ~23mm. It now keeps the ~23mm
/// the left/right swipes were tuned at (0.15 of 1920px) on every edge -
/// 0.27 of the shorter side, ~23mm on the MSI Claw's 7" 1920x1080 panel.
auto constexpr edge_band_fraction = 0.035f;
auto constexpr swipe_commit_fraction = 0.27f;

/// How far a tracked touch must travel inward (as a fraction of the
/// output's shorter dimension, like the two above) before the shell's
/// guide is shown at all. A tap that lands in the edge band is
/// still swallowed, but no longer also flashes a guide line over the game
/// for a gesture that was never going to happen.
auto constexpr guide_reveal_fraction = 0.02f;

/// How far off-axis a swipe may drift and still count, expressed as the
/// ratio the in-axis delta must exceed the off-axis one by. 1.0 is a 45°
/// cone either side of straight; the original 2.0 (a stricter ~27° cone)
/// is what real thumb swipes off a screen edge - which pivot rather than
/// travel in a straight line - were missing most of the time.
auto constexpr swipe_straightness_ratio = 1.0f;

/// Left/right edges only: the ratio used in place of
/// swipe_straightness_ratio when the off-axis drift is downward (dy >= 0).
/// A thumb swiping in from a side bezel while that same hand is still
/// gripping the device naturally arcs toward the bottom of the screen
/// rather than travelling dead-level - a lower ratio here permits a much
/// larger downward dy for the same dx (0.5 is roughly a 63° cone below
/// horizontal, versus swipe_straightness_ratio's 45°). Upward drift keeps
/// the stricter general ratio: an upward-arcing thumb swipe off a side
/// edge is not an ergonomic pattern real grips produce, so there is
/// nothing to accommodate there.
auto constexpr swipe_downward_ratio = 0.5f;

}

gp::WindowManager::WindowManager(WindowManagerTools const& tools, ShellIpc& ipc) :
    MinimalWindowManager{tools},
    ipc{ipc},
    multi_app{multi_app_enabled()}
{
    std::cerr << "handheld: multi-app " << (multi_app ? "enabled" : "disabled") << '\n';
}

bool gp::WindowManager::is_shell_surface(WindowSpecification const& spec)
{
    // Layer-shell surfaces (our wallpaper and overlay) arrive with an explicit
    // depth layer outside the application band, and/or the "attached" state.
    if (spec.state().is_set() && spec.state().value() == mir_window_state_attached)
        return true;

    if (spec.depth_layer().is_set() && spec.depth_layer().value() != mir_depth_layer_application)
        return true;

    return false;
}

bool gp::WindowManager::is_application_window(WindowInfo const& info)
{
    if (info.depth_layer() != mir_depth_layer_application)
        return false;

    if (info.state() == mir_window_state_attached)
        return false;

    switch (info.type())
    {
    case mir_window_type_normal:
    case mir_window_type_freestyle:
        return true;
    default:
        return false;
    }
}

bool gp::WindowManager::is_dialog_window(WindowInfo const& info)
{
    if (info.depth_layer() != mir_depth_layer_application)
        return false;

    if (info.state() == mir_window_state_attached)
        return false;

    switch (info.type())
    {
    case mir_window_type_dialog:
    case mir_window_type_utility:
        return true;
    default:
        return false;
    }
}

auto gp::WindowManager::centered_top_left(mir::geometry::Rectangle const& output, mir::geometry::Size const& size)
    -> mir::geometry::Point
{
    return mir::geometry::Point{
        output.top_left.x.as_int() + (output.size.width.as_int() - size.width.as_int()) / 2,
        output.top_left.y.as_int() + (output.size.height.as_int() - size.height.as_int()) / 2};
}

auto gp::WindowManager::place_new_window(
    ApplicationInfo const& app_info, WindowSpecification const& requested_specification)
    -> WindowSpecification
{
    auto spec = MinimalWindowManager::place_new_window(app_info, requested_specification);

    if (is_shell_surface(requested_specification))
        return spec;

    auto const type = spec.type().is_set() ? spec.type().value() : mir_window_type_normal;

    if (type == mir_window_type_normal || type == mir_window_type_freestyle)
    {
        // Everything the user launches owns the whole screen.
        spec.state() = mir_window_state_fullscreen;
        spec.server_side_decorated() = false;
        spec.top_left() = mir::geometry::Point{0, 0};
        spec.size() = tools.active_output().size;
    }
    else if (type == mir_window_type_dialog || type == mir_window_type_utility)
    {
        // Keep transient chrome usable by centring it on the screen. Most
        // clients (zenity included) don't know their own size until after
        // this first negotiation, so this is best-effort here; the real fix
        // for those is the recentre in handle_window_ready below, once the
        // client has committed a buffer and its size is actually known.
        if (spec.size().is_set())
            spec.top_left() = centered_top_left(tools.active_output(), spec.size().value());
        spec.server_side_decorated() = false;
    }

    return spec;
}

void gp::WindowManager::make_fullscreen(WindowInfo& window_info)
{
    if (window_info.state() == mir_window_state_fullscreen)
        return;

    WindowSpecification spec;
    spec.state() = mir_window_state_fullscreen;
    tools.place_and_size_for_state(spec, window_info);
    tools.modify_window(window_info, spec);
}

void gp::WindowManager::center_window(WindowInfo& window_info)
{
    WindowSpecification spec;
    spec.top_left() = centered_top_left(tools.active_output(), window_info.window().size());
    tools.modify_window(window_info, spec);
}

void gp::WindowManager::handle_window_ready(WindowInfo& window_info)
{
    if (is_application_window(window_info))
        make_fullscreen(window_info);
    else if (is_dialog_window(window_info))
    {
        // By the time a window is "ready" its client has committed a real
        // buffer, so its size is known even for the zenity-style dialogs
        // that had none to offer place_new_window above - recentre now
        // using that actual size rather than leaving it wherever the
        // toolkit/base class defaulted it.
        center_window(window_info);
    }

    MinimalWindowManager::handle_window_ready(window_info);

    if (is_application_window(window_info))
    {
        // Explicit, rather than trusting the base class to have done it:
        // some clients (observed with Steam/Steam Input games) never see a
        // clean "this window is now active" transition at launch without
        // this, and Steam Input in particular decides when to switch from
        // its desktop control scheme to the game's own bindings based on
        // that transition - without it, the previous scheme stays active
        // and every axis reads as whatever it was bound to (typically felt
        // as a stuck/full-deflection stick). A manual Alt-Tab masks this,
        // because Alt-Tab already does its own explicit focus change - so
        // the fix is to make every new game window's *first* appearance
        // behave the same way a later Alt-Tab into it already does.
        tools.select_active_window(window_info.window());
    }
}

void gp::WindowManager::handle_modify_window(
    WindowInfo& window_info, WindowSpecification const& modifications)
{
    auto spec = modifications;

    // Applications do not get to un-fullscreen or minimize themselves; a windowed
    // or minimized app on a handheld breaks window management.
    if (is_application_window(window_info))
    {
        if (spec.state().is_set() && spec.state().value() != mir_window_state_fullscreen)
        {
            spec.state() = mir_window_state_fullscreen;
        }
        // Nor move/resize themselves: fullscreen state owns the geometry.
        // Only guarding state above let a bare move straight through -
        // observed with Steam Big Picture on exiting a game: SDL re-applies
        // its SDL_WINDOWPOS_CENTERED position for its original 1280x800
        // size, i.e. an X11 ConfigureRequest to (320,200) on a 1920x1200
        // screen, which left the still-1920x1200 window shoved down and
        // right with the wallpaper showing above and to its left.
        // (Reset to unset rather than consume(): mir::optional_value's
        // consume() is a fatal error on an already-unset value, which
        // most modify requests - title changes and the like - are.)
        spec.top_left() = mir::optional_value<mir::geometry::Point>{};
        spec.size() = mir::optional_value<mir::geometry::Size>{};
        spec.server_side_decorated() = false;
    }
    else if (is_dialog_window(window_info) && spec.size().is_set())
    {
        // Recentre on self-resize (e.g. zenity's "Details" disclosure
        // triangle growing the window), so it doesn't drift off-centre as
        // its content changes after the initial placement above.
        spec.top_left() = centered_top_left(tools.active_output(), spec.size().value());
    }

    MinimalWindowManager::handle_modify_window(window_info, spec);
}

void gp::WindowManager::advise_new_window(WindowInfo const& window_info)
{
    MinimalWindowManager::advise_new_window(window_info);

    if (is_dialog_window(window_info))
    {
        // Floating dialogs need the shell's fullscreen overlay out of the
        // way just as much as a real application window does - notably, a
        // splash-style dialog can appear and be gone before any
        // application window ever exists (observed with Steam's own
        // "Steam is starting..." zenity splash, which is killed right
        // before Steam's real window maps), so this can't wait for the
        // apps-present/overlay-hide pair below, and can't reuse it either:
        // apps-present latches "an app is running" until an *application*
        // window closes, which a dialog-only launch would never do.
        dialog_windows.insert(window_info.window());
        ipc.send("overlay-hide-transient");
        return;
    }

    if (!is_application_window(window_info))
    {
        // Shell layer-shell surfaces (wallpaper, launcher overlay, OSK) -
        // same explicit focus transition as application windows get just
        // below, and originally added for the identical reason: an MSI
        // Claw in its firmware "Desktop Mode" reports its d-pad as plain
        // KEY_LEFT/RIGHT/UP/DOWN scancodes over a separate keyboard HID
        // interface, and without real Wayland keyboard focus on this
        // surface those events have nowhere to go.
        //
        // **2026-09-05: confirmed this does not actually fix that case.**
        // A disciplined re-test (DIAG logging on both sides of the
        // Wayland boundary - this call site, and shell/src/main.rs's
        // on_overlay_key()) showed this branch and select_active_window()
        // both running exactly as expected on every fresh Home overlay,
        // while GTK's own EventControllerKey on that same window never
        // saw a single key event. So select_active_window() does not
        // reliably grant real Wayland keyboard focus to a layer-shell
        // surface the way it does an xdg-toplevel application window - a
        // genuine, still-unresolved Mir/miral-level gap, not something
        // fixed here. gamepad-shell no longer depends on this for real
        // MSI Claw input (gamepadd/src/msi_claw.rs now targets XInput
        // Mode instead, where the controller's own joystick evdev node
        // carries real d-pad/button data directly, bypassing Wayland
        // keyboard focus entirely - see that module's own doc comment).
        // This call is left in place since it is still harmless and may
        // still help ordinary application windows/dialogs in ways this
        // investigation didn't specifically test, but a laptop keyboard
        // exercising on_overlay_key()'s own "keyboard equivalents for
        // testing without a controller" path would hit this exact same
        // unresolved gap.
        tools.select_active_window(window_info.window());
        return;
    }

    auto const was_empty = app_windows.empty();
    app_windows.insert(window_info.window());

    // Order matters: the shell refuses to hide its overlay while it believes
    // nothing is running, because that would strand the user on the
    // wallpaper. Tell it an app exists before asking it to get out of the way.
    if (was_empty)
    {
        ipc.send("apps-present");
        if (apps_present_callback)
            apps_present_callback(true);
    }

    ipc.send("overlay-hide");
}

void gp::WindowManager::advise_delete_window(WindowInfo const& window_info)
{
    MinimalWindowManager::advise_delete_window(window_info);

    if (dialog_windows.erase(window_info.window()) != 0)
    {
        // Only step in if that dialog was the only thing on screen - if an
        // application window is still up underneath, the overlay must stay
        // out of its way exactly as before.
        if (dialog_windows.empty() && app_windows.empty())
            ipc.send("home-show");
        return;
    }

    if (app_windows.erase(window_info.window()) == 0)
        return;

    if (last_active_app == window_info.window())
        last_active_app = {};

    if (app_windows.empty())
    {
        // Nothing left to look at: fall back to the launcher rather than
        // leaving the user staring at the wallpaper with no way back.
        ipc.send("apps-empty");
        ipc.send("home-show");
        if (apps_present_callback)
            apps_present_callback(false);
    }
}

void gp::WindowManager::set_apps_present_callback(std::function<void(bool)> callback)
{
    apps_present_callback = std::move(callback);
}

void gp::WindowManager::advise_focus_gained(WindowInfo const& window_info)
{
    MinimalWindowManager::advise_focus_gained(window_info);

    if (is_application_window(window_info))
        last_active_app = window_info.window();
}

/// The "soft pause": a game that is covered by a full-screen shell view
/// (Home, switcher, Settings, Store) should see itself lose focus, the
/// same signal a desktop gives it when another window is raised - SDL
/// and most engines turn that into "pause and/or mute" on their own. The
/// Quick Access Menu is meant to be glanced at mid-game, so it must not
/// trigger that.
///
/// Mapping the overlay already covers the common case on its own: the
/// shell maps it with exclusive keyboard interactivity for a full view,
/// which makes it the active window (see advise_new_window()), and with
/// none for the QAM, which leaves the game active. What mapping cannot
/// cover is a view change while the overlay stays mapped (QAM -> Home):
/// changing a mapped layer surface's keyboard interactivity does not move
/// focus in Mir (checked nested). So "full" clears focus outright when a
/// game still has it, and "qam"/"hidden" hand it back - but only when
/// focus is empty, i.e. only undoing what "full" did; anything else
/// (the overlay itself unmapping, the switcher activating a different
/// app) is already handled by Mir's own refocus or the shell's request.
void gp::WindowManager::set_overlay_state(OverlayState state)
{
    static bool const debug_focus = getenv("GAMEPAD_DEBUG_FOCUS") != nullptr;

    overlay_state = state;
    auto const active = tools.active_window();

    if (state == OverlayState::full)
    {
        if (active && is_application_window(tools.info_for(active)))
        {
            if (debug_focus)
                std::cerr << "handheld: overlay covers the game, deactivating it\n";
            tools.select_active_window(miral::Window{});
        }
        return;
    }

    if (!active && last_active_app && app_windows.count(last_active_app))
    {
        if (debug_focus)
            std::cerr << "handheld: game uncovered, reactivating it\n";
        tools.select_active_window(last_active_app);
    }
}

bool gp::WindowManager::has_application_windows() const
{
    return !app_windows.empty();
}

void gp::WindowManager::close_active_application()
{
    if (auto const window = tools.active_window())
    {
        auto& info = tools.info_for(window);
        if (is_application_window(info))
            tools.ask_client_to_close(window);
    }
}

/// See this method's own doc comment in window_manager.h for why it exists
/// apart from the base class's handle_touch_event().
///
/// Recognizes at most one gesture at a time: a fresh touch landing inside
/// the left/right/top/bottom edge band starts tracking it (and is
/// swallowed immediately - see the comment on that branch below for why),
/// further movement of that same touch past swipe_commit_fraction fires
/// the matching IPC command once, and lifting it ends tracking. Any other
/// touch - before, during, or after - is left alone.
///
/// Edge-to-destination mapping: left -> switcher (multi-app mode only;
/// otherwise the left edge is not a gesture band), right -> QAM,
/// top (swipe down) -> Home, bottom (swipe up) -> OSK. The OSK's own
/// physical button (the "hamburger"/three-bars button most controllers
/// ship) is a button plenty of games bind for their own in-game menu, so -
/// like Guide's own tap/hold meanings, see device_profile.rs's
/// Quirks::disable_button_overlay_shortcuts - it is not wired to the OSK
/// at all on a known handheld's own built-in pad, leaving this bottom-edge
/// swipe as that device's only way to reach it.
///
/// Also drives the shell's on-screen guide (edge_gesture_overlay.rs) over
/// the same control socket - the shell has no way to see these touches
/// itself (see this method's own doc comment in window_manager.h), so it
/// relies entirely on this method telling it what to draw:
///   "edge-gesture-start <edge> <x> <y> <remaining>" - moved guide_reveal_fraction in
///   "edge-gesture-update <x> <y> <remaining>"        - still tracking, not yet fired
///   "edge-gesture-end"                               - fired, lost, or lifted
/// None of these are sent for a touch that never moves guide_reveal_fraction
/// inward (e.g. a tap on a game's button inside the edge band); "start"
/// carries the original touch-down point, not the current one.
/// <edge> is one of left/right/top/bottom; <x>/<y> are the touch's current
/// position as a 0..1 fraction of the output's width/height; <remaining>
/// is how much farther along the gesture's primary axis the touch still
/// has to travel before it fires, as a 0..1 fraction of that axis's own
/// dimension (width for left/right, height for top/bottom) - i.e. what the
/// shell needs to size the "swipe this much farther" guide arrow.
/// "start" carries its own <remaining> (always the full commit distance, since
/// no distance has been covered yet) rather than leaving the shell to
/// assume a value for the gap before the first "update" arrives - the
/// first frame drawn must already be correct, since a real swipe can fire
/// before a second message ever arrives.
bool gp::WindowManager::handle_edge_gesture_touch(MirTouchEvent const* event)
{
    // GAMEPAD_DEBUG_TOUCH=1 traces gesture tracking start/commit/end live -
    // same "invisible when it goes wrong" reasoning as GAMEPAD_DEBUG_KEYS
    // above, since an edge swipe that doesn't register looks identical to
    // a stray touch that was never meant to be one.
    static bool const debug_touch = getenv("GAMEPAD_DEBUG_TOUCH") != nullptr;

    // Only while a game, not the shell's own overlay, has focus. Logged
    // only for a fresh down (not every move/up) so this doesn't spam once
    // per touch sample while the shell's own UI is being used normally.
    // overlay_state matters too: the QAM leaves the game focused (see
    // set_overlay_state()), but its panel still needs ordinary touches
    // near the right edge rather than having them swallowed as a swipe.
    auto const active_window = tools.active_window();
    if (overlay_state != OverlayState::hidden ||
        !active_window || !is_application_window(tools.info_for(active_window)))
    {
        if (debug_touch && mir_touch_event_point_count(event) > 0 &&
            mir_touch_event_action(event, 0) == mir_touch_action_down)
            std::cerr << "handheld: touch down ignored, active window is not a game"
                         " (shell overlay likely still focused)\n";
        return false;
    }

    auto const output = tools.active_output();
    auto const width = static_cast<float>(output.size.width.as_int());
    auto const height = static_cast<float>(output.size.height.as_int());
    // Band, reveal and commit distances are all measured against the
    // shorter dimension so they are the same physical size on every edge -
    // see edge_band_fraction's own doc comment.
    auto const short_side = std::min(width, height);
    auto const commit_px = short_side * swipe_commit_fraction;
    auto const point_count = mir_touch_event_point_count(event);

    // Named apart from EdgeGesture::Edge's own enumerators (a case label
    // can't double as a string), and local rather than a free function
    // since EdgeGesture is a private nested type - only a member sees it.
    auto const edge_name = [](EdgeGesture::Edge edge) -> char const* {
        switch (edge)
        {
        case EdgeGesture::Edge::left: return "left";
        case EdgeGesture::Edge::right: return "right";
        case EdgeGesture::Edge::top: return "top";
        case EdgeGesture::Edge::bottom: return "bottom";
        case EdgeGesture::Edge::none: return "none";
        }
        return "none";
    };

    if (edge_gesture.active)
    {
        for (unsigned int i = 0; i < point_count; ++i)
        {
            if (mir_touch_event_id(event, i) != edge_gesture.id)
                continue;

            if (mir_touch_event_action(event, i) == mir_touch_action_up)
            {
                if (debug_touch)
                    std::cerr << "handheld: edge gesture ended (touch up), fired="
                              << edge_gesture.fired << '\n';
                if (edge_gesture.revealed)
                    ipc.send("edge-gesture-end");
                edge_gesture = {};
                return true;
            }

            if (!edge_gesture.fired)
            {
                auto const x = mir_touch_event_axis_value(event, i, mir_touch_axis_x);
                auto const y = mir_touch_event_axis_value(event, i, mir_touch_axis_y);
                auto const dx = x - edge_gesture.start_x;
                auto const dy = y - edge_gesture.start_y;

                // "-show", not "-toggle": a swipe gives no feedback for
                // which state it's about to land on the way a deliberate
                // keypress does, so repeated swipes in the same direction
                // need to reliably land on "showing" rather than
                // alternate open/closed the way a second toggle would -
                // see show_qam()'s doc comment in shell/src/main.rs.
                // switcher-next already has this property for free (it
                // steps forward rather than closing), so it's unchanged.
                char const* command = nullptr;
                // Primary-axis progress and its dimension, filled in by
                // every switch case below regardless of whether it also
                // fires a command - what edge-gesture-update's own
                // "remaining" field is computed from, and (unlike the
                // straightness check right next to each case) not
                // conditioned on the swipe currently being on-axis, so the
                // shell's guide arrow keeps tracking distance-to-fire even
                // while the drag is temporarily outside the cone below.
                float primary_delta = 0;
                float primary_dimension = width;

                switch (edge_gesture.edge)
                {
                case EdgeGesture::Edge::left:
                {
                    primary_delta = dx;
                    primary_dimension = width;
                    auto const ratio = dy >= 0 ? swipe_downward_ratio : swipe_straightness_ratio;
                    if (dx > commit_px && dx > ratio * std::abs(dy))
                        command = "switcher-next";
                    break;
                }
                case EdgeGesture::Edge::right:
                {
                    primary_delta = -dx;
                    primary_dimension = width;
                    auto const ratio = dy >= 0 ? swipe_downward_ratio : swipe_straightness_ratio;
                    if (-dx > commit_px && -dx > ratio * std::abs(dy))
                        command = "qam-show";
                    break;
                }
                case EdgeGesture::Edge::top:
                    primary_delta = dy;
                    primary_dimension = height;
                    if (dy > commit_px && dy > swipe_straightness_ratio * std::abs(dx))
                        command = "home-show";
                    break;
                case EdgeGesture::Edge::bottom:
                    primary_delta = -dy;
                    primary_dimension = height;
                    if (-dy > commit_px && -dy > swipe_straightness_ratio * std::abs(dx))
                        command = "osk-show";
                    break;
                case EdgeGesture::Edge::none:
                    break;
                }

                if (command)
                {
                    edge_gesture.fired = true;
                    if (debug_touch)
                        std::cerr << "handheld: edge gesture fired, sending " << command
                                  << " (dx=" << dx << " dy=" << dy << ")\n";
                    ipc.send(command);
                    // The gesture is done; the shell's guide should
                    // disappear immediately rather than linger showing
                    // the last pre-fire frame until the finger actually
                    // lifts.
                    if (edge_gesture.revealed)
                        ipc.send("edge-gesture-end");
                    edge_gesture.revealed = false;
                }
                else if (!edge_gesture.revealed && primary_delta < short_side * guide_reveal_fraction)
                {
                    // Not far enough inward yet to look like a swipe
                    // rather than a tap - keep the guide hidden.
                }
                else
                {
                    if (!edge_gesture.revealed)
                    {
                        edge_gesture.revealed = true;
                        if (debug_touch)
                            std::cerr << "handheld: edge gesture guide revealed (dx=" << dx << " dy=" << dy
                                      << ")\n";

                        // From the original touch-down point, not the
                        // current one, so the guide's target line still
                        // measures the full commit distance from where
                        // the swipe actually began; the update right
                        // below then moves the ring to the touch.
                        std::ostringstream start;
                        start.precision(4);
                        start << std::fixed << "edge-gesture-start " << edge_name(edge_gesture.edge) << ' '
                              << (edge_gesture.start_x / width) << ' ' << (edge_gesture.start_y / height) << ' '
                              << (commit_px / primary_dimension);
                        ipc.send(start.str());
                    }

                    auto const remaining = std::clamp(commit_px - primary_delta, 0.0f, commit_px) / primary_dimension;

                    std::ostringstream out;
                    out.precision(4);
                    out << std::fixed << "edge-gesture-update " << (x / width) << ' ' << (y / height) << ' '
                        << remaining;
                    ipc.send(out.str());
                }
            }

            return true;
        }

        // The tracked touch isn't part of this frame at all - treat that
        // the same as it lifting, rather than leaving tracking stuck on.
        if (debug_touch)
            std::cerr << "handheld: edge gesture lost its tracked touch, resetting\n";
        if (edge_gesture.revealed)
            ipc.send("edge-gesture-end");
        edge_gesture = {};
        return false;
    }

    // Not currently tracking anything: a fresh down inside an edge band
    // starts tracking it. Swallowed immediately, before any swipe is
    // confirmed - once a touch reaches the game there is no way to retract
    // it if a gesture is recognized a few events later, which would leave
    // the game's own touch handling with a stuck contact. A tap that lands
    // in the band but never develops into a swipe is simply absorbed with
    // no effect, the same trade real platforms' own reserved edge zones
    // make.
    //
    // Only ever a candidate when it is the *only* touch on the panel: the
    // hand performing the swipe is also gripping the device, so a thumb or
    // palm resting near a bezel can put down a stray contact in an edge
    // band moments before, or during, the real swipe. Without this check
    // that stray touch - not the swipe - claims the one tracking slot
    // above and silently eats every real attempt until it lifts.
    if (point_count != 1)
    {
        if (debug_touch && point_count > 1)
            std::cerr << "handheld: " << point_count
                      << " touches on screen, ignoring any edge-band down until only one remains\n";
        return false;
    }

    for (unsigned int i = 0; i < point_count; ++i)
    {
        if (mir_touch_event_action(event, i) != mir_touch_action_down)
            continue;

        auto const x = mir_touch_event_axis_value(event, i, mir_touch_axis_x);
        auto const y = mir_touch_event_axis_value(event, i, mir_touch_axis_y);

        auto const band = short_side * edge_band_fraction;
        auto edge = EdgeGesture::Edge::none;
        if (multi_app && x < band)
            edge = EdgeGesture::Edge::left;
        else if (x > width - band)
            edge = EdgeGesture::Edge::right;
        else if (y < band)
            edge = EdgeGesture::Edge::top;
        else if (y > height - band)
            edge = EdgeGesture::Edge::bottom;

        if (edge == EdgeGesture::Edge::none)
        {
            if (debug_touch)
                std::cerr << "handheld: touch down at (" << x << ',' << y << ") on a "
                          << width << 'x' << height << " output - outside every edge band, ignored\n";
            continue;
        }

        if (debug_touch)
            std::cerr << "handheld: edge gesture tracking started, edge="
                      << static_cast<int>(edge) << " at (" << x << ',' << y << ")\n";

        edge_gesture = EdgeGesture{
            .active = true,
            .id = mir_touch_event_id(event, i),
            .edge = edge,
            .start_x = x,
            .start_y = y,
            .fired = false};

        // Nothing is sent to the shell yet - "edge-gesture-start" waits
        // until the touch has moved guide_reveal_fraction inward (see the
        // tracking branch above), so a tap here shows no guide.
        return true;
    }

    return false;
}

bool gp::WindowManager::handle_global_event(MirEvent const* raw_event)
{
    if (mir_event_get_type(raw_event) != mir_event_type_input)
        return false;

    auto const* input_event = mir_event_get_input_event(raw_event);

    if (mir_input_event_get_type(input_event) == mir_input_event_type_touch)
        return handle_edge_gesture_touch(mir_input_event_get_touch_event(input_event));

    if (mir_input_event_get_type(input_event) != mir_input_event_type_key)
        return false;

    auto const* event = mir_input_event_get_keyboard_event(input_event);

    auto const action = mir_keyboard_event_action(event);
    auto const keysym = mir_keyboard_event_keysym(event);
    auto const modifiers = mir_keyboard_event_modifiers(event) & modifier_mask;

    // The Claw 8 EX's Share button is sent as the chord F15+G (shell side:
    // shell/profiles/msi-claw-8.toml). The shell reads it from evdev itself;
    // here the G is swallowed so it doesn't also type into the focused app.
    static bool share_chord_f15_down = false;
    if (keysym == XKB_KEY_XF86Launch6)
        share_chord_f15_down = action != mir_keyboard_action_up;
    else if (share_chord_f15_down && (keysym == XKB_KEY_g || keysym == XKB_KEY_G))
        return true;

    // Shortcut handling is invisible when it goes wrong: the key simply
    // reaches the application instead. GAMEPAD_DEBUG_KEYS=1 logs what
    // the compositor received, and adds function-key aliases for the
    // shortcuts a host desktop grabs before a nested session can see them
    // (GNOME takes Alt-Tab and Super, so neither works when nested).
    static bool const debug_keys = getenv("GAMEPAD_DEBUG_KEYS") != nullptr;

    if (debug_keys)
    {
        std::cerr << "handheld: key action=" << action
                  << " keysym=0x" << std::hex << keysym << std::dec
                  << " modifiers=0x" << std::hex << modifiers << std::dec << '\n';

        if (action == mir_keyboard_action_down)
        {
            switch (keysym)
            {
            case XKB_KEY_F9:
                if (!multi_app)
                    break;
                ipc.send("switcher-next");
                return true;
            case XKB_KEY_F10:
                if (!multi_app)
                    break;
                ipc.send("switcher-commit");
                return true;
            case XKB_KEY_F11:
                ipc.send("osk-toggle");
                return true;
            case XKB_KEY_F12:
                ipc.send("home-toggle");
                return true;
            default:
                break;
            }
        }
    }

    // Alt-Tab: cycle while Alt is held, commit when it is released. This is
    // the keyboard twin of holding the controller's guide button. Left to
    // reach the focused app untouched in single-app mode.
    if (action == mir_keyboard_action_up &&
        (keysym == XKB_KEY_Alt_L || keysym == XKB_KEY_Alt_R || keysym == XKB_KEY_Meta_L))
    {
        if (alt_tab_in_progress)
        {
            alt_tab_in_progress = false;
            ipc.send("switcher-commit");
            return true;
        }
    }

    if (action != mir_keyboard_action_down && action != mir_keyboard_action_repeat)
        return false;

    if (keysym == XKB_KEY_Tab || keysym == XKB_KEY_ISO_Left_Tab)
    {
        if (multi_app && (modifiers & mir_input_event_modifier_alt))
        {
            alt_tab_in_progress = true;
            ipc.send((modifiers & mir_input_event_modifier_shift) ? "switcher-prev" : "switcher-next");
            return true;
        }

        // Ctrl-Tab: the keyboard twin of the controller's Guide+A chord
        // (qam_ui.rs's Quick Access Menu). Needs a *global* binding, not a
        // shell-side key handler like Escape/Up/Down get: the QAM's whole
        // point is opening over a running game, whose window - not the
        // shell's own overlay - holds keyboard focus at that point, so
        // only this prepended filter (see this function's own doc
        // comment) ever sees the keypress at all.
        if (modifiers & mir_input_event_modifier_ctrl)
        {
            ipc.send("qam-toggle");
            return true;
        }
    }

    // Deliberately no binding for XF86Launch6 (KEY_F15) here any more: it
    // used to open the QAM for the Claw's extra button in "Desktop Mode",
    // but the pad runs in XInput mode now, and on the Claw 8 that key is the
    // centre M button, which gamepad-shell reads itself as Guide (see
    // shell/profiles/msi-claw-8.toml). Handling it here as well made every
    // M press open the QAM.

    // The Super key is "home" on a desktop keyboard, mirroring the guide
    // button on a controller.
    if (action == mir_keyboard_action_down &&
        (keysym == XKB_KEY_Super_L || keysym == XKB_KEY_Super_R))
    {
        ipc.send("home-toggle");
        return true;
    }

    if ((modifiers & mir_input_event_modifier_alt) && keysym == XKB_KEY_F4)
    {
        close_active_application();
        return true;
    }

    // Emergency exit for development on a desktop, where there is no power
    // button menu to fall back on.
    if ((modifiers & mir_input_event_modifier_ctrl) && (modifiers & mir_input_event_modifier_alt) &&
        (keysym == XKB_KEY_BackSpace || keysym == XKB_KEY_Delete))
    {
        ipc.send("quit-request");
        return true;
    }

    // Anything else belongs to whatever has focus.
    return false;
}

void gp::WindowManager::handle_shell_command(std::string const& command)
{
    if (command == "close-active")
    {
        close_active_application();
    }
    else if (command == "overlay-state hidden")
    {
        set_overlay_state(OverlayState::hidden);
    }
    else if (command == "overlay-state qam")
    {
        set_overlay_state(OverlayState::qam);
    }
    else if (command == "overlay-state full")
    {
        set_overlay_state(OverlayState::full);
    }
    else if (command == "ping")
    {
        ipc.send("pong");
    }
    else
    {
        std::cerr << "handheld: unknown shell command: " << command << '\n';
    }
}
