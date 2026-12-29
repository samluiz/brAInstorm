#!/usr/bin/env bash
# Installs brAInstorm for the current user, without sudo.
# Usage: scripts/install.sh [--uninstall]
# PREFIX overrides the destination (default: ~/.local).
set -euo pipefail

ROOT=$(cd "$(dirname "$0")/.." && pwd)
PREFIX=${PREFIX:-$HOME/.local}
APP=io.github.samluiz.Brainstorm
BIN=$PREFIX/bin
SHARE=$PREFIX/share
MANIFEST=$SHARE/brainstorm/installed.sha256

die() { echo "install.sh: $*" >&2; exit 1; }
hash_of() { sha256sum -- "$1" | cut -d' ' -f1; }
# Whether this file is one we put there, unchanged.
ours() {
  [ -f "$1" ] && [ ! -L "$1" ] && [ -f "$MANIFEST" ] &&
    grep -qxF -- "$(hash_of "$1")  $1" "$MANIFEST"
}

uninstall() {
  [ -f "$MANIFEST" ] || { echo "Nothing installed under $PREFIX."; return; }
  local path kept=0
  while read -r path; do
    [ -e "$path" ] || [ -L "$path" ] || continue
    if ours "$path"; then
      rm -- "$path"
      echo "removed $path"
    else
      echo "kept $path: it changed since it was installed" >&2
      kept=1
    fi
  done < <(cut -c67- -- "$MANIFEST" | sort -u)
  rm -- "$MANIFEST"
  rmdir -- "$SHARE/brainstorm" 2>/dev/null || true
  return "$kept"
}

# Removes what was installed when the app was called Mediator: the files of that manifest
# that are still as they were installed. Anything changed since is kept, and so is it.
remove_old() {
  local old=$1 path kept=0
  [ -f "$old" ] || return 0
  while read -r path; do
    [ -e "$path" ] || [ -L "$path" ] || continue
    if [ -f "$path" ] && [ ! -L "$path" ] &&
      grep -qxF -- "$(hash_of "$path")  $path" "$old"; then
      rm -- "$path"
      echo "removed $path (Mediator, the old name)"
    else
      echo "kept $path: it changed since it was installed" >&2
      kept=1
    fi
  done < <(cut -c67- -- "$old" | sort -u)
  [ "$kept" = 0 ] || return 0
  rm -- "$old"
  rmdir -- "$(dirname -- "$old")" 2>/dev/null || true
}

case "${1:-}" in
  "") ;;
  --uninstall) uninstall; exit ;;
  -h | --help) sed -n '2,4s/^# //p' "$0"; exit ;;
  *) die "unknown option: $1" ;;
esac

case $PREFIX in
  /*) ;;
  *) die "PREFIX must be an absolute path" ;;
esac
# These cannot be written into the Exec line of a desktop file.
case $PREFIX in
  *['"`$\%']*) die "PREFIX has characters a desktop file cannot hold: $PREFIX" ;;
esac

cd "$ROOT"
# shellcheck source=scripts/env.sh
source scripts/env.sh
# The libraries the embedded app view links statically; a second run does nothing.
scripts/build-embed-deps.sh
cargo build --release -p brainstorm -p brainstorm-ui
OUT=${CARGO_TARGET_DIR:-$ROOT/target}/release

STAGE=$(mktemp -d)
trap 'rm -rf -- "$STAGE"' EXIT
# The launcher may not have ~/.local/bin in its PATH: give it the full path.
exec_line=$BIN/brainstorm-ui
case $exec_line in
  *[!A-Za-z0-9/_.+-]*) exec_line="\"$exec_line\"" ;;
esac
while IFS= read -r line; do
  case $line in
    Exec=*) printf 'Exec=%s\n' "$exec_line" ;;
    *) printf '%s\n' "$line" ;;
  esac
done <"data/$APP.desktop" >"$STAGE/$APP.desktop"

# source, destination, mode
FILES=(
  "$OUT/brainstorm" "$BIN/brainstorm" 755
  "$OUT/brainstorm-ui" "$BIN/brainstorm-ui" 755
  "$STAGE/$APP.desktop" "$SHARE/applications/$APP.desktop" 644
  "data/$APP.svg" "$SHARE/icons/hicolor/scalable/apps/$APP.svg" 644
  "data/$APP-symbolic.svg" "$SHARE/icons/hicolor/symbolic/apps/$APP-symbolic.svg" 644
)

# Check everything before touching anything.
refused=0
for ((i = 0; i < ${#FILES[@]}; i += 3)); do
  source=${FILES[i]} target=${FILES[i + 1]}
  [ -e "$target" ] || [ -L "$target" ] || continue
  if ! ours "$target" && ! { [ ! -L "$target" ] && cmp -s -- "$source" "$target"; }; then
    echo "install.sh: $target exists and was not installed by this script" >&2
    refused=1
  fi
done
[ "$refused" = 0 ] || die "nothing was changed; move those files away and run again"

mkdir -p -- "$SHARE/brainstorm"
# Record the new files before copying, so that an interrupted run can be repeated.
for ((i = 0; i < ${#FILES[@]}; i += 3)); do
  echo "$(hash_of "${FILES[i]}")  ${FILES[i + 1]}"
done >"$STAGE/manifest"
cat "$STAGE/manifest" >>"$MANIFEST"
for ((i = 0; i < ${#FILES[@]}; i += 3)); do
  source=${FILES[i]} target=${FILES[i + 1]} mode=${FILES[i + 2]}
  mkdir -p -- "$(dirname -- "$target")"
  # Copy aside and rename: a running binary cannot be written over.
  install -m "$mode" -- "$source" "$target.new"
  mv -f -- "$target.new" "$target"
  echo "installed $target"
done
cp -- "$STAGE/manifest" "$MANIFEST"
remove_old "$SHARE/mediator/installed.sha256"
# The entry an old AppImage added with --install.
DATA=${XDG_DATA_HOME:-$HOME/.local/share}
remove_old "$DATA/mediator/appimage-installed.sha256"
# Tells desktops to look at the icon theme again.
touch -- "$SHARE/icons/hicolor"
