/*
 * Ubuntu Handheld Shell - Settings: Network page
 *
 * Copyright (C) 2026 Canonical Ltd.
 * SPDX-License-Identifier: GPL-3.0-or-later
 */
#include "hh-settings-network.h"

#include "hh-network-manager.h"
#include "hh-osk.h"

#include <adwaita.h>

typedef struct
{
  GtkWidget        *root;
  HhNetworkManager *nm;   /* owned */
  HhOsk            *osk;  /* owned, embedded, hidden until a field is edited */

  GtkWidget *status_label;

  /* Wi-Fi: a small stack switches between the scan list and the "enter a
   * password" sub-view for one secured network at a time. */
  GtkWidget     *wifi_stack;
  GtkWidget     *wifi_list;
  GtkWidget     *wifi_connect_title;
  GtkWidget     *wifi_password_entry;
  NMAccessPoint *pending_ap;  /* unowned; which AP wifi_stack's "connect" page targets */

  /* Ethernet */
  GtkWidget *eth_status_label;
  GtkWidget *eth_dhcp_button;
  GtkWidget *eth_static_button;
  GtkWidget *eth_static_box;
  GtkWidget *eth_address_entry;
  GtkWidget *eth_prefix_entry;
  GtkWidget *eth_gateway_entry;
  GtkWidget *eth_dns_entry;
} HhSettingsNetwork;

static void rebuild_wifi_list (HhSettingsNetwork *self);
static void rebuild_ethernet (HhSettingsNetwork *self);

static void
hide_osk (HhSettingsNetwork *self)
{
  gtk_widget_set_visible (GTK_WIDGET (self->osk), FALSE);
  hh_osk_set_entry (self->osk, NULL);
}

/* --------------------------------------------------------------- Wi-Fi */

static gboolean
ap_is_secured (NMAccessPoint *ap)
{
  return (nm_access_point_get_flags (ap) & NM_802_11_AP_FLAGS_PRIVACY) != 0 ||
         nm_access_point_get_wpa_flags (ap) != NM_802_11_AP_SEC_NONE ||
         nm_access_point_get_rsn_flags (ap) != NM_802_11_AP_SEC_NONE;
}

static void
show_wifi_list (HhSettingsNetwork *self)
{
  self->pending_ap = NULL;
  hide_osk (self);
  gtk_stack_set_visible_child_name (GTK_STACK (self->wifi_stack), "list");
}

static void
show_wifi_connect (HhSettingsNetwork *self, NMAccessPoint *ap)
{
  g_autofree char *ssid_text = NULL;
  g_autofree char *title = NULL;
  GBytes *ssid = nm_access_point_get_ssid (ap);

  self->pending_ap = ap;

  ssid_text = ssid != NULL
    ? nm_utils_ssid_to_utf8 (g_bytes_get_data (ssid, NULL), g_bytes_get_size (ssid))
    : g_strdup ("this network");
  title = g_strdup_printf ("Password for \xE2\x80\x9C%s\xE2\x80\x9D", ssid_text);
  gtk_label_set_text (GTK_LABEL (self->wifi_connect_title), title);
  gtk_editable_set_text (GTK_EDITABLE (self->wifi_password_entry), "");

  gtk_stack_set_visible_child_name (GTK_STACK (self->wifi_stack), "connect");
}

static void
on_ap_row_clicked (GtkButton *button, gpointer user_data)
{
  HhSettingsNetwork *self = user_data;
  NMAccessPoint *ap = g_object_get_data (G_OBJECT (button), "hh-settings-ap");
  gboolean is_active = GPOINTER_TO_INT (g_object_get_data (G_OBJECT (button), "hh-settings-ap-active"));

  if (is_active)
    {
      /* Nothing else useful to do with an already-connected network from
       * here - forget it, same as the tooltip on this row says. */
      hh_network_manager_forget_wifi (self->nm, ap);
      return;
    }

  if (ap_is_secured (ap))
    show_wifi_connect (self, ap);
  else
    hh_network_manager_connect_wifi (self->nm, ap, NULL);
}

static void
on_wifi_connect_clicked (GtkButton *button, gpointer user_data)
{
  HhSettingsNetwork *self = user_data;
  const char *psk = gtk_editable_get_text (GTK_EDITABLE (self->wifi_password_entry));

  if (self->pending_ap != NULL)
    hh_network_manager_connect_wifi (self->nm, self->pending_ap, psk);

  show_wifi_list (self);
}

