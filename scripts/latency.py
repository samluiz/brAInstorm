#!/usr/bin/env python3
"""Stimuli and measurements of scripts/latency.sh.

Voices are bursts of a pure tone ("words"), each speaker at its own pitch, so that a voice can
be told apart from the spoken cues and still be recognized after time stretching.

    latency.py make latency|glitch FILE     writes the 3 channels to play: user, claude, gpt
    latency.py measure latency|glitch FILE  reads the 6 channels recorded
"""
import sys
import wave

import numpy as np

RATE = 48000
USER, CLAUDE, GPT = 700, 2200, 3100
WORD, GAP, PAUSE = 0.25, 0.08, 0.4


def words(groups):
    """Start times of the words of a reply with `groups` words between pauses, and its length."""
    starts, at = [], 0.0
    for count in groups:
        for _ in range(count):
            starts.append(at)
            at += WORD + GAP
        at += PAUSE - GAP
    return starts, at - PAUSE


# name: (channel, pitch, start, words per group)
SHORT, LONG = (4,), (5, 4, 5)
SCENE = {
    "u1": (0, USER, 2.0, SHORT),
    "x1": (1, CLAUDE, 5.0, LONG),
}
SCENE["y1"] = (2, GPT, round(5.0 + words(LONG)[1] + 0.3, 3), (4, 3))
SCENE["u2"] = (0, USER, 17.0, SHORT)
SCENE["x2"] = (1, CLAUDE, 20.5, LONG)
SCENE["u3"] = (0, USER, 22.5, (6,))
LENGTH = 28.0


def burst(pitch, seconds):
    t = np.arange(int(seconds * RATE)) / RATE
    edge = np.minimum(1, np.minimum(t, t[::-1]) / 0.005)
    return 0.2 * edge * np.sin(2 * np.pi * pitch * t)


def make(kind, path):
    if kind == "latency":
        out = np.zeros((int(LENGTH * RATE), 3))
        for channel, pitch, start, groups in SCENE.values():
            for at in words(groups)[0]:
                piece = burst(pitch, WORD)
                i = int((start + at) * RATE)
                out[i : i + len(piece), channel] = piece
    else:
        # The user starts the conversation; then one steady tone from Claude.
        out = np.zeros((int(28 * RATE), 3))
        for i in range(4):
            a = int((1.0 + i * (WORD + GAP)) * RATE)
            piece = burst(USER, WORD)
            out[a : a + len(piece), 0] = piece
        tone = burst(CLAUDE, 23)
        out[int(4 * RATE) : int(4 * RATE) + len(tone), 1] = tone
    with wave.open(path, "wb") as w:
        w.setnchannels(3)
        w.setsampwidth(2)
        w.setframerate(RATE)
        w.writeframes((out * 32767).astype("<i2").tobytes())


