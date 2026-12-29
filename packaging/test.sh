#!/usr/bin/env bash
# Formatting, lints and the tests that need neither PipeWire nor a screen, in the build
# container: what CI runs. Usage: packaging/test.sh
# CACHE is a Docker volume or an absolute directory for cargo's cache.
set -euo pipefail

ROOT=$(cd "$(dirname "$0")/.." && pwd)
CACHE=${CACHE:-mediator-build-cache}
IMAGE=brainstorm-test

docker build -t brainstorm-build - <"$ROOT/packaging/Dockerfile"
docker build -t "$IMAGE" - <<'DOCKER'
FROM brainstorm-build
RUN rustup component add clippy rustfmt
DOCKER
case $CACHE in /*) mkdir -p "$CACHE" ;; esac
docker run --rm \
  --user "$(id -u):$(id -g)" \
  -e HOME=/tmp -e CARGO_HOME=/cache/cargo -e CARGO_TARGET_DIR=/cache/target-test \
  -e BRAINSTORM_EMBED_CACHE=/cache/embed -e CARGO_INCREMENTAL=0 \
  -v "$CACHE:/cache" -v "$ROOT:/src:ro" -w /src \
  "$IMAGE" bash -euc '
    scripts/build-embed-deps.sh
    cargo fmt --all --check
    cargo clippy --locked --all-targets -- -D warnings
    cargo test --locked'
