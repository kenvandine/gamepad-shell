/*
 * Ubuntu Handheld Shell - tests for the compositor-side IPC framing
 *
 * Copyright (C) 2026 Canonical Ltd.
 * SPDX-License-Identifier: GPL-3.0-or-later
 */
#include "shell_ipc_framing.h"

#include <glib.h>

using uhs::extract_commands;

static void
test_single_command (void)
{
  std::string inbox = "ping\n";
  auto commands = extract_commands (inbox);

  g_assert_cmpuint (commands.size (), ==, 1);
  g_assert_cmpstr (commands[0].c_str (), ==, "ping");
  g_assert_true (inbox.empty ());
}

static void
test_multiple_commands_in_one_buffer (void)
{
  std::string inbox = "ping\nclose-active\ndisplay-select default\n";
  auto commands = extract_commands (inbox);

  g_assert_cmpuint (commands.size (), ==, 3);
  g_assert_cmpstr (commands[0].c_str (), ==, "ping");
  g_assert_cmpstr (commands[1].c_str (), ==, "close-active");
  g_assert_cmpstr (commands[2].c_str (), ==, "display-select default");
  g_assert_true (inbox.empty ());
}

static void
test_partial_line_held_back (void)
{
  std::string inbox = "ping\ndisplay-sel";
  auto commands = extract_commands (inbox);

  g_assert_cmpuint (commands.size (), ==, 1);
  g_assert_cmpstr (commands[0].c_str (), ==, "ping");
  g_assert_cmpstr (inbox.c_str (), ==, "display-sel");
}

static void
test_partial_read_completes_across_calls (void)
{
  std::string inbox = "display-sel";
  auto first = extract_commands (inbox);
  g_assert_cmpuint (first.size (), ==, 0);

  inbox += "ect default\n";
  auto second = extract_commands (inbox);

  g_assert_cmpuint (second.size (), ==, 1);
  g_assert_cmpstr (second[0].c_str (), ==, "display-select default");
  g_assert_true (inbox.empty ());
}

static void
test_empty_lines_ignored (void)
{
  std::string inbox = "\n\nping\n\n";
  auto commands = extract_commands (inbox);

  g_assert_cmpuint (commands.size (), ==, 1);
  g_assert_cmpstr (commands[0].c_str (), ==, "ping");
  g_assert_true (inbox.empty ());
}

static void
test_no_trailing_newline_holds_everything (void)
{
  std::string inbox = "ping";
  auto commands = extract_commands (inbox);

  g_assert_cmpuint (commands.size (), ==, 0);
  g_assert_cmpstr (inbox.c_str (), ==, "ping");
}

int
main (int argc, char *argv[])
{
  g_test_init (&argc, &argv, NULL);

  g_test_add_func ("/shell-ipc-framing/single-command", test_single_command);
  g_test_add_func ("/shell-ipc-framing/multiple-commands-in-one-buffer",
                   test_multiple_commands_in_one_buffer);
  g_test_add_func ("/shell-ipc-framing/partial-line-held-back", test_partial_line_held_back);
  g_test_add_func ("/shell-ipc-framing/partial-read-completes-across-calls",
                   test_partial_read_completes_across_calls);
  g_test_add_func ("/shell-ipc-framing/empty-lines-ignored", test_empty_lines_ignored);
  g_test_add_func ("/shell-ipc-framing/no-trailing-newline-holds-everything",
                   test_no_trailing_newline_holds_everything);

  return g_test_run ();
}
