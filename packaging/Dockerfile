# Build environment of the AppImage. Ubuntu 24.04 is the oldest distribution supported:
# glibc 2.39, GTK 4.14, libadwaita 1.5, PipeWire 1.0.
FROM ubuntu:24.04@sha256:541f4bc68ba6724c7bbf055e3f8e9fd1be134f690a5521a22e7904249ed82f09

RUN apt-get update && DEBIAN_FRONTEND=noninteractive apt-get install -y --no-install-recommends \
      adwaita-icon-theme build-essential ca-certificates clang curl desktop-file-utils file \
      gsettings-desktop-schemas libadwaita-1-dev libclang-dev libgtk-4-dev libpipewire-0.3-dev \
      librsvg2-bin librsvg2-common patchelf pkg-config xz-utils \
      libexpat1-dev libffi-dev libwayland-dev libxkbcommon-dev ninja-build python3 \
    && rm -rf /var/lib/apt/lists/*

ENV RUSTUP_HOME=/opt/rustup CARGO_HOME=/opt/cargo PATH=/opt/cargo/bin:/usr/sbin:/usr/bin:/sbin:/bin

# The dependencies need Rust 1.92 or newer (gtk4-rs); edition 2024 needs 1.85.
ARG RUST_VERSION=1.96.0

# fetch URL SHA256 FILE
RUN set -eu; mkdir -p /opt/tools; cd /opt/tools; \
    fetch() { curl -sSfL --retry 3 "$1" -o "$3"; echo "$2  $3" | sha256sum -c -; }; \
    fetch https://static.rust-lang.org/rustup/archive/1.28.2/x86_64-unknown-linux-gnu/rustup-init \
      20a06e644b0d9bd2fbdbfd52d42540bdde820ea7df86e92e533c073da0cdd43c rustup-init; \
    fetch https://github.com/AppImage/appimagetool/releases/download/1.9.1/appimagetool-x86_64.AppImage \
      ed4ce84f0d9caff66f50bcca6ff6f35aae54ce8135408b3fa33abfc3cb384eb0 appimagetool.AppImage; \
    fetch https://github.com/AppImage/type2-runtime/releases/download/20251108/runtime-x86_64 \
      2fca8b443c92510f1483a883f60061ad09b46b978b2631c807cd873a47ec260d runtime-x86_64; \
    fetch https://raw.githubusercontent.com/AppImageCommunity/pkg2appimage/15a64c20dc23a0154622ba25829364323903b6b5/excludelist \
      50db0f894f34b169c47a5cbc0c17dbab61e9edebca5bc8269a1e6ac1bf4bdad9 excludelist; \
    chmod +x rustup-init appimagetool.AppImage; \
    ./rustup-init -y --no-modify-path --profile minimal --default-toolchain "$RUST_VERSION"; \
    ./appimagetool.AppImage --appimage-extract >/dev/null; mv squashfs-root appimagetool; \
    rm rustup-init appimagetool.AppImage; chmod -R a+rX /opt

# A named volume mounted here starts with these permissions, so any user can write to it.
RUN mkdir -m 1777 /cache
