/*
 * Casilda Wayland Compositor Widget, as modified for Mediator.
 *
 * Copyright (C) 2024-2026  Juan Pablo Ugarte
 *
 * This library is free software; you can redistribute it and/or
 * modify it under the terms of the GNU Lesser General Public
 * License as published by the Free Software Foundation;
 * version 2.1 of the License.
 *
 * library is distributed in the hope that it will be useful,
 * but WITHOUT ANY WARRANTY; without even the implied warranty of
 * MERCHANTABILITY or FITNESS FOR A PARTICULAR PURPOSE.  See the GNU
 * Lesser General Public License for more details.
 *
 * You should have received a copy of the GNU Lesser General Public
 * License along with this library; if not, write to the Free Software
 * Foundation, Inc., 51 Franklin Street, Fifth Floor, Boston, MA  02110-1301  USA
 *
 * Authors:
 *   Juan Pablo Ugarte <juanpablougarte@gmail.com>
 *
 * SPDX-License-Identifier: LGPL-2.1-only
 *
 * Modified in 2026 for Mediator: one application fills the widget. Windows without a
 * parent are maximized and follow the widget size, dialogs stay centered above them,
 * every surface is tracked, frame callbacks are only sent when drawn, and keyboard and
 * pointer handling were rewritten. See UPSTREAM.md.
 */

#include "casilda-config.h"

#define _POSIX_C_SOURCE 200809L /* clock_gettime */
#define WLR_USE_UNSTABLE 1
#define G_LOG_DOMAIN "Casilda"

#include <linux/input-event-codes.h>
#include <wayland-server-core.h>
#include <wlr/backend.h>
#include <wlr/backend/interface.h>
#include <wlr/interfaces/wlr_keyboard.h>
#include <wlr/interfaces/wlr_output.h>
#include <wlr/interfaces/wlr_pointer.h>
#include <wlr/types/wlr_compositor.h>
#include <wlr/types/wlr_cursor_shape_v1.h>
#include <wlr/types/wlr_data_device.h>
#include <wlr/types/wlr_fractional_scale_v1.h>
#include <wlr/types/wlr_keyboard.h>
#include <wlr/types/wlr_output.h>
#include <wlr/types/wlr_output_layout.h>
#include <wlr/types/wlr_pointer.h>
#include <wlr/types/wlr_pointer_gestures_v1.h>
#include <wlr/types/wlr_seat.h>
#include <wlr/types/wlr_server_decoration.h>
#include <wlr/types/wlr_subcompositor.h>
#include <wlr/types/wlr_viewporter.h>
#include <wlr/types/wlr_xdg_activation_v1.h>
#include <wlr/types/wlr_xdg_decoration_v1.h>
#include <wlr/types/wlr_xdg_foreign_registry.h>
#include <wlr/types/wlr_xdg_foreign_v1.h>
#include <wlr/types/wlr_xdg_foreign_v2.h>
#include <wlr/types/wlr_xdg_output_v1.h>
#include <wlr/types/wlr_xdg_shell.h>
#include <xkbcommon/xkbcommon.h>

#include <gtk/gtk.h>

#ifdef GDK_WINDOWING_WAYLAND
#include <gdk/wayland/gdkwayland.h>
#endif

#include "casilda-compositor.h"
#include "casilda-private.h"
#include "casilda-wayland-source.h"

#if !GTK_CHECK_VERSION (4, 18, 0)
#  define GDK_ACTION_NONE ((GdkDragAction) 0)
#endif

/* Size advertised to clients before the widget has one. */
#define DEFAULT_WIDTH 1280
#define DEFAULT_HEIGHT 800
/* Surface units of one wheel notch, as other compositors send them. */
#define WHEEL_STEP 15
#define MAX_KEYCODE 768
#define POSITIONER_MARGIN 4

typedef struct CasildaToplevel CasildaToplevel;
typedef struct CasildaPopup CasildaPopup;

typedef struct
{
  GtkWidget *self;

  struct wl_display *wl_display;
  GSource           *wl_source;
  gboolean           listening;

  struct wlr_keyboard     keyboard;
  struct wlr_pointer      pointer;
  struct wlr_backend      backend;
  struct wlr_backend_impl backend_impl;
  struct wlr_output       output;
  struct wlr_output_impl  output_impl;
  struct wlr_seat        *seat;
  struct wlr_pointer_gestures_v1  *pointer_gestures;
  struct wlr_xdg_foreign_registry *foreign_registry;

  struct wl_listener output_bind;
  struct wl_listener new_surface;
  struct wl_listener new_xdg_toplevel;
  struct wl_listener new_xdg_popup;
  struct wl_listener new_decoration;
  struct wl_listener request_activate;
  struct wl_listener request_set_shape;
  struct wl_listener request_cursor;
  struct wl_listener request_set_selection;
  struct wl_listener request_start_drag;

  /* All toplevels, and those on screen with the topmost first */
  GList *all_toplevels;
  GList *toplevels;

  CasildaWindowsFunc windows_func;
  gpointer           windows_data;
  guint              n_windows;

  gdouble     scale;
  GdkSurface *root_surface;

  /* Pointer, in widget coordinates */
  gdouble          pointer_x, pointer_y;
  guint            buttons;
  gdouble          origin_x, origin_y; /* of the surface that has the implicit grab */
  CasildaToplevel *moving;
  gdouble          move_x, move_y;
  gboolean         scroll_begun;

  /* Keyboard */
  GdkDevice          *gkeyboard;
  GdkDevice          *gpointer;
  struct xkb_keymap  *host_keymap;
  gboolean            pressed[MAX_KEYCODE];
  guint               n_pressed;
  GtkEventController *key_capture;
  GtkWidget          *key_root;
  gulong              active_handler;

  /* Cursor surface of the client */
  struct wl_listener cursor_commit;
  struct wl_listener cursor_destroy;
  gint               hotspot_x, hotspot_y;

  GdkClipboard       *clipboard;
  gulong              clipboard_handler;
  GdkContentProvider *clipboard_provider;

  /* Drag and drop */
  GdkDrag            *drag;
  GtkDropTargetAsync *drop_target;
  GdkContentProvider *drag_provider;
  GdkTexture         *drag_icon_texture;
  struct wl_listener  drag_icon_commit;
  struct wl_listener  drag_icon_destroy;
} CasildaCompositorPrivate;

struct _CasildaCompositor
{
  GtkWidget parent;
};

/* Every wl_surface: keeps the texture of its last buffer in surface->data. */
typedef struct
{
  CasildaCompositorPrivate *priv;
  struct wlr_surface       *surface;
  struct wl_listener        commit;
  struct wl_listener        destroy;
} CasildaSurface;

struct CasildaToplevel
{
  CasildaCompositorPrivate *priv;
  struct wlr_xdg_toplevel  *xdg_toplevel;
  struct wlr_xdg_toplevel_decoration_v1 *decoration;

  gboolean fill; /* kept at the size of the widget */
  gboolean mapped;
  gint     x, y;
  GList   *popups;

  struct wl_listener map;
  struct wl_listener unmap;
  struct wl_listener commit;
  struct wl_listener destroy;
  struct wl_listener request_move;
  struct wl_listener request_maximize;
  struct wl_listener request_fullscreen;

  struct wl_listener decoration_mode;
  struct wl_listener decoration_destroy;
};

struct CasildaPopup
{
  CasildaCompositorPrivate *priv;
  CasildaToplevel          *toplevel; /* root of the popup chain */
  CasildaPopup             *parent;
  struct wlr_xdg_popup     *xdg_popup;
  GList                    *popups;

  struct wl_listener commit;
  struct wl_listener destroy;
};

G_DEFINE_TYPE_WITH_PRIVATE (CasildaCompositor, casilda_compositor, GTK_TYPE_WIDGET)

#define GET_PRIVATE(d) ((CasildaCompositorPrivate *) casilda_compositor_get_instance_private ((CasildaCompositor *) d))

static void
listener_add (struct wl_listener *listener, struct wl_signal *signal, wl_notify_func_t notify)
{
  listener->notify = notify;
  wl_signal_add (signal, listener);
}

static void
listener_clear (struct wl_listener *listener)
{
  if (listener->notify)
    {
      wl_list_remove (&listener->link);
      listener->notify = NULL;
    }
}

static void
queue_draw (CasildaCompositorPrivate *priv)
{
  if (priv->self)
    gtk_widget_queue_draw (priv->self);
}

static void
get_view_size (CasildaCompositorPrivate *priv, gint *width, gint *height)
{
  *width = gtk_widget_get_width (priv->self);
  *height = gtk_widget_get_height (priv->self);

  if (*width <= 0 || *height <= 0)
    {
      *width = DEFAULT_WIDTH;
      *height = DEFAULT_HEIGHT;
    }
}

/* Surfaces */

static void
surface_handle_commit (struct wl_listener *listener, G_GNUC_UNUSED void *data)
{
  CasildaSurface *s = wl_container_of (listener, s, commit);
  struct wlr_surface *surface = s->surface;
  GdkTexture **stored = (GdkTexture **) &surface->data;

  if (!wlr_surface_has_buffer (surface))
    g_clear_object (stored);
  else if (surface->current.buffer)
    {
      GdkTexture *texture = casilda_buffer_texture_from_wlr (surface->current.buffer,
                                                             &surface->buffer_damage,
                                                             *stored);
      g_clear_object (stored);
      *stored = texture;
    }

  queue_draw (s->priv);
}

static void
surface_handle_destroy (struct wl_listener *listener, G_GNUC_UNUSED void *data)
{
  CasildaSurface *s = wl_container_of (listener, s, destroy);
  GdkTexture **stored = (GdkTexture **) &s->surface->data;

  g_clear_object (stored);
  listener_clear (&s->commit);
  listener_clear (&s->destroy);
  queue_draw (s->priv);
  g_free (s);
}

static void
surface_notify_scale (CasildaCompositorPrivate *priv, struct wlr_surface *surface)
{
  gdouble scale = MAX (priv->scale, 1.0);

  wlr_fractional_scale_v1_notify_scale (surface, scale);
  wlr_surface_set_preferred_buffer_scale (surface, (int32_t) (scale + 0.999));
}

