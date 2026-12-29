# Usage: source scripts/env.sh
# Only does something when pipewire-devel is not installed and there are headers extracted in the user cache.
_sr="$HOME/.cache/brainstorm-sysroot"
if [ ! -e /usr/lib64/pkgconfig/libpipewire-0.3.pc ] && [ -d "$_sr/usr/include" ]; then
  export PKG_CONFIG_PATH="$_sr/usr/lib64/pkgconfig" PKG_CONFIG_SYSROOT_DIR="$_sr"
  export BINDGEN_EXTRA_CLANG_ARGS="-isystem $(gcc -print-file-name=include)"
fi
unset _sr