static void
on_wifi_cancel_clicked (GtkButton *button, gpointer user_data)
{
  show_wifi_list (user_data);
}

static GtkWidget *
build_ap_row (HhSettingsNetwork *self, NMAccessPoint *ap, gboolean is_active)
{
  GBytes *ssid = nm_access_point_get_ssid (ap);
  g_autofree char *ssid_text = ssid != NULL
    ? nm_utils_ssid_to_utf8 (g_bytes_get_data (ssid, NULL), g_bytes_get_size (ssid))
    : NULL;
  GtkWidget *button = gtk_button_new ();
  GtkWidget *row = gtk_box_new (GTK_ORIENTATION_HORIZONTAL, 14);
  GtkWidget *label = gtk_label_new (ssid_text != NULL && *ssid_text != '\0' ? ssid_text : "(hidden network)");
  GtkWidget *strength_icon;
  guint8 strength = nm_access_point_get_strength (ap);
  const char *strength_name;

  if (strength >= 80)
    strength_name = "network-wireless-signal-excellent-symbolic";
  else if (strength >= 55)
    strength_name = "network-wireless-signal-good-symbolic";
  else if (strength >= 30)
    strength_name = "network-wireless-signal-ok-symbolic";
  else
    strength_name = "network-wireless-signal-weak-symbolic";

  gtk_widget_set_halign (label, GTK_ALIGN_START);
  gtk_widget_set_hexpand (label, TRUE);
  gtk_box_append (GTK_BOX (row), label);

  if (is_active)
    {
      GtkWidget *connected = gtk_label_new ("Connected");

      gtk_widget_add_css_class (connected, "settings-option-description");
      gtk_box_append (GTK_BOX (row), connected);
    }

  if (ap_is_secured (ap))
    gtk_box_append (GTK_BOX (row), gtk_image_new_from_icon_name ("network-wireless-encrypted-symbolic"));

  strength_icon = gtk_image_new_from_icon_name (strength_name);
  gtk_box_append (GTK_BOX (row), strength_icon);

  gtk_button_set_child (GTK_BUTTON (button), row);
  gtk_widget_add_css_class (button, "settings-option-row");
  if (is_active)
    {
      gtk_widget_add_css_class (button, "current");
      gtk_widget_set_tooltip_text (button, "Forget this network");
    }

  g_object_set_data_full (G_OBJECT (button), "hh-settings-ap-ssid",
                          g_strdup (ssid_text != NULL ? ssid_text : ""), g_free);
  g_object_set_data (G_OBJECT (button), "hh-settings-ap", ap);
  g_object_set_data (G_OBJECT (button), "hh-settings-ap-active", GINT_TO_POINTER (is_active));
  g_signal_connect (button, "clicked", G_CALLBACK (on_ap_row_clicked), self);

  return button;
}

static void
rebuild_wifi_list (HhSettingsNetwork *self)
{
  NMDeviceWifi *device = hh_network_manager_get_wifi_device (self->nm);
  GtkWidget *child;
  const GPtrArray *aps;
  NMAccessPoint *active_ap;

  while ((child = gtk_widget_get_first_child (self->wifi_list)) != NULL)
    gtk_box_remove (GTK_BOX (self->wifi_list), child);

  if (device == NULL)
    {
      GtkWidget *label = gtk_label_new ("No Wi-Fi adapter found.");

      gtk_widget_add_css_class (label, "settings-status-label");
      gtk_box_append (GTK_BOX (self->wifi_list), label);
      return;
    }

  active_ap = nm_device_wifi_get_active_access_point (device);
  aps = nm_device_wifi_get_access_points (device);

  if (aps == NULL || aps->len == 0)
    {
      GtkWidget *label = gtk_label_new ("No networks found nearby.");

      gtk_widget_add_css_class (label, "settings-status-label");
      gtk_box_append (GTK_BOX (self->wifi_list), label);
      return;
    }

  for (guint i = 0; i < aps->len; i++)
    {
      NMAccessPoint *ap = g_ptr_array_index (aps, i);

      gtk_box_append (GTK_BOX (self->wifi_list), build_ap_row (self, ap, ap == active_ap));
    }
}