static void
server_new_surface (struct wl_listener *listener, void *data)
{
  CasildaCompositorPrivate *priv = wl_container_of (listener, priv, new_surface);
  CasildaSurface *s = g_new0 (CasildaSurface, 1);

  s->priv = priv;
  s->surface = data;
  listener_add (&s->commit, &s->surface->events.commit, surface_handle_commit);
  listener_add (&s->destroy, &s->surface->events.destroy, surface_handle_destroy);
  wlr_surface_send_enter (s->surface, &priv->output);
  surface_notify_scale (priv, s->surface);
}

/* Drawing */

typedef struct
{
  GtkSnapshot    *snapshot;
  struct timespec now;
  gint            x, y;
} SnapshotData;

static void
snapshot_surface_iter (struct wlr_surface *surface, int sx, int sy, void *data)
{
  SnapshotData *sdata = data;
  GdkTexture *texture = surface->data;

  if (texture)
    {
      gfloat scale = MAX (surface->current.scale, 1);
      /* Size of the buffer and of the surface, both in surface coordinates */
      gfloat bw = gdk_texture_get_width (texture) / scale;
      gfloat bh = gdk_texture_get_height (texture) / scale;
      gfloat w = surface->current.width;
      gfloat h = surface->current.height;
      enum wl_output_transform transform = surface->current.transform;
      graphene_rect_t rect;

      gtk_snapshot_save (sdata->snapshot);
      gtk_snapshot_translate (sdata->snapshot,
                              &GRAPHENE_POINT_INIT (sdata->x + sx, sdata->y + sy));
      gtk_snapshot_push_clip (sdata->snapshot, &GRAPHENE_RECT_INIT (0, 0, w, h));

      if (transform & WL_OUTPUT_TRANSFORM_90)
        {
          gfloat tmp = bw;
          bw = bh;
          bh = tmp;
        }

      if (surface->current.viewport.has_src)
        {
          struct wlr_fbox *src = &surface->current.viewport.src;
          gfloat kx = w / src->width, ky = h / src->height;

          rect = GRAPHENE_RECT_INIT (-src->x * kx, -src->y * ky, bw * kx, bh * ky);
        }
      else
        rect = GRAPHENE_RECT_INIT (0, 0, w, h);

      if (transform != WL_OUTPUT_TRANSFORM_NORMAL)
        {
          gfloat rw = rect.size.width, rh = rect.size.height;

          /* Draw around the centre so one rotation and mirror cover all eight cases */
          gtk_snapshot_translate (sdata->snapshot,
                                  &GRAPHENE_POINT_INIT (rect.origin.x + rw / 2,
                                                        rect.origin.y + rh / 2));
          gtk_snapshot_rotate (sdata->snapshot, (transform & 3) * 90);
          if (transform >= WL_OUTPUT_TRANSFORM_FLIPPED)
            gtk_snapshot_scale (sdata->snapshot, -1.0, 1.0);
          if (transform & WL_OUTPUT_TRANSFORM_90)
            {
              gfloat tmp = rw;
              rw = rh;
              rh = tmp;
            }
          rect = GRAPHENE_RECT_INIT (-rw / 2, -rh / 2, rw, rh);
        }

      gtk_snapshot_append_texture (sdata->snapshot, texture, &rect);
      gtk_snapshot_pop (sdata->snapshot);
      gtk_snapshot_restore (sdata->snapshot);
    }

  /* Frame callbacks are sent only when we draw, so hidden apps stay idle. */
  wlr_surface_send_frame_done (surface, &sdata->now);
}

static void
snapshot_tree (SnapshotData *data, struct wlr_surface *surface, gint x, gint y)
{
  data->x = x;
  data->y = y;
  wlr_surface_for_each_surface (surface, snapshot_surface_iter, data);
}

/* parent_x/y: origin of the parent's window geometry in widget coordinates */
static void
snapshot_popup (CasildaPopup *popup, SnapshotData *data, gint parent_x, gint parent_y)
{
  struct wlr_xdg_surface *xdg_surface = popup->xdg_popup->base;
  gint x = parent_x + popup->xdg_popup->current.geometry.x;
  gint y = parent_y + popup->xdg_popup->current.geometry.y;

  if (xdg_surface->surface->mapped)
    snapshot_tree (data, xdg_surface->surface,
                   x - xdg_surface->geometry.x, y - xdg_surface->geometry.y);

  for (GList *l = g_list_last (popup->popups); l; l = l->prev)
    snapshot_popup (l->data, data, x, y);
}

static gboolean
toplevel_has_dialog (CasildaToplevel *toplevel)
{
  for (GList *l = toplevel->priv->toplevels; l; l = l->next)
    {
      CasildaToplevel *other = l->data;

      if (other->xdg_toplevel->parent == toplevel->xdg_toplevel)
        return TRUE;
    }

  return FALSE;
}

static void
casilda_compositor_snapshot (GtkWidget *widget, GtkSnapshot *snapshot)
{
  CasildaCompositorPrivate *priv = GET_PRIVATE (widget);
  SnapshotData data = { snapshot, {0, }, 0, 0 };

  clock_gettime (CLOCK_MONOTONIC, &data.now);

  /* Bottom to top */
  for (GList *l = g_list_last (priv->toplevels); l; l = l->prev)
    {
      CasildaToplevel *toplevel = l->data;
      struct wlr_xdg_surface *xdg_surface = toplevel->xdg_toplevel->base;
      gboolean dim = toplevel_has_dialog (toplevel);

      if (dim)
        {
          graphene_matrix_t matrix;
          graphene_vec4_t offset;

          graphene_matrix_init_scale (&matrix, 0.8, 0.8, 0.8);
          graphene_vec4_init (&offset, 0, 0, 0, 0);
          gtk_snapshot_push_color_matrix (snapshot, &matrix, &offset);
        }

      snapshot_tree (&data, xdg_surface->surface,
                     toplevel->x - xdg_surface->geometry.x,
                     toplevel->y - xdg_surface->geometry.y);

      if (dim)
        gtk_snapshot_pop (snapshot);

      for (GList *p = g_list_last (toplevel->popups); p; p = p->prev)
        snapshot_popup (p->data, &data, toplevel->x, toplevel->y);
    }
}

/* Keyboard */

static struct xkb_keymap *
host_keymap_ref (CasildaCompositorPrivate *priv)
{
#ifdef GDK_WINDOWING_WAYLAND
  if (priv->gkeyboard && GDK_IS_WAYLAND_DEVICE (priv->gkeyboard))
    {
      struct xkb_keymap *keymap = gdk_wayland_device_get_xkb_keymap (priv->gkeyboard);

      if (keymap)
        return xkb_keymap_ref (keymap);
    }
#endif

  /* Not on Wayland: the XKB_DEFAULT_* variables, or US. */
  struct xkb_context *context = xkb_context_new (XKB_CONTEXT_NO_FLAGS);
  struct xkb_keymap *keymap = xkb_keymap_new_from_names (context, NULL, XKB_KEYMAP_COMPILE_NO_FLAGS);
  xkb_context_unref (context);

  return keymap;
}

/* The host compositor replaces the keymap when the user changes layouts. */
static void
keyboard_update_keymap (CasildaCompositorPrivate *priv)
{
  gboolean is_wayland = FALSE;

#ifdef GDK_WINDOWING_WAYLAND
  is_wayland = priv->gkeyboard && GDK_IS_WAYLAND_DEVICE (priv->gkeyboard);
#endif

  if (priv->host_keymap && !is_wayland)
    return;

  struct xkb_keymap *keymap = host_keymap_ref (priv);

  if (keymap && keymap != priv->host_keymap)
    {
      wlr_keyboard_set_keymap (&priv->keyboard, keymap);
      g_clear_pointer (&priv->host_keymap, xkb_keymap_unref);
      priv->host_keymap = xkb_keymap_ref (keymap);
    }

  g_clear_pointer (&keymap, xkb_keymap_unref);
}

static xkb_mod_mask_t
keymap_mask (struct xkb_keymap *keymap, const char *name)
{
  xkb_mod_index_t index = xkb_keymap_mod_get_index (keymap, name);

  return index == XKB_MOD_INVALID ? 0 : 1u << index;
}

/* Lock modifiers and the layout come from the host: they change outside this view. */
static void
keyboard_update_modifiers (CasildaCompositorPrivate *priv, guint32 group)
{
  struct wlr_keyboard_modifiers mods = priv->keyboard.modifiers;
  xkb_mod_mask_t caps, num, locked = mods.locked;

  if (!priv->host_keymap)
    return;

  caps = keymap_mask (priv->host_keymap, XKB_MOD_NAME_CAPS);
  num = keymap_mask (priv->host_keymap, XKB_MOD_NAME_NUM);
  locked &= ~(caps | num);

  if (priv->gkeyboard && gdk_device_get_caps_lock_state (priv->gkeyboard))
    locked |= caps;
  if (priv->gkeyboard && gdk_device_get_num_lock_state (priv->gkeyboard))
    locked |= num;

  wlr_keyboard_notify_modifiers (&priv->keyboard, mods.depressed, mods.latched, locked, group);
  wlr_seat_keyboard_notify_modifiers (priv->seat, &priv->keyboard.modifiers);
}

static void
keyboard_key (CasildaCompositorPrivate *priv, uint32_t time, uint32_t code, gboolean down)
{
  struct wlr_keyboard_key_event event = {
    .time_msec = time,
    .keycode = code,
    .update_state = true,
    .state = down ? WL_KEYBOARD_KEY_STATE_PRESSED : WL_KEYBOARD_KEY_STATE_RELEASED,
  };

  /* GTK repeats held keys itself; the client does its own repeating. */
  if (code >= MAX_KEYCODE || priv->pressed[code] == down)
    return;

  priv->pressed[code] = down;
  priv->n_pressed += down ? 1 : -1;

  wlr_keyboard_notify_key (&priv->keyboard, &event);
  wlr_seat_keyboard_notify_key (priv->seat, time, code, event.state);
  wlr_seat_keyboard_notify_modifiers (priv->seat, &priv->keyboard.modifiers);
}

static void
keyboard_release_all (CasildaCompositorPrivate *priv)
{
  for (uint32_t code = 0; code < MAX_KEYCODE && priv->n_pressed; code++)
    keyboard_key (priv, GDK_CURRENT_TIME, code, FALSE);
}

