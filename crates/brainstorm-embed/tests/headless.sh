#!/usr/bin/env bash
# Runs the tests that need a compositor in a private headless GNOME Shell compositor
# (mutter), with its own bus, home and runtime directory: nothing of yours is touched.
# Usage: crates/brainstorm-embed/tests/headless.sh
set -euo pipefail
ROOT=$(cd "$(dirname "$0")/../../.." && pwd)
cd "$ROOT"
source scripts/env.sh
cargo test -p brainstorm-embed --test teardown --no-run
binary=$(cargo test -p brainstorm-embed --test teardown --no-run --message-format=json 2>/dev/null |
  sed -n 's/.*"executable":"\([^"]*teardown-[^"]*\)".*/\1/p' | head -n1)
tmp=$(mktemp -d)
mkdir -m 700 "$tmp/run" "$tmp/home"
# gvfs and the portals may leave mounts behind if started; they are not.
trap 'rm -rf "$tmp"' EXIT
env -i PATH=/usr/bin HOME="$tmp/home" XDG_RUNTIME_DIR="$tmp/run" GSETTINGS_BACKEND=memory \
  GIO_USE_VFS=local GDK_DEBUG=no-portals GTK_A11Y=none NO_AT_BRIDGE=1 G_DEBUG=fatal-criticals \
  dbus-run-session -- bash -c '
    mutter --headless --wayland --no-x11 --virtual-monitor 1280x800 --wayland-display mt-test >"$2/mutter.log" 2>&1 &
    mutter=$!
    for _ in $(seq 100); do [ -S "$XDG_RUNTIME_DIR/mt-test" ] && break; sleep 0.1; done
    WAYLAND_DISPLAY=mt-test GDK_BACKEND=wayland BRAINSTORM_EMBED_TEST=1 timeout 100 "$1"
    status=$?
    kill $mutter; wait $mutter 2>/dev/null
    exit $status' _ "$binary" "$tmp"
