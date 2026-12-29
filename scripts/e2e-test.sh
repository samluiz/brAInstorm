#!/usr/bin/env bash
# End-to-end check of the real `brainstorm` binary on fake devices only: no real mic,
# speakers or app streams are touched. Usage: scripts/e2e-test.sh
set -u
cd "$(dirname "$0")/.."
source scripts/env.sh
P=test-e2e-
BIN=target/debug/brainstorm
TMP=$(mktemp -d)
DAEMON=; WATCHER=; FAILED=0
NOFALL='{ node.dont-fallback=true node.dont-reconnect=true }'
defaults() { pactl get-default-sink; pactl get-default-source; }
cli() { "$BIN" "$@" --prefix "$P"; }
check() { if eval "$2"; then echo "ok   $1"; else echo "FAIL $1"; FAILED=1; fi; }
cleanup() {
  [ -n "$WATCHER" ] && kill "$WATCHER" 2>/dev/null
  [ -n "$DAEMON" ] && kill "$DAEMON" 2>/dev/null && wait "$DAEMON" 2>/dev/null
  for n in speaker room voice; do pw-cli destroy "$P$n" >/dev/null 2>&1; done
  rm -rf "$TMP"
}
trap cleanup EXIT
node() {
  pw-cli create-node adapter "{ factory.name=support.null-audio-sink node.name=$P$1 media.class=$2 audio.position=[ MONO ] object.linger=true monitor.channel-volumes=true priority.session=0 }" >/dev/null
}
# tone NAME FREQ SECONDS TARGET: plays in the background; sets PLAYER.
tone() {
  ffmpeg -v error -y -f lavfi -i "sine=f=$2:r=48000:d=$3" -af volume=2 "$TMP/$1.wav"
  pw-cat -p -P "$NOFALL" --target "$P$4" "$TMP/$1.wav" & PLAYER=$!
}
# strength SOURCE FREQ: dBFS of that frequency over one second of recording.
strength() {
  timeout 1.6 pw-cat -r -P "$NOFALL" --target "$P$1" --channels 1 --rate 48000 --format s16 "$TMP/rec.wav"
  python3 -I - "$TMP/rec.wav" "$2" <<'PY'
import sys, numpy as np
b = open(sys.argv[1], 'rb').read()[44:]
a = np.frombuffer(b[:len(b)//2*2], '<i2')[-48000:] / 32768
t = np.arange(len(a)) / 48000
v = abs(np.mean(a * np.exp(-2j*np.pi*float(sys.argv[2])*t))) * 2 if len(a) else 0
print(round(20*np.log10(v + 1e-6)))
PY
}
state() { cli status | grep '^state:'; }
# watched FILE: checks the snapshots of a conversation, from before anyone speaks.
watched() {
  python3 -I - "$1" <<'PY'
import sys, json
snaps = [json.loads(l) for l in open(sys.argv[1])]
who = lambda s, i: next(p for p in s['participants'] if p['id'] == i)
links = lambda s: {(l['from'], l['to']) for l in s['links']}
talking = [s for s in snaps if who(s, 'claude')['speaking'] and s['turn'].get('floor') == 'claude']
everyone = {('user', 'claude'), ('user', 'gpt')}
problems = []
if not snaps or who(snaps[0], 'claude')['level'] != -120: problems.append('first snapshot not silent')
if not any(who(s, 'claude')['level'] > -30 for s in talking): problems.append('claude level did not rise')
if not any(links(s) == everyone | {('claude', 'gpt')} for s in talking): problems.append('no claude->gpt link')
if not any(s['turn'].get('floor') == 'gpt' and links(s) == everyone | {('gpt', 'claude')} for s in snaps):
    problems.append('links did not follow the floor to gpt')
if any(a == b for s in snaps for a, b in links(s)): problems.append('an AI hears itself')
print(f'     {len(snaps)} snapshots', *problems, sep='; ')
sys.exit(1 if problems else 0)
PY
}

BEFORE=$(defaults)
cargo build -q || exit 1
node speaker Audio/Sink; node room Audio/Source/Virtual; node voice Audio/Sink; sleep .4
pw-link "${P}voice:monitor_MONO" "${P}room:input_MONO"
"$BIN" start --prefix "$P" --no-capture-apps --mic "${P}room" --speakers "${P}speaker" >"$TMP/log" 2>&1 & DAEMON=$!
for _ in $(seq 60); do cli status >/dev/null 2>&1 && break; sleep .1; done
sleep 1
cli status

"$BIN" watch --prefix "$P" >"$TMP/watch" & WATCHER=$!
sleep .5
check "watch: a snapshot at once, then nothing while idle" '[ "$(wc -l <"$TMP/watch")" = 1 ]'
cli conversation; sleep .3
check "conversation: waits for the user" 'state | grep -q "waiting for you to start"'
tone voice 300 1.5 voice; wait "$PLAYER"; sleep 1.3
S=$(state); echo "     $S"
check "the user's voice starts it" 'grep -q "floor: open" <<<"$S"'
tone claude 440 6 ai-claude-out; A=$PLAYER; sleep 2.6
strength mic-gpt 440 >"$TMP/g" & N=$!
sed 's/rec.wav/rec2.wav/' <(declare -f strength) >"$TMP/fn"; C=$(source "$TMP/fn"; strength mic-claude 440); wait "$N"; G=$(<"$TMP/g")
echo "     claude speaking: mic-gpt $G dBFS, mic-claude $C dBFS"
check "gpt hears claude" '[ "$G" -gt -30 ]'
check "claude never hears itself" '[ "$C" -lt -80 ]'
check "the fake speaker is fed through the echo reference" 'pw-link -l | grep -A4 "^${P}ai-claude-out:monitor_FL" | grep -q "${P}echo-reference"'
check "and never directly" '! pw-link -l | grep -A4 "^${P}ai-claude-out:monitor" | grep -q "${P}speaker"'
wait "$A"; sleep 1.3
S=$(state); echo "     $S"
check "the floor is open again" 'grep -q "floor: open" <<<"$S"'
tone gpt 700 2 ai-gpt-out; sleep .6; S=$(state); echo "     $S"
check "the floor moved to gpt by itself" 'grep -q "floor: gpt" <<<"$S"'
wait "$PLAYER"; sleep 1.3
S=$(state); echo "     $S"
check "and open again after its reply" 'grep -q "floor: open" <<<"$S"'
kill "$WATCHER"; wait "$WATCHER" 2>/dev/null; WATCHER=
check "watch: levels move and links match the conversation" 'watched "$TMP/watch"'
cli all; check "all: both mics linked" '[ "$(cli status | grep -o "user→mic-[a-z]*" | sort -u | wc -l)" = 2 ]'
cli stop; check "stop: no mic linked" '! cli status | grep -q "→mic-"'
pkill -KILL -f "^pipewire -c .*/${P}brainstorm-aec.conf"; sleep 3
cli conversation >/dev/null
check "a killed echo canceller comes back" 'pw-link -l | grep -A4 "^${P}echo-clean:capture_MONO" | grep -q "${P}relay-from-user"'
check "and the voices go through it again" 'pw-link -l | grep -A4 "^${P}ai-claude-out:monitor_FL" | grep -q "${P}echo-reference"'
"$BIN" watch --prefix "$P" >/dev/null & WATCHER=$!; sleep .3
kill "$DAEMON"; wait "$DAEMON"; RC=$?; DAEMON=
sleep .3
check "watch ends with the daemon" '! kill -0 "$WATCHER" 2>/dev/null'
wait "$WATCHER"; WRC=$?; WATCHER=
check "and without an error" '[ "$WRC" = 0 ]'
check "clean exit" '[ "$RC" = 0 ]'
check "no brainstorm node left" '! pw-link -io | grep -E "^${P}(ai|mic|echo|meter|relay)-"'
check "default devices unchanged" '[ "$BEFORE" = "$(defaults)" ]'
[ "$FAILED" = 0 ] || { echo '--- daemon log'; cat "$TMP/log"; }
exit $FAILED