/* A modifier held since before the view had the keyboard, as in Ctrl+click. */
static void
keyboard_sync_modifiers (CasildaCompositorPrivate *priv, GdkModifierType state)
{
  xkb_mod_mask_t depressed = 0;

  if (priv->n_pressed || !priv->host_keymap)
    return;

  if (state & GDK_SHIFT_MASK)
    depressed |= keymap_mask (priv->host_keymap, XKB_MOD_NAME_SHIFT);
  if (state & GDK_CONTROL_MASK)
    depressed |= keymap_mask (priv->host_keymap, XKB_MOD_NAME_CTRL);
  if (state & GDK_ALT_MASK)
    depressed |= keymap_mask (priv->host_keymap, XKB_MOD_NAME_ALT);
  if (state & GDK_SUPER_MASK)
    depressed |= keymap_mask (priv->host_keymap, XKB_MOD_NAME_LOGO);

  if (depressed == priv->keyboard.modifiers.depressed)
    return;

  wlr_keyboard_notify_modifiers (&priv->keyboard, depressed,
                                 priv->keyboard.modifiers.latched,
                                 priv->keyboard.modifiers.locked,
                                 priv->keyboard.modifiers.group);
  wlr_seat_keyboard_notify_modifiers (priv->seat, &priv->keyboard.modifiers);
}

/* Runs on the window before anything else: while we have the focus, every key is the app's. */
static gboolean
on_root_key_event (G_GNUC_UNUSED GtkEventControllerLegacy *controller,
                   GdkEvent                               *event,
                   CasildaCompositorPrivate               *priv)
{
  GdkEventType type = gdk_event_get_event_type (event);

  if ((type != GDK_KEY_PRESS && type != GDK_KEY_RELEASE) ||
      gtk_root_get_focus (GTK_ROOT (priv->key_root)) != priv->self)
    return FALSE;

  guint keycode = gdk_key_event_get_keycode (event);

  /* GDK reports XKB keycodes, Wayland evdev ones */
  if (keycode < 8)
    return TRUE;

  keyboard_update_keymap (priv);
  keyboard_update_modifiers (priv, gdk_key_event_get_layout (event));
  keyboard_key (priv, gdk_event_get_time (event), keycode - 8, type == GDK_KEY_PRESS);

  return TRUE;
}

static void keyboard_reenter (CasildaCompositorPrivate *priv);

/* GTK moves no focus when the window is deactivated or activated again, or reports it
 * before the window counts as active, so follow the window itself. */
static void
on_root_active_changed (GtkWindow *window, G_GNUC_UNUSED GParamSpec *pspec, CasildaCompositorPrivate *priv)
{
  if (!gtk_window_is_active (window))
    keyboard_release_all (priv);
  else if (gtk_root_get_focus (GTK_ROOT (window)) == priv->self)
    keyboard_reenter (priv);
}

static void
key_capture_remove (CasildaCompositorPrivate *priv)
{
  if (!priv->key_root)
    return;

  g_clear_signal_handler (&priv->active_handler, priv->key_root);
  gtk_widget_remove_controller (priv->key_root, priv->key_capture);
  priv->key_capture = NULL;
  priv->key_root = NULL;
}

/* Added again on each focus, so that it runs before controllers added in the meantime. */
static void
key_capture_add (CasildaCompositorPrivate *priv)
{
  GtkRoot *root = gtk_widget_get_root (priv->self);

  key_capture_remove (priv);

  if (!root)
    return;

  priv->key_root = GTK_WIDGET (root);
  priv->key_capture = gtk_event_controller_legacy_new ();
  gtk_event_controller_set_propagation_phase (priv->key_capture, GTK_PHASE_CAPTURE);
  g_signal_connect (priv->key_capture, "event", G_CALLBACK (on_root_key_event), priv);
  gtk_widget_add_controller (priv->key_root, priv->key_capture);

  if (GTK_IS_WINDOW (root))
    priv->active_handler = g_signal_connect (root, "notify::is-active",
                                             G_CALLBACK (on_root_active_changed), priv);
}

static void
keyboard_enter (CasildaCompositorPrivate *priv)
{
  CasildaToplevel *top = priv->toplevels ? priv->toplevels->data : NULL;

  GtkRoot *root = gtk_widget_get_root (priv->self);

  /* Not gtk_widget_has_focus(): it is still false while the window becomes active. */
  if (!top || !root || gtk_root_get_focus (root) != priv->self)
    return;

  wlr_seat_keyboard_notify_enter (priv->seat,
                                  top->xdg_toplevel->base->surface,
                                  priv->keyboard.keycodes,
                                  priv->keyboard.num_keycodes,
                                  &priv->keyboard.modifiers);
}

static void clipboard_offer (CasildaCompositorPrivate *priv);

/* A fresh wl_keyboard.enter, with no key or modifier left over from before. */
static void
keyboard_reenter (CasildaCompositorPrivate *priv)
{
  keyboard_update_keymap (priv);
  keyboard_release_all (priv);
  keyboard_sync_modifiers (priv, 0);
  wlr_seat_keyboard_notify_clear_focus (priv->seat);
  clipboard_offer (priv);
  keyboard_enter (priv);
}

static void
on_focus_enter (G_GNUC_UNUSED GtkEventControllerFocus *controller, CasildaCompositorPrivate *priv)
{
  key_capture_add (priv);
  keyboard_reenter (priv);
}

static void
on_focus_leave (G_GNUC_UNUSED GtkEventControllerFocus *controller, CasildaCompositorPrivate *priv)
{
  keyboard_release_all (priv);
  /* Dismisses open menus */
  wlr_seat_pointer_end_grab (priv->seat);
  wlr_seat_keyboard_end_grab (priv->seat);
  wlr_seat_keyboard_notify_clear_focus (priv->seat);
}

/* Windows */

static void
windows_changed (CasildaCompositorPrivate *priv)
{
  guint n = g_list_length (priv->toplevels);

  if (n == priv->n_windows)
    return;

  priv->n_windows = n;

  if (priv->windows_func)
    priv->windows_func (n, priv->windows_data);
}

/* Brings a toplevel and then its dialogs to the front. */
static void
toplevel_raise (CasildaToplevel *toplevel)
{
  CasildaCompositorPrivate *priv = toplevel->priv;
  GList *dialogs = NULL;

  priv->toplevels = g_list_remove (priv->toplevels, toplevel);
  priv->toplevels = g_list_prepend (priv->toplevels, toplevel);

  for (GList *l = priv->toplevels; l; l = l->next)
    {
      CasildaToplevel *other = l->data;

      if (other->xdg_toplevel->parent == toplevel->xdg_toplevel)
        dialogs = g_list_prepend (dialogs, other);
    }

  for (GList *l = dialogs; l; l = l->next)
    toplevel_raise (l->data);

  g_list_free (dialogs);
}

static void
toplevel_focus (CasildaToplevel *toplevel)
{
  CasildaCompositorPrivate *priv = toplevel->priv;

  if (priv->toplevels && priv->toplevels->data == toplevel &&
      priv->seat->keyboard_state.focused_surface)
    return;

  toplevel_raise (toplevel);
  keyboard_enter (priv);
  queue_draw (priv);
}

/* Dialogs stay inside the view and in its middle. */
static void
toplevel_place (CasildaToplevel *toplevel)
{
  struct wlr_box geometry = toplevel->xdg_toplevel->base->geometry;
  gint width, height;

  get_view_size (toplevel->priv, &width, &height);

  if (toplevel->fill)
    {
      toplevel->x = 0;
      toplevel->y = 0;
    }
  else
    {
      toplevel->x = MAX (0, (width - geometry.width) / 2);
      toplevel->y = MAX (0, (height - geometry.height) / 2);
    }
}

static void
toplevel_configure_fill (CasildaToplevel *toplevel)
{
  gint width, height;

  get_view_size (toplevel->priv, &width, &height);
  wlr_xdg_toplevel_set_maximized (toplevel->xdg_toplevel, true);
  wlr_xdg_toplevel_set_activated (toplevel->xdg_toplevel, true);
  wlr_xdg_toplevel_set_size (toplevel->xdg_toplevel, width, height);
}

static void
toplevel_set_decoration_mode (CasildaToplevel *toplevel)
{
  /* Server side, and we draw none: the app fills the view. */
  if (toplevel->decoration && toplevel->xdg_toplevel->base->initialized)
    wlr_xdg_toplevel_decoration_v1_set_mode (toplevel->decoration,
                                             WLR_XDG_TOPLEVEL_DECORATION_V1_MODE_SERVER_SIDE);
}

static void
toplevel_handle_commit (struct wl_listener *listener, G_GNUC_UNUSED void *data)
{
  CasildaToplevel *toplevel = wl_container_of (listener, toplevel, commit);
  struct wlr_xdg_toplevel *xdg_toplevel = toplevel->xdg_toplevel;

  if (xdg_toplevel->base->initial_commit)
    {
      struct wlr_xdg_toplevel_state *state = &xdg_toplevel->current;
      gboolean fixed = state->min_width > 0 && state->min_width == state->max_width &&
                       state->min_height > 0 && state->min_height == state->max_height;
      gint width, height;

      toplevel->fill = !xdg_toplevel->parent && !fixed;
      get_view_size (toplevel->priv, &width, &height);

      if (wl_resource_get_version (xdg_toplevel->resource) >= 5) /* wm_capabilities */
        wlr_xdg_toplevel_set_wm_capabilities (xdg_toplevel, 0);

      if (toplevel->fill)
        toplevel_configure_fill (toplevel);
      else
        {
          if (wl_resource_get_version (xdg_toplevel->resource) >= 4) /* configure_bounds */
            wlr_xdg_toplevel_set_bounds (xdg_toplevel, width, height);
          wlr_xdg_toplevel_set_size (xdg_toplevel, 0, 0);
        }

      toplevel_set_decoration_mode (toplevel);
    }
  else if (toplevel->mapped && !toplevel->fill && toplevel->priv->moving != toplevel)
    toplevel_place (toplevel);
}

