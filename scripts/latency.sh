#!/usr/bin/env bash
# Measures what the mediation costs in time, on fake devices only: no real mic, speakers or app
# streams are touched. Usage: scripts/latency.sh [--glitch]
# --glitch instead plays a steady tone for 20 s under some load and looks for breaks in it.
# QUANTUM=480 forces the graph quantum, to tell breaks of our own from those of the canceller
# at the quantum PipeWire picks by itself.
# KEEP=file.wav keeps the recording (ref user, claude, gpt, mic-claude, mic-gpt, speakers).
set -u
cd "$(dirname "$0")/.."
source scripts/env.sh
P=test-lat-$$-
BIN=target/debug/brainstorm
KIND=latency; [ "${1:-}" = --glitch ] && KIND=glitch
TMP=$(mktemp -d)
DAEMON=; REC=; PLAY=; LOAD=()
NOFALL='node.dont-fallback=true node.dont-reconnect=true'
cli() { "$BIN" "$@" --prefix "$P"; }
cleanup() {
  for pid in $PLAY $REC "${LOAD[@]}"; do kill "$pid" 2>/dev/null; done
  [ -n "$DAEMON" ] && kill "$DAEMON" 2>/dev/null && wait "$DAEMON" 2>/dev/null
  for n in speaker room voice ear; do pw-cli destroy "$P$n" >/dev/null 2>&1; done
  rm -rf "$TMP"
}
trap cleanup EXIT
# One clock for all the fake devices, like a sound card.
node() {
  pw-cli create-node adapter "{ factory.name=support.null-audio-sink node.name=$P$1 media.class=$2 audio.position=[ MONO ] object.linger=true monitor.channel-volumes=true priority.session=0 node.group=${P}clock ${QUANTUM:+node.force-quantum=$QUANTUM} }" >/dev/null
}
link() {
  for _ in $(seq 100); do pw-link "$1" "$2" 2>/dev/null && return; sleep .02; done
  echo "could not link $1 -> $2" >&2; exit 1
}

cargo build -q -p brainstorm || exit 1
python3 -I scripts/latency.py make "$KIND" "$TMP/play.wav" || exit 1
node speaker Audio/Sink; node room Audio/Source/Virtual; node voice Audio/Sink; sleep .4
link "${P}voice:monitor_MONO" "${P}room:input_MONO"
"$BIN" start --prefix "$P" --no-capture-apps --mic "${P}room" --speakers "${P}speaker" >"$TMP/log" 2>&1 & DAEMON=$!
for _ in $(seq 60); do cli status 2>/dev/null | grep -q '^state:' && break; sleep .1; done
sleep 1
cli conversation >/dev/null || { cat "$TMP/log"; exit 1; }

pw-cat -r --target 0 --channels 6 --channel-map aux0,aux1,aux2,aux3,aux4,aux5 --rate 48000 --format s16 \
  -P "{ node.name=${P}recorder $NOFALL }" "$TMP/rec.wav" & REC=$!
# The microphones and speakers first, so nothing that is played goes unrecorded.
link "${P}mic-claude:capture_MONO" "${P}recorder:input_4"
link "${P}mic-gpt:capture_MONO" "${P}recorder:input_5"
link "${P}speaker:monitor_MONO" "${P}recorder:input_6"
if [ "$KIND" = glitch ]; then
  for _ in $(seq $(($(nproc) / 2))); do timeout 40 sh -c 'while :; do :; done' & LOAD+=($!); done
fi
pw-cat -p --target 0 --channel-map aux0,aux1,aux2 -P "{ node.name=${P}player $NOFALL }" "$TMP/play.wav" & PLAY=$!
i=1
for to in "${P}voice:playback_MONO" "${P}ai-claude-out:playback_FL" "${P}ai-gpt-out:playback_FL"; do
  link "${P}player:output_$i" "${P}recorder:input_$i"
  link "${P}player:output_$i" "$to"
  i=$((i + 1))
done
timeout 40 tail --pid="$PLAY" -f /dev/null
sleep 2
kill -INT "$REC"; wait "$REC" 2>/dev/null; REC=; PLAY=
[ -n "${KEEP:-}" ] && cp "$TMP/rec.wav" "$KEEP"
python3 -I scripts/latency.py measure "$KIND" "$TMP/rec.wav" || { cat "$TMP/log"; exit 1; }
