#!/usr/bin/env bash
# Runs inside the build container: compiles and assembles the AppImage.
# /src (read only) is the source tree, /packaging this directory, /dist the output.
# Besides the AppImage it writes the matching source archive, and the two test programs
# that tests/inside.sh runs, to /dist/test-tools.
set -euo pipefail

APP=io.github.samluiz.Brainstorm
LIBDIR=/usr/lib/x86_64-linux-gnu
VERSION=$(sed -n 's/^version = "\(.*\)"/\1/p' /src/Cargo.toml | head -n1)

# The static libraries of the embedded app view, kept in the cache volume.
export BRAINSTORM_EMBED_CACHE=/cache/embed
/src/scripts/build-embed-deps.sh

# The cached build is trusted for dependencies only. Cargo compares file times, so a
# different or restored source tree could otherwise leave a stale binary behind.
cargo clean --release --manifest-path /src/Cargo.toml -p brainstorm-core -p brainstorm-audio \
  -p brainstorm-protocol -p brainstorm-embed -p brainstorm -p brainstorm-ui
cargo build --release --locked --manifest-path /src/Cargo.toml -p brainstorm -p brainstorm-ui
# Test programs for the embedded view; they are not part of the AppImage.
cargo build --release --locked --manifest-path /src/Cargo.toml -p brainstorm-embed --example embed
teardown=$(cargo test --release --locked --manifest-path /src/Cargo.toml -p brainstorm-embed \
  --test teardown --no-run --message-format=json |
  sed -n 's/.*"executable":"\([^"]*teardown-[^"]*\)".*/\1/p' | head -n1)
mkdir -p /dist/test-tools
install -m 755 "$CARGO_TARGET_DIR/release/examples/embed" /dist/test-tools/embed
install -m 755 "$teardown" /dist/test-tools/embed-teardown

DIR=$(mktemp -d)/AppDir
BIN=$DIR/usr/bin LIB=$DIR/usr/lib SHARE=$DIR/usr/share
mkdir -p "$BIN" "$LIB" "$SHARE/applications" "$SHARE/glib-2.0/schemas" \
  "$SHARE/icons/hicolor/scalable/apps" "$SHARE/icons/hicolor/symbolic/apps" \
  "$SHARE/brainstorm/no-gio-modules" "$SHARE/doc"

install -m 755 "$CARGO_TARGET_DIR/release/brainstorm" "$CARGO_TARGET_DIR/release/brainstorm-ui" "$BIN/"
strip "$BIN/brainstorm" "$BIN/brainstorm-ui"
gcc -shared -fPIC -O2 -Wall -Wextra -Werror /packaging/env-shim.c -o "$LIB/libbrainstorm-env.so" -ldl
strip "$LIB/libbrainstorm-env.so"

# GIO runs this to open desktop apps; env-shim.c says where it is. It needs only glibc.
install -D -m 755 "$LIBDIR/glib-2.0/gio-launch-desktop" "$DIR/usr/libexec/gio-launch-desktop"

