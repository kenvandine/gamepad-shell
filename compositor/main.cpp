/*
 * Gamepad Shell - Mir based compositor for gaming handhelds
 *
 * Copyright (C) 2026 Canonical Ltd.
 * SPDX-License-Identifier: GPL-3.0-or-later
 */
#include "frame_timing.h"
#include "window_manager.h"
#include "shell_ipc.h"
#include "timing_renderer.h"

#include <miral/application.h>
#include <miral/configuration_option.h>
#include <miral/cursor_theme.h>
#include <miral/custom_renderer.h>
#include <miral/display_configuration.h>
#include <miral/display_configuration_option.h>
#include <miral/external_client.h>
#include <miral/keymap.h>
#include <miral/prepend_event_filter.h>
#include <miral/runner.h>
#include <miral/set_window_management_policy.h>
#include <miral/wayland_extensions.h>
#include <miral/x11_support.h>

#include <mir/graphics/platform.h>
#include <mir/renderer/gl/gl_surface.h>
#include <mir/server.h>
#include <mir/shell/idle_handler.h>
#include <mir/renderers/gl/renderer.h>
#include <mir/thread_name.h>

#include <algorithm>
#include <cctype>
#include <chrono>
#include <climits>
#include <cstdio>
#include <cstdlib>
#include <filesystem>
#include <fstream>
#include <iostream>
#include <memory>
#include <optional>
#include <sstream>
#include <string>
#include <thread>
#include <unistd.h>
#include <vector>

namespace
{
auto executable_of(pid_t pid) -> std::string
{
    char link[64];
    std::snprintf(link, sizeof(link), "/proc/%d/exe", pid);

    char target[PATH_MAX];
    auto const len = ::readlink(link, target, sizeof(target) - 1);
    if (len <= 0)
        return {};

    target[len] = '\0';
    return target;
}

/// True if a still-alive process named "Xwayland" has `parent_pid` as its
/// parent. Used by main()'s Xwayland watchdog - see its own comment for
/// why: MirAL's XWaylandConnector has no mechanism of its own to notice
/// the Xwayland process it forked dying after a successful start, so this
/// compositor has to watch for it externally via /proc instead.
auto xwayland_child_running(pid_t parent_pid) -> bool
{
    std::error_code ec;
    for (auto const& entry : std::filesystem::directory_iterator{"/proc", ec})
    {
        auto const name = entry.path().filename().string();
        if (name.empty() || !std::all_of(name.begin(), name.end(), [](unsigned char c) { return std::isdigit(c); }))
            continue;

        std::ifstream status{entry.path() / "status"};
        std::string line;
        bool is_xwayland = false;
        pid_t ppid = -1;
        while (std::getline(status, line))
        {
            if (line.rfind("Name:", 0) == 0)
                is_xwayland = line.find("Xwayland") != std::string::npos;
            else if (line.rfind("PPid:", 0) == 0)
                ppid = std::atoi(line.c_str() + 5);
        }

        if (is_xwayland && ppid == parent_pid)
            return true;
    }
    return false;
}

/// Shell privileges are granted on the executable behind the connection, not
/// on a name a client could claim for itself.
auto is_our_shell(miral::Application const& app, std::string const& shell_binary) -> bool
{
    if (!app)
        return false;

    auto const pid = miral::pid_of(app);
    if (pid <= 0)
        return false;

    return !shell_binary.empty() && executable_of(pid) == shell_binary;
}

/// Formats a frame-timing snapshot as the single space-separated
/// key=value line the "perf-report" IPC command sends back - see that
/// command's doc comment in main() for the reasoning.
auto format_stats(gp::FrameTimingStats const& stats) -> std::string
{
    std::ostringstream out;
    out.precision(2);
    out << std::fixed;
    out << "perf-report count=" << stats.count
        << " mean_ms=" << stats.mean_ms
        << " min_ms=" << stats.min_ms
        << " max_ms=" << stats.max_ms
        << " p99_ms=" << stats.p99_ms
        << " p999_ms=" << stats.p999_ms;
    return out.str();
}

/// Formats a histogram snapshot as "perf-histogram <bucket_width_ms>
/// <count>,<count>,..." - comma-joined so a single split on whitespace
/// still separates the header fields from the (variable-length) bucket
/// list cleanly.
auto format_histogram(gp::FrameTimingHistogram const& histogram) -> std::string
{
    std::ostringstream out;
    out.precision(2);
    out << std::fixed;
    out << "perf-histogram " << histogram.bucket_width_ms << " ";
    for (std::size_t i = 0; i < histogram.counts.size(); i++)
    {
        if (i != 0)
            out << ",";
        out << histogram.counts[i];
    }
    return out.str();
}

auto format_capture_state(bool enabled) -> std::string
{
    return std::string{"perf-capture-state "} + (enabled ? "on" : "off");
}
}

