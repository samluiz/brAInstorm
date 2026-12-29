/*
 * Casilda Wayland Compositor Widget, as modified for Mediator (see UPSTREAM.md).
 *
 * Copyright (C) 2024-2026  Juan Pablo Ugarte
 *
 * SPDX-License-Identifier: LGPL-2.1-only
 */

#pragma once

#include <gtk/gtk.h>

#define CASILDA_COMPOSITOR_TYPE (casilda_compositor_get_type ())
G_DECLARE_FINAL_TYPE (CasildaCompositor, casilda_compositor, CASILDA, COMPOSITOR, GtkWidget)

/* Called when the number of windows on screen changes. */
typedef void (*CasildaWindowsFunc) (guint n_windows, gpointer user_data);

CasildaCompositor *casilda_compositor_new (const gchar *socket);

gboolean           casilda_compositor_is_listening (CasildaCompositor *compositor);

void               casilda_compositor_set_windows_func (CasildaCompositor  *compositor,
                                                        CasildaWindowsFunc  func,
                                                        gpointer            user_data);

void               casilda_compositor_close_windows (CasildaCompositor *compositor);
