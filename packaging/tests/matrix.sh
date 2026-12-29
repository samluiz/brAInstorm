#!/usr/bin/env bash
# Runs the AppImage in containers of several distributions.
# Usage: packaging/tests/matrix.sh [distro...]
# Nothing touches the host's audio or display: each container has its own PipeWire,
# WirePlumber and headless compositor. Containers are removed on exit; logs and
# screenshots go to dist/matrix/.
set -uo pipefail

ROOT=$(cd "$(dirname "$0")/../.." && pwd)
# The newest version; a Mediator-*.AppImage of before the rename does not count.
APPIMAGE=$(ls "$ROOT"/dist/brAInstorm-*-x86_64.AppImage | sort -V | tail -n1)
OUT=$ROOT/dist/matrix
mkdir -p "$OUT"

declare -A IMAGE=(
  [ubuntu2404]=ubuntu:24.04 [debian13]=debian:13 [fedora44]=fedora:44 [fedora40]=fedora:40
  [arch]=archlinux:latest [tumbleweed]=opensuse/tumbleweed:latest
  [ubuntu2204]=ubuntu:22.04 [debian12]=debian:12
)
ALL=(ubuntu2404 debian13 fedora44 fedora40 arch tumbleweed ubuntu2204 debian12)

status=0
for distro in "${@:-${ALL[@]}}"; do
  echo "== $distro (${IMAGE[$distro]})"
  timeout 900 docker run --rm --name "brainstorm-build-test-$distro" \
    -v "$ROOT/dist/test-tools:/test-tools:ro" \
    -e OWNER="$(id -u):$(id -g)" \
    -v "$APPIMAGE:/app/brAInstorm.AppImage:ro" -v "$ROOT/packaging/tests:/tests:ro" \
    -v "$OUT:/out" "${IMAGE[$distro]}" bash /tests/inside.sh "$distro" >"$OUT/$distro.log" 2>&1
  code=$?
  grep -E '^(ok|FAIL|SKIP|note) ' "$OUT/$distro.log"
  [ "$code" = 0 ] || { echo "exit status $code, see $OUT/$distro.log"; status=1; }
done
exit $status