int main(int argc, char const* argv[])
{
    miral::MirRunner runner{argc, argv};

    // MirAL's XWaylandConnector lazily forks Xwayland on the first X11
    // connection attempt, then hands it the listening sockets directly
    // (Xwayland, not Mir, calls accept() on them from then on). If that
    // Xwayland process later dies on its own, nothing in Mir notices:
    // there is no SIGCHLD/pidfd watch anywhere in its frontend, so it
    // just leaves its XWaylandServer pointing at a dead process forever,
    // and every later X11 client fails to connect for the rest of this
    // session - confirmed live debugging a gamepad-minecraft crash where
    // only reinstalling/reverting gamepad-shell (which really just
    // restarted this process) ever recovered it, regardless of which
    // build was installed.
    //
    // We can't patch Mir's own frontend from here, so the recovery is
    // coarser: watch our own child processes for an "Xwayland" that
    // disappears after having been seen running, and fail out with a
    // non-zero exit so restart-condition: on-failure (snap/snapcraft.yaml)
    // restarts the whole session - the same recovery manual testing
    // already confirmed works, just automatic instead of requiring
    // someone to notice and SSH in.
    std::thread xwayland_watchdog{[]
        {
            mir::set_thread_name("Xwayland watchdog");
            auto const self_pid = getpid();
            bool seen_running = false;
            while (true)
            {
                std::this_thread::sleep_for(std::chrono::seconds(5));
                if (xwayland_child_running(self_pid))
                {
                    seen_running = true;
                }
                else if (seen_running)
                {
                    std::cerr << "handheld: Xwayland exited unexpectedly; restarting the session to recover\n";
                    std::_Exit(1);
                }
            }
        }};
    xwayland_watchdog.detach();

    miral::ExternalClientLauncher external_client;
    gp::ShellIpc ipc{runner};

    miral::DisplayConfiguration display_config{runner};

    // Always capturing, regardless of whether anything is asking for the
    // data right now - see frame_timing.h's doc comment for the
    // thread-safety/overhead reasoning, and TimingRenderer for where
    // record_frame() actually gets called from.
    gp::FrameTimingRecorder frame_timing;

    miral::CustomRenderer const custom_renderer{
        [&frame_timing](
            std::unique_ptr<mir::graphics::gl::OutputSurface> output_surface,
            std::shared_ptr<mir::graphics::GLRenderingProvider> gl_provider) -> std::unique_ptr<mir::renderer::Renderer>
        {
            // The same concrete renderer Mir uses by default when no
            // miral::CustomRenderer is installed at all - constructed
            // directly rather than via mir::renderer::gl::RendererFactory,
            // whose create_renderer_for() is declared in the installed
            // headers but not actually exported from libmirplatform on
            // this build (a link error, checked).
            auto inner = std::make_unique<mir::renderer::gl::Renderer>(std::move(gl_provider), std::move(output_surface));
            return std::make_unique<gp::TimingRenderer>(std::move(inner), frame_timing);
        }};

    // miral::DisplayConfiguration has no getter for the active layout, only
    // select_layout()/list_layouts(), so this mirrors what
    // display_config.layout_option() itself resolves MIR_SERVER_DISPLAY_LAYOUT
    // (or --display-layout) to at startup: "default" when neither is given.
    std::string current_layout = "default";
    if (auto const env_layout = getenv("MIR_SERVER_DISPLAY_LAYOUT"))
        current_layout = env_layout;

    std::string shell_binary = GAMEPAD_SHELL_BINARY;
    if (auto const override_path = getenv("GAMEPAD_SHELL_BINARY"))
        shell_binary = override_path;

    // Only the shell may drive the surface stack or enumerate other clients'
    // windows. Games get the ordinary desktop extension set.
    auto const shell_only = [&shell_binary](miral::WaylandExtensions::EnableInfo const& info)
    {
        return is_our_shell(info.app(), shell_binary);
    };

    miral::WaylandExtensions extensions;
    extensions
        .conditionally_enable(miral::WaylandExtensions::zwlr_layer_shell_v1, shell_only)
        .conditionally_enable(miral::WaylandExtensions::zwlr_foreign_toplevel_manager_v1, shell_only)
        // Lets the shell type into whatever surface has keyboard focus, for
        // its on-screen keyboard. Restricted to the shell for the same
        // reason as the other two: an arbitrary client should not get to
        // synthesise keystrokes into other applications.
        .conditionally_enable(miral::WaylandExtensions::zwp_virtual_keyboard_manager_v1, shell_only)
        // Lets the shell drive the pointer with the left stick, for desktop
        // apps with no gamepad support and for the shell's own launcher.
        // Same reasoning as the virtual keyboard: not for arbitrary clients.
        .conditionally_enable(miral::WaylandExtensions::zwlr_virtual_pointer_manager_v1, shell_only)
        .enable(miral::WaylandExtensions::zxdg_output_manager_v1)
        .enable(miral::WaylandExtensions::zwlr_screencopy_manager_v1);

    // MirAL owns the policy for the lifetime of the server; this observer lets
    // the IPC callback reach it without taking ownership.
    gp::WindowManager* window_manager = nullptr;

    // Mir's idle timer only counts input and wayland idle-inhibit requests,
    // so a game that is running but driven by nothing we see (or that never
    // inhibits) would have the display blanked under it. While any
    // application window is mapped, turn the display-off timeout off.
    std::shared_ptr<mir::shell::IdleHandler> idle_handler;
    std::optional<std::chrono::seconds> idle_timeout;
    if (auto const env = getenv("MIR_SERVER_IDLE_TIMEOUT"))
    {
        if (auto const seconds = std::atoi(env); seconds > 0)
            idle_timeout = std::chrono::seconds{seconds};
    }

    auto const capture_idle_handler = [&](mir::Server& server)
    {
        server.add_init_callback([&server, &idle_handler] { idle_handler = server.the_idle_handler(); });
    };

    miral::SetWindowManagementPolicy const set_policy{
        [&](miral::WindowManagerTools const& tools) -> std::unique_ptr<miral::WindowManagementPolicy>
        {
            auto policy = std::make_unique<gp::WindowManager>(tools, ipc);
            window_manager = policy.get();
            policy->set_apps_present_callback([&idle_handler, &idle_timeout](bool present)
            {
                if (!idle_handler)
                    return;
                idle_handler->set_display_off_timeout(
                    present ? std::nullopt : std::optional<mir::time::Duration>{idle_timeout});
            });
            return policy;
        }};

    ipc.set_command_handler([&](std::string const& command)
    {
        if (command == "quit")
        {
            runner.stop();
            return;
        }
        if (command == "display-list")
        {
            auto const layouts = display_config.list_layouts();
            std::string joined;
            for (auto const& name : layouts)
            {
                if (!joined.empty())
                    joined += ",";
                joined += name;
            }
            ipc.send("display-layouts " + joined);
            ipc.send("display-current " + current_layout);
            return;
        }
        if (std::string const prefix = "display-select "; command.rfind(prefix, 0) == 0)
        {
            auto const name = command.substr(prefix.size());
            auto const layouts = display_config.list_layouts();

            // Never hand an arbitrary string from the shell straight to Mir;
            // only apply names this compositor's own layout file actually has.
            if (std::find(layouts.begin(), layouts.end(), name) != layouts.end())
            {
                display_config.select_layout(name);
                current_layout = name;
                ipc.send("display-current " + current_layout);
            }
            return;
        }
        // Capture runs continuously (see frame_timing above) whether or not
        // anyone has ever asked for a report - these commands just read
        // back whatever the ring buffer already has, computed on-demand
        // rather than pushed every frame, so there is no per-frame IPC
        // cost either. Polled periodically by the Settings > Performance
        // page and the corner HUD while either is visible; also usable
        // ad hoc, e.g. `nc -U $GAMEPAD_SOCKET`.
        if (command == "perf-report" || command.rfind("perf-report ", 0) == 0)
        {
            std::size_t window = 0;
            if (command.size() > 12)
            {
                try {
                    window = std::stoul(command.substr(12));
                } catch (...) {}
            }
            auto const samples = (window > 0) ? frame_timing.snapshot_recent(window) : frame_timing.snapshot();
            ipc.send(format_stats(gp::compute_stats(samples)));
            return;
        }
        if (command == "perf-histogram" || command.rfind("perf-histogram ", 0) == 0)
        {
            std::size_t window = 0;
            if (command.size() > 15)
            {
                try {
                    window = std::stoul(command.substr(15));
                } catch (...) {}
            }
            auto const samples = (window > 0) ? frame_timing.snapshot_recent(window) : frame_timing.snapshot();
            ipc.send(format_histogram(gp::compute_histogram(samples, 1.0, 50)));
            return;
        }
        if (command == "perf-capture-status")
        {
            ipc.send(format_capture_state(frame_timing.is_enabled()));
            return;
        }
        if (std::string const prefix = "perf-capture "; command.rfind(prefix, 0) == 0)
        {
            auto const arg = command.substr(prefix.size());
            if (arg == "on" || arg == "off")
            {
                frame_timing.set_enabled(arg == "on");
                ipc.send(format_capture_state(frame_timing.is_enabled()));
            }
            return;
        }
        if (window_manager)
            window_manager->handle_shell_command(command);
    });

    // Test-only: sends one IPC command to the shell shortly after it
    // connects, for scripted nested testing (see tests/visual/capture.py)
    // where synthetic input via XTest proved unreliable in a sandboxed X11
    // nesting environment - this sidesteps input injection entirely. Not
    // documented outside the test suite, same as GAMEPAD_NO_SHELL
    // and GAMEPAD_DEBUG_KEYS above.
    std::thread test_command_thread;

    runner.add_start_callback([&]
    {
        auto const display = runner.wayland_display();
        if (!display.is_set())
        {
            std::cerr << "handheld: no Wayland display, cannot start the shell\n";
            runner.stop();
            return;
        }

        if (!ipc.start(display.value()))
            std::cerr << "handheld: control socket unavailable, global shortcuts disabled\n";

        // Inherited by the shell and by every app it launches, which is what
        // makes toolkits pick Wayland, Yaru and Ubuntu Sans without extra config.
        setenv("XDG_SESSION_TYPE", "wayland", 1);
        setenv("XDG_CURRENT_DESKTOP", "gamepad", 1);
        setenv("GDK_BACKEND", "wayland", 1);
        setenv("QT_QPA_PLATFORM", "wayland;xcb", 1);
        setenv("SDL_VIDEODRIVER", "wayland,x11", 1);
        setenv("CLUTTER_BACKEND", "wayland", 1);
        setenv("MOZ_ENABLE_WAYLAND", "1", 1);
        setenv("GTK_CSD", "0", 1);
        setenv("QT_WAYLAND_DISABLE_WINDOWDECORATION", "1", 1);

        if (getenv("GAMEPAD_NO_SHELL"))
        {
            std::cerr << "handheld: GAMEPAD_NO_SHELL set, not launching " << shell_binary << '\n';
            return;
        }

        if (external_client.launch(std::vector<std::string>{shell_binary}) < 0)
            std::cerr << "handheld: failed to launch shell: " << shell_binary << '\n';

        if (auto const test_command = getenv("GAMEPAD_TEST_COMMAND"))
        {
            std::string const command = test_command;
            int delay_ms = 2000;
            if (auto const delay_env = getenv("GAMEPAD_TEST_COMMAND_DELAY_MS"))
                delay_ms = std::atoi(delay_env);

            test_command_thread = std::thread([&ipc, command, delay_ms]
            {
                std::this_thread::sleep_for(std::chrono::milliseconds(delay_ms));
                ipc.send(command);
            });
        }
    });

    runner.add_stop_callback([&]
    {
        window_manager = nullptr;
        ipc.stop();
    });

    // Prepended, so the shell's shortcuts win over whatever has focus. A
    // fullscreen game would otherwise swallow every key including the way out.
    miral::PrependEventFilter const global_shortcuts{
        [&](MirEvent const* event)
        {
            return window_manager != nullptr && window_manager->handle_global_event(event);
        }};

    auto const result = runner.run_with({
        capture_idle_handler,
        set_policy,
        global_shortcuts,
        extensions,
        external_client,
        custom_renderer,
        miral::CursorTheme{"Yaru"},
        miral::Keymap{},
        miral::display_configuration_options,
        display_config,
        display_config.layout_option(),
        miral::X11Support{}.default_to_enabled(),
    });

    if (test_command_thread.joinable())
        test_command_thread.join();

    return result;
}
