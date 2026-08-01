/*
 * Ubuntu Handheld Shell - compositor <-> shell control channel: framing
 *
 * Copyright (C) 2026 Canonical Ltd.
 * SPDX-License-Identifier: GPL-3.0-or-later
 */
#include "shell_ipc_framing.h"

std::vector<std::string> uhs::extract_commands(std::string& inbox)
{
    std::vector<std::string> commands;

    for (std::string::size_type nl; (nl = inbox.find('\n')) != std::string::npos;)
    {
        auto const command = inbox.substr(0, nl);
        inbox.erase(0, nl + 1);
        if (!command.empty())
            commands.push_back(command);
    }

    return commands;
}
