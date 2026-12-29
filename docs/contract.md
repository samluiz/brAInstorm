# Contract between the modules

Everything is in English: code, comments, tests, files, scripts, docs, commands, messages and node names.

- `brainstorm-core`: pure logic. `brainstorm-audio`: PipeWire. `brainstorm` (binary `brainstorm`, socket `brainstorm.sock`): daemon and CLI that join the two.
- The public signatures in `brainstorm-core/src/{types,machine,detector}.rs` and `brainstorm-audio/src/lib.rs` are the contract. Private and internal fields are free.
- Build: `source scripts/env.sh && cargo build`.

## Command line
    brainstorm start [--mic NAME] [--speakers NAME] [--no-capture-apps] [--prefix P]
                   [--no-echo-cancel] [--threshold DBFS] [--hangover MS] [--language en|pt]
    brainstorm turn claude|gpt [--prefix P]
    brainstorm all|stop|status [--prefix P]
    brainstorm conversation [--prefix P]
    brainstorm language en|pt [--prefix P]
    brainstorm watch [--prefix P]
    brainstorm --version

On the socket each request is one line (`turn gpt`, `all`, `conversation`, `language pt`, `stop`, `status`) and each reply starts with `ok ` or `error `.
The exception is `watch`: the reply is a stream of snapshots (see below).

## Watch
- One `Snapshot` (`brainstorm-protocol`) per line, as JSON: one at once, then on change, at most 30 per second. Nothing is sent while nothing changes, so the stream may stay silent indefinitely; it ends (EOF) when the daemon goes away. A refusal is a line starting with `error `.
- `level` is the peak since the previous snapshot. A change under 1 dB is no change. Anything below -70 dBFS is sent as -120.
- `links` are the applied plan without the speakers. `audible` is false for an AI whose link to the speakers is not in the plan.
- A slow watcher loses old snapshots; one that accepts nothing for 2 s is dropped. At most 4 watchers, counted apart from the other requests. The client sends nothing after `watch`.

## Nodes and ports (verified on PipeWire 1.6.9)
| Node | media.class | position | ports |
|---|---|---|---|
| `ai-<id>-out` | Audio/Sink | FL FR | `playback_FL/FR`, `monitor_FL/FR` |
| `mic-<id>` | Audio/Source/Virtual | MONO | `input_MONO`, `capture_MONO` |

`adapter` factory with `factory.name=support.null-audio-sink`, `priority.session=0`, `node.virtual=true`. No `object.linger` in the app (the nodes die with it).
A repeated link returns "File exists". Without a link, `mic-<id>` delivers silence and keeps existing.

## Relays: what each AI hears
A voice never goes straight into `mic-<id>`. Our own streams carry it, and a mixer per AI (`mixer.rs`) decides what goes on:

    ai-<x>-out → relay-from-<x> ┐
    microphone → relay-from-user┴ mixer of Y → relay-to-<y> → mic-<y>

- The apps cannot tell voices apart, so a change of speaker is announced with a recorded cue ("From GPT:"), under a second long. Unannounced means the user.
- The user needs no cue in `mic-<x>` once `<x>` has answered: when `<x>` itself talks for 100 ms while the others can hear it, the next unannounced voice is a new message to it, and the user's words pass at once. An AI held back does not count.
- The voice waits for the cue and catches up: it is played up to 1.35x faster at the same pitch (`stretch.rs`) and long pauses are shortened, until no lag is left; then it passes bit for bit. Cues and briefings are never hurried. No word is lost, not even those said before the floor was granted.
- One voice at a time. The user cuts in on an AI after 150 ms of speech, which drops what was left of that AI; shorter noises do not count.
- Links to the AIs' relays are permanent. The microphone's exists only while the plan has some `user→X`: after Stop, the real microphone is closed.
- Cues and briefings are recordings in `crates/brainstorm-audio/cues` (English and Portuguese): they are speech for the AIs, the one thing in the project that is not only in English.
- For the speakers, FL→FL and FR→FR. The relays are mono: linking FL and FR would add +6 dB, so they get FL only.

## Links per state
`user→X` is the user heard by X; `X→Y` is X heard by Y. X→X is always forbidden.

| State | Microphones | Speakers |
|---|---|---|
| User, target X | user→X | all AIs |
| User, no target | none | all AIs |
| All | user→each AI | no leader: all; with a leader: only the leader |
| Conversation, floor X | user→each AI; X→every other AI | only X |
| Conversation, floor X in a pause | user→each AI; X→every other AI | all but the false starts |
| Conversation, floor open | user→each AI | all AIs |

- All: the leader is the first AI to speak. When the leader stops, the leader becomes the first AI in order that is still speaking, or None.
- An invalid command does not change the state.

