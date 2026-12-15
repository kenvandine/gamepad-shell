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

#include <cstdint>
#include <functional>
#include <set>

typedef struct MirEvent MirEvent;
typedef struct MirTouchEvent MirTouchEvent;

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
    void advise_focus_gained(miral::WindowInfo const& window_info) override;

    /// Handle a command sent by the shell over the control socket.
    void handle_shell_command(std::string const& command);

    /// Close the focused application window, if any.
    void close_active_application();

    /// True when at least one application (non-shell) window is mapped.
    bool has_application_windows() const;

    /// Called with whether any application window is mapped, each time that
    /// changes. Used to keep the display awake while a game is running even
    /// when it never sends an idle-inhibit request (and the user is not
    /// touching the controller).
    void set_apps_present_callback(std::function<void(bool)> callback);

private:
    ShellIpc& ipc;
    std::function<void(bool)> apps_present_callback;

    /// Application windows currently mapped, most recently added last.
    std::set<miral::Window> app_windows;

    /// Dialog/utility windows currently mapped. Tracked separately from
    /// app_windows: dialogs need the shell overlay out of the way just as
    /// much as an application window does (see advise_new_window), but
    /// must not be able to latch "an app is running" the way app_windows
    /// does - a dialog can appear and disappear (e.g. Steam's startup
    /// zenity splash) without any application window ever existing.
    std::set<miral::Window> dialog_windows;

    /// What the shell's overlay is currently showing, as last reported by
    /// its "overlay-state" command - see handle_shell_command().
    enum class OverlayState { hidden, qam, full };
    OverlayState overlay_state = OverlayState::hidden;

    /// The application window that most recently had focus, so it can be
    /// handed focus back after "overlay-state full" took it away - see
    /// set_overlay_state().
    miral::Window last_active_app;

    /// Applies an "overlay-state" command: deactivates the focused game
    /// while a full-screen shell view covers it, and reactivates it when
    /// the overlay goes away or only the Quick Access Menu is showing.
    void set_overlay_state(OverlayState state);

    /// True while the user is holding Alt during an Alt-Tab gesture.
    bool alt_tab_in_progress = false;

    /// GAMEPAD_MULTI_APP (set from `snap set gamepad-shell multi-app=...`
    /// by gamepad-session). When false, nothing here can reach the
    /// shell's task switcher: no Alt-Tab, no F9/F10 debug aliases, and
    /// the left screen edge is not a gesture band at all.
    bool const multi_app;

    /// Tracks an in-progress screen-edge swipe gesture, if any - see
    /// handle_edge_gesture_touch(). At most one is tracked at a time (the
    /// first touch to land inside an edge band while none is active); other
    /// simultaneous touches are left alone.
    struct EdgeGesture
    {
        enum class Edge { none, left, right, top, bottom };

        bool active = false;
        std::int32_t id = 0;
        Edge edge = Edge::none;
        float start_x = 0;
        float start_y = 0;
        /// Set once this gesture has already sent its IPC command, so a
        /// swipe that keeps moving after crossing the threshold doesn't
        /// send it again before the finger lifts.
        bool fired = false;
        /// Set once "edge-gesture-start" has been sent to the shell - held
        /// back until the touch has moved guide_reveal_fraction inward, so
        /// a tap that never becomes a swipe never shows a guide either.
        bool revealed = false;
    };
    EdgeGesture edge_gesture;

    /// Screen-edge swipe gestures (switcher/QAM/Home/OSK) - the touch twin of
    /// handle_global_event()'s keyboard shortcuts, called from it for
    /// mir_input_event_type_touch events. Named apart from the base class's
    /// own virtual handle_touch_event() (ordinary touch-to-focus dispatch,
    /// which only ever sees touches no client consumed - on a handheld a
    /// fullscreen app always has focus, so exactly like handle_global_event
    /// vs handle_keyboard_event above, it would never see anything here).
    ///
    /// Gated to only recognize gestures while a game, not the shell's own
    /// overlay, has focus - the shell's GTK4 surfaces (e.g. Settings' own
    /// left-edge category rail) need ordinary touch handling instead.
    ///
    /// \return true when the event was consumed and must not reach clients.
    bool handle_edge_gesture_touch(MirTouchEvent const* event);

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
