# Vendored Casilda

- Project: Casilda, a Wayland compositor widget for GTK 4, by Juan Pablo Ugarte.
- Source: https://gitlab.gnome.org/jpu/casilda
- Commit: `3f5ad69b2b5c29cdb9efd0b03c2ad4f8ef80470f` (main, 2026-12-20; `git describe`: `1.6.0-7-g3f5ad69`).
- Licence: LGPL-2.1-only, see `COPYING` next to this file.
- Files taken: the C sources and headers of `src/` that are here. Upstream's meson build,
  public `casilda.h`, version template and macOS keymap code are not used.

## Changes

Every change is in [`../casilda-mediator.patch`](../casilda-mediator.patch), a unified diff
from that commit's `src/` to this directory (`git apply` on an upstream checkout).

- `casilda-compositor.c`, `.h`: largely rewritten for one application filling the widget.
  Parentless windows are maximized and follow the widget size, dialogs and popups stay inside
  it, decorations are refused, every surface is tracked, frame callbacks are sent only when
  the widget draws, keyboard and pointer input go through legacy event controllers, and the
  public API is reduced to what `mediator-embed` needs.
  - The output is embedded in the widget, so teardown calls `wlr_output_finish()`; calling
    `wlr_output_destroy()` on it would `free()` widget memory.
  - When the host window becomes active again, the keyboard re-enters the focused surface
    with all keys released and modifiers cleared.
- `casilda-buffer.c`: builds with GTK 4.14 (memory textures without
  `GdkMemoryTextureBuilder`, deep colour formats only from 4.20), keeps dmabuf buffers locked
  while their texture lives, prefers a render node.
- `casilda-content-provider.c`, `casilda-data-source.c`: listener removal on finalize, error
  on a missing source, file descriptors closed on every path.
- `casilda-config.h`: new, replaces the header meson generates.