/* --------------------------------------------------------------- Ethernet */

static void
on_eth_dhcp_clicked (GtkButton *button, gpointer user_data)
{
  HhSettingsNetwork *self = user_data;

  gtk_widget_set_visible (self->eth_static_box, FALSE);
  hh_network_manager_set_ethernet_dhcp (self->nm);
}

static void
on_eth_static_clicked (GtkButton *button, gpointer user_data)
{
  HhSettingsNetwork *self = user_data;

  gtk_widget_set_visible (self->eth_static_box, TRUE);
}

static void
on_eth_apply_clicked (GtkButton *button, gpointer user_data)
{
  HhSettingsNetwork *self = user_data;
  const char *address = gtk_editable_get_text (GTK_EDITABLE (self->eth_address_entry));
  const char *prefix_text = gtk_editable_get_text (GTK_EDITABLE (self->eth_prefix_entry));
  const char *gateway = gtk_editable_get_text (GTK_EDITABLE (self->eth_gateway_entry));
  const char *dns = gtk_editable_get_text (GTK_EDITABLE (self->eth_dns_entry));
  guint64 prefix = g_ascii_strtoull (prefix_text, NULL, 10);

  if (*address == '\0' || prefix == 0 || prefix > 32)
    return;

  hh_network_manager_set_ethernet_static (self->nm, address, (guint) prefix, gateway, dns);
}

static void
rebuild_ethernet (HhSettingsNetwork *self)
{
  NMDeviceEthernet *device = hh_network_manager_get_ethernet_device (self->nm);

  if (device == NULL)
    {
      gtk_label_set_text (GTK_LABEL (self->eth_status_label), "No wired adapter found.");
      gtk_widget_set_sensitive (self->eth_dhcp_button, FALSE);
      gtk_widget_set_sensitive (self->eth_static_button, FALSE);
      return;
    }

  gtk_widget_set_sensitive (self->eth_dhcp_button, TRUE);
  gtk_widget_set_sensitive (self->eth_static_button, TRUE);

  switch (nm_device_get_state (NM_DEVICE (device)))
    {
    case NM_DEVICE_STATE_ACTIVATED:
      gtk_label_set_text (GTK_LABEL (self->eth_status_label), "Connected");
      break;
    case NM_DEVICE_STATE_UNAVAILABLE:
    case NM_DEVICE_STATE_DISCONNECTED:
      gtk_label_set_text (GTK_LABEL (self->eth_status_label), "Cable unplugged");
      break;
    default:
      gtk_label_set_text (GTK_LABEL (self->eth_status_label), "Connecting\xE2\x80\xA6");
      break;
    }
}

/* --------------------------------------------------------- NM plumbing */

static void
on_nm_changed (HhNetworkManager *nm, gpointer user_data)
{
  HhSettingsNetwork *self = user_data;

  rebuild_wifi_list (self);
  rebuild_ethernet (self);
}

static void
on_nm_ready (HhNetworkManager *nm, gpointer user_data)
{
  HhSettingsNetwork *self = user_data;
  gboolean available = hh_network_manager_is_available (nm);

  gtk_widget_set_visible (self->status_label, !available);
  if (!available)
    gtk_label_set_text (GTK_LABEL (self->status_label), "NetworkManager is not available.");

  if (available)
    hh_network_manager_scan_wifi (nm);

  on_nm_changed (nm, self);
}

static void
on_nm_error (HhNetworkManager *nm, const char *message, gpointer user_data)
{
  HhSettingsNetwork *self = user_data;

  gtk_widget_set_visible (self->status_label, TRUE);
  gtk_label_set_text (GTK_LABEL (self->status_label), message);
}

/* Re-scan every time the page is shown, same reasoning as the Display
 * page's re-query on map: cheap, and it means results are fresh whenever
 * anyone actually looks. */
static void
on_page_mapped (GtkWidget *widget, gpointer user_data)
{
  HhSettingsNetwork *self = user_data;

  if (hh_network_manager_is_available (self->nm))
    hh_network_manager_scan_wifi (self->nm);
}

static void
on_osk_closed (HhOsk *osk, gpointer user_data)
{
  gtk_widget_set_visible (GTK_WIDGET (osk), FALSE);
}

