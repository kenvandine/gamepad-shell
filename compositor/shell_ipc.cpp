/*
 * Ubuntu Handheld Shell - compositor <-> shell control channel
 *
 * Copyright (C) 2026 Canonical Ltd.
 * SPDX-License-Identifier: GPL-3.0-or-later
 */
#include "shell_ipc.h"

#include <mir/fd.h>

#include <sys/socket.h>
#include <sys/un.h>
#include <unistd.h>

#include <cerrno>
#include <cstdlib>
#include <cstring>
#include <iostream>

namespace
{
auto runtime_dir() -> std::string
{
    if (auto const dir = getenv("XDG_RUNTIME_DIR"))
        return dir;
    return "/tmp";
}
}

struct uhs::ShellIpc::Self
{
    explicit Self(miral::MirRunner& runner) : runner{runner} {}

    miral::MirRunner& runner;
    std::string path;
    int listen_fd = -1;
    int client_fd = -1;
    std::string inbox;
    CommandHandler on_command;

    std::unique_ptr<miral::FdHandle> listen_handle;
    std::unique_ptr<miral::FdHandle> client_handle;

    void accept_shell();
    void read_from_shell();
    void drop_shell();
};

uhs::ShellIpc::ShellIpc(miral::MirRunner& runner) :
    self{std::make_unique<Self>(runner)}
{
}

uhs::ShellIpc::~ShellIpc()
{
    stop();
}

auto uhs::ShellIpc::socket_path() const -> std::string const&
{
    return self->path;
}

void uhs::ShellIpc::set_command_handler(CommandHandler handler)
{
    self->on_command = std::move(handler);
}

bool uhs::ShellIpc::start(std::string const& wayland_display)
{
    self->path = runtime_dir() + "/ubuntu-handheld-shell-" + wayland_display + ".sock";

    // A stale socket from a crashed session would make bind() fail.
    ::unlink(self->path.c_str());

    auto const fd = ::socket(AF_UNIX, SOCK_STREAM | SOCK_CLOEXEC | SOCK_NONBLOCK, 0);
    if (fd < 0)
    {
        std::cerr << "handheld: cannot create control socket: " << strerror(errno) << '\n';
        return false;
    }

    sockaddr_un addr{};
    addr.sun_family = AF_UNIX;
    if (self->path.size() >= sizeof(addr.sun_path))
    {
        std::cerr << "handheld: control socket path too long: " << self->path << '\n';
        ::close(fd);
        return false;
    }
    std::strncpy(addr.sun_path, self->path.c_str(), sizeof(addr.sun_path) - 1);

    if (::bind(fd, reinterpret_cast<sockaddr*>(&addr), sizeof(addr)) < 0)
    {
        std::cerr << "handheld: cannot bind " << self->path << ": " << strerror(errno) << '\n';
        ::close(fd);
        return false;
    }

    if (::listen(fd, 4) < 0)
    {
        std::cerr << "handheld: cannot listen on " << self->path << ": " << strerror(errno) << '\n';
        ::close(fd);
        return false;
    }

    self->listen_fd = fd;
    self->listen_handle = self->runner.register_fd_handler(
        mir::Fd{fd}, [this](int) { self->accept_shell(); });

    setenv("UBUNTU_HANDHELD_SOCKET", self->path.c_str(), 1);
    return true;
}

void uhs::ShellIpc::stop()
{
    self->client_handle.reset();
    self->listen_handle.reset();
    self->client_fd = -1;
    self->listen_fd = -1;
    if (!self->path.empty())
    {
        ::unlink(self->path.c_str());
        self->path.clear();
    }
}

void uhs::ShellIpc::Self::accept_shell()
{
    auto const fd = ::accept4(listen_fd, nullptr, nullptr, SOCK_CLOEXEC | SOCK_NONBLOCK);
    if (fd < 0)
        return;

    // Only one shell at a time; a reconnecting shell replaces the old one.
    if (client_fd >= 0)
        drop_shell();

    client_fd = fd;
    inbox.clear();
    client_handle = runner.register_fd_handler(mir::Fd{fd}, [this](int) { read_from_shell(); });
}

void uhs::ShellIpc::Self::drop_shell()
{
    client_handle.reset();
    client_fd = -1;
    inbox.clear();
}

void uhs::ShellIpc::Self::read_from_shell()
{
    char buffer[512];
    for (;;)
    {
        auto const n = ::read(client_fd, buffer, sizeof(buffer));
        if (n > 0)
        {
            inbox.append(buffer, static_cast<size_t>(n));
        }
        else if (n == 0)
        {
            drop_shell();
            return;
        }
        else
        {
            if (errno == EINTR)
                continue;
            if (errno != EAGAIN && errno != EWOULDBLOCK)
                drop_shell();
            break;
        }
    }

    for (std::string::size_type nl; (nl = inbox.find('\n')) != std::string::npos;)
    {
        auto const command = inbox.substr(0, nl);
        inbox.erase(0, nl + 1);
        if (!command.empty() && on_command)
            on_command(command);
    }
}

void uhs::ShellIpc::send(std::string const& message)
{
    if (self->client_fd < 0)
        return;

    auto const line = message + "\n";
    auto remaining = line.size();
    auto const* data = line.data();

    while (remaining > 0)
    {
        auto const n = ::send(self->client_fd, data, remaining, MSG_NOSIGNAL);
        if (n > 0)
        {
            data += n;
            remaining -= static_cast<size_t>(n);
            continue;
        }
        if (n < 0 && errno == EINTR)
            continue;
        // A wedged or dead shell must never block the compositor's main loop.
        if (n < 0 && (errno == EAGAIN || errno == EWOULDBLOCK))
            return;
        self->drop_shell();
        return;
    }
}
