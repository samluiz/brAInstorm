#!/usr/bin/env bash
# Builds what brainstorm-embed links statically: wlroots and the libraries it needs that
# Ubuntu 24.04 ships too old (wayland-server, wayland-protocols, libdrm, pixman).
# Every source is an official release tarball checked against a pinned SHA-256.
# Usage: scripts/build-embed-deps.sh
# Result: $BRAINSTORM_EMBED_CACHE (default ~/.cache/brainstorm-embed)/prefix. A second run
# does nothing until this script changes.
set -euo pipefail

# The sysroot of scripts/env.sh is for the Rust build; here it would rewrite our paths.
unset PKG_CONFIG_SYSROOT_DIR PKG_CONFIG_LIBDIR

self=$(readlink -f "$0")
cache=${BRAINSTORM_EMBED_CACHE:-${XDG_CACHE_HOME:-$HOME/.cache}/brainstorm-embed}
prefix=$cache/prefix
if cmp -s "$self" "$prefix/built-with.sh"; then
  echo "brainstorm-embed dependencies are up to date in $prefix"
  exit 0
fi

die() {
  echo "build-embed-deps: $*" >&2
  echo "  Fedora: sudo dnf install gcc ninja-build pkgconf-pkg-config python3 curl libffi-devel libxkbcommon-devel wayland-devel expat-devel" >&2
  echo "  Ubuntu: sudo apt-get install build-essential ninja-build pkg-config python3 curl libffi-dev libxkbcommon-dev libexpat1-dev" >&2
  exit 1
}
for tool in cc ninja pkg-config python3 curl sha256sum tar xz; do
  command -v "$tool" >/dev/null || die "'$tool' is not installed"
done
for package in libffi xkbcommon; do
  pkg-config --exists "$package" || die "the development files of $package are missing"
done
# wayland only accepts a scanner of its own version. A matching one from the system
# spares building ours, which needs expat.
scanner=false
if ! pkg-config --exact-version=1.26.0 wayland-scanner; then
  scanner=true
  pkg-config --exists expat || die "the development files of expat are missing"
fi

mkdir -p "$cache/downloads"
rm -rf "$prefix" "$cache/work"
mkdir -p "$prefix/licenses" "$cache/work"

# fetch NAME URL SHA256: downloads, verifies and unpacks into work/NAME.
fetch() {
  local file=$cache/downloads/${2##*/}
  if ! echo "$3  $file" | sha256sum -c --status - 2>/dev/null; then
    curl -sSfL --retry 3 "$2" -o "$file.part"
    echo "$3  $file.part" | sha256sum -c --quiet - || die "checksum mismatch for $2"
    mv "$file.part" "$file"
  fi
  mkdir "$cache/work/$1"
  tar -xf "$file" -C "$cache/work/$1" --strip-components=1
}

fetch meson https://github.com/mesonbuild/meson/releases/download/1.9.1/meson-1.9.1.tar.gz \
  4e076606f2afff7881d195574bddcd8d89286f35a17b4977a216f535dc0c74ac
fetch wayland https://gitlab.freedesktop.org/wayland/wayland/-/releases/1.26.0/downloads/wayland-1.26.0.tar.xz \
  64176eaa46e4969903e286f8e5ef8331affc17fdf03ac9b58381d2b23162b7a3
fetch wayland-protocols https://gitlab.freedesktop.org/wayland/wayland-protocols/-/releases/1.47/downloads/wayland-protocols-1.47.tar.xz \
  5fd4349bcbc9bab9a46f8cf77d1f434296a7a052c87440a094f63fcf62a58e20
fetch libdrm https://dri.freedesktop.org/libdrm/libdrm-2.4.129.tar.xz \
  5978183f978d697e26a50ba066174964efb0ab97caa1ecaa1b861fbe5ddf77dc
fetch pixman https://www.x.org/releases/individual/lib/pixman-0.46.4.tar.xz \
  a098c33924754ad43f981b740f6d576c70f9ed1006e12221b1845431ebce1239
fetch wlroots https://gitlab.freedesktop.org/wlroots/wlroots/-/releases/0.20.2/downloads/wlroots-0.20.2.tar.gz \
  80c567d2ed4efb2cfa6b077f22c7a710d9c78ba4e185a75e8694001114af0733

# wlroots asks for xkbcommon 1.8 but builds against older ones; we must use the same
# libxkbcommon as GTK, and Ubuntu 24.04 has 1.6.
sed -i "s/version: '>=1\.8\.0'/version: '>=1.5.0'/" "$cache/work/wlroots/meson.build"
# Two LED names came with xkbcommon 1.8; an older library just does not have those LEDs.
sed -i '0,/^#include/s//#include <xkbcommon\/xkbcommon-names.h>\n#ifndef XKB_LED_NAME_COMPOSE\n#define XKB_LED_NAME_COMPOSE "Compose"\n#define XKB_LED_NAME_KANA "Kana"\n#endif\n#include/' \
  "$cache/work/wlroots/types/wlr_keyboard.c"
# wl_proxy_get_queue needs libwayland 1.23, newer than Ubuntu 24.04's. The display is on the
# default queue, which NULL names just as well. Only the unused Wayland backend calls it.
sed -i 's/wl_proxy_get_queue((struct wl_proxy \*)wl->remote_display)/NULL/' \
  "$cache/work/wlroots/backend/wayland/output.c"

export PKG_CONFIG_PATH=$prefix/lib/pkgconfig:$prefix/share/pkgconfig${PKG_CONFIG_PATH:+:$PKG_CONFIG_PATH}

# build NAME [meson options...]
build() {
  local name=$1
  shift
  echo "== $name"
  local log=$cache/work/$name.log
  {
    python3 "$cache/work/meson/meson.py" setup "$cache/work/$name.build" "$cache/work/$name" \
      --prefix="$prefix" --libdir=lib --default-library=static --buildtype=release \
      --wrap-mode=nofallback -Dwerror=false -Db_staticpic=true "$@" &&
      ninja -C "$cache/work/$name.build" install
  } >"$log" 2>&1 || {
    tail -n 40 "$log" >&2
    die "building $name failed, see $log"
  }
  local licence
  for licence in "$cache/work/$name"/{COPYING,LICENSE}; do
    [ ! -f "$licence" ] || cp "$licence" "$prefix/licenses/$name"
  done
}

build wayland -Dscanner=$scanner -Dtests=false -Ddocumentation=false -Ddtd_validation=false
build wayland-protocols -Dtests=false
build libdrm -Dauto_features=disabled -Dtests=false
build pixman -Dtests=disabled -Ddemos=disabled -Dgtk=disabled -Dlibpng=disabled
build wlroots -Dbackends= -Drenderers= -Dallocators= -Dxwayland=disabled \
  -Dsession=disabled -Dcolor-management=disabled -Dlibliftoff=disabled \
  -Dxcb-errors=disabled -Dexamples=false
# libdrm's tarball has no licence file; its terms are the MIT text in its headers.
sed -n '1,/\*\//p' "$cache/work/libdrm/xf86drm.c" >"$prefix/licenses/libdrm"

rm -rf "$cache/work"
cp "$self" "$prefix/built-with.sh"
echo "brainstorm-embed dependencies installed in $prefix"
