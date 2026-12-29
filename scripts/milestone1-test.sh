#!/usr/bin/env bash
# milestone1-test.sh: tests milestone 1 routing using only test-* nodes.
# Does not touch the real mic, speakers or apps. MIC and SPEAKERS point to
# nonexistent names, and CLAUDE_BIN/GPT_BIN match only pw-cat (fake) and a
# nonexistent binary, so no real stream is changed.
set -euo pipefail

DIR=$(cd "$(dirname "$0")" && pwd)
M="$DIR/milestone1.sh"

PREFIX=test-
CLAUDE_BIN=pw-cat
GPT_BIN=milestone1-no-app-gpt
MIC=milestone1-mic-missing
SPEAKERS=milestone1-speakers-missing
# only this test's fake app: capture/release/teardown do not touch other pw-cat streams
STREAM_FILTER='^fake-app-test$'
export PREFIX CLAUDE_BIN GPT_BIN MIC SPEAKERS STREAM_FILTER

N_CLAUDE="${PREFIX}ai-claude-out"
N_GPT="${PREFIX}ai-gpt-out"
M_CLAUDE="${PREFIX}mic-claude"
M_GPT="${PREFIX}mic-gpt"

mkdir -p "$HOME/.cache"
WORK=$(mktemp -d "$HOME/.cache/milestone1-test.XXXXXX")
PIDS=()
FAILURES=0
START=$SECONDS

ok()    { echo "  OK     $*"; }
fail()  { echo "  FAIL   $*"; FAILURES=$((FAILURES + 1)); }
check() { local desc=$1; shift; if "$@"; then ok "$desc"; else fail "$desc"; fi; }

cleanup() {
  local p
  for p in "${PIDS[@]:-}"; do
    [ -n "$p" ] && kill "$p" 2>/dev/null || true
    [ -n "$p" ] && wait "$p" 2>/dev/null || true
  done
  "$M" teardown >/dev/null 2>&1 || true
  rm -rf "$WORK"
}
trap cleanup EXIT

# ---------------------------------------------------------------- utilities
JQ_LINKS='
  . as $all
  | ([$all[] | select(.type == "PipeWire:Interface:Node") | {key: (.id | tostring), value: .info.props["node.name"]}] | from_entries) as $nn
  | ([$all[] | select(.type == "PipeWire:Interface:Port") | {key: (.id | tostring), value: {n: (.info.props["node.id"] | tostring), p: .info.props["port.name"]}}] | from_entries) as $pp
  | [$all[] | select(.type == "PipeWire:Interface:Link")
      | ($pp[(.info["output-port-id"] | tostring)]) as $po
      | ($pp[(.info["input-port-id"] | tostring)]) as $pi
      | {o: ($nn[$po.n] + ":" + $po.p), i: ($nn[$pi.n] + ":" + $pi.p)}]'

links()      { pw-dump 2>/dev/null | jq -r "$JQ_LINKS"' | .[] | "\(.o) -> \(.i)"'; }
linked()     { links | grep -xF "$1 -> $2" >/dev/null; }
links_into() { links | grep -c " -> $1\$" || true; }
links_from() { links | grep -c "^$1 -> " || true; }

node_id() { pw-dump 2>/dev/null | jq -r --arg n "$1" '[.[] | select(.type == "PipeWire:Interface:Node" and .info.props["node.name"] == $n)] | .[0].id // empty'; }
node_serial() { pw-dump 2>/dev/null | jq -r --arg n "$1" '[.[] | select(.type == "PipeWire:Interface:Node" and .info.props["node.name"] == $n)] | .[0].info.props["object.serial"] // empty'; }
node_count() { pw-dump 2>/dev/null | jq --arg n "$1" '[.[] | select(.type == "PipeWire:Interface:Node" and .info.props["node.name"] == $n)] | length'; }
target_of() { pw-metadata -n default 2>/dev/null | awk -F"'" -v id="$1" '$0 ~ ("id:" id " ") && $2 == "target.object" {print $4; exit}'; }

make_wav() { # file freq seconds amplitude (stereo, 48 kHz)
  python3 -I - "$1" "$2" "$3" "$4" <<'PY'
import sys, wave, struct, math
path, freq, secs, amp = sys.argv[1], float(sys.argv[2]), float(sys.argv[3]), float(sys.argv[4])
rate = 48000
n = int(rate * secs)
w = wave.open(path, 'wb')
w.setnchannels(2); w.setsampwidth(2); w.setframerate(rate)
buf = bytearray()
for i in range(n):
    v = int(amp * 32767 * math.sin(2 * math.pi * freq * i / rate))
    buf += struct.pack('<hh', v, v)
w.writeframes(bytes(buf))
w.close()
PY
}

