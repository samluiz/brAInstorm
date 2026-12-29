//! Tests against the real PipeWire. Everything uses nodes with a unique prefix per test:
//! none touches the loudspeakers, the real microphone or the apps.
use brainstorm_audio::{AudioEvent, AudioHandle, Config, Direction, start};
use brainstorm_core::{AiId, Language, Link, Profile, RoutingPlan, Source, Target};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::Receiver;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

/// RMS of a sine wave of amplitude 0.5.
const TONE_DBFS: f32 = -9.03;

fn ai(id: &str) -> AiId {
    AiId(id.into())
}

fn link(from: &str, to: &str) -> Link {
    Link {
        from: if from == "user" {
            Source::User
        } else {
            Source::Ai(ai(from))
        },
        to: if to == "speakers" {
            Target::Speakers
        } else {
            Target::Mic(ai(to))
        },
    }
}

fn prefix(test: &str) -> String {
    format!("t{}-{test}-", std::process::id())
}

fn config(p: &str, binaries: [&str; 2]) -> Config {
    let profile = |id: &str, binary: &str| Profile {
        id: ai(id),
        name: id.to_uppercase(),
        binaries: vec![binary.to_string()],
    };
    Config {
        prefix: p.to_string(),
        profiles: vec![profile("a", binaries[0]), profile("b", binaries[1])],
        mic: Some(format!("{p}realmic")),
        speakers: Some(format!("{p}realspk")),
        capture_streams: false,
        threshold: -45.0,
        language: Language::English,
    }
}

fn without_apps(p: &str) -> Config {
    config(p, ["missing-a", "missing-b"])
}

/// Helper process terminated (by its own PID) when it goes out of scope.
struct Process(Child);

