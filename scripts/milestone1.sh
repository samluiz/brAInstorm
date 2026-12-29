#!/usr/bin/env bash
# milestone1.sh: milestone 1 routing with PipeWire 1.6.9 tools.
# Does not restart PipeWire/WirePlumber, does not change default devices and
# does not touch real app streams, except capture/release/teardown, which act
# only on the streams of the configured binary (CLAUDE_BIN / GPT_BIN).
#
# Variables:
#   PREFIX        node name prefix (empty = real names; the test uses test-)
#   MIC           real microphone source    (default: pactl get-default-source)
#   SPEAKERS      real speaker sink         (default: pactl get-default-sink)
#   MIC_CHANNEL   stereo mic channel to use, e.g. FL (default: FL; mono uses capture_MONO)
#   CLAUDE_BIN    application.process.binary of Claude (default: claude-desktop)
#   GPT_BIN       application.process.binary of ChatGPT (default: ChatGPT,
#                 the one installed in /usr/lib/chatgpt; codex-launcher is another binary)
#   STREAM_FILTER optional regex on node.name; restricts capture/release/streams
#                 (empty = all streams of the binary). The test uses a named fake app.
set -euo pipefail

PREFIX="${PREFIX-}"
CLAUDE_BIN="${CLAUDE_BIN:-claude-desktop}"
GPT_BIN="${GPT_BIN:-ChatGPT}"
MIC_CHANNEL="${MIC_CHANNEL:-}"
STREAM_FILTER="${STREAM_FILTER:-}"

N_CLAUDE="${PREFIX}ai-claude-out"
N_GPT="${PREFIX}ai-gpt-out"
M_CLAUDE="${PREFIX}mic-claude"
M_GPT="${PREFIX}mic-gpt"

error() { echo "milestone1: $*" >&2; exit 1; }
warn()  { echo "milestone1: $*" >&2; }

usage() {
  cat <<'USAGE'
usage: milestone1.sh COMMAND [ARG]
  create                creates the four nodes (idempotent)
  streams [claude|gpt]  lists the app streams (id, class, binary, state, target)
  capture claude|gpt    points the app's streams at its nodes (target.object)
  release claude|gpt    removes target.object from those streams
  turn claude|gpt       real mic -> mic-X (removes mic links first)
  both                  real mic -> mic-claude and mic-gpt; Claude monitor -> mic-gpt
  monitor X Y           monitor of X -> mic-Y (X != Y)   [extra, used by tests]
  stop                  removes all links arriving at mic-claude/mic-gpt
  speakers              monitors of both outputs -> real speakers (FL->FL, FR->FR)
  status                state of nodes, links, targets and default devices
  teardown              release both, remove links and destroy the four nodes
  keys                  g: toggle real mic -> mic-gpt; x: undo mic links; q: quit
USAGE
}

for c in pw-dump pw-cli pw-link pw-metadata jq pactl; do
  command -v "$c" >/dev/null 2>&1 || error "missing command $c"
done