static void
toplevel_handle_map (struct wl_listener *listener, G_GNUC_UNUSED void *data)
{
  CasildaToplevel *toplevel = wl_container_of (listener, toplevel, map);
  CasildaCompositorPrivate *priv = toplevel->priv;

  toplevel->mapped = TRUE;
  toplevel_place (toplevel);
  toplevel_focus (toplevel);
  queue_draw (priv);
  windows_changed (priv);
}

static void
toplevel_remove (CasildaToplevel *toplevel)
{
  CasildaCompositorPrivate *priv = toplevel->priv;

  if (!toplevel->mapped)
    return;

  toplevel->mapped = FALSE;
  priv->toplevels = g_list_remove (priv->toplevels, toplevel);

  if (priv->moving == toplevel)
    priv->moving = NULL;

  keyboard_enter (priv);
  queue_draw (priv);
  windows_changed (priv);
}

static void
toplevel_handle_unmap (struct wl_listener *listener, G_GNUC_UNUSED void *data)
{
  CasildaToplevel *toplevel = wl_container_of (listener, toplevel, unmap);

  toplevel_remove (toplevel);
}

static void
popup_forget_toplevel (CasildaPopup *popup)
{
  popup->toplevel = NULL;

  for (GList *l = popup->popups; l; l = l->next)
    popup_forget_toplevel (l->data);
}

static void
decoration_clear (CasildaToplevel *toplevel)
{
  listener_clear (&toplevel->decoration_mode);
  listener_clear (&toplevel->decoration_destroy);
  toplevel->decoration = NULL;
}

static void
toplevel_handle_destroy (struct wl_listener *listener, G_GNUC_UNUSED void *data)
{
  CasildaToplevel *toplevel = wl_container_of (listener, toplevel, destroy);

  toplevel_remove (toplevel);
  decoration_clear (toplevel);

  listener_clear (&toplevel->map);
  listener_clear (&toplevel->unmap);
  listener_clear (&toplevel->commit);
  listener_clear (&toplevel->destroy);
  listener_clear (&toplevel->request_move);
  listener_clear (&toplevel->request_maximize);
  listener_clear (&toplevel->request_fullscreen);

  for (GList *l = toplevel->popups; l; l = l->next)
    popup_forget_toplevel (l->data);
  g_list_free (toplevel->popups);

  toplevel->priv->all_toplevels = g_list_remove (toplevel->priv->all_toplevels, toplevel);
  toplevel->xdg_toplevel->base->data = NULL;
  g_free (toplevel);
}

static void
toplevel_handle_request_move (struct wl_listener *listener, G_GNUC_UNUSED void *data)
{
  CasildaToplevel *toplevel = wl_container_of (listener, toplevel, request_move);
  CasildaCompositorPrivate *priv = toplevel->priv;

  if (toplevel->fill || !priv->buttons)
    return;

  priv->moving = toplevel;
  priv->move_x = priv->pointer_x - toplevel->x;
  priv->move_y = priv->pointer_y - toplevel->y;
}

/* The app stays maximized; a configure is still owed as the answer. */
static void
toplevel_handle_request_maximize (struct wl_listener *listener, G_GNUC_UNUSED void *data)
{
  CasildaToplevel *toplevel = wl_container_of (listener, toplevel, request_maximize);

  if (toplevel->xdg_toplevel->base->initialized)
    wlr_xdg_surface_schedule_configure (toplevel->xdg_toplevel->base);
}

static void
toplevel_handle_request_fullscreen (struct wl_listener *listener, G_GNUC_UNUSED void *data)
{
  CasildaToplevel *toplevel = wl_container_of (listener, toplevel, request_fullscreen);

  if (toplevel->xdg_toplevel->base->initialized)
    wlr_xdg_toplevel_set_fullscreen (toplevel->xdg_toplevel,
                                     toplevel->xdg_toplevel->requested.fullscreen);
}

static void
server_new_xdg_toplevel (struct wl_listener *listener, void *data)
{
  CasildaCompositorPrivate *priv = wl_container_of (listener, priv, new_xdg_toplevel);
  struct wlr_xdg_toplevel *xdg_toplevel = data;
  struct wlr_surface *surface = xdg_toplevel->base->surface;
  CasildaToplevel *toplevel = g_new0 (CasildaToplevel, 1);

  toplevel->priv = priv;
  toplevel->xdg_toplevel = xdg_toplevel;
  xdg_toplevel->base->data = toplevel;
  priv->all_toplevels = g_list_prepend (priv->all_toplevels, toplevel);

  listener_add (&toplevel->map, &surface->events.map, toplevel_handle_map);
  listener_add (&toplevel->unmap, &surface->events.unmap, toplevel_handle_unmap);
  listener_add (&toplevel->commit, &surface->events.commit, toplevel_handle_commit);
  listener_add (&toplevel->destroy, &xdg_toplevel->events.destroy, toplevel_handle_destroy);
  listener_add (&toplevel->request_move, &xdg_toplevel->events.request_move, toplevel_handle_request_move);
  listener_add (&toplevel->request_maximize, &xdg_toplevel->events.request_maximize,
                toplevel_handle_request_maximize);
  listener_add (&toplevel->request_fullscreen, &xdg_toplevel->events.request_fullscreen,
                toplevel_handle_request_fullscreen);
}

static void
decoration_handle_mode (struct wl_listener *listener, G_GNUC_UNUSED void *data)
{
  CasildaToplevel *toplevel = wl_container_of (listener, toplevel, decoration_mode);

  toplevel_set_decoration_mode (toplevel);
}

static void
decoration_handle_destroy (struct wl_listener *listener, G_GNUC_UNUSED void *data)
{
  CasildaToplevel *toplevel = wl_container_of (listener, toplevel, decoration_destroy);

  decoration_clear (toplevel);
}

static void
server_new_decoration (G_GNUC_UNUSED struct wl_listener *listener, void *data)
{
  struct wlr_xdg_toplevel_decoration_v1 *decoration = data;
  CasildaToplevel *toplevel = decoration->toplevel->base->data;

  if (!toplevel)
    return;

  decoration_clear (toplevel);
  toplevel->decoration = decoration;
  listener_add (&toplevel->decoration_mode, &decoration->events.request_mode, decoration_handle_mode);
  listener_add (&toplevel->decoration_destroy, &decoration->events.destroy, decoration_handle_destroy);
  toplevel_set_decoration_mode (toplevel);
}

/* Popups */

static void
popup_handle_commit (struct wl_listener *listener, G_GNUC_UNUSED void *data)
{
  CasildaPopup *popup = wl_container_of (listener, popup, commit);

  if (!popup->xdg_popup->base->initial_commit)
    return;

  if (popup->toplevel)
    {
      CasildaToplevel *toplevel = popup->toplevel;
      gint width, height;

      get_view_size (popup->priv, &width, &height);

      /* The view, in the coordinates of the parent window */
      struct wlr_box box = {
        .x = -toplevel->x + POSITIONER_MARGIN,
        .y = -toplevel->y + POSITIONER_MARGIN,
        .width = width - POSITIONER_MARGIN * 2,
        .height = height - POSITIONER_MARGIN * 2,
      };

      wlr_xdg_popup_unconstrain_from_box (popup->xdg_popup, &box);
    }

  wlr_xdg_surface_schedule_configure (popup->xdg_popup->base);
}

static void
popup_handle_destroy (struct wl_listener *listener, G_GNUC_UNUSED void *data)
{
  CasildaPopup *popup = wl_container_of (listener, popup, destroy);

  if (popup->parent)
    popup->parent->popups = g_list_remove (popup->parent->popups, popup);
  else if (popup->toplevel)
    popup->toplevel->popups = g_list_remove (popup->toplevel->popups, popup);

  for (GList *l = popup->popups; l; l = l->next)
    ((CasildaPopup *) l->data)->parent = NULL;
  g_list_free (popup->popups);

  listener_clear (&popup->commit);
  listener_clear (&popup->destroy);
  popup->xdg_popup->base->data = NULL;
  queue_draw (popup->priv);
  g_free (popup);
}

static void
server_new_xdg_popup (struct wl_listener *listener, void *data)
{
  CasildaCompositorPrivate *priv = wl_container_of (listener, priv, new_xdg_popup);
  struct wlr_xdg_popup *xdg_popup = data;
  struct wlr_xdg_surface *parent;
  CasildaPopup *popup;

  if (!xdg_popup->parent || !(parent = wlr_xdg_surface_try_from_wlr_surface (xdg_popup->parent)) || !parent->data)
    return;

  popup = g_new0 (CasildaPopup, 1);
  popup->priv = priv;
  popup->xdg_popup = xdg_popup;
  xdg_popup->base->data = popup;

  if (parent->role == WLR_XDG_SURFACE_ROLE_TOPLEVEL)
    {
      popup->toplevel = parent->data;
      popup->toplevel->popups = g_list_prepend (popup->toplevel->popups, popup);
    }
  else
    {
      popup->parent = parent->data;
      popup->toplevel = popup->parent->toplevel;
      popup->parent->popups = g_list_prepend (popup->parent->popups, popup);
    }

  listener_add (&popup->commit, &xdg_popup->base->surface->events.commit, popup_handle_commit);
  listener_add (&popup->destroy, &xdg_popup->events.destroy, popup_handle_destroy);
}

/* Pointer */

/* x/y: origin of the parent's window geometry. Returns the surface at the pointer. */
static struct wlr_surface *
popup_surface_at (CasildaPopup *popup, gint x, gint y, double *sx, double *sy)
{
  struct wlr_xdg_surface *xdg_surface = popup->xdg_popup->base;
  CasildaCompositorPrivate *priv = popup->priv;
  struct wlr_surface *surface;

  x += popup->xdg_popup->current.geometry.x;
  y += popup->xdg_popup->current.geometry.y;

  for (GList *l = popup->popups; l; l = l->next)
    if ((surface = popup_surface_at (l->data, x, y, sx, sy)))
      return surface;

  if (!xdg_surface->surface->mapped)
    return NULL;

  return wlr_surface_surface_at (xdg_surface->surface,
                                 priv->pointer_x - x + xdg_surface->geometry.x,
                                 priv->pointer_y - y + xdg_surface->geometry.y,
                                 sx, sy);
}

