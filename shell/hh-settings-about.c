/*
 * Ubuntu Handheld Shell - Settings: About page
 *
 * Copyright (C) 2026 Canonical Ltd.
 * SPDX-License-Identifier: GPL-3.0-or-later
 */
#include "hh-settings-about.h"

#include <gio/gio.h>
#include <string.h>
#include <sys/statvfs.h>
#include <sys/utsname.h>

static char *
read_sysfs_line (const char *path)
{
  g_autofree char *contents = NULL;

  if (!g_file_get_contents (path, &contents, NULL, NULL))
    return NULL;

  return g_strdup (g_strchomp (contents));
}

static char *
device_model (void)
{
  g_autofree char *vendor = read_sysfs_line ("/sys/class/dmi/id/sys_vendor");
  g_autofree char *product = read_sysfs_line ("/sys/class/dmi/id/product_name");

  if (vendor == NULL && product == NULL)
    return g_strdup ("Unknown");

  if (vendor == NULL)
    return g_steal_pointer (&product);
  if (product == NULL)
    return g_steal_pointer (&vendor);

  return g_strdup_printf ("%s %s", vendor, product);
}

static char *
kernel_version (void)
{
  struct utsname info;

  if (uname (&info) != 0)
    return g_strdup ("Unknown");

  return g_strdup_printf ("%s %s", info.sysname, info.release);
}

static char *
os_pretty_name (void)
{
  char *name = g_get_os_info (G_OS_INFO_KEY_PRETTY_NAME);

  return name != NULL ? name : g_strdup ("Unknown");
}

/* /proc/cpuinfo has no fixed schema across architectures; "model name" (x86)
 * and "Hardware"/"model" (arm) are the common cases. First match wins. */
static char *
cpu_model (void)
{
  g_autofree char *contents = NULL;
  g_auto (GStrv) lines = NULL;

  if (!g_file_get_contents ("/proc/cpuinfo", &contents, NULL, NULL))
    return g_strdup ("Unknown");

  lines = g_strsplit (contents, "\n", -1);

  for (guint pass = 0; pass < 2; pass++)
    {
      const char *key = pass == 0 ? "model name" : "Hardware";

      for (guint i = 0; lines[i] != NULL; i++)
        {
          if (g_str_has_prefix (lines[i], key))
            {
              const char *colon = strchr (lines[i], ':');

              if (colon != NULL)
                {
                  char *value = g_strdup (colon + 1);

                  return g_strstrip (value);
                }
            }
        }
    }

  return g_strdup ("Unknown");
}

/* "Used" is MemTotal - MemAvailable, the same estimate `free -h` and most
 * system monitors use - not MemTotal - MemFree, which counts reclaimable
 * page cache as "used" and reports a number nobody would recognise as
 * their actual free memory. */
static char *
memory_summary (void)
{
  g_autofree char *contents = NULL;
  g_auto (GStrv) lines = NULL;
  guint64 total_kib = 0;
  guint64 available_kib = 0;

  if (!g_file_get_contents ("/proc/meminfo", &contents, NULL, NULL))
    return g_strdup ("Unknown");

  lines = g_strsplit (contents, "\n", -1);

  for (guint i = 0; lines[i] != NULL; i++)
    {
      if (g_str_has_prefix (lines[i], "MemTotal:"))
        total_kib = g_ascii_strtoull (lines[i] + strlen ("MemTotal:"), NULL, 10);
      else if (g_str_has_prefix (lines[i], "MemAvailable:"))
        available_kib = g_ascii_strtoull (lines[i] + strlen ("MemAvailable:"), NULL, 10);
    }

  if (total_kib == 0 || available_kib == 0 || available_kib > total_kib)
    return g_strdup ("Unknown");

  {
    double total_gib = total_kib / (1024.0 * 1024.0);
    double used_gib = (total_kib - available_kib) / (1024.0 * 1024.0);

    return g_strdup_printf ("%.1f GiB used of %.1f GiB", used_gib, total_gib);
  }
}

static char *
storage_summary (void)
{
  struct statvfs info;

  if (statvfs ("/", &info) != 0)
    return g_strdup ("Unknown");

  {
    double total_gib = (double) info.f_blocks * info.f_frsize / (1024.0 * 1024.0 * 1024.0);
    double free_gib = (double) info.f_bavail * info.f_frsize / (1024.0 * 1024.0 * 1024.0);

    return g_strdup_printf ("%.0f GiB free of %.0f GiB", free_gib, total_gib);
  }
}

/* Best-effort: the kernel driver bound to the primary GPU, read straight
 * from sysfs. Not a renderer/VRAM query - just enough to say "amdgpu" vs
 * "i915" vs "virtio_gpu" at a glance. */
static char *
gpu_driver (void)
{
  g_autofree char *contents = NULL;
  g_auto (GStrv) lines = NULL;

  if (!g_file_get_contents ("/sys/class/drm/card0/device/uevent", &contents, NULL, NULL))
    return g_strdup ("Unknown");

  lines = g_strsplit (contents, "\n", -1);

  for (guint i = 0; lines[i] != NULL; i++)
    {
      if (g_str_has_prefix (lines[i], "DRIVER="))
        return g_strdup (lines[i] + strlen ("DRIVER="));
    }

  return g_strdup ("Unknown");
}

static GtkWidget *
build_row (const char *label_text, const char *value_text)
{
  GtkWidget *row = gtk_box_new (GTK_ORIENTATION_HORIZONTAL, 24);
  GtkWidget *label = gtk_label_new (label_text);
  GtkWidget *value = gtk_label_new (value_text);

  gtk_widget_add_css_class (row, "about-row");
  gtk_widget_add_css_class (label, "about-row-label");
  gtk_widget_add_css_class (value, "about-row-value");

  gtk_widget_set_halign (label, GTK_ALIGN_START);
  gtk_widget_set_halign (value, GTK_ALIGN_END);
  gtk_widget_set_hexpand (label, TRUE);
  gtk_label_set_selectable (GTK_LABEL (value), FALSE);
  gtk_label_set_ellipsize (GTK_LABEL (value), PANGO_ELLIPSIZE_END);

  gtk_box_append (GTK_BOX (row), label);
  gtk_box_append (GTK_BOX (row), value);

  return row;
}

GtkWidget *
hh_settings_about_new (void)
{
  GtkWidget *page = gtk_box_new (GTK_ORIENTATION_VERTICAL, 4);
  g_autofree char *os = os_pretty_name ();
  g_autofree char *kernel = kernel_version ();
  g_autofree char *model = device_model ();
  g_autofree char *cpu = cpu_model ();
  g_autofree char *memory = memory_summary ();
  g_autofree char *storage = storage_summary ();
  g_autofree char *gpu = gpu_driver ();

  gtk_widget_add_css_class (page, "about-page");

  gtk_box_append (GTK_BOX (page), build_row ("Device", model));
  gtk_box_append (GTK_BOX (page), build_row ("Operating System", os));
  gtk_box_append (GTK_BOX (page), build_row ("Kernel", kernel));
  gtk_box_append (GTK_BOX (page), build_row ("Processor", cpu));
  gtk_box_append (GTK_BOX (page), build_row ("Memory", memory));
  gtk_box_append (GTK_BOX (page), build_row ("Storage", storage));
  gtk_box_append (GTK_BOX (page), build_row ("Graphics", gpu));
  gtk_box_append (GTK_BOX (page), build_row ("Shell Version", HH_VERSION));

  return page;
}
