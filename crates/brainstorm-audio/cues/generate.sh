#!/usr/bin/env bash
# Records the announcements again. Usage: crates/brainstorm-audio/cues/generate.sh [NAME.LANG...]
# Piper varies from take to take: check them by transcription and redo the bad ones by name.
# Needs ffmpeg and uv, and downloads Piper with two voices to ~/.cache/brainstorm-cues.
# The voices were trained on public domain (en) and CC0 (pt) recordings.
set -euo pipefail
ONLY="$*"
OUT=$(cd "$(dirname "$0")" && pwd)
mkdir -p ~/.cache/brainstorm-cues && cd ~/.cache/brainstorm-cues
[ -x v/bin/python ] || uv venv -q -p 3.12 v
v/bin/python -c 'import piper' 2>/dev/null || uv pip install -q -p v/bin/python piper-tts
declare -A MODEL=([en]=en_US-ljspeech-high [pt]=pt_BR-faber-medium)
declare -A FROM=([en]=en/en_US/ljspeech/high [pt]=pt/pt_BR/faber/medium)
for lang in en pt; do
  for file in "${MODEL[$lang]}.onnx" "${MODEL[$lang]}.onnx.json"; do
    [ -s "$file" ] || curl -sfL -o "$file" "https://huggingface.co/rhasspy/piper-voices/resolve/main/${FROM[$lang]}/$file"
  done
done
# say LANG NAME TEXT [SPEED]: trimmed, evened out, raw mono s16le at 24 kHz. SPEED is Piper's
# length scale: the smaller, the faster.
say() {
  [[ -z $ONLY || " $ONLY " == *" $2.$1 "* ]] || return 0
  printf '%s' "$3" | v/bin/python -m piper -m "${MODEL[$1]}.onnx" --length-scale "${4:-0.9}" --sentence-silence 0.1 -f "$2.$1.wav" 2>/dev/null
  local trim=silenceremove=start_periods=1:start_threshold=-45dB
  ffmpeg -v error -y -i "$2.$1.wav" -af "$trim,areverse,$trim,areverse,loudnorm=I=-20:TP=-3,apad=pad_dur=0.08" \
    -ar 24000 -ac 1 -f s16le "$OUT/$2.$1.s16"
}
en() { echo "Hi, $1. You are on a call with a human and $2. I say who speaks, and nobody announced means the human. Reply in one or two short sentences, don't say who you are. Say: ready."; }
pt() { echo "Olá, $1. Você está com um humano e o $2. Eu digo quem fala, e se ninguém for anunciado é o humano. Responda em uma ou duas frases curtas, sem se apresentar. Diga: pronto."; }
# Spelled the way that speech recognition gets the names right.
GPT='Chat G P T' CLAUDE='Clódi'
pids=()
# The announcements are heard before every change of speaker, so they are as short as speech
# recognition allows: each was checked by transcription in front of a sentence.
say en user "From the user:" 0.75 & pids+=($!)
say en claude "From Claude:" 0.85 & pids+=($!)
say en gpt "From GPT:" 0.75 & pids+=($!)
say pt user "O usuário diz:" 0.75 & pids+=($!)
say pt claude "O $CLAUDE diz:" 0.9 & pids+=($!)
say pt gpt "O G P T diz:" 0.8 & pids+=($!)
say en brief-claude "$(en Clode ChatGPT)" 0.68 & pids+=($!)
say en brief-gpt "$(en ChatGPT Clode)" 0.68 & pids+=($!)
say pt brief-claude "$(pt "$CLAUDE" "$GPT")" 0.73 & pids+=($!)
say pt brief-gpt "$(pt "$GPT" "$CLAUDE")" 0.73 & pids+=($!)
for pid in "${pids[@]}"; do wait "$pid"; done