static struct wlr_surface *
surface_at_pointer (CasildaCompositorPrivate *priv, CasildaToplevel **found, double *sx, double *sy)
{
  for (GList *l = priv->toplevels; l; l = l->next)
    {
      CasildaToplevel *toplevel = l->data;
      struct wlr_xdg_surface *xdg_surface = toplevel->xdg_toplevel->base;
      struct wlr_surface *surface = NULL;

      *found = toplevel;

      for (GList *p = toplevel->popups; p && !surface; p = p->next)
        surface = popup_surface_at (p->data, toplevel->x, toplevel->y, sx, sy);

      if (!surface)
        surface = wlr_surface_surface_at (xdg_surface->surface,
                                          priv->pointer_x - toplevel->x + xdg_surface->geometry.x,
                                          priv->pointer_y - toplevel->y + xdg_surface->geometry.y,
                                          sx, sy);

      if (surface)
        return surface;
    }

  *found = NULL;
  return NULL;
}

static void
pointer_motion (CasildaCompositorPrivate *priv, gdouble x, gdouble y, uint32_t time)
{
  CasildaToplevel *toplevel;
  struct wlr_surface *surface;
  double sx, sy;

  priv->pointer_x = x;
  priv->pointer_y = y;

  if (priv->moving)
    {
      priv->moving->x = x - priv->move_x;
      priv->moving->y = y - priv->move_y;
      queue_draw (priv);
      return;
    }

  /* While a button is held the surface under the press keeps the pointer. */
  if (priv->buttons && priv->seat->pointer_state.focused_surface && !priv->drag)
    {
      wlr_seat_pointer_notify_motion (priv->seat, time, x - priv->origin_x, y - priv->origin_y);
      wlr_seat_pointer_notify_frame (priv->seat);
      return;
    }

  surface = surface_at_pointer (priv, &toplevel, &sx, &sy);

  if (surface)
    {
      wlr_seat_pointer_notify_enter (priv->seat, surface, sx, sy);
      wlr_seat_pointer_notify_motion (priv->seat, time, sx, sy);
    }
  else
    {
      wlr_seat_pointer_notify_clear_focus (priv->seat);
      gtk_widget_set_cursor (priv->self, NULL);
    }

  wlr_seat_pointer_notify_frame (priv->seat);
}

static void
on_motion_enter (GtkEventControllerMotion *controller, gdouble x, gdouble y, CasildaCompositorPrivate *priv)
{
  pointer_motion (priv, x, y,
                  gtk_event_controller_get_current_event_time (GTK_EVENT_CONTROLLER (controller)));
}

static void
on_motion (GtkEventControllerMotion *controller, gdouble x, gdouble y, CasildaCompositorPrivate *priv)
{
  pointer_motion (priv, x, y,
                  gtk_event_controller_get_current_event_time (GTK_EVENT_CONTROLLER (controller)));
}

static void
on_motion_leave (G_GNUC_UNUSED GtkEventControllerMotion *controller, CasildaCompositorPrivate *priv)
{
  if (priv->buttons || priv->drag)
    return;

  wlr_seat_pointer_notify_clear_focus (priv->seat);
  wlr_seat_pointer_notify_frame (priv->seat);
}

static uint32_t
evdev_button (guint button)
{
  switch (button)
    {
    case 1: return BTN_LEFT;
    case 2: return BTN_MIDDLE;
    case 3: return BTN_RIGHT;
    case 8: return BTN_SIDE;
    case 9: return BTN_EXTRA;
    default: return 0;
    }
}

static void
pointer_button (CasildaCompositorPrivate *priv, guint button, gboolean down, uint32_t time)
{
  uint32_t code = evdev_button (button);
  CasildaToplevel *toplevel = NULL;
  struct wlr_surface *surface;
  double sx = 0, sy = 0;

  if (!code)
    return;

  if (down)
    {
      surface = surface_at_pointer (priv, &toplevel, &sx, &sy);

      if (!priv->buttons)
        {
          priv->origin_x = priv->pointer_x - sx;
          priv->origin_y = priv->pointer_y - sy;
        }
      priv->buttons++;

      /* A window behind a dialog gets the click but not the front. */
      if (toplevel && surface && !toplevel_has_dialog (toplevel))
        toplevel_focus (toplevel);
    }
  else if (priv->buttons)
    priv->buttons--;

  wlr_seat_pointer_notify_button (priv->seat, time, code,
                                  down ? WL_POINTER_BUTTON_STATE_PRESSED : WL_POINTER_BUTTON_STATE_RELEASED);
  wlr_seat_pointer_notify_frame (priv->seat);

  if (!priv->buttons)
    {
      priv->moving = NULL;
      pointer_motion (priv, priv->pointer_x, priv->pointer_y, time);
    }
}

/* Where a pointer event is in the widget, including any transform of its ancestors. */
static gboolean
event_position (CasildaCompositorPrivate *priv, GdkEvent *event, graphene_point_t *out)
{
  GtkNative *native = gtk_widget_get_native (priv->self);
  double x, y, dx, dy;

  if (!native || !gdk_event_get_position (event, &x, &y))
    return FALSE;

  gtk_native_get_surface_transform (native, &dx, &dy);

  return gtk_widget_compute_point (GTK_WIDGET (native), priv->self,
                                   &GRAPHENE_POINT_INIT (x - dx, y - dy), out);
}

/* Buttons are taken as raw events so that no gesture around us can cancel them. */
static gboolean
on_button_event (G_GNUC_UNUSED GtkEventControllerLegacy *controller,
                 GdkEvent                               *event,
                 CasildaCompositorPrivate               *priv)
{
  GdkEventType type = gdk_event_get_event_type (event);
  graphene_point_t point;

  if (type != GDK_BUTTON_PRESS && type != GDK_BUTTON_RELEASE)
    return FALSE;

  if (event_position (priv, event, &point))
    pointer_motion (priv, point.x, point.y, gdk_event_get_time (event));

  if (type == GDK_BUTTON_PRESS)
    {
      gtk_widget_grab_focus (priv->self);
      keyboard_sync_modifiers (priv, gdk_event_get_modifier_state (event));
    }

  pointer_button (priv, gdk_button_event_get_button (event), type == GDK_BUTTON_PRESS,
                  gdk_event_get_time (event));

  return TRUE;
}

static void
on_scroll_begin (G_GNUC_UNUSED GtkEventControllerScroll *controller, CasildaCompositorPrivate *priv)
{
  priv->scroll_begun = TRUE;
}

static gboolean
on_scroll (GtkEventControllerScroll *controller, gdouble dx, gdouble dy, CasildaCompositorPrivate *priv)
{
  uint32_t time = gtk_event_controller_get_current_event_time (GTK_EVENT_CONTROLLER (controller));
  GdkEvent *event = gtk_event_controller_get_current_event (GTK_EVENT_CONTROLLER (controller));
  gboolean wheel = gtk_event_controller_scroll_get_unit (controller) == GDK_SCROLL_UNIT_WHEEL;
  enum wl_pointer_axis_source source = wheel ? WL_POINTER_AXIS_SOURCE_WHEEL :
    priv->scroll_begun ? WL_POINTER_AXIS_SOURCE_FINGER : WL_POINTER_AXIS_SOURCE_CONTINUOUS;
  double delta[2] = { dx, dy };
  const enum wl_pointer_axis axis[2] = { WL_POINTER_AXIS_HORIZONTAL_SCROLL, WL_POINTER_AXIS_VERTICAL_SCROLL };

  if (event)
    keyboard_sync_modifiers (priv, gdk_event_get_modifier_state (event));

  for (int i = 0; i < 2; i++)
    if (delta[i] != 0.0)
      wlr_seat_pointer_notify_axis (priv->seat, time, axis[i],
                                    wheel ? delta[i] * WHEEL_STEP : delta[i],
                                    wheel ? delta[i] * WLR_POINTER_AXIS_DISCRETE_STEP : 0,
                                    source, WL_POINTER_AXIS_RELATIVE_DIRECTION_IDENTICAL);

  wlr_seat_pointer_notify_frame (priv->seat);

  return TRUE;
}

static void
on_scroll_end (GtkEventControllerScroll *controller, CasildaCompositorPrivate *priv)
{
  uint32_t time = gtk_event_controller_get_current_event_time (GTK_EVENT_CONTROLLER (controller));

  if (!priv->scroll_begun)
    return;

  priv->scroll_begun = FALSE;

  for (int axis = 0; axis < 2; axis++)
    wlr_seat_pointer_notify_axis (priv->seat, time, axis, 0, 0, WL_POINTER_AXIS_SOURCE_FINGER,
                                  WL_POINTER_AXIS_RELATIVE_DIRECTION_IDENTICAL);
  wlr_seat_pointer_notify_frame (priv->seat);
}

static gboolean
on_touchpad_event (GtkEventControllerLegacy *controller, GdkEvent *event, CasildaCompositorPrivate *priv)
{
  uint32_t time = gtk_event_controller_get_current_event_time (GTK_EVENT_CONTROLLER (controller));
  GdkEventType type = gdk_event_get_event_type (event);
  GdkTouchpadGesturePhase phase;
  double dx, dy;

  if (type != GDK_TOUCHPAD_SWIPE && type != GDK_TOUCHPAD_PINCH && type != GDK_TOUCHPAD_HOLD)
    return FALSE;

  phase = gdk_touchpad_event_get_gesture_phase (event);

  if (phase == GDK_TOUCHPAD_GESTURE_PHASE_BEGIN)
    {
      guint fingers = gdk_touchpad_event_get_n_fingers (event);

      if (type == GDK_TOUCHPAD_SWIPE)
        wlr_pointer_gestures_v1_send_swipe_begin (priv->pointer_gestures, priv->seat, time, fingers);
      else if (type == GDK_TOUCHPAD_PINCH)
        wlr_pointer_gestures_v1_send_pinch_begin (priv->pointer_gestures, priv->seat, time, fingers);
      else
        wlr_pointer_gestures_v1_send_hold_begin (priv->pointer_gestures, priv->seat, time, fingers);
    }
  else if (phase == GDK_TOUCHPAD_GESTURE_PHASE_UPDATE && type != GDK_TOUCHPAD_HOLD)
    {
      gdk_touchpad_event_get_deltas (event, &dx, &dy);

      if (type == GDK_TOUCHPAD_SWIPE)
        wlr_pointer_gestures_v1_send_swipe_update (priv->pointer_gestures, priv->seat, time, dx, dy);
      else
        wlr_pointer_gestures_v1_send_pinch_update (priv->pointer_gestures, priv->seat, time, dx, dy,
                                                   gdk_touchpad_event_get_pinch_scale (event),
                                                   gdk_touchpad_event_get_pinch_angle_delta (event) * (180.0 / G_PI));
    }
  else if (phase == GDK_TOUCHPAD_GESTURE_PHASE_END || phase == GDK_TOUCHPAD_GESTURE_PHASE_CANCEL)
    {
      bool cancel = phase == GDK_TOUCHPAD_GESTURE_PHASE_CANCEL;

      if (type == GDK_TOUCHPAD_SWIPE)
        wlr_pointer_gestures_v1_send_swipe_end (priv->pointer_gestures, priv->seat, time, cancel);
      else if (type == GDK_TOUCHPAD_PINCH)
        wlr_pointer_gestures_v1_send_pinch_end (priv->pointer_gestures, priv->seat, time, cancel);
      else
        wlr_pointer_gestures_v1_send_hold_end (priv->pointer_gestures, priv->seat, time, cancel);
    }

  return TRUE;
}

