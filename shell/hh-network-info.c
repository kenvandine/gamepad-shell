/*
 * Ubuntu Handheld Shell - IP address display for remote debugging
 *
 * Copyright (C) 2026 Canonical Ltd.
 * SPDX-License-Identifier: GPL-3.0-or-later
 */
#include "hh-network-info.h"

#include <ifaddrs.h>
#include <net/if.h>
#include <netdb.h>
#include <sys/socket.h>

#define CMDLINE_DEBUG_TOKEN "ubuntu-handheld-debug"
#define REFRESH_SECONDS 10

struct _HhNetworkInfo
{
  GtkBox parent_instance;

  GtkWidget *label;
  guint      refresh_source;
};

G_DEFINE_FINAL_TYPE (HhNetworkInfo, hh_network_info, GTK_TYPE_BOX)

static gboolean
debug_mode_requested (void)
{
  g_autofree char *cmdline = NULL;
  g_auto (GStrv) tokens = NULL;

  if (!g_file_get_contents ("/proc/cmdline", &cmdline, NULL, NULL))
    return FALSE;

  tokens = g_strsplit (cmdline, " ", -1);
  for (guint i = 0; tokens[i] != NULL; i++)
    {
      if (g_strcmp0 (g_strstrip (tokens[i]), CMDLINE_DEBUG_TOKEN) == 0)
        return TRUE;
    }

  return FALSE;
}

/* Comma-separated numeric IPv4 addresses of every up, non-loopback
 * interface, or %NULL if there aren't any (no network yet). */
static char *
find_ip_addresses (void)
{
  struct ifaddrs *addrs = NULL;
  g_autoptr (GString) result = NULL;

  if (getifaddrs (&addrs) != 0)
    return NULL;

  result = g_string_new (NULL);

  for (struct ifaddrs *ifa = addrs; ifa != NULL; ifa = ifa->ifa_next)
    {
      char host[NI_MAXHOST];

      if (ifa->ifa_addr == NULL || ifa->ifa_addr->sa_family != AF_INET)
        continue;

      if ((ifa->ifa_flags & IFF_LOOPBACK) != 0)
        continue;

      if (getnameinfo (ifa->ifa_addr, sizeof (struct sockaddr_in),
                       host, sizeof (host), NULL, 0, NI_NUMERICHOST) != 0)
        continue;

      if (result->len > 0)
        g_string_append (result, ", ");
      g_string_append (result, host);
    }

  freeifaddrs (addrs);

  if (result->len == 0)
    return NULL;

  return g_strdup (result->str);
}

static gboolean
update_addresses (gpointer user_data)
{
  HhNetworkInfo *self = HH_NETWORK_INFO (user_data);
  g_autofree char *addresses = find_ip_addresses ();

  gtk_label_set_text (GTK_LABEL (self->label), addresses != NULL ? addresses : "no network");

  return G_SOURCE_CONTINUE;
}

static void
hh_network_info_dispose (GObject *object)
{
  HhNetworkInfo *self = HH_NETWORK_INFO (object);

  g_clear_handle_id (&self->refresh_source, g_source_remove);

  G_OBJECT_CLASS (hh_network_info_parent_class)->dispose (object);
}

static void
hh_network_info_class_init (HhNetworkInfoClass *klass)
{
  G_OBJECT_CLASS (klass)->dispose = hh_network_info_dispose;
}

static void
hh_network_info_init (HhNetworkInfo *self)
{
  gtk_widget_add_css_class (GTK_WIDGET (self), "network-info");

  self->label = gtk_label_new ("");
  gtk_box_append (GTK_BOX (self), self->label);

  update_addresses (self);
  self->refresh_source = g_timeout_add_seconds (REFRESH_SECONDS, update_addresses, self);
}

GtkWidget *
hh_network_info_new (void)
{
  if (!debug_mode_requested ())
    return NULL;

  return g_object_new (HH_TYPE_NETWORK_INFO, NULL);
}
