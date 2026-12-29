#!/usr/bin/env bash
# Runs inside a test container (see matrix.sh).
set -u
distro=$1
FAILED=0
ok() { echo "ok   $*"; }
fail() { echo "FAIL $*"; FAILED=1; }
check() { if eval "$2" >/tmp/check.log 2>&1; then ok "$1"; else fail "$1"; sed 's/^/     /' /tmp/check.log | tail -n 15; fi; }
finish() { chown -R "$OWNER" /out; exit "$FAILED"; }

# Packages: what a desktop installation has, then the tools this test needs.
case $distro in
  ubuntu* | debian*)
    export DEBIAN_FRONTEND=noninteractive
    install() { apt-get install -y -q --no-install-recommends "$@" >>/tmp/install.log; }
    apt-get update -q >/tmp/install.log
    DESKTOP="libegl1 libgl1 libwayland-client0 libx11-6 libx11-xcb1 libfontconfig1 libfreetype6
      libharfbuzz0b libfribidi0 libdrm2 libgbm1 libasound2t64 libcom-err2 libgpg-error0 fonts-dejavu-core xkb-data"
    case $distro in ubuntu2204 | debian12) DESKTOP=${DESKTOP/libasound2t64/libasound2} ;; esac
    AUDIO="pipewire pipewire-bin wireplumber"
    TOOLS="weston dbus procps" ;;
  fedora*)
    install() { dnf install -y -q --setopt=install_weak_deps=False "$@" >>/tmp/install.log 2>&1; }
    DESKTOP="libglvnd-egl libglvnd-glx mesa-libEGL libwayland-client libX11 libX11-xcb fontconfig
      freetype harfbuzz fribidi libdrm mesa-libgbm alsa-lib dejavu-sans-fonts xkeyboard-config"
    AUDIO="pipewire pipewire-utils wireplumber"
    TOOLS="weston dbus-daemon procps-ng" ;;
  arch)
    install() { pacman -S --noconfirm --needed -q "$@" >>/tmp/install.log 2>&1; }
    pacman -Syu --noconfirm -q >/tmp/install.log 2>&1
    DESKTOP="libglvnd mesa wayland libx11 fontconfig freetype2 harfbuzz fribidi libdrm alsa-lib
      ttf-dejavu xkeyboard-config"
    AUDIO="pipewire pipewire-audio wireplumber"
    TOOLS="weston dbus procps-ng" ;;
  tumbleweed)
    install() { zypper -n -q install --no-recommends "$@" >>/tmp/install.log 2>&1; }
    zypper -n -q --gpg-auto-import-keys refresh >/tmp/install.log 2>&1
    DESKTOP="libglvnd Mesa-libEGL1 Mesa-libGL1 libwayland-client0 libX11-6 libX11-xcb1 fontconfig
      libfreetype6 libharfbuzz0 libfribidi0 libdrm2 libgbm1 libasound2 dejavu-fonts xkeyboard-config
      gawk"
    AUDIO="pipewire pipewire-tools wireplumber"
    TOOLS="weston dbus-1-daemon procps" ;;
esac
# shellcheck disable=SC2086
install $DESKTOP || { fail "desktop packages"; tail -n 20 /tmp/install.log; finish; }

# A private copy, since the mount is read only. There is no FUSE in a container.
cp /app/brAInstorm.AppImage /opt/ && chmod +x /opt/brAInstorm.AppImage
export APPIMAGE_EXTRACT_AND_RUN=1
app=/opt/brAInstorm.AppImage
(cd /opt && ./brAInstorm.AppImage --appimage-extract >/dev/null)
root=/opt/squashfs-root

case $distro in
  ubuntu2204 | debian12)
    out=$($app --cli --version 2>&1) && fail "expected to be refused, but ran: $out"
    echo "$out" | sed 's/^/     /'
    out=$($app 2>&1); code=$?
    echo "$out" | sed 's/^/     /'
    check "refused with a plain message about glibc" '[ $code = 1 ] && grep -q "too old" <<<"$out"'
    finish ;;