/* Cursor */

static void
cursor_apply (CasildaCompositorPrivate *priv, struct wlr_surface *surface)
{
  GdkTexture *texture = surface->data;

  if (!texture)
    {
      gtk_widget_set_cursor_from_name (priv->self, "none");
      return;
    }

  g_autoptr (GdkCursor) cursor = gdk_cursor_new_from_texture (texture,
                                                              CLAMP (priv->hotspot_x, 0, gdk_texture_get_width (texture) - 1),
                                                              CLAMP (priv->hotspot_y, 0, gdk_texture_get_height (texture) - 1),
                                                              NULL);
  gtk_widget_set_cursor (priv->self, cursor);
}

static void
cursor_clear (CasildaCompositorPrivate *priv)
{
  listener_clear (&priv->cursor_commit);
  listener_clear (&priv->cursor_destroy);
}

static void
cursor_handle_commit (struct wl_listener *listener, void *data)
{
  CasildaCompositorPrivate *priv = wl_container_of (listener, priv, cursor_commit);
  struct wlr_surface *surface = data;

  priv->hotspot_x -= surface->current.dx;
  priv->hotspot_y -= surface->current.dy;
  cursor_apply (priv, surface);
}

static void
cursor_handle_destroy (struct wl_listener *listener, G_GNUC_UNUSED void *data)
{
  CasildaCompositorPrivate *priv = wl_container_of (listener, priv, cursor_destroy);

  cursor_clear (priv);
}

static void
seat_request_cursor (struct wl_listener *listener, void *data)
{
  CasildaCompositorPrivate *priv = wl_container_of (listener, priv, request_cursor);
  struct wlr_seat_pointer_request_set_cursor_event *event = data;

  if (priv->seat->pointer_state.focused_client != event->seat_client)
    return;

  cursor_clear (priv);

  if (!event->surface)
    {
      gtk_widget_set_cursor_from_name (priv->self, "none");
      return;
    }

  priv->hotspot_x = event->hotspot_x;
  priv->hotspot_y = event->hotspot_y;
  listener_add (&priv->cursor_commit, &event->surface->events.commit, cursor_handle_commit);
  listener_add (&priv->cursor_destroy, &event->surface->events.destroy, cursor_handle_destroy);

  if (event->surface->data)
    cursor_apply (priv, event->surface);
}

static void
server_request_set_shape (struct wl_listener *listener, void *data)
{
  CasildaCompositorPrivate *priv = wl_container_of (listener, priv, request_set_shape);
  struct wlr_cursor_shape_manager_v1_request_set_shape_event *event = data;

  if (priv->seat->pointer_state.focused_client != event->seat_client)
    return;

  cursor_clear (priv);
  gtk_widget_set_cursor_from_name (priv->self, wlr_cursor_shape_v1_name (event->shape));
}

static void
server_request_activate (G_GNUC_UNUSED struct wl_listener *listener, void *data)
{
  struct wlr_xdg_activation_v1_request_activate_event *event = data;
  struct wlr_xdg_toplevel *xdg_toplevel = wlr_xdg_toplevel_try_from_wlr_surface (event->surface);
  CasildaToplevel *toplevel = xdg_toplevel ? xdg_toplevel->base->data : NULL;

  if (toplevel && toplevel->mapped)
    toplevel_focus (toplevel);
}

/* Clipboard */

static void
clipboard_offer (CasildaCompositorPrivate *priv)
{
  /* What the app copied itself is already its own selection. */
  if (!priv->clipboard ||
      (priv->clipboard_provider &&
       gdk_clipboard_get_content (priv->clipboard) == priv->clipboard_provider))
    return;

  struct wlr_data_source *source = casilda_data_source_new (G_OBJECT (priv->clipboard));
  wlr_seat_set_selection (priv->seat, source, wl_display_next_serial (priv->wl_display));
}

static void
on_clipboard_changed (G_GNUC_UNUSED GdkClipboard *clipboard, CasildaCompositorPrivate *priv)
{
  clipboard_offer (priv);
}

static void
seat_request_set_selection (struct wl_listener *listener, void *data)
{
  CasildaCompositorPrivate *priv = wl_container_of (listener, priv, request_set_selection);
  struct wlr_seat_request_set_selection_event *event = data;

  wlr_seat_set_selection (priv->seat, event->source, event->serial);

  if (!priv->clipboard || !event->source)
    return;

  g_set_object (&priv->clipboard_provider, NULL);
  priv->clipboard_provider = casilda_content_provider_new (event->source);

  g_signal_handlers_block_by_func (priv->clipboard, on_clipboard_changed, priv);
  gdk_clipboard_set_content (priv->clipboard, priv->clipboard_provider);
  g_signal_handlers_unblock_by_func (priv->clipboard, on_clipboard_changed, priv);
}

/* Drag and drop */

static void
drag_icon_clear (CasildaCompositorPrivate *priv)
{
  g_clear_object (&priv->drag_icon_texture);
  listener_clear (&priv->drag_icon_commit);
  listener_clear (&priv->drag_icon_destroy);
}

static void
drag_icon_handle_commit (struct wl_listener *listener, void *data)
{
  CasildaCompositorPrivate *priv = wl_container_of (listener, priv, drag_icon_commit);
  struct wlr_surface *surface = data;

  if (!surface->data || !priv->drag)
    return;

  g_set_object (&priv->drag_icon_texture, surface->data);
  gtk_drag_icon_set_from_paintable (priv->drag, GDK_PAINTABLE (priv->drag_icon_texture),
                                    -surface->current.dx, -surface->current.dy);
}

static void
drag_icon_handle_destroy (struct wl_listener *listener, G_GNUC_UNUSED void *data)
{
  CasildaCompositorPrivate *priv = wl_container_of (listener, priv, drag_icon_destroy);

  drag_icon_clear (priv);
}

static void on_drag_finished (GdkDrag *drag, CasildaCompositorPrivate *priv);
static void on_drag_cancel (GdkDrag *drag, GdkDragCancelReason reason, CasildaCompositorPrivate *priv);

static void
drag_end (CasildaCompositorPrivate *priv, gboolean success)
{
  gtk_drop_target_async_set_formats (priv->drop_target, NULL);

  g_signal_handlers_disconnect_by_func (priv->drag, on_drag_finished, priv);
  g_signal_handlers_disconnect_by_func (priv->drag, on_drag_cancel, priv);
  gdk_drag_drop_done (priv->drag, success);
  g_clear_object (&priv->drag);

  priv->buttons = 1;
  pointer_button (priv, 1, FALSE, GDK_CURRENT_TIME);
  wlr_seat_pointer_notify_clear_focus (priv->seat);
}

static void
on_drag_finished (G_GNUC_UNUSED GdkDrag *drag, CasildaCompositorPrivate *priv)
{
  drag_end (priv, TRUE);
}

static void
on_drag_cancel (G_GNUC_UNUSED GdkDrag *drag, G_GNUC_UNUSED GdkDragCancelReason reason, CasildaCompositorPrivate *priv)
{
  drag_end (priv, FALSE);
}

static void
seat_request_start_drag (struct wl_listener *listener, void *data)
{
  CasildaCompositorPrivate *priv = wl_container_of (listener, priv, request_start_drag);
  struct wlr_seat_request_start_drag_event *event = data;
  struct wlr_drag *drag = event->drag;

  if (priv->drag || !drag->source ||
      !wlr_seat_validate_pointer_grab_serial (priv->seat, event->origin, event->serial))
    {
      if (drag->source)
        wlr_data_source_destroy (drag->source);
      return;
    }

  wlr_seat_start_pointer_drag (priv->seat, drag, event->serial);

  g_set_object (&priv->drag_provider, NULL);
  priv->drag_provider = casilda_content_provider_new (drag->source);

  GdkDragAction actions = casilda_data_source_action_from_wl (drag->source->actions);
  g_autoptr (GdkContentFormats) formats = gdk_content_provider_ref_formats (priv->drag_provider);

  gtk_drop_target_async_set_formats (priv->drop_target, formats);
  gtk_drop_target_async_set_actions (priv->drop_target, actions);

  priv->drag = gdk_drag_begin (gtk_native_get_surface (gtk_widget_get_native (priv->self)),
                               priv->gpointer, priv->drag_provider, actions,
                               priv->pointer_x, priv->pointer_y);
  if (!priv->drag)
    return;

  g_signal_connect (priv->drag, "dnd-finished", G_CALLBACK (on_drag_finished), priv);
  g_signal_connect (priv->drag, "cancel", G_CALLBACK (on_drag_cancel), priv);

  if (drag->icon)
    {
      struct wlr_surface *surface = drag->icon->surface;

      listener_add (&priv->drag_icon_commit, &surface->events.commit, drag_icon_handle_commit);
      listener_add (&priv->drag_icon_destroy, &surface->events.destroy, drag_icon_handle_destroy);
    }
}

static gboolean
on_drop_accept (G_GNUC_UNUSED GtkDropTargetAsync       *target,
                G_GNUC_UNUSED GdkDrop                  *drop,
                G_GNUC_UNUSED CasildaCompositorPrivate *priv)
{
  return TRUE;
}