# Peak and estimated amplitude (Goertzel) at the given frequencies.
measure() { # file freq...
  python3 -I - "$@" <<'PY'
import sys, wave, struct, math
f = sys.argv[1]; freqs = [float(x) for x in sys.argv[2:]]
w = wave.open(f, 'rb'); rate = w.getframerate(); ch = w.getnchannels()
n = w.getnframes(); raw = w.readframes(n); w.close()
vals = struct.unpack('<%dh' % (len(raw) // 2), raw)
x = [v / 32768.0 for v in vals[::ch]]
N = len(x)
out = ["peak=%.4f" % max((abs(v) for v in x), default=0.0)]
for fr in freqs:
    k = 2 * math.cos(2 * math.pi * fr / rate)
    s1 = s2 = 0.0
    for v in x:
        s0 = v + k * s1 - s2
        s2, s1 = s1, s0
    p = s1 * s1 + s2 * s2 - k * s1 * s2
    out.append("a%d=%.4f" % (int(fr), 2 * math.sqrt(max(p, 0.0)) / N if N else 0.0))
print(" ".join(out))
PY
}
value() { echo "$1" | tr ' ' '\n' | awk -F= -v k="$2" '$1 == k {print $2}'; }
lt()  { awk -v a="$1" -v b="$2" 'BEGIN {exit !(a < b)}'; }
gt()  { awk -v a="$1" -v b="$2" 'BEGIN {exit !(a > b)}'; }

record() { # target file  (1 s, mono; the meter is a milestone1-* stream)
  # pw-cat -r exits with 1 when --sample-count is reached; only the file matters
  timeout 6 pw-cat -r --target "$1" -P "{ node.name=milestone1-meter }" \
    --format s16 --rate 48000 --channels 1 --sample-count 48000 "$2" >/dev/null 2>&1 || true
  [ -s "$2" ] || { echo "empty recording: $2" >&2; return 1; }
}

silence()  { local v; v=$(measure "$1"); lt "$(value "$v" peak)" 0.002; }
# has FILE FREQ: FREQ present (>0.05) and 1000 Hz absent (<0.02)
has()      { local v; v=$(measure "$1" "$2" 1000); gt "$(value "$v" "a$2")" 0.05 && lt "$(value "$v" a1000)" 0.02; }
no_1000()  { local v; v=$(measure "$1" 1000); lt "$(value "$v" a1000)" 0.02; }
test_nodes() { pw-dump 2>/dev/null | jq '[.[] | select(.type == "PipeWire:Interface:Node" and ((.info.props["node.name"] // "") | startswith("test-")))] | length'; }
found_fake() { [ -n "$(node_id fake-app-test)" ] && [ -n "$(node_id milestone1-meter-capture)" ]; }
fake_outside_claude() { ! linked "fake-app-test:output_FL" "$N_CLAUDE:playback_FL"; }

echo "== 0. initial state"
if [ "$(test_nodes)" != 0 ]; then
  echo "  (leftovers from a previous test; tearing down)"
  "$M" teardown >/dev/null 2>&1 || true
fi
D0_SINK=$(pactl get-default-sink)
D0_SRC=$(pactl get-default-source)
REAL0=$(links | grep -E '^Claude:|-> Claude:' || true)
ok "defaults: sink=$D0_SINK source=$D0_SRC"

echo "== 1. create (and idempotence)"
"$M" create
"$M" create >/dev/null
check "four nodes exist, no duplicates after creating again" [ "$(test_nodes)" = 4 ]

echo "== 2. tones on the outputs (no link yet)"
make_wav "$WORK/tone-claude.wav" 440 10 0.25
make_wav "$WORK/tone-gpt.wav" 1000 10 0.25
make_wav "$WORK/silence.wav" 0 10 0
[ -n "$(node_id "$N_CLAUDE")" ] && [ -n "$(node_id "$N_GPT")" ] || { echo "test outputs missing"; exit 1; }
pw-cat -p -P "{ node.name=milestone1-tone-claude }" --target "$N_CLAUDE" "$WORK/tone-claude.wav" &
PIDS+=($!)
pw-cat -p -P "{ node.name=milestone1-tone-gpt }" --target "$N_GPT" "$WORK/tone-gpt.wav" &
PIDS+=($!)
sleep 0.5

echo "== 3. no link: mics silent"
record "$M_GPT" "$WORK/a-gpt.wav"
record "$M_CLAUDE" "$WORK/a-claude.wav"
check "mic-gpt silent with no link" silence "$WORK/a-gpt.wav"
check "mic-claude silent with no link" silence "$WORK/a-claude.wav"

echo "== 4. Claude -> mic-gpt (Claude monitor, FL -> input_MONO)"
"$M" monitor claude gpt
sleep 0.3
check "link test-ai-claude-out:monitor_FL -> test-mic-gpt:input_MONO exists" linked "$N_CLAUDE:monitor_FL" "$M_GPT:input_MONO"
record "$M_GPT" "$WORK/b-gpt.wav"
record "$M_CLAUDE" "$WORK/b-claude.wav"
check "Claude (440 Hz) reaches mic-gpt" has "$WORK/b-gpt.wav" 440
check "GPT tone (1000 Hz) does not leak into mic-gpt" no_1000 "$WORK/b-gpt.wav"
check "Claude never returns to mic-claude (silence)" silence "$WORK/b-claude.wav"
check "mic-claude has no input link" [ "$(links_into "$M_CLAUDE:input_MONO")" = 0 ]

echo "== 5. stop: back to silence"
"$M" stop
sleep 0.3
check "no link reaches the mics" [ "$(links_into "$M_GPT:input_MONO")$(links_into "$M_CLAUDE:input_MONO")" = 00 ]
record "$M_GPT" "$WORK/c-gpt.wav"
check "mic-gpt back to silence after stop (Claude tone still playing)" silence "$WORK/c-gpt.wav"

echo "== 6. capture/release with fake app (pw-cat), meter excluded"
kill "${PIDS[@]:-}" 2>/dev/null || true
wait 2>/dev/null || true
PIDS=()
pw-cat -r -P "{ node.name=milestone1-meter-capture }" --target "$M_GPT" --format s16 --rate 48000 --channels 1 --sample-count 960000 "$WORK/meter.wav" &
PIDS+=($!)
pw-cat -p -P "{ node.name=fake-app-test }" --target "$N_GPT" "$WORK/silence.wav" &
PIDS+=($!)
sleep 0.7
FAKE=$(node_id fake-app-test)
MET=$(node_id milestone1-meter-capture)
check "fake app and meter exist" found_fake
check "fake app starts linked to test-ai-gpt-out" linked "fake-app-test:output_FL" "$N_GPT:playback_FL"
"$M" streams claude
"$M" capture claude
sleep 0.7
SERIAL_CLAUDE=$(node_serial "$N_CLAUDE")
check "target.object of fake app = serial of test-ai-claude-out" [ "$(target_of "$FAKE")" = "$SERIAL_CLAUDE" ]
check "meter has no target.object" [ -z "$(target_of "$MET")" ]
check "fake app links to test-ai-claude-out" linked "fake-app-test:output_FL" "$N_CLAUDE:playback_FL"
"$M" release claude
sleep 0.7
check "release removes target.object of fake app" [ -z "$(target_of "$FAKE")" ]
check "fake app left test-ai-claude-out" fake_outside_claude
echo "  links of fake app after release:"
links | grep '^fake-app-test' | sed 's/^/    /' || true
kill "${PIDS[@]:-}" 2>/dev/null || true
wait 2>/dev/null || true
PIDS=()

echo "== 7. teardown and final checks"
"$M" teardown
check "test nodes removed" [ "$(test_nodes)" = 0 ]
check "default devices same before and after" [ "$D0_SINK" = "$(pactl get-default-sink)" ] && [ "$D0_SRC" = "$(pactl get-default-source)" ]
REAL1=$(links | grep -E '^Claude:|-> Claude:' || true)
check "links of real apps (Claude) unchanged" [ "$REAL0" = "$REAL1" ]
echo "== test links in pw-link -l (must be empty after teardown)"
pw-link -l 2>/dev/null | grep -c test- || true

DUR=$((SECONDS - START))
echo "== duration: ${DUR}s"
[ "$DUR" -lt 60 ] || fail "test took more than 1 minute"
if [ "$FAILURES" -eq 0 ]; then
  echo "RESULT: all checks passed"
else
  echo "RESULT: $FAILURES failure(s)"
  exit 1
fi