def read(path):
    raw = open(path, "rb").read()
    start = raw.index(b"data") + 8
    a = np.frombuffer(raw[start : start + (len(raw) - start) // 12 * 12], "<i2")
    return a.reshape(-1, 6).T / 32768


HOP = RATE // 200  # 5 ms
WIN = RATE // 100


def frames(x):
    n = (len(x) - WIN) // HOP
    return np.lib.stride_tricks.sliding_window_view(x, WIN)[: n * HOP : HOP]


def sound(x):
    """Frames with anything audible."""
    return np.sqrt((frames(x) ** 2).mean(1)) > 10 ** (-45 / 20)


# Frames a tone must last to count: speech in the cues is this pure for an instant only.
WORDLIKE = 16


def tone(x, pitch):
    """Frames that are mostly the given pitch."""
    f = frames(x)
    power = (f**2).mean(1)
    t = np.arange(WIN) / RATE
    amp = np.abs(f @ np.exp(-2j * np.pi * pitch * t)) * 2 / WIN
    return (power > 10 ** (-45 / 10)) & (amp**2 / 2 > 0.6 * power)


def runs(mask, after=0.0, least=WORDLIKE):
    """(start, end) in seconds of the runs of at least `least` frames, ignoring brief holes."""
    out = []
    edges = np.flatnonzero(np.diff(np.concatenate([[0], mask.astype(int), [0]])))
    for a, b in edges.reshape(-1, 2):
        if out and a - out[-1][1] <= 2:
            out[-1][1] = b
        else:
            out.append([a, b])
    return [
        (a * HOP / RATE, (b - 1) * HOP / RATE + WIN / RATE)
        for a, b in out
        if b - a >= least and a * HOP / RATE >= after
    ]


def measure_latency(path):
    ref_user, ref_claude, ref_gpt, mic_claude, mic_gpt, speaker = read(path)
    refs = [ref_user, ref_claude, ref_gpt]
    sent = {}
    for name, (channel, pitch, start, groups) in SCENE.items():
        # When the player actually started, from the first stimulus.
        offset = runs(tone(refs[0], USER))[0][0] - SCENE["u1"][2]
        found = runs(tone(refs[channel], pitch), start + offset - 0.1)
        count = sum(groups)
        sent[name] = (found[0][0], found[count - 1][1])

    def first(x, pitch, after):
        found = runs(tone(x, pitch), after)
        return found[0] if found else (float("nan"), float("nan"))

    def onset(x, after):
        found = runs(sound(x), after, least=3)
        return found[0][0] if found else float("nan")

    def last_end(x, pitch, after, before):
        found = [r for r in runs(tone(x, pitch), after) if r[0] < before]
        return found[-1][1] if found else float("nan")

    ms = lambda seconds: "lost" if seconds != seconds else f"{seconds * 1000:6.0f}"
    rows = []
    row = lambda name, value: rows.append(f"{name:52} {ms(value)}")

    start = sent["u1"][0]
    row("a  user -> mic-claude, first turn", onset(mic_claude, start) - start)
    start = sent["u2"][0]
    row("a  user -> mic of the AI that just spoke", onset(mic_gpt, start) - start)
    row("b  user -> mic of the other AI, first sound", onset(mic_claude, start) - start)
    row("b  user -> mic of the other AI, first word", first(mic_claude, USER, start)[0] - start)

    start, end = sent["x1"]
    row("c  AI -> mic of the other, first sound", onset(mic_gpt, start) - start)
    row("c  AI -> mic of the other, first word", first(mic_gpt, CLAUDE, start)[0] - start)
    row("c  AI -> mic of the other, LAST word late by", last_end(mic_gpt, CLAUDE, start, end + 5) - end)

    start = sent["y1"][0]
    heard = first(speaker, GPT, start - 0.05)
    x_stops = last_end(speaker, CLAUDE, sent["x1"][0], start + 1)
    row("d  silence in the speakers before the answer", heard[0] - x_stops)
    row("d  answer late in the speakers by", heard[0] - start)
    total = lambda x: sum(b - a for a, b in runs(tone(x, GPT), start - 0.05) if a < start + 4)
    row("d  of the answer never heard in the speakers", max(0.0, total(ref_gpt) - total(speaker)))

    start = sent["u3"][0]
    cut = last_end(mic_gpt, CLAUDE, sent["x2"][0], start + 3)
    row("e  cut in -> AI dropped from the other's mic", cut - start)
    row("e  cut in -> user's first word in the other's mic", first(mic_gpt, USER, start)[0] - start)
    row("e  cut in -> user's first word in the AI's own mic", first(mic_claude, USER, start)[0] - start)
    print(f"{'':52} {'ms':>6}")
    print("\n".join(rows))


def measure_glitch(path):
    """Breaks in a steady tone, once it is all caught up (from the sixth second on)."""
    channels = read(path)
    start = runs(tone(channels[1], CLAUDE))[0][0]
    failed = False
    for name, x in (("mic-gpt", channels[4]), ("speakers", channels[5])):
        part = x[int((start + 3) * RATE) : int((start + 21) * RATE)]
        amp = np.sqrt(2 * np.mean(part**2))
        # A pure tone satisfies x[n] = 2 cos(w) x[n-1] - x[n-2].
        k = 2 * np.cos(2 * np.pi * CLAUDE / RATE)
        error = np.abs(part[2:] - k * part[1:-1] + part[:-2])
        broken = np.flatnonzero(error > 0.05 * amp + 4 / 32768)
        count = int(np.sum(np.diff(broken, prepend=-RATE) > RATE // 100))
        dropouts = len(runs(~sound(part), least=1))
        ok = amp > 0.05 and count == 0 and dropouts == 0
        failed |= not ok
        print(f"{'ok  ' if ok else 'FAIL'} {name}: {len(part) / RATE:.0f} s, level {amp:.2f}, "
              f"{count} discontinuities, {dropouts} dropouts")
    sys.exit(1 if failed else 0)


if __name__ == "__main__":
    command, kind, path = sys.argv[1:]
    if command == "make":
        make(kind, path)
    elif kind == "latency":
        measure_latency(path)
    else:
        measure_glitch(path)