static GdkDragAction
drop_action (CasildaCompositorPrivate *priv)
{
  if (priv->seat->drag_source)
    return casilda_data_source_action_from_wl (priv->seat->drag_source->current_dnd_action);

  return GDK_ACTION_NONE;
}

static gboolean
on_drop (G_GNUC_UNUSED GtkDropTargetAsync *target,
         GdkDrop                          *drop,
         double                            x,
         double                            y,
         CasildaCompositorPrivate         *priv)
{
  GdkDragAction action = drop_action (priv);

  if (priv->drag)
    gdk_drop_finish (drop, action);
  else
    {
      /* The data source finishes the drop once the data has been read */
      g_object_set_data (G_OBJECT (drop), "dnd-action", GUINT_TO_POINTER (action));

      /* GTK consumed the real button release */
      pointer_motion (priv, x, y, GDK_CURRENT_TIME);
      priv->buttons = 1;
      pointer_button (priv, 1, FALSE, GDK_CURRENT_TIME);
    }

  return action != GDK_ACTION_NONE;
}

static GdkDragAction
on_drop_enter (G_GNUC_UNUSED GtkDropTargetAsync *target,
               GdkDrop                          *drop,
               gdouble                           x,
               gdouble                           y,
               CasildaCompositorPrivate         *priv)
{
  /* A drag coming from the host: start one inside, sourced by the top window */
  if (!priv->drag && priv->toplevels)
    {
      CasildaToplevel *toplevel = priv->toplevels->data;
      struct wl_client *client = wl_resource_get_client (toplevel->xdg_toplevel->resource);
      struct wlr_seat_client *seat_client = wlr_seat_client_for_wl_client (priv->seat, client);
      struct wlr_data_source *source;
      struct wlr_drag *drag;
      uint32_t serial;

      if (!seat_client)
        return GDK_ACTION_NONE;

      source = casilda_data_source_new (G_OBJECT (drop));
      drag = wlr_drag_create (seat_client, source, NULL);

      if (!drag)
        {
          wlr_data_source_destroy (source);
          return GDK_ACTION_NONE;
        }

      /* wlroots starts a drag from a button press */
      wlr_seat_pointer_notify_enter (priv->seat, toplevel->xdg_toplevel->base->surface, -16, -16);
      serial = wlr_seat_pointer_notify_button (priv->seat, GDK_CURRENT_TIME, BTN_LEFT,
                                               WL_POINTER_BUTTON_STATE_PRESSED);
      wlr_seat_start_pointer_drag (priv->seat, drag, serial);
    }

  pointer_motion (priv, x, y, GDK_CURRENT_TIME);

  return drop_action (priv);
}

static void
on_drop_leave (G_GNUC_UNUSED GtkDropTargetAsync *target,
               G_GNUC_UNUSED GdkDrop            *drop,
               CasildaCompositorPrivate         *priv)
{
  if (!priv->drag && priv->seat->drag_source)
    wlr_data_source_destroy (priv->seat->drag_source);
  else
    wlr_seat_pointer_notify_clear_focus (priv->seat);
}

static GdkDragAction
on_drop_motion (G_GNUC_UNUSED GtkDropTargetAsync *target,
                G_GNUC_UNUSED GdkDrop            *drop,
                gdouble                           x,
                gdouble                           y,
                CasildaCompositorPrivate         *priv)
{
  pointer_motion (priv, x, y, GDK_CURRENT_TIME);

  return drop_action (priv);
}

/* Output */

static void
set_output_resolution (CasildaCompositorPrivate *priv)
{
  struct wlr_output_state state;
  gint width, height;

  get_view_size (priv, &width, &height);

  wlr_output_state_init (&state);
  wlr_output_state_set_enabled (&state, true);
  /* A refresh rate, in mHz: clients pace their animations by it. */
  wlr_output_state_set_custom_mode (&state, width * priv->scale, height * priv->scale, 60000);
  wlr_output_state_set_scale (&state, priv->scale);
  wlr_output_commit_state (&priv->output, &state);
  wlr_output_state_finish (&state);
}

static void
scale_iter (struct wlr_surface *surface, G_GNUC_UNUSED int sx, G_GNUC_UNUSED int sy, void *data)
{
  surface_notify_scale (data, surface);
}

static void
on_root_surface_scale (GdkSurface *surface, G_GNUC_UNUSED GParamSpec *pspec, GtkWidget *widget)
{
  CasildaCompositorPrivate *priv = GET_PRIVATE (widget);

  priv->scale = gdk_surface_get_scale (surface);
  set_output_resolution (priv);

  for (GList *l = priv->toplevels; l; l = l->next)
    {
      CasildaToplevel *toplevel = l->data;

      wlr_xdg_surface_for_each_surface (toplevel->xdg_toplevel->base, scale_iter, priv);
    }
}

static void
casilda_compositor_size_allocate (GtkWidget *widget, int w, int h, G_GNUC_UNUSED int baseline)
{
  CasildaCompositorPrivate *priv = GET_PRIVATE (widget);

  if (w <= 0 || h <= 0)
    return;

  set_output_resolution (priv);

  for (GList *l = priv->all_toplevels; l; l = l->next)
    {
      CasildaToplevel *toplevel = l->data;

      if (!toplevel->xdg_toplevel->base->initialized)
        continue;

      if (toplevel->fill)
        {
          if (toplevel->xdg_toplevel->scheduled.width != w ||
              toplevel->xdg_toplevel->scheduled.height != h)
            toplevel_configure_fill (toplevel);
        }
      else if (toplevel->mapped)
        toplevel_place (toplevel);
    }
}

static void
casilda_compositor_realize (GtkWidget *widget)
{
  CasildaCompositorPrivate *priv = GET_PRIVATE (widget);
  GdkSeat *seat;

  GTK_WIDGET_CLASS (casilda_compositor_parent_class)->realize (widget);

  seat = gdk_display_get_default_seat (gtk_widget_get_display (widget));
  /* A compositor without input devices has no seat. */
  if (seat)
    {
      g_set_object (&priv->gkeyboard, gdk_seat_get_keyboard (seat));
      g_set_object (&priv->gpointer, gdk_seat_get_pointer (seat));
    }
  keyboard_update_keymap (priv);

  priv->root_surface = gtk_native_get_surface (gtk_widget_get_native (widget));
  priv->scale = gdk_surface_get_scale (priv->root_surface);
  g_signal_connect (priv->root_surface, "notify::scale", G_CALLBACK (on_root_surface_scale), widget);
  set_output_resolution (priv);

  priv->clipboard = gtk_widget_get_clipboard (widget);
  priv->clipboard_handler = g_signal_connect (priv->clipboard, "changed",
                                              G_CALLBACK (on_clipboard_changed), priv);
  clipboard_offer (priv);
}

static void
casilda_compositor_unrealize (GtkWidget *widget)
{
  CasildaCompositorPrivate *priv = GET_PRIVATE (widget);

  if (priv->clipboard)
    {
      /* Do not leave a clipboard that reads from a compositor about to go away. */
      if (priv->clipboard_provider &&
          gdk_clipboard_get_content (priv->clipboard) == priv->clipboard_provider)
        gdk_clipboard_set_content (priv->clipboard, NULL);
      g_clear_signal_handler (&priv->clipboard_handler, priv->clipboard);
      priv->clipboard = NULL;
    }

  if (priv->root_surface)
    {
      g_signal_handlers_disconnect_by_func (priv->root_surface, on_root_surface_scale, widget);
      priv->root_surface = NULL;
    }

  GTK_WIDGET_CLASS (casilda_compositor_parent_class)->unrealize (widget);
}

static void
casilda_compositor_unroot (GtkWidget *widget)
{
  CasildaCompositorPrivate *priv = GET_PRIVATE (widget);

  keyboard_release_all (priv);
  key_capture_remove (priv);

  GTK_WIDGET_CLASS (casilda_compositor_parent_class)->unroot (widget);
}

/* wlroots */

static bool
backend_start (G_GNUC_UNUSED struct wlr_backend *backend)
{
  return true;
}

static void
backend_destroy (struct wlr_backend *backend)
{
  CasildaCompositorPrivate *priv = wl_container_of (backend, priv, backend);

  wlr_backend_finish (&priv->backend);
  /* Not wlr_output_destroy(): without a destroy hook it frees the output, and ours is
   * part of the widget. */
  wlr_output_finish (&priv->output);
}

static bool
output_commit (G_GNUC_UNUSED struct wlr_output             *output,
               G_GNUC_UNUSED const struct wlr_output_state *state)
{
  return true;
}

static void
output_handle_bind (G_GNUC_UNUSED struct wl_listener *listener, void *data)
{
  const struct wlr_output_event_bind *e = data;
  struct wlr_output *o = e->output;

  wl_output_send_geometry (e->resource, 0, 0, o->phys_width, o->phys_height, o->subpixel,
                           o->make, o->model, o->transform);
}