# The SVG loader: GTK renders every symbolic icon through it.
loader=$(echo $LIBDIR/gdk-pixbuf-2.0/*/loaders/libpixbufloader-svg.so)
cp "$loader" "$LIB/"
# A bare module name is looked up in the RUNPATH, so the cache has no absolute paths.
"$LIBDIR/gdk-pixbuf-2.0/gdk-pixbuf-query-loaders" "$loader" |
  sed "s|^\"$(dirname "$loader")/|\"|" >"$SHARE/brainstorm/loaders.cache"
grep -q '^"libpixbufloader-svg.so"' "$SHARE/brainstorm/loaders.cache"

# Everything the UI and the loader need, except what has to come from the host.
# libpipewire must be the host's: its plugins and the running server have to match.
mapfile -t excluded < <(sed 's/#.*//' /opt/tools/excludelist | awk 'NF {print $1}')
declare -A skip=() seen=()
for name in "${excluded[@]}" libpipewire-0.3.so.0; do skip[$name]=1; done
declare -A system=()
while read -r name path; do system[$name]=${system[$name]:-$path}; done \
  < <(ldconfig -p | awk '/x86-64/ {print $1, $NF}')

queue=("$BIN/brainstorm-ui" "$LIB/libpixbufloader-svg.so")
while ((${#queue[@]})); do
  file=${queue[0]}
  queue=("${queue[@]:1}")
  for name in $(patchelf --print-needed "$file"); do
    [ -z "${skip[$name]:-}${seen[$name]:-}" ] || continue
    seen[$name]=1
    path=${system[$name]:-}
    [ -n "$path" ] || { echo "cannot find $name, needed by $file" >&2; exit 1; }
    cp -L "$path" "$LIB/$name"
    queue+=("$LIB/$name")
    # The licence text of the package the library came from.
    package=$(dpkg -S "$(readlink -f "$path")" 2>/dev/null || dpkg -S "$path")
    package=${package%%:*}
    mkdir -p "$SHARE/doc/$package"
    cp "/usr/share/doc/$package/copyright" "$SHARE/doc/$package/"
  done
done

install -D -m 644 /src/LICENSE "$SHARE/doc/brainstorm/LICENSE"
# What is linked statically into brainstorm-ui (see README.md, "Licences").
cp -r "$BRAINSTORM_EMBED_CACHE/prefix/licenses/." "$SHARE/doc/"
vendor=/src/crates/brainstorm-embed/vendor
mkdir -p "$SHARE/doc/casilda"
cp "$vendor/casilda/COPYING" "$vendor/casilda/UPSTREAM.md" "$vendor/casilda-mediator.patch" \
  "$SHARE/doc/casilda/"
cat >"$SHARE/doc/casilda/NOTICE" <<NOTICE
brainstorm-ui contains Casilda, a library under the GNU LGPL 2.1 (see COPYING), modified
for brAInstorm and statically linked. The complete source of this build, including the
modified library and the scripts to rebuild it and relink, is the archive
brAInstorm-$VERSION-source.tar.xz, distributed together with this AppImage.
NOTICE

# RUNPATH instead of LD_LIBRARY_PATH: nothing to leak into the host programs we start.
# `brainstorm` gets none on purpose: it only uses the host's libraries.
for library in "$LIB"/*.so*; do patchelf --set-rpath '$ORIGIN' "$library"; done
patchelf --set-rpath '$ORIGIN/../lib' "$BIN/brainstorm-ui"
patchelf --add-needed libbrainstorm-env.so "$BIN/brainstorm-ui"

cp /usr/share/glib-2.0/schemas/org.gtk.*.gschema.xml \
   /usr/share/glib-2.0/schemas/org.gnome.desktop.*.gschema.xml \
   /usr/share/glib-2.0/schemas/org.gnome.desktop.enums.xml "$SHARE/glib-2.0/schemas/" 2>/dev/null || true
glib_compile=$LIBDIR/glib-2.0/glib-compile-schemas
[ -x "$glib_compile" ] || glib_compile=$(command -v glib-compile-schemas)
"$glib_compile" --strict "$SHARE/glib-2.0/schemas"

# The symbolic icons of Adwaita, for hosts that do not ship that theme.
mkdir -p "$SHARE/icons/Adwaita"
cp -r /usr/share/icons/Adwaita/symbolic "$SHARE/icons/Adwaita/"
# An index of our own that lists only the directories copied.
adwaita=/usr/share/icons/Adwaita
directories=$(cd "$adwaita" && find symbolic -mindepth 1 -maxdepth 1 -type d | sort)
{
  printf '[Icon Theme]\nName=Adwaita\nComment=Symbolic icons only\nInherits=hicolor\nHidden=true\n'
  printf 'Directories=%s\n' "$(paste -sd, <<<"$directories")"
  for directory in $directories; do
    printf '\n[%s]\nSize=16\nMinSize=8\nMaxSize=512\nType=Scalable\n' "$directory"
  done
} >"$SHARE/icons/Adwaita/index.theme"
cp /usr/share/icons/hicolor/index.theme "$SHARE/icons/hicolor/"
cp "/src/data/$APP.svg" "$SHARE/icons/hicolor/scalable/apps/"
cp "/src/data/$APP-symbolic.svg" "$SHARE/icons/hicolor/symbolic/apps/"

# Images are recognised by their MIME type; not every system has the database.
mkdir -p "$SHARE/mime"
cp /usr/share/mime/mime.cache "$SHARE/mime/"

desktop-file-validate "/src/data/$APP.desktop"
cp "/src/data/$APP.desktop" "$SHARE/applications/"
cp "/src/data/$APP.desktop" "/src/data/$APP.svg" "$DIR/"
rsvg-convert -w 256 -h 256 "/src/data/$APP.svg" -o "$DIR/.DirIcon"
install -m 755 /packaging/AppRun "$DIR/AppRun"

# The newest glibc symbol version used by anything we ship: AppRun checks the host has it.
glibc=$(find "$BIN" "$LIB" "$DIR/usr/libexec" -type f -exec objdump -T {} + |
  grep -o 'GLIBC_[0-9][0-9.]*' | sed 's/GLIBC_//' | sort -Vu | tail -n1)
echo "$glibc" >"$SHARE/brainstorm/glibc-required"
echo "$VERSION" >"$SHARE/brainstorm/version"
echo "Required glibc: $glibc; bundled libraries: $(find "$LIB" -type f | wc -l)"

output=brAInstorm-$VERSION-x86_64.AppImage
ARCH=x86_64 /opt/tools/appimagetool/AppRun --no-appstream \
  --runtime-file /opt/tools/runtime-x86_64 "$DIR" "/dist/$output.new"
# A running copy keeps reading the old file, so replace it instead of writing over it.
mv -f "/dist/$output.new" "/dist/$output"
source=brAInstorm-$VERSION-source.tar.xz
tar -C /src --owner=0 --group=0 --sort=name --exclude=__pycache__ --transform "s,^,brAInstorm-$VERSION/," \
  -cJf "/dist/$source.new" .gitignore LICENSE README.md Cargo.lock Cargo.toml brand crates data docs packaging scripts
mv -f "/dist/$source.new" "/dist/$source"
ls -l "/dist/$output" "/dist/$source"
sha256sum "/dist/$output" "/dist/$source"