esac

# Without the PipeWire packages: the preflight has to say so.
if ! command -v pipewire >/dev/null; then
  out=$($app --check 2>&1); code=$?
  echo "$out" | sed 's/^/     /'
  check "preflight reports the missing PipeWire" '[ $code != 0 ] && grep -q "Missing:" <<<"$out"'
fi
# shellcheck disable=SC2086
install $AUDIO || { fail "audio packages"; tail -n 20 /tmp/install.log; finish; }

# Every library and every symbol, resolved by the real loader with the real RUNPATHs.
unresolved=$(for f in "$root"/usr/bin/* "$root"/usr/lib/*.so*; do
  ldd -r "$f" 2>&1 | grep -E 'not found|undefined symbol' | sed "s|^|${f##*/}: |"
done)
check "no unresolved library or symbol (ldd -r on $(ls "$root"/usr/bin/* "$root"/usr/lib/*.so* | wc -l) files)" \
  '[ -z "$unresolved" ] || { echo "$unresolved"; false; }'
check "the host's libpipewire is used" 'ldd "$root/usr/bin/brainstorm" | grep -qE "libpipewire-0.3.so.0 => (/usr)?/lib"'
check "--cli --version" '$app --cli --version'
check "--version" '$app --version'

# Where the pieces came from.
pkg_of() {
  case $distro in
    ubuntu* | debian*) dpkg -S "$1" 2>/dev/null | cut -d: -f1 ;;
    fedora* | tumbleweed) rpm -qf --qf '%{NAME}\n' "$1" ;;
    arch) pacman -Qoq "$1" ;;
  esac
}
for f in "$(command -v pipewire)" "$(command -v pw-link)" "$(command -v wireplumber)" \
  /usr/lib*/pipewire-0.3/libpipewire-module-echo-cancel.so /usr/lib/*/pipewire-0.3/libpipewire-module-echo-cancel.so \
  /usr/lib*/spa-0.2/aec/libspa-aec-webrtc.so /usr/lib/*/spa-0.2/aec/libspa-aec-webrtc.so; do
  [ -e "$f" ] && echo "note $f is in package $(pkg_of "$(readlink -f "$f")" || pkg_of "$f")"
done

# shellcheck disable=SC2086
install $TOOLS || { fail "test tools"; tail -n 20 /tmp/install.log; finish; }

export XDG_RUNTIME_DIR=/tmp/rt HOME=/root
mkdir -p -m 700 $XDG_RUNTIME_DIR
eval "$(dbus-launch --sh-syntax 2>/dev/null)" || true
if [ -z "${DBUS_SESSION_BUS_ADDRESS:-}" ]; then
  export DBUS_SESSION_BUS_ADDRESS=unix:path=$XDG_RUNTIME_DIR/bus
  dbus-daemon --session --address="$DBUS_SESSION_BUS_ADDRESS" --nofork >/tmp/dbus.log 2>&1 &
fi
pipewire >/tmp/pipewire.log 2>&1 &
sleep 1
wireplumber >/tmp/wireplumber.log 2>&1 &
sleep 3
node() {
  pw-cli create-node adapter "{ factory.name=support.null-audio-sink node.name=$1 media.class=$2 audio.position=[ MONO ] object.linger=true priority.session=0 }" >/dev/null
}
node test-speaker Audio/Sink
node test-room Audio/Source/Virtual
sleep 1
check "--check passes" '$app --check'

# The daemon from the AppImage against this container's PipeWire, echo canceller included.
# Extract-and-run deletes its directory when a run ends, even if another run of the same
# file is still using it, so concurrent calls go through the already extracted tree.
direct=$root/AppRun
audio="--prefix test- --no-capture-apps --mic test-room --speakers test-speaker"
# shellcheck disable=SC2086
$direct --cli start $audio >/tmp/daemon.log 2>&1 &
daemon=$!
for _ in $(seq 100); do $direct --cli status --prefix test- >/dev/null 2>&1 && break; sleep .2; done
check "daemon up with echo cancellation (--cli status)" '$direct --cli status --prefix test-'
check "turn and links (--cli turn claude)" \
  '$direct --cli turn claude --prefix test- && sleep 1 && $direct --cli status --prefix test- | grep -q "mic-claude"'
kill $daemon 2>/dev/null; wait $daemon 2>/dev/null
pkill -x brainstorm 2>/dev/null; sleep 1
check "no node left after the daemon stops" '! pw-link -io | grep -E "^test-(ai|mic|echo|meter|relay)-"'
[ "$FAILED" = 0 ] || tail -n 15 /tmp/daemon.log

# The window, on a headless compositor. It has to start the daemon itself.
weston --backend=headless --renderer=pixman --debug --socket=test-wl --width=1280 --height=800 \
  --idle-time=0 >/tmp/weston.log 2>&1 &
sleep 2
export WAYLAND_DISPLAY=test-wl
# Marks of the user's own environment, which children must get back unchanged.
export XDG_DATA_DIRS=/usr/local/share:/usr/share
unset LD_LIBRARY_PATH APPIMAGE_EXTRACT_AND_RUN
# shellcheck disable=SC2086
$app --appimage-extract-and-run $audio >/tmp/ui.log 2>&1 &
ui=$!
sleep 9
check "the window is still running after 9 s" 'pgrep -x brainstorm-ui'
check "the window started the daemon" '$direct --cli status --prefix test-'
check "no CSS rejected by the bundled GTK" '! grep -q "Theme parser" /tmp/ui.log'
check "no GTK or loader error in its output" '! grep -E "CRITICAL|-ERROR \\*\\*|symbol lookup|Failed to load|Could not load|has no directories" /tmp/ui.log'
grep -v '^$' /tmp/ui.log | sed 's/^/     ui: /' | head -n 60
(cd /tmp && weston-screenshooter >/tmp/shot.log 2>&1) && cp /tmp/wayland-screenshot-*.png "/out/$distro.png" \
  && ok "screenshot in dist/matrix/$distro.png" || echo "SKIP screenshot: $(head -n1 /tmp/shot.log)"

supervisor=$(pgrep -nf -- '--supervise' | head -n1)
check "the daemon runs under brainstorm-ui --supervise" \
  '[ -n "$supervisor" ] && [ "$(ps -o ppid= -p "$(pgrep -nx brainstorm)" | tr -d " ")" = "$supervisor" ]'
for process in brainstorm "pipewire -c"; do
  pid=$(pgrep -nf -- "${process}( |\$)" | head -n1)
  [ "$process" = brainstorm ] && pid=$(pgrep -nx brainstorm)
  [ -n "$pid" ] || { fail "no '$process' child to inspect"; continue; }
  env=$(tr '\0' '\n' <"/proc/$pid/environ")
  echo "note environment of '$process' (pid $pid), filtered:"
  grep -E '^(LD_|GTK_|GDK_|GIO_|GSETTINGS_|XDG_DATA|APPDIR|APPIMAGE|ARGV0|OWD)' <<<"$env" | sed 's/^/     /'
  check "'$process' has the user's environment" \
    '! grep -qE "^(LD_LIBRARY_PATH|LD_PRELOAD|GTK_|GDK_|GIO_MODULE|GSETTINGS_|APPDIR|APPIMAGE=|ARGV0|OWD=)|appimage_extracted|\.mount_" <<<"$env" && grep -qx "XDG_DATA_DIRS=/usr/local/share:/usr/share" <<<"$env"'
done
pid=$(pgrep -nx brainstorm-ui)
echo "note brainstorm-ui itself has in memory what /proc cannot show; its libraries:"
grep -oE '/[^ ]+\.so[^ ]*' /proc/$pid/maps | sort -u | awk '/appimage_extracted/ {b++; next} {h++} END {print "     " b " from the AppImage, " h " from the host"}'
# Closing the window from outside must stop the daemon it started.
kill "$(pgrep -ox brainstorm-ui)" 2>/dev/null
sleep 3
check "the daemon stops with the window" '! pgrep -x brainstorm && ! pw-link -io | grep -E "^test-(ai|mic|echo|meter)-"'
kill $ui 2>/dev/null; pkill -x brainstorm 2>/dev/null

# "Open app", through the window's own code, with stand-ins for the two desktop apps.
mkdir -p /tmp/apps/applications
for pair in claude:com.anthropic.Claude gpt:chatgpt; do
  id=${pair%%:*}
  printf '[Desktop Entry]\nType=Application\nName=Fake\nExec=sh -c "env >/tmp/%s.env"\n' "$id" \
    >"/tmp/apps/applications/${pair#*:}.desktop"
  XDG_DATA_DIRS=/tmp/apps:/usr/share $app --appimage-extract-and-run --open "$id" >"/tmp/$id.log" 2>&1
  code=$?
  sleep 1
  check "open app: $id" '[ "$code" = 0 ] && [ -s "/tmp/$id.env" ]'
  sed 's/^/     open: /' "/tmp/$id.log"
  check "$id gets the user's environment" \
    'grep -qx "XDG_DATA_DIRS=/tmp/apps:/usr/share" "/tmp/$id.env" && ! grep -qE "^(LD_LIBRARY_PATH|GDK_|GTK_|GIO_MODULE|GIO_LAUNCH_DESKTOP|APPDIR|APPIMAGE=|ARGV0|OWD=)" "/tmp/$id.env"'
done

# The embedded app view, with a simple Wayland client, on the bundled libraries.
embed_env="LD_LIBRARY_PATH=$root/usr/lib XDG_DATA_DIRS=/usr/share:$root/usr/share
  GSETTINGS_BACKEND=memory GTK_A11Y=none G_DEBUG=fatal-criticals"
rm -f /tmp/embed.cmd /tmp/embed.png
# shellcheck disable=SC2086
env $embed_env BRAINSTORM_EMBED_LOG=1 EMBED_CMD=/tmp/embed.cmd EMBED_SHOT=/tmp/embed.png \
  timeout 60 /test-tools/embed host 1.0 -- /test-tools/embed client >/tmp/embed.log 2>&1 &
embed=$!
seen() { for _ in $(seq 150); do grep -q "$1" /tmp/embed.log && return 0; sleep .2; done; return 1; }
check "embedded view: the client's window is shown inside" 'seen "HOST event Shown"'
check "embedded view: the client fills it" 'seen "APP size 1200x700"'
echo shot >/tmp/embed.cmd
check "embedded view: screenshot" 'seen "HOST screenshot$" && cp /tmp/embed.png "/out/$distro-embed.png"'
echo close >/tmp/embed.cmd
check "embedded view: close reaches the client, which exits" \
  'seen "APP close requested" && seen "HOST close done" && grep -q "HOST event Exited exit status: 0" /tmp/embed.log'
echo quit >/tmp/embed.cmd
wait $embed
[ "$FAILED" = 0 ] || tail -n 20 /tmp/embed.log
# shellcheck disable=SC2086
check "embedded view: repeated creation and teardown with clients" \
  'env $embed_env BRAINSTORM_EMBED_TEST=1 timeout 120 /test-tools/embed-teardown'

# The menu entry.
export APPIMAGE_EXTRACT_AND_RUN=1
desktop=$HOME/.local/share/applications/io.github.samluiz.Brainstorm.desktop
check "--install" '$app --install && grep -qx "Exec=$app" "$desktop"'
check "--install twice" '$app --install'
check "--uninstall removes it all" '$app --uninstall && [ ! -e "$desktop" ] && [ ! -e $HOME/.local/share/brainstorm ]'
mkdir -p "$(dirname "$desktop")"; echo unrelated >"$desktop"
check "--install does not overwrite an unrelated file" '! $app --install && grep -qx unrelated "$desktop"'
finish