## Conversation (hands-free)
- It starts by itself the first time every app is in voice mode, unless the user has already chosen a mode. Entering it plays a briefing into each AI's microphone, once per voice session (per microphone stream); one cut short by Stop is repeated.
- Nothing is relayed until the user first speaks, so the answers to the briefing do not set the AIs talking to each other.
- The first AI to answer gets the floor. Voice apps always answer, so the other one may start too: it is held back from the speakers, hears the floor holder, and gives up. When the holder stops (after the hangover), the floor is open again.
- The floor does not wait for the hangover when somebody is ready to answer: once the holder has been quiet for 300 ms (`Lull::Pause`), an AI that starts from then on takes the floor at once. Every AI that may do so is linked to the speakers for the pause, so its first sound is heard. An AI that was already speaking when the holder went quiet (100 ms, `Lull::Hush`) is a false start: it stays unlinked until the holder is done. A holder that resumes first keeps the floor.
- The user speaking takes the floor from anyone. An AI still speaking when the user stops keeps the floor, so a noise does not derail it.
- The AIs go on answering each other until the user speaks or presses Stop.

## Environment safety
The user may be in a voice conversation right now. In development and tests: do not restart PipeWire/WirePlumber, do not change default devices, do not move, link or unlink real app streams, do not kill other people's processes, do not install packages or use sudo. Use nodes with a test prefix, `capture_streams: false`, and clean up whatever you create.

## Loudspeakers and echo (the user's requirement: no headphones)
Echo cancellation is on by default, done by `libpipewire-module-echo-cancel` (WebRTC) in a `pipewire -c` process that is a child of the daemon. "Speakers" in the code is the output the user listens to.

    AI voices → echo-reference → loudspeakers
    real microphone → canceller → echo-clean → relays → mic-<id>

- `Config.mic = echo-clean`, `Config.speakers = echo-reference`. The AIs' voices never go straight to the loudspeakers: they must go through the reference.
- The canceller's own streams are `echo-capture` and `echo-playback`.
- The user's level meter reads `echo-clean`, not the raw microphone.
- Only what goes through the reference is cancelled; music or video from other apps is not.

## Latency
`scripts/latency.sh` measures what the mediation costs, on fake devices only, in under a minute. `--glitch` plays a steady tone for 20 s under load and looks for breaks. `KEEP=file.wav` keeps the recording.

The canceller sets the pace: it handles one block of 480 samples per graph cycle and drops what a longer cycle brings, so its capture stream forces that quantum. Near silence its filters used to spend 40% of a core on denormal numbers, enough for the kernel to kill its realtime thread; `cpu.zero.denormals` brings that to 2%. If it dies anyway the daemon starts it again once and the links come back by themselves.

## User interface
- `brainstorm-protocol`: the snapshot types and the client side of the socket. Used by the daemon, the CLI and the UI.
- `brainstorm-ui` (binary `brainstorm-ui`, app id `io.github.samluiz.Brainstorm`, visible name "brAInstorm"): GTK4 + libadwaita. It never talks to PipeWire. It connects to a running daemon or starts `brainstorm start` as a child, sends request lines, and draws the snapshots from `watch`.
- `canvas.rs` is a widget that knows nothing about the daemon: snapshots in, "give turn" and "open app" out.
- Closing the window stops the daemon only if this window started it, which hands the apps back to the normal audio.

## Embedded apps (0.2.0)
"Open app" runs the provider's real desktop app inside its block on the canvas.
- `brainstorm-embed` owns the compositor widget (Casilda 1.6.0 vendored and patched for GTK 4.14, wlroots 0.20, both linked statically). Its public API in `lib.rs` is the contract; it knows nothing about providers or the canvas.
- brAInstorm never reads, stores or sends what the apps draw, and never injects input: only the user's own pointer and keyboard reach them.
- The room frames itself: it always shows every block, gliding when an app opens, shrinks or closes and following the window when that is resized. Panning, zooming or dragging by hand stops that until the next app opens, shrinks or closes.
- When an app enters voice mode its block shrinks to the waveform by itself after about a second; "Show app" brings it back, and it then stays until voice mode really ends (streams gone for 5 s) and begins again.
- An app that is already open elsewhere cannot be moved in. brAInstorm never closes it; it says so and leaves the choice to the user.
- Opening an app in its own window, as in 0.1.0, stays available and is the fallback when embedding does not work.
- Testing with the real apps: only with a throwaway profile (`--user-data-dir=<temp>`), run through the app's binary and not its launcher script, in a private headless compositor, never signed in, never touching `~/.config/Claude`, `~/.config/Codex` or running instances.