static void
compositor_wlr_init (CasildaCompositorPrivate *priv, const gchar *socket)
{
  struct wlr_output_state state;

  priv->wl_display = wl_display_create ();

  priv->backend_impl.start = backend_start;
  priv->backend_impl.destroy = backend_destroy;
  wlr_backend_init (&priv->backend, &priv->backend_impl);

  if (g_getenv ("MEDIATOR_EMBED_SHM") == NULL)
    casilda_buffer_configure_dmabuf (priv->wl_display);
  casilda_buffer_configure_shm (priv->wl_display);

  struct wlr_compositor *compositor = wlr_compositor_create (priv->wl_display, 6, NULL);
  listener_add (&priv->new_surface, &compositor->events.new_surface, server_new_surface);
  wlr_subcompositor_create (priv->wl_display);
  wlr_data_device_manager_create (priv->wl_display);
  wlr_viewporter_create (priv->wl_display);
  wlr_fractional_scale_manager_v1_create (priv->wl_display, 1);

  struct wlr_xdg_shell *xdg_shell = wlr_xdg_shell_create (priv->wl_display, 6);
  listener_add (&priv->new_xdg_toplevel, &xdg_shell->events.new_toplevel, server_new_xdg_toplevel);
  listener_add (&priv->new_xdg_popup, &xdg_shell->events.new_popup, server_new_xdg_popup);

  struct wlr_xdg_decoration_manager_v1 *decoration = wlr_xdg_decoration_manager_v1_create (priv->wl_display);
  listener_add (&priv->new_decoration, &decoration->events.new_toplevel_decoration, server_new_decoration);
  wlr_server_decoration_manager_set_default_mode (wlr_server_decoration_manager_create (priv->wl_display),
                                                  WLR_SERVER_DECORATION_MANAGER_MODE_SERVER);

  struct wlr_xdg_activation_v1 *activation = wlr_xdg_activation_v1_create (priv->wl_display);
  listener_add (&priv->request_activate, &activation->events.request_activate, server_request_activate);

  struct wlr_cursor_shape_manager_v1 *shapes = wlr_cursor_shape_manager_v1_create (priv->wl_display, 1);
  listener_add (&priv->request_set_shape, &shapes->events.request_set_shape, server_request_set_shape);

  priv->pointer_gestures = wlr_pointer_gestures_v1_create (priv->wl_display);

  priv->seat = wlr_seat_create (priv->wl_display, "seat0");
  listener_add (&priv->request_cursor, &priv->seat->events.request_set_cursor, seat_request_cursor);
  listener_add (&priv->request_set_selection, &priv->seat->events.request_set_selection,
                seat_request_set_selection);
  listener_add (&priv->request_start_drag, &priv->seat->events.request_start_drag, seat_request_start_drag);

  priv->foreign_registry = wlr_xdg_foreign_registry_create (priv->wl_display);
  wlr_xdg_foreign_v1_create (priv->wl_display, priv->foreign_registry);
  wlr_xdg_foreign_v2_create (priv->wl_display, priv->foreign_registry);

  wlr_pointer_init (&priv->pointer, NULL, "Casilda-pointer");
  wlr_keyboard_init (&priv->keyboard, NULL, "Casilda-keyboard");
  wlr_keyboard_set_repeat_info (&priv->keyboard, 25, 600);
  wlr_seat_set_keyboard (priv->seat, &priv->keyboard);
  wlr_seat_set_capabilities (priv->seat, WL_SEAT_CAPABILITY_POINTER | WL_SEAT_CAPABILITY_KEYBOARD);

  /* The output */
  priv->output_impl.commit = output_commit;
  wlr_output_state_init (&state);
  wlr_output_state_set_custom_mode (&state, DEFAULT_WIDTH, DEFAULT_HEIGHT, 60000);
  wlr_output_state_set_enabled (&state, true);
  wlr_output_init (&priv->output, &priv->backend, &priv->output_impl,
                   wl_display_get_event_loop (priv->wl_display), &state);
  wlr_output_state_finish (&state);
  priv->output.make = g_strdup ("Casilda");
  priv->output.model = g_strdup (CASILDA_VERSION_S);
  wlr_output_set_name (&priv->output, "CasildaCompositor");
  listener_add (&priv->output_bind, &priv->output.events.bind, output_handle_bind);

  struct wlr_output_layout *layout = wlr_output_layout_create (priv->wl_display);
  wlr_output_layout_add_auto (layout, &priv->output);
  wlr_xdg_output_manager_v1_create (priv->wl_display, layout);
  wlr_output_create_global (&priv->output, priv->wl_display);

  if (socket)
    priv->listening = wl_display_add_socket (priv->wl_display, socket) == 0;
}

/* GObject */

static void
casilda_compositor_init (CasildaCompositor *compositor)
{
  GtkWidget *widget = GTK_WIDGET (compositor);
  CasildaCompositorPrivate *priv = GET_PRIVATE (compositor);
  GtkEventController *controller;

  priv->self = widget;
  priv->scale = 1.0;

  gtk_widget_set_overflow (widget, GTK_OVERFLOW_HIDDEN);
  gtk_widget_set_focusable (widget, TRUE);

  controller = gtk_event_controller_motion_new ();
  g_signal_connect (controller, "enter", G_CALLBACK (on_motion_enter), priv);
  g_signal_connect (controller, "motion", G_CALLBACK (on_motion), priv);
  g_signal_connect (controller, "leave", G_CALLBACK (on_motion_leave), priv);
  gtk_widget_add_controller (widget, controller);

  controller = gtk_event_controller_legacy_new ();
  g_signal_connect (controller, "event", G_CALLBACK (on_button_event), priv);
  gtk_widget_add_controller (widget, controller);

  controller = gtk_event_controller_scroll_new (GTK_EVENT_CONTROLLER_SCROLL_BOTH_AXES);
  g_signal_connect (controller, "scroll-begin", G_CALLBACK (on_scroll_begin), priv);
  g_signal_connect (controller, "scroll", G_CALLBACK (on_scroll), priv);
  g_signal_connect (controller, "scroll-end", G_CALLBACK (on_scroll_end), priv);
  gtk_widget_add_controller (widget, controller);

  controller = gtk_event_controller_legacy_new ();
  g_signal_connect (controller, "event", G_CALLBACK (on_touchpad_event), priv);
  gtk_widget_add_controller (widget, controller);

  controller = gtk_event_controller_focus_new ();
  g_signal_connect (controller, "enter", G_CALLBACK (on_focus_enter), priv);
  g_signal_connect (controller, "leave", G_CALLBACK (on_focus_leave), priv);
  gtk_widget_add_controller (widget, controller);

  priv->drop_target = gtk_drop_target_async_new (NULL, GDK_ACTION_COPY | GDK_ACTION_MOVE | GDK_ACTION_LINK | GDK_ACTION_ASK);
  g_signal_connect (priv->drop_target, "accept", G_CALLBACK (on_drop_accept), priv);
  g_signal_connect (priv->drop_target, "drop", G_CALLBACK (on_drop), priv);
  g_signal_connect (priv->drop_target, "drag-enter", G_CALLBACK (on_drop_enter), priv);
  g_signal_connect (priv->drop_target, "drag-leave", G_CALLBACK (on_drop_leave), priv);
  g_signal_connect (priv->drop_target, "drag-motion", G_CALLBACK (on_drop_motion), priv);
  gtk_widget_add_controller (widget, GTK_EVENT_CONTROLLER (priv->drop_target));
}

CasildaCompositor *
casilda_compositor_new (const gchar *socket)
{
  CasildaCompositor *compositor = g_object_new (CASILDA_COMPOSITOR_TYPE, NULL);
  CasildaCompositorPrivate *priv = GET_PRIVATE (compositor);

  compositor_wlr_init (priv, socket);

  priv->wl_source = casilda_wayland_source_new (priv->wl_display);
  g_source_attach (priv->wl_source, NULL);

  if (!wlr_backend_start (&priv->backend))
    g_warning ("Could not start the backend");

  return compositor;
}

gboolean
casilda_compositor_is_listening (CasildaCompositor *compositor)
{
  return GET_PRIVATE (compositor)->listening;
}

void
casilda_compositor_set_windows_func (CasildaCompositor  *compositor,
                                     CasildaWindowsFunc  func,
                                     gpointer            user_data)
{
  CasildaCompositorPrivate *priv = GET_PRIVATE (compositor);

  priv->windows_func = func;
  priv->windows_data = user_data;
}

/* As if each window's close button had been pressed, dialogs first. */
void
casilda_compositor_close_windows (CasildaCompositor *compositor)
{
  CasildaCompositorPrivate *priv = GET_PRIVATE (compositor);

  for (GList *l = priv->toplevels; l; l = l->next)
    {
      CasildaToplevel *toplevel = l->data;

      wlr_xdg_toplevel_send_close (toplevel->xdg_toplevel);
    }
}

/* Disconnects the clients while the widget is still whole. */
static void
casilda_compositor_dispose (GObject *object)
{
  CasildaCompositorPrivate *priv = GET_PRIVATE (object);

  priv->windows_func = NULL;

  if (priv->wl_display)
    wl_display_destroy_clients (priv->wl_display);

  G_OBJECT_CLASS (casilda_compositor_parent_class)->dispose (object);
}

static void
casilda_compositor_finalize (GObject *object)
{
  CasildaCompositorPrivate *priv = GET_PRIVATE (object);

  priv->self = NULL;

  if (priv->wl_display)
    {
      wl_display_destroy_clients (priv->wl_display);

      /* wlroots asserts that nobody is still listening when it tears down */
      listener_clear (&priv->output_bind);
      listener_clear (&priv->new_surface);
      listener_clear (&priv->new_xdg_toplevel);
      listener_clear (&priv->new_xdg_popup);
      listener_clear (&priv->new_decoration);
      listener_clear (&priv->request_activate);
      listener_clear (&priv->request_set_shape);
      listener_clear (&priv->request_cursor);
      listener_clear (&priv->request_set_selection);
      listener_clear (&priv->request_start_drag);
      cursor_clear (priv);
      drag_icon_clear (priv);

      wlr_keyboard_finish (&priv->keyboard);
      wlr_pointer_finish (&priv->pointer);
      wlr_backend_destroy (&priv->backend);

      g_source_destroy (priv->wl_source);
      g_clear_pointer (&priv->wl_source, g_source_unref);
      wl_display_destroy (priv->wl_display);
    }

  g_list_free (priv->toplevels);
  g_list_free (priv->all_toplevels);
  g_clear_pointer (&priv->host_keymap, xkb_keymap_unref);
  g_clear_object (&priv->gkeyboard);
  g_clear_object (&priv->gpointer);
  g_clear_object (&priv->drag);
  g_clear_object (&priv->clipboard_provider);
  g_clear_object (&priv->drag_provider);

  G_OBJECT_CLASS (casilda_compositor_parent_class)->finalize (object);
}

static void
casilda_compositor_class_init (CasildaCompositorClass *klass)
{
  GObjectClass *object_class = G_OBJECT_CLASS (klass);
  GtkWidgetClass *widget_class = GTK_WIDGET_CLASS (klass);

  object_class->dispose = casilda_compositor_dispose;
  object_class->finalize = casilda_compositor_finalize;

  widget_class->snapshot = casilda_compositor_snapshot;
  widget_class->size_allocate = casilda_compositor_size_allocate;
  widget_class->realize = casilda_compositor_realize;
  widget_class->unrealize = casilda_compositor_unrealize;
  widget_class->unroot = casilda_compositor_unroot;
}
