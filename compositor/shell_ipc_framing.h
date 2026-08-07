/*
 * Gamepad Shell - compositor <-> shell control channel: framing
 *
 * Copyright (C) 2026 Canonical Ltd.
 * SPDX-License-Identifier: GPL-3.0-or-later
 */
#ifndef GAMEPAD_SHELL_IPC_FRAMING_H
#define GAMEPAD_SHELL_IPC_FRAMING_H

#include <string>
#include <vector>

namespace uhs
{
/**
 * Splits complete newline-delimited commands out of a byte buffer.
 *
 * Consumes each complete line (up to and including its '\n') from `inbox`,
 * returning the non-empty ones in order; a trailing partial line with no
 * '\n' yet is left in `inbox` for the next call. Kept free of any socket or
 * Mir dependency so it can be unit-tested directly, and so the framing
 * stays byte-identical if this channel is ever reimplemented.
 */
std::vector<std::string> extract_commands(std::string& inbox);
}

#endif // GAMEPAD_SHELL_IPC_FRAMING_H
