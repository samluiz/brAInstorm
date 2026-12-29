# AppImage packaging

## Build

    packaging/build-appimage.sh

Needs Docker and nothing else. The result is `dist/brAInstorm-<version>-x86_64.AppImage`,
owned by you, with `dist/brAInstorm-<version>-source.tar.xz` (see "Licences") and the test
programs in `dist/test-tools/`. The build runs in Ubuntu 24.04 with a pinned Rust toolchain; appimagetool,
the AppImage runtime, rustup-init and the AppImage excludelist are downloaded from their
official sources and checked against pinned SHA-256 sums. Cargo's cache lives in the
Docker volume `mediator-build-cache`. `SRC=<dir>` builds another copy of the source tree.

| File | Purpose |
|---|---|
| `Dockerfile` | build environment |
| `build-appimage.sh` | entry point, on the host |
| `assemble.sh` | compiles and assembles the AppDir, in the container |
| `AppRun` | preflight, `--cli`, `--install` |
| `env-shim.c` | keeps the AppImage's variables out of child processes |
| `test.sh` | lints and tests in the build environment, as CI runs them |
| `tests/matrix.sh` | tests in containers: `packaging/tests/matrix.sh [distro...]` |

## Use

    chmod +x brAInstorm-*.AppImage
    ./brAInstorm-*.AppImage                  # the window
    ./brAInstorm-*.AppImage --check          # what is this system missing?
    ./brAInstorm-*.AppImage --cli status     # the `brainstorm` command line
    ./brAInstorm-*.AppImage --install        # applications menu entry
    ./brAInstorm-*.AppImage --uninstall

`--install` writes a desktop file and two icons under `~/.local/share`
(`$XDG_DATA_HOME`). The desktop's global-shortcuts portal identifies the app by that
file, so run it if you want global shortcuts, and run it again after moving or renaming
the AppImage. It refuses to replace files it did not write (for example those of
`scripts/install.sh`), and `--uninstall` leaves alone files changed since.

No FUSE 2 is needed: the runtime is static. It does need `fusermount3` or `fusermount`.
Without FUSE, use `--appimage-extract-and-run`; then do not run a second copy at the same
time (for example `--cli status` while the window is open), because whichever ends first
deletes the extracted files. Extracting once with `--appimage-extract` and running
`squashfs-root/AppRun` avoids that.

## Supported systems

x86_64, glibc 2.39 or newer, PipeWire with WirePlumber as the audio server.

- The embedded app view needs a Wayland session (it has not been tried under X11).
- Supported: Ubuntu 24.04+, Debian 13+, Fedora 40+, Arch, openSUSE Tumbleweed, and
  derivatives of those.
- Too old: Ubuntu 22.04, Debian 12 and anything else before glibc 2.39. AppRun says so.
- Not supported: musl distributions, NixOS without `appimage-run`, other architectures.

## Requirements on the host

PipeWire is deliberately not bundled: its plugins have to match the running server.

| Distribution | Packages |
|---|---|
| Debian, Ubuntu | `pipewire pipewire-bin wireplumber` (`pw-link` is in `pipewire-bin`; the echo-cancel module in `libpipewire-0.3-modules` and the WebRTC plugin in `libspa-0.2-modules`, both pulled in by those) |
| Fedora | `pipewire pipewire-utils wireplumber` (`pw-link` is in `pipewire-utils`) |
| Arch | `pipewire pipewire-audio wireplumber` (the WebRTC plugin is in `pipewire-audio`) |
| openSUSE Tumbleweed | `pipewire pipewire-tools wireplumber` (`pw-link` is in `pipewire-tools`) |

A normal desktop installation also has what an AppImage expects from any system: Mesa
(EGL/GL), fontconfig, FreeType, HarfBuzz, FriBidi, libgpg-error, libcom_err, the Wayland and X11 client libraries
and fonts. Global shortcuts also need an XDG desktop portal that implements them (GNOME
48+, KDE Plasma, Hyprland).

On a PulseAudio desktop (PipeWire not the audio server) brAInstorm does not work.

## Updates

The window asks GitHub once a day, and 5 seconds after it opens, for the newest release
(`crates/brainstorm-ui/src/update.rs`). If there is one, a button appears in the header: it
downloads the AppImage next to the running one, compares it with the release's
`SHA256SUMS`, and renames it over the old file, whose name and permissions stay. So the
directory has to be writable. The sum guards against a damaged download, not against a
compromised GitHub account: the release is not signed. Outside an AppImage nothing is
asked unless the user does, and the button opens the release page.

## What is inside

GTK 4.14, libadwaita 1.5 and their dependencies (minus the AppImage excludelist and
`libpipewire`), the SVG image loader, compiled GSettings schemas, Adwaita's symbolic
icons. The licence texts of the bundled libraries are in `usr/share/doc/`.

`brainstorm-ui` also contains, linked statically, the compositor of the embedded app view:
Casilda (modified, `crates/brainstorm-embed/vendor/`), wlroots, the Wayland server library,
pixman and libdrm. `scripts/build-embed-deps.sh` builds all but Casilda from release
archives pinned by SHA-256, both here and on a developer's machine; `libwayland-client`
and the graphics drivers stay the host's.

## Licences

wlroots, Wayland, pixman and libdrm are MIT-licensed; their texts are in `usr/share/doc/`.
**Casilda is LGPL-2.1-only** and statically linked, so whoever passes the AppImage on has
to let the recipient modify that library and relink the program (LGPL 2.1, section 6):

- give `brAInstorm-<version>-source.tar.xz`, made by the same build, together with the
  AppImage (same release page or download folder). It has the application's source, the
  modified Casilda with its patch, and every script needed to rebuild and relink;
- keep the licence text, patch and notice the AppImage carries in `usr/share/doc/casilda/`;
- add no terms that forbid modifying the program for one's own use, or reverse engineering
  to debug such modifications.

To relink with a changed Casilda: edit `crates/brainstorm-embed/vendor/casilda/` and run
`packaging/build-appimage.sh`.

No `LD_LIBRARY_PATH`: libraries are found through `RUNPATH=$ORIGIN`. AppRun exports
nothing. `brainstorm` links only against the host and has no changes. `brainstorm-ui` loads
`libbrainstorm-env.so`, which sets `GDK_PIXBUF_MODULE_FILE`, `GIO_MODULE_DIR`,
`XDG_DATA_DIRS` (the host's directories first), `GDK_DEBUG=portals` and
`GIO_LAUNCH_DESKTOP` (the bundled helper GIO opens apps with) inside the
process, and gives every program it starts the values it found.

## Limits

- The window uses the bundled GTK and libadwaita, not the system's: no custom GTK theme,
  and no third-party GTK or GIO modules from the host's GIO directory. Fonts, cursor and
  colour scheme come from the desktop portal.
- Libraries the host provides (Mesa, HarfBuzz, fontconfig) run against the bundled GLib.
  A much newer distribution could need a rebuild.
- The preflight looks for modules in the usual directories
  (`/usr/lib/x86_64-linux-gnu`, `/usr/lib64`, `/usr/lib`, `/usr/local/...`, and
  `PIPEWIRE_MODULE_DIR`, `SPA_PLUGIN_DIR`). `BRAINSTORM_SKIP_PREFLIGHT=1` skips it.
- The AppImage is not signed and has no zsync update information; it updates itself (below).
