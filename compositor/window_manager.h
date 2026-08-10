/*
 * Gamepad Shell - window management policy
 *
 * Copyright (C) 2026 Canonical Ltd.
 * SPDX-License-Identifier: GPL-3.0-or-later
 */
#ifndef GAMEPAD_WINDOW_MANAGER_H
#define GAMEPAD_WINDOW_MANAGER_H

#include <miral/minimal_window_manager.h>
#include <miral/window_manager_tools.h>

#include <mir/geometry/forward.h>

#include <set>

typedef struct MirEvent MirEvent;

namespace gp
{
class ShellIpc;

/**
 * A window management policy for a games handheld.
 *
 * There is no window management in the desktop sense: every application
 * window is fullscreen and undecorated, exactly one is visible at a time,
 * and the shell (a layer-shell client) provides the launcher and switcher
 * on top. Dialogs and menus are left floating and centred so that things
 * like file pickers still work, and - like application windows - they get
 * the shell's overlay out of their way while they exist.
 */
class WindowManager : public miral::MinimalWindowManager
{
public:
    WindowManager(miral::WindowManagerTools const& tools, ShellIpc& ipc);

    auto place_new_window(
        miral::ApplicationInfo const& app_info,
        miral::WindowSpecification const& requested_specification)
        -> miral::WindowSpecification override;

    void handle_window_ready(miral::WindowInfo& window_info) override;
    void handle_modify_window(
        miral::WindowInfo& window_info, miral::WindowSpecification const& modifications) override;

    /// Global shortcut handling.
    ///
    /// This runs from a prepended event filter rather than from
    /// handle_keyboard_event, because the window management policy only sees
    /// key events that no client consumed — and on a handheld a fullscreen
    /// app always has focus, so it would never see anything.
    ///
    /// \return true when the event was consumed and must not reach clients.
    bool handle_global_event(MirEvent const* event);

    void advise_new_window(miral::WindowInfo const& window_info) override;
    void advise_delete_window(miral::WindowInfo const& window_info) override;

    /// Handle a command sent by the shell over the control socket.
    void handle_shell_command(std::string const& command);

    /// Close the focused application window, if any.
    void close_active_application();

    /// True when at least one application (non-shell) window is mapped.
    bool has_application_windows() const;

private:
    ShellIpc& ipc;

    /// Application windows currently mapped, most recently added last.
    std::set<miral::Window> app_windows;

    /// Dialog/utility windows currently mapped. Tracked separately from
    /// app_windows: dialogs need the shell overlay out of the way just as
    /// much as an application window does (see advise_new_window), but
    /// must not be able to latch "an app is running" the way app_windows
    /// does - a dialog can appear and disappear (e.g. Steam's startup
    /// zenity splash) without any application window ever existing.
    std::set<miral::Window> dialog_windows;

    /// True while the user is holding Alt during an Alt-Tab gesture.
    bool alt_tab_in_progress = false;

    static bool is_shell_surface(miral::WindowSpecification const& spec);
    static bool is_application_window(miral::WindowInfo const& info);
    static bool is_dialog_window(miral::WindowInfo const& info);

    /// Compute the top-left needed to centre a window of \p size on \p output.
    static auto centered_top_left(mir::geometry::Rectangle const& output, mir::geometry::Size const& size)
        -> mir::geometry::Point;

    void make_fullscreen(miral::WindowInfo& window_info);
    void center_window(miral::WindowInfo& window_info);
};
}

#endif // GAMEPAD_WINDOW_MANAGER_H
