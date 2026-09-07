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
#include <mir/renderers/gl/renderer.h>

#include <algorithm>
#include <cctype>
#include <chrono>
#include <climits>
#include <cstdio>
#include <cstdlib>
#include <filesystem>
#include <fstream>
#include <iostream>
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

/// Where miral's own DisplayConfiguration reads/writes the per-user
/// override - not exposed by its API (only list_layouts()/select_layout()/
/// layout_option()), so this mirrors data/gamepad-session.in's identical
/// resolution by hand. Returns nullopt only if neither XDG_CONFIG_HOME
/// nor HOME is set, which would mean the session script itself already
/// failed earlier.
auto resolve_display_config_path() -> std::optional<std::filesystem::path>
{
    if (auto const xdg_config_home = getenv("XDG_CONFIG_HOME"))
        return std::filesystem::path(xdg_config_home) / "gamepad-compositor.display";
    if (auto const home = getenv("HOME"))
        return std::filesystem::path(home) / ".config" / "gamepad-compositor.display";
    return std::nullopt;
}

/// Rewrites every "scale: <n>" line inside `layout`'s YAML block (its
/// 2-space-indented layout key; interior lines indented >= 4 spaces) to
/// `scale`, preserving each line's own indentation and anything after the
/// numeric value. Returns nullopt if `layout` isn't present in `content`
/// at all. A same-shaped, independently-tested twin of this lives in
/// shell/src/settings_display.rs's rewrite_layout_scale(), used by the
/// Settings > Display scale picker - duplicated rather than shared since
/// nothing else in this project links C++ and Rust code together.
auto rewrite_layout_scale(std::string const& content, std::string const& layout, std::string const& scale)
    -> std::optional<std::string>
{
    std::vector<std::string> lines;
    {
        std::istringstream in(content);
        std::string line;
        while (std::getline(in, line))
            lines.push_back(line);
    }

    std::string const key = "  " + layout + ":";
    size_t start = lines.size();
    for (size_t i = 0; i < lines.size(); ++i)
    {
        if (lines[i] == key)
        {
            start = i;
            break;
        }
    }
    if (start == lines.size())
        return std::nullopt;

    size_t end = lines.size();
    for (size_t i = start + 1; i < lines.size(); ++i)
    {
        auto const indent = lines[i].find_first_not_of(' ');
        if (indent == std::string::npos)
            continue; // blank line, still inside the block
        if (indent < 4)
        {
            end = i;
            break;
        }
    }

    for (size_t i = start + 1; i < end; ++i)
    {
        auto& line = lines[i];
        auto const indent_len = line.find_first_not_of(' ');
        if (indent_len == std::string::npos)
            continue;
        std::string const indent = line.substr(0, indent_len);
        std::string const rest = line.substr(indent_len);
        if (rest.rfind("scale:", 0) != 0)
            continue;

        auto const after_key = rest.substr(6);
        size_t value_start = after_key.find_first_not_of(' ');
        if (value_start == std::string::npos)
            value_start = after_key.size();
        size_t value_end = value_start;
        while (value_end < after_key.size() &&
               (std::isdigit(static_cast<unsigned char>(after_key[value_end])) || after_key[value_end] == '.'))
            ++value_end;
        std::string const trailing = after_key.substr(value_end);

        line = indent + "scale: " + scale + trailing;
    }

    std::string result;
    for (auto const& line : lines)
    {
        result += line;
        result += '\n';
    }
    return result;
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

    miral::ExternalClientLauncher external_client;
    gp::ShellIpc ipc{runner};

    // Captured before construction, below: whether a per-user
    // gamepad-compositor.display already existed on disk. If not, miral
    // is about to auto-generate one from whatever it actually detects -
    // see the first-boot scale seed in the start callback below for why
    // this matters and [[display-layout-decision]] for why that seed
    // patches this auto-generated file in place rather than shipping one.
    auto const display_config_path = resolve_display_config_path();
    bool const had_display_config = display_config_path && std::filesystem::exists(*display_config_path);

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

    miral::SetWindowManagementPolicy const set_policy{
        [&](miral::WindowManagerTools const& tools) -> std::unique_ptr<miral::WindowManagementPolicy>
        {
            auto policy = std::make_unique<gp::WindowManager>(tools, ipc);
            window_manager = policy.get();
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
        if (command == "perf-report")
        {
            ipc.send(format_stats(gp::compute_stats(frame_timing.snapshot())));
            return;
        }
        if (command == "perf-histogram")
        {
            ipc.send(format_histogram(gp::compute_histogram(frame_timing.snapshot(), 1.0, 50)));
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

        // First boot only (no per-user gamepad-compositor.display existed
        // when this process started, see had_display_config above): miral
        // just auto-generated one from whatever hardware it actually
        // detected - every device model reports a different connector
        // name (Virtual-1 in the emulator, eDP-1 on the MSI Claw, ...), so
        // there is no hardware-independent file this project could ship
        // instead. Patch its scale up to a legible default here, in
        // place, by editing the layout already active (never by adding a
        // differently-named one - see [[display-layout-decision]] and
        // data/gamepad-compositor.display's own header for why only the
        // literal name "default" is known to enable the panel on real
        // hardware). Best-effort: exactly when miral finishes writing
        // that file relative to this callback firing is not documented
        // (no Mir source available locally, see PLAN.md SS4.10/SS4.13),
        // so this retries briefly on a missing/empty/not-yet-matching
        // file and silently gives up rather than risk hanging session
        // start over a first-boot cosmetic default.
        if (!had_display_config && display_config_path)
        {
            bool patched = false;
            for (int attempt = 0; attempt < 20 && !patched; ++attempt)
            {
                if (attempt > 0)
                    std::this_thread::sleep_for(std::chrono::milliseconds(100));

                std::error_code exists_error;
                if (!std::filesystem::exists(*display_config_path, exists_error) || exists_error)
                    continue;

                std::ifstream in(*display_config_path);
                std::stringstream buffer;
                buffer << in.rdbuf();
                in.close();
                if (buffer.str().empty())
                    continue;

                auto const rewritten = rewrite_layout_scale(buffer.str(), current_layout, "1.5");
                if (!rewritten)
                    continue;

                std::ofstream out(*display_config_path, std::ios::trunc);
                out << *rewritten;
                out.close();
                patched = true;
                std::cerr << "handheld: seeded " << current_layout << " scale to 1.5 in "
                           << *display_config_path << " (first boot)\n";
            }
            if (!patched)
                std::cerr << "handheld: could not seed a first-boot display scale, leaving miral's own default\n";
        }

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
