#!/usr/bin/env bash
# Builds dist/brAInstorm-<version>-x86_64.AppImage and its source archive inside Docker.
# Usage: packaging/build-appimage.sh
# SRC=<dir> builds another copy of the source tree; the result still goes to ./dist.
# The cargo cache is kept in the Docker volume mediator-build-cache.
set -euo pipefail

ROOT=$(cd "$(dirname "$0")/.." && pwd)
SRC=${SRC:-$ROOT}
IMAGE=brainstorm-build

docker build -t "$IMAGE" - <"$ROOT/packaging/Dockerfile"
mkdir -p "$ROOT/dist"
docker run --rm --name brainstorm-build \
  --user "$(id -u):$(id -g)" \
  -e HOME=/tmp -e CARGO_HOME=/cache/cargo -e CARGO_TARGET_DIR=/cache/target \
  -v mediator-build-cache:/cache \
  -v "$SRC:/src:ro" \
  -v "$ROOT/packaging:/packaging:ro" \
  -v "$ROOT/dist:/dist" \
  "$IMAGE" bash /packaging/assemble.sh