static void
free_network (gpointer data)
{
  HhSettingsNetwork *self = data;

  g_signal_handlers_disconnect_by_data (self->nm, self);
  g_object_unref (self->nm);
  g_free (self);
}

/* ------------------------------------------------------------- building */

static GtkWidget *
build_section_label (const char *text)
{
  GtkWidget *label = gtk_label_new (text);

  gtk_widget_add_css_class (label, "settings-section-title");
  gtk_widget_set_halign (label, GTK_ALIGN_START);
  return label;
}

static GtkWidget *
build_wifi_page (HhSettingsNetwork *self)
{
  GtkWidget *page = gtk_box_new (GTK_ORIENTATION_VERTICAL, 10);
  GtkWidget *connect_page = gtk_box_new (GTK_ORIENTATION_VERTICAL, 14);
  GtkWidget *connect_buttons = gtk_box_new (GTK_ORIENTATION_HORIZONTAL, 10);
  GtkWidget *connect_button;
  GtkWidget *cancel_button;

  self->wifi_list = gtk_box_new (GTK_ORIENTATION_VERTICAL, 8);
  gtk_box_append (GTK_BOX (page), self->wifi_list);

  self->wifi_connect_title = gtk_label_new ("");
  gtk_widget_add_css_class (self->wifi_connect_title, "settings-option-title");
  gtk_widget_set_halign (self->wifi_connect_title, GTK_ALIGN_START);
  gtk_box_append (GTK_BOX (connect_page), self->wifi_connect_title);

  self->wifi_password_entry = gtk_password_entry_new ();
  gtk_password_entry_set_show_peek_icon (GTK_PASSWORD_ENTRY (self->wifi_password_entry), TRUE);
  gtk_widget_add_css_class (self->wifi_password_entry, "settings-entry");
  gtk_box_append (GTK_BOX (connect_page), self->wifi_password_entry);

  connect_button = gtk_button_new_with_label ("Connect");
  gtk_widget_add_css_class (connect_button, "settings-option-row");
  g_signal_connect (connect_button, "clicked", G_CALLBACK (on_wifi_connect_clicked), self);

  cancel_button = gtk_button_new_with_label ("Cancel");
  gtk_widget_add_css_class (cancel_button, "settings-option-row");
  g_signal_connect (cancel_button, "clicked", G_CALLBACK (on_wifi_cancel_clicked), self);

  gtk_box_append (GTK_BOX (connect_buttons), connect_button);
  gtk_box_append (GTK_BOX (connect_buttons), cancel_button);
  gtk_box_append (GTK_BOX (connect_page), connect_buttons);

  self->wifi_stack = gtk_stack_new ();
  gtk_stack_add_named (GTK_STACK (self->wifi_stack), page, "list");
  gtk_stack_add_named (GTK_STACK (self->wifi_stack), connect_page, "connect");

  return self->wifi_stack;
}

