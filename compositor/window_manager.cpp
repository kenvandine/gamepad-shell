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

#include <cstdlib>
#include <iostream>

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
}

gp::WindowManager::WindowManager(WindowManagerTools const& tools, ShellIpc& ipc) :
    MinimalWindowManager{tools},
    ipc{ipc}
{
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
        // below, and for the identical reason: confirmed live on a real
        // MSI Claw that the very first layer-shell surface Mir ever maps
        // (the launcher overlay, on a cold boot before any game has run)
        // does not reliably receive real Wayland keyboard focus on its
        // own, even though it requests KeyboardMode::Exclusive. This
        // controller reports its d-pad as plain KEY_LEFT/RIGHT/UP/DOWN
        // scancodes over a separate keyboard HID interface (confirmed via
        // raw evdev capture - not BTN_DPAD/ABS_HAT on the joystick
        // interface gamepad.rs reads), so without real focus those key
        // events have nowhere to go and are silently dropped - matching
        // exactly the "d-pad dead in the launcher until some unrelated
        // button is pressed" reports in DPAD_DEBUG_NOTES.md, since
        // Alt-Tab is the one thing already doing its own explicit focus
        // change (see handle_window_ready's own comment on this same
        // shape of bug for application windows).
        tools.select_active_window(window_info.window());
        return;
    }

    auto const was_empty = app_windows.empty();
    app_windows.insert(window_info.window());

    // Order matters: the shell refuses to hide its overlay while it believes
    // nothing is running, because that would strand the user on the
    // wallpaper. Tell it an app exists before asking it to get out of the way.
    if (was_empty)
        ipc.send("apps-present");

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

    if (app_windows.empty())
    {
        // Nothing left to look at: fall back to the launcher rather than
        // leaving the user staring at the wallpaper with no way back.
        ipc.send("apps-empty");
        ipc.send("home-show");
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

bool gp::WindowManager::handle_global_event(MirEvent const* raw_event)
{
    if (mir_event_get_type(raw_event) != mir_event_type_input)
        return false;

    auto const* input_event = mir_event_get_input_event(raw_event);
    if (mir_input_event_get_type(input_event) != mir_input_event_type_key)
        return false;

    auto const* event = mir_input_event_get_keyboard_event(input_event);

    auto const action = mir_keyboard_event_action(event);
    auto const keysym = mir_keyboard_event_keysym(event);
    auto const modifiers = mir_keyboard_event_modifiers(event) & modifier_mask;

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
                ipc.send("switcher-next");
                return true;
            case XKB_KEY_F10:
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
    // the keyboard twin of holding the controller's guide button.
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
        if (modifiers & mir_input_event_modifier_alt)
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

    // The Claw's own second "Menu/View"-style button (not the one already
    // wired to Alt-Tab above) - confirmed live with GAMEPAD_DEBUG_KEYS=1
    // while the controller is in its "Desktop Mode" (see
    // DPAD_DEBUG_NOTES.md): sends this single vendor key, unclaimed by
    // anything else here, no modifier needed. A real button beats
    // Ctrl-Tab above for this controller specifically, since Desktop Mode
    // has no way to hold two keys from one physical press.
    if (keysym == XKB_KEY_XF86Launch6)
    {
        ipc.send("qam-toggle");
        return true;
    }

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
    else if (command == "ping")
    {
        ipc.send("pong");
    }
    else
    {
        std::cerr << "handheld: unknown shell command: " << command << '\n';
    }
}