# ---------------------------------------------------------------- snapshot
# TSV lines, one per object:
#   N id serial name class binary state appName
#   P id nodeid nodeName portName direction
#   L id outNode outPort inNode inPort state
JQ_SNAP='
  . as $all
  | ($all | map(select(.type == "PipeWire:Interface:Node"))) as $nodes
  | ($all | map(select(.type == "PipeWire:Interface:Port"))) as $ports
  | ([$nodes[] | {key: (.id | tostring), value: (.info.props["node.name"] // "")}] | from_entries) as $nn
  | ([$ports[] | {key: (.id | tostring), value: {node: ((.info.props["node.id"] // "") | tostring), name: (.info.props["port.name"] // "")}}] | from_entries) as $pp
  | def pn($k): ($pp[$k] // {node: "", name: ""});
  ( $nodes[] | ["N", (.id | tostring), ((.info.props["object.serial"] // "") | tostring),
        (.info.props["node.name"] // ""), (.info.props["media.class"] // ""),
        (.info.props["application.process.binary"] // ""), (.info.state // ""),
        (.info.props["application.name"] // "")] | @tsv ),
  ( $ports[] | ["P", (.id | tostring), ((.info.props["node.id"] // "") | tostring),
        (.info.props["node.name"] // ""), (.info.props["port.name"] // ""), (.info.direction // "")] | @tsv ),
  ( $all[] | select(.type == "PipeWire:Interface:Link")
      | (.info["output-port-id"] | tostring) as $o
      | (.info["input-port-id"] | tostring) as $i
      | ["L", (.id | tostring), ($nn[pn($o).node] // ""), pn($o).name,
          ($nn[pn($i).node] // ""), pn($i).name, (.info.state // "")] | @tsv )
'

SNAP=""
refresh() {
  SNAP=$(pw-dump 2>/dev/null | jq -r "$JQ_SNAP") || error "pw-dump failed (is PipeWire running?)"
}

node_id()     { printf '%s\n' "$SNAP" | awk -F'\t' -v n="$1" '$1=="N" && $4==n {print $2; exit}'; }
node_serial() { printf '%s\n' "$SNAP" | awk -F'\t' -v n="$1" '$1=="N" && $4==n {print $3; exit}'; }
exists()      { [ -n "$(node_id "$1")" ]; }

require_nodes() {
  refresh
  local n
  for n in "$N_CLAUDE" "$N_GPT" "$M_CLAUDE" "$M_GPT"; do
    exists "$n" || error "does not exist: $n (run: milestone1.sh create)"
  done
}

validate_ai() {
  case ${1:-} in
    claude|gpt) ;;
    *) error "invalid AI: '${1:-}' (use claude or gpt)" ;;
  esac
}

ai_name()   { if [ "$1" = claude ]; then echo "$N_CLAUDE"; else echo "$N_GPT"; fi; }
mic_name()  { if [ "$1" = claude ]; then echo "$M_CLAUDE"; else echo "$M_GPT"; fi; }
bin_of()    { if [ "$1" = claude ]; then echo "$CLAUDE_BIN"; else echo "$GPT_BIN"; fi; }

real_mic()      { echo "${MIC:-$(pactl get-default-source)}"; }
real_speakers() { echo "${SPEAKERS:-$(pactl get-default-sink)}"; }

# Capture port of the real mic: MONO if present; otherwise a single channel (stereo).
mic_channel() {
  local mic=$1
  if printf '%s\n' "$SNAP" | awk -F'\t' -v n="$mic" '$1=="P" && $4==n && $5=="capture_MONO" {f=1} END {exit !f}'; then
    echo capture_MONO
  else
    echo "capture_${MIC_CHANNEL:-FL}"
  fi
}

# ---------------------------------------------------------------- links
# Links "output" to "input" (node:port). A repeated link ("File exists") is not an error.
link() {
  local out
  if out=$(pw-link -w "$1" "$2" 2>&1); then
    echo "linked: $1 -> $2"
    return 0
  fi
  case $out in
    *"File exists"*) echo "already linked: $1 -> $2"; return 0 ;;
  esac
  error "failed to link $1 -> $2: $out"
}

# Removes all links whose input is one of the mics.
unlink_mics() {
  refresh
  local id
  for id in $(printf '%s\n' "$SNAP" | awk -F'\t' -v a="$M_CLAUDE" -v b="$M_GPT" '$1=="L" && ($5==a || $5==b) {print $2}'); do
    pw-link -d "$id" >/dev/null 2>&1 || warn "failed to remove link $id"
    echo "removed link $id"
  done
}

# ---------------------------------------------------------------- streams
# Streams of an app: id, serial, class, name. Excludes the meter and test tones (milestone1-*).
streams_of() {
  local bin
  bin=$(bin_of "$1")
  printf '%s\n' "$SNAP" | awk -F'\t' -v b="$bin" -v f="$STREAM_FILTER" '
    $1=="N" && ($5=="Stream/Output/Audio" || $5=="Stream/Input/Audio") && ($6==b || ($6=="" && $8==b)) && $4 !~ /^milestone1-/ \
      && (f == "" || $4 ~ f) {
      print $2 "\t" $3 "\t" $5 "\t" $4
    }'
}

# current target.object of a stream (empty if none)
current_target() {
  pw-metadata -n default 2>/dev/null | awk -F"'" -v id="$1" '$0 ~ ("id:" id " ") && $2=="target.object" {print $4; exit}'
}

cmd_capture() {
  local app=$1 id serial class name target target_serial found=0
  require_nodes
  refresh
  while IFS=$'\t' read -r id serial class name; do
    [ -n "$id" ] || continue
    found=1
    if [ "$class" = Stream/Output/Audio ]; then target=$(ai_name "$app"); else target=$(mic_name "$app"); fi
    target_serial=$(node_serial "$target")
    [ -n "$target_serial" ] || error "no serial for $target"
    pw-metadata -n default "$id" target.object "$target_serial" Spa:Id >/dev/null || error "pw-metadata failed on stream $id"
    echo "captured: $name (id $id, $class) -> $target (serial $target_serial)"
  done <<< "$(streams_of "$app")"
  [ "$found" = 1 ] || echo "no stream for $app (binary $(bin_of "$app")); is the app open?"
}

cmd_release() {
  local app=$1 id serial class name found=0 failed=0
  refresh
  while IFS=$'\t' read -r id serial class name; do
    [ -n "$id" ] || continue
    found=1
    # -d without a numeric id would erase all PipeWire metadata
    [[ $id =~ ^[0-9]+$ ]] || error "invalid stream id: '$id'"
    pw-metadata -n default -d "$id" target.object >/dev/null 2>&1 || true
    if [ -n "$(current_target "$id")" ]; then
      warn "target.object of $name (id $id) is still set: removal failed"
      failed=1
    else
      echo "released: $name (id $id)"
    fi
  done <<< "$(streams_of "$app")"
  [ "$found" = 1 ] || echo "no stream for $app to release"
  [ "$failed" = 0 ]
}

cmd_streams() {
  local app
  refresh
  for app in ${1:-claude gpt}; do
    echo "== $app (binary $(bin_of "$app"))"
    printf '%s\n' "$SNAP" | awk -F'\t' -v b="$(bin_of "$app")" -v f="$STREAM_FILTER" '
      $1=="N" && ($5=="Stream/Output/Audio" || $5=="Stream/Input/Audio") && ($6==b || ($6=="" && $8==b)) \
        && (f == "" || $4 ~ f) {
        print $2 "\t" $5 "\t" ($6 != "" ? $6 : $8) "\t" $7 "\t" $4
      }' | while IFS=$'\t' read -r id class bin state name; do
      printf '  id=%s  %-19s  %-16s  %-8s  %s  target=%s\n' "$id" "$class" "$bin" "$state" "$name" "$(current_target "$id")"
    done
  done
}

# ---------------------------------------------------------------- create / destroy
create_node() {
  local name=$1 class=$2 pos=$3 i
  refresh
  if exists "$name"; then
    echo "already exists: $name"
    return 0
  fi
  pw-cli create-node adapter "{ factory.name=support.null-audio-sink node.name=$name node.description=$name media.class=$class audio.position=[ $pos ] object.linger=true monitor.channel-volumes=true node.virtual=true priority.session=0 }" >/dev/null \
    || error "pw-cli failed to create $name"
  for i in 1 2 3 4 5 6 7 8 9 10; do
    refresh
    if exists "$name"; then
      echo "created: $name"
      return 0
    fi
    sleep 0.2
  done
  error "$name did not appear in the graph"
}

cmd_create() {
  create_node "$N_CLAUDE" Audio/Sink "FL FR"
  create_node "$N_GPT" Audio/Sink "FL FR"
  create_node "$M_CLAUDE" Audio/Source/Virtual MONO
  create_node "$M_GPT" Audio/Source/Virtual MONO
}

cmd_teardown() {
  local id name n
  refresh
  cmd_release claude
  cmd_release gpt
  refresh
  for id in $(printf '%s\n' "$SNAP" | awk -F'\t' -v a="$N_CLAUDE" -v b="$N_GPT" -v c="$M_CLAUDE" -v d="$M_GPT" \
      '$1=="L" && ($3==a || $3==b || $3==c || $3==d || $5==a || $5==b || $5==c || $5==d) {print $2}'); do
    pw-link -d "$id" >/dev/null 2>&1 || warn "failed to remove link $id"
    echo "removed link $id"
  done
  for n in "$N_CLAUDE" "$N_GPT" "$M_CLAUDE" "$M_GPT"; do
    refresh
    # destroys all copies of each name (old runs may have left duplicates)
    for id in $(printf '%s\n' "$SNAP" | awk -F'\t' -v n="$n" '$1=="N" && $4==n {print $2}'); do
      pw-cli destroy "$id" >/dev/null 2>&1 || warn "failed to destroy $n (id $id)"
      echo "destroyed: $n (id $id)"
    done
  done
  refresh
  for n in "$N_CLAUDE" "$N_GPT" "$M_CLAUDE" "$M_GPT"; do
    exists "$n" && warn "still exists: $n"
  done
  return 0
}

# ---------------------------------------------------------------- routing
cmd_turn() {
  local ai=$1 m c
  require_nodes
  m=$(real_mic); refresh; c=$(mic_channel "$m")
  unlink_mics
  link "$m:$c" "$(mic_name "$ai"):input_MONO"
}

cmd_both() {
  local m c
  require_nodes
  m=$(real_mic); refresh; c=$(mic_channel "$m")
  unlink_mics
  link "$m:$c" "$M_CLAUDE:input_MONO"
  link "$m:$c" "$M_GPT:input_MONO"
  link "$N_CLAUDE:monitor_FL" "$M_GPT:input_MONO"
}

cmd_monitor() {
  local x=$1 y=$2
  [ "$x" != "$y" ] || error "monitor of $x to mic-$y is forbidden (X->X)"
  require_nodes
  link "$(ai_name "$x"):monitor_FL" "$(mic_name "$y"):input_MONO"
}

cmd_speakers() {
  local f ai
  require_nodes
  f=$(real_speakers)
  for ai in claude gpt; do
    link "$(ai_name "$ai"):monitor_FL" "$f:playback_FL"
    link "$(ai_name "$ai"):monitor_FR" "$f:playback_FR"
  done
}

cmd_stop() {
  require_nodes
  unlink_mics
}

cmd_status() {
  local n id ser
  refresh
  echo "== default devices"
  echo "sink:   $(pactl get-default-sink)"
  echo "source: $(pactl get-default-source)"
  echo "real mic: $(real_mic)   real speakers: $(real_speakers)"
  echo "== nodes"
  for n in "$N_CLAUDE" "$N_GPT" "$M_CLAUDE" "$M_GPT"; do
    id=$(node_id "$n")
    if [ -n "$id" ]; then
      echo "  $n  id=$id serial=$(node_serial "$n")"
    else
      echo "  $n  (missing)"
    fi
  done
  echo "== links on mics"
  printf '%s\n' "$SNAP" | awk -F'\t' -v a="$M_CLAUDE" -v b="$M_GPT" \
    '$1=="L" && ($5==a || $5==b) {printf "  id=%s %s:%s -> %s:%s\n", $2, $3, $4, $5, $6}'
  echo "== targets of app streams"
  cmd_streams
}

cmd_keys() {
  local k m c id
  require_nodes
  echo "g: toggle real mic -> mic-gpt | x: undo mic links | q: quit"
  while IFS= read -rsn1 k; do
    case $k in
      g|G)
        refresh
        m=$(real_mic); c=$(mic_channel "$m")
        id=$(printf '%s\n' "$SNAP" | awk -F'\t' -v a="$m" -v pa="$c" -v b="$M_GPT" \
            '$1=="L" && $3==a && $4==pa && $5==b && $6=="input_MONO" {print $2; exit}')
        if [ -n "$id" ]; then
          pw-link -d "$id" >/dev/null 2>&1 && echo "unlinked mic -> mic-gpt (link $id)"
        else
          link "$m:$c" "$M_GPT:input_MONO"
        fi
        ;;
      x|X) unlink_mics ;;
      q|Q) break ;;
    esac
  done
}

# ---------------------------------------------------------------- dispatch
case ${1:-} in
  create)   cmd_create ;;
  streams)
    [ -z "${2:-}" ] || validate_ai "$2"
    cmd_streams "${2:-}" ;;
  capture) validate_ai "${2:-}"; cmd_capture "$2" ;;
  release) validate_ai "${2:-}"; refresh; cmd_release "$2" ;;
  turn)    validate_ai "${2:-}"; cmd_turn "$2" ;;
  both)    cmd_both ;;
  monitor)
    validate_ai "${2:-}"; validate_ai "${3:-}"
    cmd_monitor "$2" "$3" ;;
  stop)     cmd_stop ;;
  speakers) cmd_speakers ;;
  status)   cmd_status ;;
  teardown) cmd_teardown ;;
  keys)     cmd_keys ;;
  -h|--help|"") usage ;;
  *) usage >&2; error "unknown subcommand: $1" ;;
esac