impl Drop for Process {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// Fake "real devices": null nodes that live as long as pw-cli does.
fn devices(nodes: &[(String, &str, &str)]) -> Process {
    let mut child = Command::new("pw-cli")
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("pw-cli");
    let stdin = child.stdin.as_mut().expect("stdin");
    for (name, class, position) in nodes {
        writeln!(
            stdin,
            "create-node adapter {{ factory.name=support.null-audio-sink node.name={name} \
             media.class={class} audio.position=\"{position}\" node.virtual=true priority.session=0 }}"
        )
        .expect("creating test node");
    }
    stdin.flush().expect("flush");
    Process(child)
}

fn mic_and_speakers(p: &str, speakers_position: &str) -> Process {
    devices(&[
        (format!("{p}realmic"), "Audio/Source/Virtual", "[ MONO ]"),
        (format!("{p}realspk"), "Audio/Sink", speakers_position),
    ])
}

fn output_of(command: &str, args: &[&str]) -> String {
    let output = Command::new(command).args(args).output().expect(command);
    String::from_utf8_lossy(&output.stdout).into_owned()
}

/// Links involving the test's nodes: (output port, input port, id).
fn links(p: &str) -> Vec<(String, String, u32)> {
    let mut port = String::new();
    let mut found = Vec::new();
    for line in output_of("pw-link", &["-l", "-I"]).lines() {
        let mut fields = line.split_whitespace();
        let Some(first) = fields.next() else {
            continue;
        };
        match fields.next() {
            Some("|->") => {
                let target: Vec<_> = fields.skip(1).collect();
                let target = target.join(" ");
                if port.starts_with(p) || target.starts_with(p) {
                    found.push((port.clone(), target, first.parse().expect("id")));
                }
            }
            Some("|<-") => {}
            Some(name) => port = name.to_string(),
            None => {}
        }
    }
    found.sort();
    found
}

/// Only the links that follow the plan: not those of meters and helpers, nor the ones
/// between the relays and the AIs, which are always there.
fn plan_links(p: &str) -> Vec<(String, String, u32)> {
    let strip = |port: &str| port.strip_prefix(p).unwrap_or(port).to_string();
    links(p)
        .into_iter()
        .filter(|(s, e, _)| {
            [s, e]
                .iter()
                .all(|n| n.starts_with(p) && !n.contains("meter") && !n.contains("aux"))
                && !s.contains("relay-to-")
                && (!e.contains("relay-from-") || e.contains("relay-from-user"))
        })
        .map(|(s, e, id)| (strip(&s), strip(&e), id))
        .collect()
}

fn wait_for(what: &str, mut condition: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(8);
    while !condition() {
        assert!(Instant::now() < deadline, "did not happen in time: {what}");
        thread::sleep(Duration::from_millis(50));
    }
}

fn wait_for_event(
    events: &Receiver<AudioEvent>,
    mut accepts: impl FnMut(&AudioEvent) -> bool,
) -> AudioEvent {
    let deadline = Instant::now() + Duration::from_secs(15);
    loop {
        let rest = deadline.saturating_duration_since(Instant::now());
        let event = events.recv_timeout(rest).expect("expected event");
        if accepts(&event) {
            return event;
        }
        assert!(!matches!(event, AudioEvent::Error(_)), "{event:?}");
    }
}

fn ready(cfg: Config) -> (AudioHandle, Receiver<AudioEvent>) {
    let (handle, events) = start(cfg).expect("start");
    wait_for_event(&events, |e| matches!(e, AudioEvent::Ready));
    (handle, events)
}

/// Highest level of the requested source during the window.
fn peak(events: &Receiver<AudioEvent>, source: &Source, window: Duration) -> (f32, usize) {
    while events.try_recv().is_ok() {}
    let end = Instant::now() + window;
    let (mut max, mut blocks) = (-120.0_f32, 0);
    while let Ok(event) = events.recv_timeout(end.saturating_duration_since(Instant::now())) {
        if let AudioEvent::Level { source: s, dbfs } = event
            && &s == source
        {
            max = max.max(dbfs);
            blocks += 1;
        }
        if Instant::now() >= end {
            break;
        }
    }
    (max, blocks)
}

/// pw-cat playing a continuous (mono) tone, linked to nothing until `connect`.
fn tone(name: &str, amplitude: f32) -> Process {
    let mut child = Command::new("pw-cat")
        .args(["-p", "--raw", "--format", "f32", "--rate", "48000"])
        .args(["--channels", "1", "--channel-map", "mono", "--target", "0"])
        .args(["-P", &properties(name), "-"])
        .stdin(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .expect("pw-cat");
    feed(&mut child, amplitude);
    Process(child)
}

fn properties(name: &str) -> String {
    format!(
        "{{ node.name = \"{name}\" node.autoconnect = false \
         state.restore-target = false state.restore-props = false }}"
    )
}

/// Writes a 480 Hz sine wave to the process's input until it dies.
fn feed(child: &mut Child, amplitude: f32) {
    let mut stdin = child.stdin.take().expect("stdin");
    thread::spawn(move || {
        let block: Vec<u8> = (0..4800)
            .flat_map(|i| {
                let phase = i as f32 * std::f32::consts::TAU / 100.0;
                (amplitude * phase.sin()).to_le_bytes()
            })
            .collect();
        while stdin.write_all(&block).is_ok() {}
    });
}

/// pw-cat recording from a port, with the RMS of the latest stretch.
struct Recorder {
    _process: Process,
    samples: Arc<Mutex<Vec<f32>>>,
}

impl Recorder {
    fn new(name: &str, source: &str) -> Self {
        let mut child = Command::new("pw-cat")
            .args(["-r", "--raw", "--format", "f32", "--rate", "48000"])
            .args(["--channels", "1", "--channel-map", "mono", "--target", "0"])
            .args(["-P", &properties(name), "-"])
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .expect("pw-cat");
        let mut stdout = child.stdout.take().expect("stdout");
        let samples = Arc::new(Mutex::new(Vec::new()));
        let sink = samples.clone();
        thread::spawn(move || {
            let mut block = [0u8; 4096];
            let mut rest = Vec::new();
            while let Ok(n) = stdout.read(&mut block) {
                if n == 0 {
                    break;
                }
                rest.extend_from_slice(&block[..n]);
                let whole = rest.len() / 4 * 4;
                sink.lock().unwrap().extend(
                    rest[..whole]
                        .chunks_exact(4)
                        .map(|a| f32::from_le_bytes(a.try_into().unwrap())),
                );
                rest.drain(..whole);
            }
        });
        connect(source, &format!("{name}:input_MONO"));
        Self {
            _process: Process(child),
            samples,
        }
    }

    /// dBFS of whatever arrives from now on.
    fn level(&self) -> f32 {
        thread::sleep(Duration::from_millis(300));
        let start = self.samples.lock().unwrap().len();
        thread::sleep(Duration::from_millis(600));
        let samples = self.samples.lock().unwrap();
        let stretch = &samples[start..];
        assert!(stretch.len() > 4800, "recorder got no data");
        let mean = stretch.iter().map(|v| v * v).sum::<f32>() / stretch.len() as f32;
        (10.0 * mean.log10()).max(-120.0)
    }
}

/// Links two ports once they show up (the link dies with the test's processes).
fn connect(output: &str, input: &str) {
    wait_for(&format!("link {output} → {input}"), || {
        Command::new("pw-link")
            .args([output, input])
            .stderr(Stdio::null())
            .status()
            .expect("pw-link")
            .success()
    });
}

fn plan(pairs: &[(&str, &str)]) -> RoutingPlan {
    pairs.iter().map(|(from, to)| link(from, to)).collect()
}

#[test]
#[ignore = "needs PipeWire"]
fn nodes_created_duplicate_refused_and_cleanup() {
    let p = prefix("nodes");
    let _real = mic_and_speakers(&p, "[ FL FR ]");
    let (handle, _events) = ready(without_apps(&p));
    let ports = output_of("pw-link", &["-io"]);
    for port in [
        "ai-a-out:playback_FL",
        "ai-a-out:monitor_FR",
        "ai-b-out:playback_FR",
        "mic-a:input_MONO",
        "mic-b:capture_MONO",
    ] {
        assert!(ports.contains(&format!("{p}{port}")), "missing {port}");
    }
    let error = start(without_apps(&p)).err().expect("should refuse");
    assert!(error.to_string().contains("already exists"), "{error}");
    handle.shutdown().expect("shutdown");
    drop(_real);
    wait_for("nodes removed", || {
        !output_of("pw-link", &["-io"]).contains(&p)
    });
}

#[test]
#[ignore = "needs PipeWire"]
fn tone_reaches_other_mic_only_with_link_and_levels_are_consistent() {
    let p = prefix("tone");
    let _real = mic_and_speakers(&p, "[ FL FR ]");
    let (handle, events) = ready(without_apps(&p));
    let mic_a = Recorder::new(&format!("{p}aux-ra"), &format!("{p}mic-a:capture_MONO"));
    let mic_b = Recorder::new(&format!("{p}aux-rb"), &format!("{p}mic-b:capture_MONO"));
    let name = format!("{p}aux-tone");
    let _tone = tone(&name, 0.5);
    for channel in ["FL", "FR"] {
        connect(
            &format!("{name}:output_MONO"),
            &format!("{p}ai-a-out:playback_{channel}"),
        );
    }
    let source_a = Source::Ai(ai("a"));

    assert!(mic_b.level() < -100.0, "B heard without a link");
    let (level, blocks) = peak(&events, &source_a, Duration::from_millis(500));
    assert!((level - TONE_DBFS).abs() < 1.0, "meter of A: {level}");
    assert!(blocks > 30, "too few blocks: {blocks}");
    let (level_b, blocks_b) = peak(&events, &Source::Ai(ai("b")), Duration::from_millis(500));
    assert!(
        level_b < -100.0 && blocks_b > 5,
        "B: {level_b} ({blocks_b})"
    );

    // The plan also asks for A→mic-A, which must be refused.
    handle.set_plan(plan(&[("a", "b"), ("a", "a")])).unwrap();
    let heard = mic_b.level();
    assert!((heard - TONE_DBFS).abs() < 1.0, "B heard {heard}");
    assert!(mic_a.level() < -100.0, "A heard its own voice");

    handle.set_plan(RoutingPlan::new()).unwrap();
    assert!(mic_b.level() < -100.0, "B kept hearing");

    // User level: the test mic is only measured while someone is using it.
    let voice = format!("{p}aux-voice");
    let _voice = tone(&voice, 0.25);
    connect(
        &format!("{voice}:output_MONO"),
        &format!("{p}realmic:input_MONO"),
    );
    handle.set_plan(plan(&[("user", "a")])).unwrap();
    let heard = mic_a.level();
    assert!((heard - (TONE_DBFS - 6.02)).abs() < 1.0, "A heard {heard}");
    let (level, _) = peak(&events, &Source::User, Duration::from_millis(500));
    assert!((level - (TONE_DBFS - 6.02)).abs() < 1.0, "user: {level}");

    handle.shutdown().unwrap();
}

#[test]
#[ignore = "needs PipeWire"]
fn plan_change_applies_only_the_difference() {
    let p = prefix("swap");
    let _real = mic_and_speakers(&p, "[ FL FR ]");
    let (handle, _events) = ready(without_apps(&p));
    let have = |n: usize| {
        wait_for(&format!("{n} links"), || plan_links(&p).len() == n);
        plan_links(&p)
    };
    let pair = |l: &(String, String, u32)| format!("{} > {}", l.0, l.1);

    handle
        .set_plan(plan(&[("user", "a"), ("a", "speakers"), ("b", "speakers")]))
        .unwrap();
    let before = have(5);
    let names: Vec<_> = before.iter().map(pair).collect();
    assert_eq!(
        names,
        [
            "ai-a-out:monitor_FL > realspk:playback_FL",
            "ai-a-out:monitor_FR > realspk:playback_FR",
            "ai-b-out:monitor_FL > realspk:playback_FL",
            "ai-b-out:monitor_FR > realspk:playback_FR",
            "realmic:capture_MONO > relay-from-user:input_MONO",
        ]
    );

    handle
        .set_plan(plan(&[("user", "b"), ("a", "speakers"), ("a", "b")]))
        .unwrap();
    let after = have(3);
    for l in &after {
        assert!(before.contains(l), "link recreated: {l:?}");
    }
    assert!(!after.iter().any(|l| l.0.starts_with("ai-b-out")));

    // A link removed from outside comes back.
    let target = after
        .iter()
        .find(|l| l.1 == "relay-from-user:input_MONO")
        .unwrap();
    let removed = Command::new("pw-link")
        .args(["-d", &target.2.to_string()])
        .status()
        .expect("pw-link");
    assert!(removed.success(), "could not remove {target:?}");
    // The new link may well get the id of the old one, so only its presence can be checked.
    thread::sleep(Duration::from_millis(300));
    wait_for("link recreated", || {
        plan_links(&p).iter().any(|l| l.1 == target.1)
    });

    handle.set_plan(RoutingPlan::new()).unwrap();
    have(0);
    handle.shutdown().unwrap();
}

#[test]
#[ignore = "needs PipeWire"]
fn waits_for_pinned_devices_and_mono_speakers_get_fl_only() {
    let p = prefix("mono");
    let (handle, events) = start(without_apps(&p)).expect("start");
    handle
        .set_plan(plan(&[("user", "a"), ("a", "speakers")]))
        .unwrap();
    thread::sleep(Duration::from_millis(1200));
    assert!(
        !events
            .try_iter()
            .any(|e| matches!(e, AudioEvent::Ready | AudioEvent::Error(_)))
    );
    assert!(
        links(&p).is_empty(),
        "linked before the devices: {:?}",
        links(&p)
    );
    // Like the echo canceller: mono source and target that show up later.
    let _real = mic_and_speakers(&p, "[ MONO ]");
    wait_for_event(&events, |e| matches!(e, AudioEvent::Ready));
    wait_for("links", || plan_links(&p).len() == 2);
    let names: Vec<_> = plan_links(&p).into_iter().map(|l| (l.0, l.1)).collect();
    assert_eq!(
        names,
        [
            ("ai-a-out:monitor_FL", "realspk:playback_MONO"),
            ("realmic:capture_MONO", "relay-from-user:input_MONO"),
        ]
        .map(|(s, e)| (s.to_string(), e.to_string()))
    );
    // The pinned speakers go away: the voice must not be diverted to another target.
    drop(_real);
    wait_for("links removed", || plan_links(&p).is_empty());
    thread::sleep(Duration::from_millis(500));
    let diverted: Vec<_> = links(&p)
        .into_iter()
        .filter(|l| l.0.contains("-out:") && !l.1.contains("meter") && !l.1.contains("relay"))
        .collect();
    assert!(diverted.is_empty(), "{diverted:?}");
    handle.shutdown().unwrap();
}

#[test]
#[ignore = "needs PipeWire"]
fn pinned_device_that_never_shows_up_becomes_an_error() {
    let p = prefix("missing");
    let started = Instant::now();
    let (handle, events) = start(without_apps(&p)).expect("start");
    let error = wait_for_event(&events, |e| matches!(e, AudioEvent::Error(_)));
    assert!(started.elapsed() > Duration::from_secs(5), "{error:?}");
    wait_for("nodes removed", || {
        !output_of("pw-link", &["-io"]).contains(&p)
    });
    handle.shutdown().unwrap();
}

/// Copy of pw-cat with a unique name: it is the only "app" the test may capture.
struct FakeApp {
    binary: String,
    path: PathBuf,
}

impl FakeApp {
    fn new(dir: &Path, name: &str) -> Self {
        let path = dir.join(name);
        let source = output_of("sh", &["-c", "readlink -f \"$(command -v pw-cat)\""]);
        std::fs::copy(source.trim(), &path).expect("copying pw-cat");
        Self {
            binary: name.to_string(),
            path,
        }
    }

    /// Opens a stream aimed at a test device, playing only silence.
    fn open(&self, mode: &str, node: &str, target: &str) -> Process {
        let mut child = Command::new(&self.path)
            .args([mode, "--raw", "--format", "f32", "--rate", "48000"])
            .args(["--channels", "1", "--channel-map", "mono", "--target", target])
            .args([
                "-P",
                &format!("{{ node.name = \"{node}\" state.restore-target = false state.restore-props = false }}"),
                "-",
            ])
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("fake app");
        if mode == "-p" {
            feed(&mut child, 0.0);
        }
        Process(child)
    }
}

/// Is there a link from one node (port prefix) to another?
fn linked(p: &str, from: &str, to: &str) -> bool {
    links(p).iter().any(|(s, e, _)| {
        s.starts_with(&format!("{p}{from}:")) && e.starts_with(&format!("{p}{to}:"))
    })
}

#[test]
#[ignore = "needs PipeWire"]
fn captures_and_releases_the_app_streams() {
    let p = prefix("capture");
    let dir = std::env::temp_dir().join(format!("{p}apps"));
    std::fs::create_dir_all(&dir).unwrap();
    let app = FakeApp::new(&dir, &format!("fk{}", std::process::id()));
    let _real = mic_and_speakers(&p, "[ FL FR ]");
    wait_for("devices", || {
        output_of("pw-link", &["-io"]).contains(&format!("{p}realspk:playback_FL"))
    });
    let player = app.open("-p", &format!("{p}aux-play"), &format!("{p}realspk"));
    wait_for("initial stream", || linked(&p, "aux-play", "realspk"));

    let mut cfg = config(&p, [&app.binary, "missing-b"]);
    cfg.capture_streams = true;
    let (handle, events) = ready(cfg);
    let captured = |direction: Direction| {
        let event = wait_for_event(&events, |e| matches!(e, AudioEvent::StreamCaptured { .. }));
        match event {
            AudioEvent::StreamCaptured {
                ai: who,
                direction: d,
                node_id,
            } => {
                assert_eq!((who, d), (ai("a"), direction));
                node_id
            }
            _ => unreachable!(),
        }
    };
    let output_id = captured(Direction::Output);
    wait_for("output captured", || {
        linked(&p, "aux-play", "ai-a-out") && !linked(&p, "aux-play", "realspk")
    });
    // A stream that shows up later is captured too.
    let recorder = app.open("-r", &format!("{p}aux-record"), &format!("{p}realmic"));
    let mic_id = captured(Direction::Microphone);
    wait_for("microphone captured", || linked(&p, "mic-a", "aux-record"));

    drop(recorder);
    wait_for_event(
        &events,
        |e| matches!(e, AudioEvent::StreamGone { node_id, direction: Direction::Microphone, .. } if *node_id == mic_id),
    );

    handle.shutdown().unwrap();
    wait_for("output released", || linked(&p, "aux-play", "realspk"));
    let metadata = output_of("pw-metadata", &["-n", "default", &output_id.to_string()]);
    assert!(!metadata.contains("target.object"), "{metadata}");
    drop(player);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
#[ignore = "needs PipeWire"]
fn an_ai_is_announced_to_the_other_and_a_briefing_is_heard() {
    let p = prefix("cues");
    let _real = mic_and_speakers(&p, "[ FL FR ]");
    let mut cfg = without_apps(&p);
    cfg.profiles[0].id = ai("claude");
    cfg.profiles[1].id = ai("gpt");
    let (handle, _events) = ready(cfg);
    let mic = Recorder::new(&format!("{p}aux-r"), &format!("{p}mic-gpt:capture_MONO"));
    let name = format!("{p}aux-tone");
    handle
        .set_plan(plan(&[("user", "gpt"), ("claude", "gpt")]))
        .unwrap();
    thread::sleep(Duration::from_millis(300));
    let _tone = tone(&name, 0.5);
    connect(
        &format!("{name}:output_MONO"),
        &format!("{p}ai-claude-out:playback_FL"),
    );
    // "From Claude:" is speech, so it is never as steady as the tone after it.
    thread::sleep(Duration::from_millis(2500));
    let samples = mic.samples.lock().unwrap().clone();
    let first = samples.iter().position(|v| v.abs() > 0.02).expect("heard");
    let level = |from: usize| {
        let stretch = &samples[from..from + 4800];
        let mean = stretch.iter().map(|v| v * v).sum::<f32>() / 4800.0;
        10.0 * mean.log10()
    };
    let cue: Vec<f32> = (0..6).map(|i| level(first + i * 4800)).collect();
    assert!(
        cue.iter().filter(|l| (*l - TONE_DBFS).abs() > 1.0).count() > 3,
        "no announcement: {cue:?}"
    );
    let heard = mic.level();
    assert!((heard - TONE_DBFS).abs() < 1.0, "then the voice: {heard}");

    handle.set_plan(plan(&[("user", "gpt")])).unwrap();
    thread::sleep(Duration::from_millis(2500));
    assert!(mic.level() < -100.0);
    handle.brief(ai("gpt")).unwrap();
    assert!(mic.level() > -40.0, "no briefing");
    handle.set_plan(RoutingPlan::new()).unwrap();
    assert!(mic.level() < -100.0, "the briefing went on after Stop");
    handle.shutdown().unwrap();
}
