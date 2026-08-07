/*
 * Gamepad Shell - compositor <-> shell control channel
 *
 * Copyright (C) 2026 Canonical Ltd.
 * SPDX-License-Identifier: GPL-3.0-or-later
 */
#ifndef GAMEPAD_SHELL_IPC_H
#define GAMEPAD_SHELL_IPC_H

#include <miral/runner.h>

#include <functional>
#include <memory>
#include <string>

namespace uhs
{
/**
 * A tiny newline-delimited control channel between the compositor and the
 * shell client.
 *
 * The compositor owns the listening socket; the shell connects to it. This
 * lets the compositor forward global shortcuts (which the shell can never see,
 * because a fullscreen app holds keyboard focus) and lets the shell ask the
 * compositor to do things only it can do, such as closing the active window.
 *
 * The socket lives in $XDG_RUNTIME_DIR and is named after the Wayland display
 * so that nested test instances do not collide with a real session.
 */
class ShellIpc
{
public:
    using CommandHandler = std::function<void(std::string const& command)>;

    explicit ShellIpc(miral::MirRunner& runner);
    ~ShellIpc();

    ShellIpc(ShellIpc const&) = delete;
    ShellIpc& operator=(ShellIpc const&) = delete;

    /// Bind and listen. Must be called once the Wayland display name is known.
    /// Returns false (and logs) if the socket could not be created.
    bool start(std::string const& wayland_display);

    /// Close the listening socket and any connected shell.
    void stop();

    /// Fire-and-forget a message to the connected shell. No-op when the shell
    /// is not (yet) connected, which keeps startup races harmless.
    void send(std::string const& message);

    /// Invoked on the Mir main loop for each command received from the shell.
    void set_command_handler(CommandHandler handler);

    auto socket_path() const -> std::string const&;

private:
    struct Self;
    std::unique_ptr<Self> const self;
};
}

#endif // GAMEPAD_SHELL_IPC_H