static GtkWidget *
build_ethernet_section (HhSettingsNetwork *self)
{
  GtkWidget *section = gtk_box_new (GTK_ORIENTATION_VERTICAL, 10);
  GtkWidget *mode_row = gtk_box_new (GTK_ORIENTATION_HORIZONTAL, 10);
  GtkWidget *apply_button;

  self->eth_status_label = gtk_label_new ("");
  gtk_widget_add_css_class (self->eth_status_label, "settings-status-label");
  gtk_widget_set_halign (self->eth_status_label, GTK_ALIGN_START);
  gtk_box_append (GTK_BOX (section), self->eth_status_label);

  self->eth_dhcp_button = gtk_button_new_with_label ("Automatic (DHCP)");
  gtk_widget_add_css_class (self->eth_dhcp_button, "settings-option-row");
  g_signal_connect (self->eth_dhcp_button, "clicked", G_CALLBACK (on_eth_dhcp_clicked), self);

  self->eth_static_button = gtk_button_new_with_label ("Static IP");
  gtk_widget_add_css_class (self->eth_static_button, "settings-option-row");
  g_signal_connect (self->eth_static_button, "clicked", G_CALLBACK (on_eth_static_clicked), self);

  gtk_box_append (GTK_BOX (mode_row), self->eth_dhcp_button);
  gtk_box_append (GTK_BOX (mode_row), self->eth_static_button);
  gtk_box_append (GTK_BOX (section), mode_row);

  self->eth_static_box = gtk_box_new (GTK_ORIENTATION_VERTICAL, 8);
  gtk_widget_set_visible (self->eth_static_box, FALSE);

  self->eth_address_entry = gtk_entry_new ();
  gtk_entry_set_placeholder_text (GTK_ENTRY (self->eth_address_entry), "IP address, e.g. 192.168.1.50");
  self->eth_prefix_entry = gtk_entry_new ();
  gtk_entry_set_placeholder_text (GTK_ENTRY (self->eth_prefix_entry), "Prefix length, e.g. 24");
  self->eth_gateway_entry = gtk_entry_new ();
  gtk_entry_set_placeholder_text (GTK_ENTRY (self->eth_gateway_entry), "Gateway, e.g. 192.168.1.1");
  self->eth_dns_entry = gtk_entry_new ();
  gtk_entry_set_placeholder_text (GTK_ENTRY (self->eth_dns_entry), "DNS servers, comma separated");

  {
    GtkWidget *entries[] = { self->eth_address_entry, self->eth_prefix_entry,
                             self->eth_gateway_entry, self->eth_dns_entry };

    for (guint i = 0; i < G_N_ELEMENTS (entries); i++)
      {
        gtk_widget_add_css_class (entries[i], "settings-entry");
        gtk_box_append (GTK_BOX (self->eth_static_box), entries[i]);
      }
  }

  apply_button = gtk_button_new_with_label ("Apply");
  gtk_widget_add_css_class (apply_button, "settings-option-row");
  g_signal_connect (apply_button, "clicked", G_CALLBACK (on_eth_apply_clicked), self);
  gtk_box_append (GTK_BOX (self->eth_static_box), apply_button);

  gtk_box_append (GTK_BOX (section), self->eth_static_box);

  return section;
}

GtkWidget *
hh_settings_network_new (void)
{
  HhSettingsNetwork *self = g_new0 (HhSettingsNetwork, 1);
  GtkWidget *scroller;
  GtkWidget *content;

  self->root = gtk_box_new (GTK_ORIENTATION_VERTICAL, 0);
  gtk_widget_add_css_class (self->root, "network-page");

  self->status_label = gtk_label_new ("");
  gtk_widget_add_css_class (self->status_label, "settings-status-label");
  gtk_widget_set_visible (self->status_label, FALSE);
  gtk_box_append (GTK_BOX (self->root), self->status_label);

  content = gtk_box_new (GTK_ORIENTATION_VERTICAL, 24);
  gtk_box_append (GTK_BOX (content), build_section_label ("Wi-Fi"));
  gtk_box_append (GTK_BOX (content), build_wifi_page (self));
  gtk_box_append (GTK_BOX (content), build_section_label ("Ethernet"));
  gtk_box_append (GTK_BOX (content), build_ethernet_section (self));

  scroller = gtk_scrolled_window_new ();
  gtk_scrolled_window_set_policy (GTK_SCROLLED_WINDOW (scroller),
                                  GTK_POLICY_NEVER, GTK_POLICY_AUTOMATIC);
  gtk_scrolled_window_set_child (GTK_SCROLLED_WINDOW (scroller), content);
  gtk_widget_set_vexpand (scroller, TRUE);
  gtk_box_append (GTK_BOX (self->root), scroller);

  self->osk = HH_OSK (hh_osk_new (NULL));
  gtk_widget_set_visible (GTK_WIDGET (self->osk), FALSE);
  g_signal_connect (self->osk, "closed", G_CALLBACK (on_osk_closed), NULL);
  gtk_box_append (GTK_BOX (self->root), GTK_WIDGET (self->osk));

  self->nm = hh_network_manager_new ();
  g_signal_connect (self->nm, "ready", G_CALLBACK (on_nm_ready), self);
  g_signal_connect (self->nm, "changed", G_CALLBACK (on_nm_changed), self);
  g_signal_connect (self->nm, "error", G_CALLBACK (on_nm_error), self);

  g_signal_connect (self->root, "map", G_CALLBACK (on_page_mapped), self);

  g_object_set_data_full (G_OBJECT (self->root), "hh-settings-network", self, free_network);
  g_object_set_data (G_OBJECT (self->root), "hh-settings-osk", self->osk);

  return self->root;
}
