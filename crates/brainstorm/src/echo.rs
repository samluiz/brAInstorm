//! Echo cancellation for use with loudspeakers: a child `pipewire` process loads
//! module-echo-cancel. The child never outlives the daemon.
use anyhow::{Context, Result, bail};
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::os::unix::fs::OpenOptionsExt;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

/// A canceller that dies twice within this is not worth starting again.
const STABLE: Duration = Duration::from_secs(20);
const NODES_TIMEOUT: Duration = Duration::from_secs(5);
/// How often it confirms that the nodes still exist.
const NODES_CHECK_INTERVAL: Duration = Duration::from_secs(2);

/// Source with the microphone already free of echo.
pub fn clean_node(prefix: &str) -> String {
    format!("{prefix}echo-clean")
}

/// Sink where whatever should play on the speakers and be cancelled is played.
pub fn reference_node(prefix: &str) -> String {
    format!("{prefix}echo-reference")
}

fn node_names(prefix: &str) -> [String; 4] {
    [
        clean_node(prefix),
        reference_node(prefix),
        format!("{prefix}echo-capture"),
        format!("{prefix}echo-playback"),
    ]
}

/// Only what appears in node names; nothing that closes quotes or opens blocks in the conf.
fn validate_name(name: &str) -> Result<()> {
    let valid = !name.is_empty()
        && name.len() <= 200
        && name
            .chars()
            .all(|c| c.is_alphanumeric() || "._:+-@".contains(c));
    if !valid {
        bail!("invalid device name: {name:?}");
    }
    Ok(())
}

/// Without a target the stream follows the default device; with one, it never falls elsewhere.
fn target_props(name: Option<&str>) -> Result<String> {
    let Some(name) = name else {
        return Ok(String::new());
    };
    validate_name(name)?;
    Ok(format!(
        " target.object = \"{name}\" node.dont-reconnect = true node.dont-fallback = true"
    ))
}

/// The module cancels one block of 480 frames per graph cycle and throws away whatever a
/// longer cycle brings: without `force-quantum`, sound is lost in both directions.
/// Near silence its filters slow down many times on denormal numbers, long enough for the
/// system to kill it: hence `cpu.zero.denormals`.
fn conf(prefix: &str, mic: Option<&str>, speakers: Option<&str>) -> Result<String> {
    let [clean, reference, capture, playback] = node_names(prefix);
    for name in [&clean, &reference, &capture, &playback] {
        validate_name(name)?;
    }
    let (mic, speakers) = (target_props(mic)?, target_props(speakers)?);
    Ok(format!(
        r#"context.properties = {{ log.level = 2 cpu.zero.denormals = true }}
context.spa-libs = {{ audio.convert.* = audioconvert/libspa-audioconvert support.* = support/libspa-support }}
context.modules = [
 {{ name = libpipewire-module-rt flags = [ ifexists nofail ] }}
 {{ name = libpipewire-module-protocol-native }}
 {{ name = libpipewire-module-client-node }}
 {{ name = libpipewire-module-adapter }}
 {{ name = libpipewire-module-echo-cancel
   args = {{
     library.name = aec/libspa-aec-webrtc
     audio.rate = 48000 audio.channels = 1 audio.position = [ MONO ]
     capture.props = {{ node.name = "{capture}" node.force-quantum = 480{mic} }}
     source.props = {{ node.name = "{clean}" priority.session = 0 }}
     sink.props = {{ node.name = "{reference}" priority.session = 0 }}
     playback.props = {{ node.name = "{playback}"{speakers} }}
   }} }}
]
"#
    ))
}

/// Output (`-o`) or input (`-i`) ports of the graph, one per line.
fn list_ports(direction: &str) -> Result<String> {
    let output = Command::new("pw-link")
        .arg(direction)
        .stdin(Stdio::null())
        .output()
        .context("could not run pw-link")?;
    if !output.status.success() {
        bail!("pw-link failed: is PipeWire responding?");
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

fn has_node(ports: &str, name: &str) -> bool {
    // Names may contain ':', so compare the prefix instead of splitting.
    ports.lines().any(|l| {
        l.trim()
            .strip_prefix(name)
            .is_some_and(|rest| rest.starts_with(':'))
    })
}

fn spawn(conf_file: &Path) -> Result<Child> {
    let mut command = Command::new("pipewire");
    command
        .arg("-c")
        .arg(conf_file)
        .stdin(Stdio::null())
        // Outside the terminal's group: Ctrl-C does not kill it too early.
        .process_group(0);
    let parent = std::process::id();
    // SAFETY: between fork and exec there are only safe system calls
    // (prctl and getppid), with no allocation or locks.
    unsafe {
        command.pre_exec(move || {
            if libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGKILL) != 0 {
                return Err(std::io::Error::last_os_error());
            }
            // The parent may have died before prctl.
            if libc::getppid() as u32 != parent {
                return Err(std::io::ErrorKind::Interrupted.into());
            }
            Ok(())
        });
    }
    command
        .spawn()
        .context("could not start the `pipewire` process")
}

/// The child process; dropping the value kills and reaps only it.
pub struct EchoCanceller {
    child: Child,
    conf_file: PathBuf,
    nodes: [String; 4],
    last_check: Instant,
    /// When the current process was started.
    since: Instant,
    restarted: bool,
}

impl EchoCanceller {
    /// Must be called on the main thread: PR_SET_PDEATHSIG applies to the
    /// thread that created the child.
    pub fn start(
        dir: &Path,
        prefix: &str,
        mic: Option<&str>,
        speakers: Option<&str>,
        cancelled: impl Fn() -> bool,
    ) -> Result<Self> {
        let text = conf(prefix, mic, speakers)?;
        let nodes = node_names(prefix);
        let all = list_ports("-io")?;
        if let Some(name) = nodes.iter().find(|n| has_node(&all, n)) {
            bail!("node {name} already exists; is another canceller running?");
        }
        if let Some(name) = mic
            && !has_node(&list_ports("-o")?, name)
        {
            bail!("microphone not found: {name}");
        }
        if let Some(name) = speakers
            && !has_node(&list_ports("-i")?, name)
        {
            bail!("sound output not found: {name}");
        }

        let conf_file = dir.join(format!("{prefix}brainstorm-aec.conf"));
        OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(&conf_file)
            .and_then(|mut f| f.write_all(text.as_bytes()))
            .context("could not write the canceller's conf")?;

        let child = spawn(&conf_file)?;
        let mut canceller = Self {
            child,
            conf_file,
            nodes,
            last_check: Instant::now(),
            since: Instant::now(),
            restarted: false,
        };

        let end = Instant::now() + NODES_TIMEOUT;
        loop {
            canceller.ensure_alive()?;
            let all = list_ports("-io")?;
            if canceller.nodes.iter().all(|n| has_node(&all, n)) {
                return Ok(canceller);
            }
            if cancelled() {
                bail!("interrupted while the canceller was coming up");
            }
            if Instant::now() >= end {
                bail!("the echo canceller's nodes did not show up in time");
            }
            thread::sleep(Duration::from_millis(100));
        }
    }

    fn ensure_alive(&mut self) -> Result<()> {
        if let Some(status) = self.child.try_wait()? {
            bail!("the echo canceller process ended ({status})");
        }
        Ok(())
    }

    /// Brings a dead canceller back: the system may kill it for using the processor too long
    /// at real-time priority. The engine links its nodes again when they show up. Error if
    /// it dies again soon or its nodes are missing.
    pub fn check(&mut self) -> Result<()> {
        if let Err(error) = self.ensure_alive() {
            if self.restarted && self.since.elapsed() < STABLE {
                return Err(error);
            }
            eprintln!("warning: {error}; starting it again");
            self.child = spawn(&self.conf_file)?;
            self.since = Instant::now();
            self.restarted = true;
        }
        if self.last_check.elapsed() >= NODES_CHECK_INTERVAL {
            self.last_check = Instant::now();
            let all = list_ports("-io")?;
            if let Some(name) = self.nodes.iter().find(|n| !has_node(&all, n))
                && self.since.elapsed() >= NODES_TIMEOUT
            {
                bail!("the echo canceller lost node {name}");
            }
        }
        Ok(())
    }
}

impl Drop for EchoCanceller {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        let _ = fs::remove_file(&self.conf_file);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn without_target_the_conf_follows_the_defaults() {
        let c = conf("test-", None, None).unwrap();
        assert!(c.contains("node.force-quantum = 480"));
        assert!(!c.contains("target.object") && !c.contains("dont-fallback"));
        assert!(c.contains("node.name = \"test-echo-clean\" priority.session = 0"));
        assert!(c.contains("node.name = \"test-echo-reference\" priority.session = 0"));
    }

    #[test]
    fn with_target_the_conf_pins_the_device() {
        let c = conf(
            "",
            Some("alsa_input.pci-0000.analog-stereo"),
            Some("bluez:AA:BB"),
        )
        .unwrap();
        assert!(c.contains("target.object = \"alsa_input.pci-0000.analog-stereo\""));
        assert!(c.contains("target.object = \"bluez:AA:BB\""));
        assert_eq!(c.matches("node.dont-fallback = true").count(), 2);
    }

    #[test]
    fn names_that_would_break_the_conf_are_refused() {
        for name in ["", "a\"b", "a b", "a}b", "a\nb", "a\\b", "a#b", "{x", "a=b"] {
            assert!(conf("", Some(name), None).is_err(), "{name:?}");
            assert!(conf("", None, Some(name)).is_err(), "{name:?}");
        }
    }

    #[test]
    fn finds_the_node_by_its_whole_name() {
        let ports = "  a:b:capture_MONO\ntest-echo-clean:capture_MONO\n";
        assert!(has_node(ports, "a:b") && has_node(ports, "test-echo-clean"));
        assert!(!has_node(ports, "echo-clean") && !has_node(ports, "test-echo"));
    }
}

/// Measures the cancellation with a fake speaker and microphone (null sinks); no
/// real device is used and nothing is actually played.
/// Run with: `cargo test -p brainstorm echo_measured -- --ignored --nocapture`.
#[cfg(test)]
#[allow(clippy::field_reassign_with_default)] // `Cleanup` implements Drop
mod integration {
    use super::*;

    const P: &str = "test-med-";
    const RATE: usize = 48000;
    /// Rate of the files written by espeak-ng.
    const SPEECH_RATE: usize = 22050;

    /// Tears down what the test created, even if it fails.
    #[derive(Default)]
    struct Cleanup {
        nodes: Vec<String>,
        processes: Vec<Child>,
        dir: PathBuf,
    }

    impl Drop for Cleanup {
        fn drop(&mut self) {
            for p in &mut self.processes {
                let _ = p.kill();
                let _ = p.wait();
            }
            for node in &self.nodes {
                let _ = Command::new("pw-cli").args(["destroy", node]).output();
            }
            let _ = fs::remove_dir_all(&self.dir);
        }
    }

    fn run(program: &str, args: &[&str]) -> String {
        let s = Command::new(program).args(args).output().unwrap();
        assert!(s.status.success(), "{program} {args:?} failed");
        String::from_utf8_lossy(&s.stdout).into_owned()
    }

    fn wait_for(what: &str, mut done: impl FnMut() -> bool) {
        let end = Instant::now() + Duration::from_secs(5);
        while !done() {
            assert!(Instant::now() < end, "timed out: {what}");
            thread::sleep(Duration::from_millis(100));
        }
    }

    fn connect(from: &str, to: &str) {
        wait_for(&format!("link {from} → {to}"), || {
            Command::new("pw-link")
                .args([from, to])
                .output()
                .is_ok_and(|s| s.status.success())
        });
    }

    fn defaults() -> String {
        run("pactl", &["get-default-sink"]) + &run("pactl", &["get-default-source"])
    }

    fn read_wav(path: &Path, channels: usize) -> Vec<Vec<f32>> {
        let bytes = fs::read(path).unwrap();
        let start = bytes.windows(4).position(|w| w == b"data").unwrap() + 8;
        let samples: Vec<f32> = bytes[start..]
            .chunks_exact(2)
            .map(|b| f32::from(i16::from_le_bytes([b[0], b[1]])) / 32768.0)
            .collect();
        (0..channels)
            .map(|c| samples.iter().skip(c).step_by(channels).copied().collect())
            .collect()
    }

    fn write_stereo(path: &Path, left: &[f32], right: &[f32]) {
        let data_len = (left.len() * 4) as u32;
        let mut w = Vec::new();
        w.extend_from_slice(b"RIFF");
        w.extend((36 + data_len).to_le_bytes());
        w.extend_from_slice(b"WAVEfmt ");
        w.extend(16u32.to_le_bytes());
        w.extend(1u16.to_le_bytes());
        w.extend(2u16.to_le_bytes());
        w.extend((RATE as u32).to_le_bytes());
        w.extend((RATE as u32 * 4).to_le_bytes());
        w.extend(4u16.to_le_bytes());
        w.extend(16u16.to_le_bytes());
        w.extend_from_slice(b"data");
        w.extend(data_len.to_le_bytes());
        for (l, r) in left.iter().zip(right) {
            for s in [l, r] {
                w.extend(((s * 32767.0) as i16).to_le_bytes());
            }
        }
        fs::write(path, w).unwrap();
    }

    /// Synthetic speech repeated up to `seconds`, normalized to the requested peak.
    fn synthesize(dir: &Path, voice: &str, text: &str, seconds: usize, peak: f32) -> Vec<f32> {
        let file = dir.join(format!("{voice}.wav"));
        run(
            "espeak-ng",
            &["-v", voice, "-w", file.to_str().unwrap(), text],
        );
        let original = read_wav(&file, 1).remove(0);
        // Resampled here so the player does not have to do it during playback.
        let speech: Vec<f32> = (0..(original.len() - 1) * RATE / SPEECH_RATE)
            .map(|i| {
                let position = i as f64 * SPEECH_RATE as f64 / RATE as f64;
                let (index, fraction) = (position as usize, position.fract() as f32);
                original[index] * (1.0 - fraction) + original[index + 1] * fraction
            })
            .collect();
        let max = speech.iter().fold(0f32, |m, s| m.max(s.abs()));
        speech
            .iter()
            .cycle()
            .take(seconds * RATE)
            .map(|s| s / max * peak)
            .collect()
    }

    /// Energy (RMS) in 10 ms frames.
    fn envelope(signal: &[f32], rate: usize) -> Vec<f32> {
        (0..signal.len() * 100 / rate)
            .map(|i| {
                let q = &signal[i * rate / 100..(i + 1) * rate / 100];
                (q.iter().map(|s| s * s).sum::<f32>() / q.len() as f32).sqrt()
            })
            .collect()
    }

    /// Level in dBFS of the envelope between two instants, in seconds.
    fn level(env: &[f32], from: usize, to: usize, delay: usize) -> f32 {
        // A loaded machine can drop samples and leave the recording short.
        let q = &env[(from * 100 + delay).min(env.len())..(to * 100 + delay).min(env.len())];
        10.0 * (q.iter().map(|s| s * s).sum::<f32>() / q.len() as f32 + 1e-12).log10()
    }

    fn correlation(
        reference: &[f32],
        recorded: &[f32],
        from: usize,
        to: usize,
        delay: usize,
    ) -> f32 {
        let a = &reference[from * 100..to * 100];
        let end = (to * 100 + delay).min(recorded.len());
        let b = &recorded[(from * 100 + delay).min(end)..end];
        let mean = |v: &[f32]| v.iter().sum::<f32>() / v.len() as f32;
        let (ma, mb) = (mean(a), mean(b));
        let (mut ab, mut aa, mut bb) = (0.0, 0.0, 0.0);
        for (x, y) in a.iter().zip(b) {
            ab += (x - ma) * (y - mb);
            aa += (x - ma) * (x - ma);
            bb += (y - mb) * (y - mb);
        }
        ab / (aa * bb).sqrt().max(1e-12)
    }

    /// How well the envelope of `recorded` follows `voice`: median over 1 s
    /// windows of the best correlation across lags. The lag is signed and
    /// searched per window because dropped samples shift the recording.
    fn tracking(voice: &[f32], recorded: &[f32], from: usize, to: usize) -> f32 {
        let mut best: Vec<f32> = (from..to)
            .map(|second| {
                let window = &voice[second * 100..(second + 1) * 100];
                (-150..150)
                    .filter_map(|lag: isize| {
                        let start = (second * 100).checked_add_signed(lag)?;
                        let slice = recorded.get(start..start + 100)?;
                        Some(correlation(window, slice, 0, 1, 0))
                    })
                    .fold(f32::MIN, f32::max)
            })
            .collect();
        best.sort_by(f32::total_cmp);
        best[best.len() / 2]
    }

    #[test]
    #[ignore = "needs PipeWire and espeak-ng and takes ~40 s"]
    fn echo_measured_with_fake_devices() {
        let dir = std::env::temp_dir().join(format!("med-echo-{}", std::process::id()));
        fs::create_dir(&dir).unwrap();
        let mut cleanup = Cleanup::default();
        cleanup.dir = dir.clone();
        let before = defaults();

        let [speaker, mic, voice] = ["speaker", "mic", "voice"].map(|n| format!("{P}{n}"));
        // One shared clock, like a real sound card: separate fake clocks drop samples, and
        // each drop shifts the echo and briefly defeats the canceller.
        for (name, class) in [
            (&speaker, "Audio/Sink"),
            (&mic, "Audio/Source/Virtual"),
            (&voice, "Audio/Sink"),
        ] {
            let props = format!(
                "{{ factory.name=support.null-audio-sink node.name={name} media.class={class} \
                 audio.position=[ MONO ] object.linger=true monitor.channel-volumes=true \
                 priority.session=0 node.group={P}clock node.force-quantum=480 }}"
            );
            run("pw-cli", &["create-node", "adapter", &props]);
            cleanup.nodes.push(name.clone());
        }
        let mut canceller =
            EchoCanceller::start(&dir, P, Some(&mic), Some(&speaker), || false).unwrap();
        // The person's voice reaches the mic; the speaker does too, delayed, further below.
        connect(
            &format!("{voice}:monitor_MONO"),
            &format!("{mic}:input_MONO"),
        );

        let far = synthesize(
            &dir,
            "en-us+f3",
            "The quick brown fox jumps over the lazy dog. Echo cancellation must remove \
             every word that comes out of the loudspeaker, even while somebody else talks.",
            20,
            0.35,
        );
        let near = synthesize(
            &dir,
            "en-gb",
            "Now I want to interrupt the conversation. My voice has to arrive whole, \
             even with the loudspeakers playing the answer of the artificial intelligence.",
            18,
            0.25,
        );
        // 0-2 s silence, 2-12 speaker only, 12-22 double talk, 22-30 person only.
        let total = 31 * RATE;
        let mut left = vec![0.0; total];
        let mut right = vec![0.0; total];
        left[2 * RATE..22 * RATE].copy_from_slice(&far);
        right[12 * RATE..30 * RATE].copy_from_slice(&near);
        let (play_wav, record_wav) = (dir.join("play.wav"), dir.join("record.wav"));
        write_stereo(&play_wav, &left, &right);

        // `--target 0`: nothing links by itself, so nothing reaches a real device.
        let pw_cat = |mode: &str, name: &str, file: &Path| {
            Command::new("pw-cat")
                .args([mode, "--target", "0", "--channels", "2"])
                .args(["--rate", "48000"])
                .args(["-P", &format!("{{ node.name = {name} }}")])
                .arg(file)
                .spawn()
                .unwrap()
        };
        let (recorder, player) = (format!("{P}recorder"), format!("{P}player"));
        cleanup.processes.push(pw_cat("-r", &recorder, &record_wav));
        connect(
            &format!("{mic}:capture_MONO"),
            &format!("{recorder}:input_FL"),
        );
        connect(
            &format!("{}:capture_MONO", clean_node(P)),
            &format!("{recorder}:input_FR"),
        );
        cleanup.processes.push(pw_cat("-p", &player, &play_wav));
        connect(
            &format!("{player}:output_FL"),
            &format!("{}:playback_MONO", reference_node(P)),
        );
        connect(
            &format!("{player}:output_FR"),
            &format!("{voice}:playback_MONO"),
        );

        // The room's "air". Real echo always arrives late; a zero-delay copy overstates
        // the cancellation by tens of dB.
        let (air_in, air_out) = (format!("{P}air-in"), format!("{P}air-out"));
        cleanup.processes.push(
            Command::new("pw-loopback")
                .args(["-c", "1", "-m", "[ MONO ]", "-d", "0.04"])
                .args([
                    "-i",
                    &format!("{{ node.name={air_in} node.autoconnect=false }}"),
                ])
                .args([
                    "-o",
                    &format!("{{ node.name={air_out} node.autoconnect=false }}"),
                ])
                .spawn()
                .unwrap(),
        );
        connect(
            &format!("{speaker}:monitor_MONO"),
            &format!("{air_in}:input_MONO"),
        );
        connect(
            &format!("{air_out}:output_MONO"),
            &format!("{mic}:input_MONO"),
        );

        let end = Instant::now() + Duration::from_secs(50);
        while cleanup.processes[1].try_wait().unwrap().is_none() {
            assert!(Instant::now() < end, "playback did not finish");
            canceller.check().unwrap();
            thread::sleep(Duration::from_millis(200));
        }
        thread::sleep(Duration::from_secs(1));
        // SIGINT so pw-cat closes the file properly.
        // SAFETY: the PID belongs to a child of ours not yet reaped.
        unsafe { libc::kill(cleanup.processes[0].id() as i32, libc::SIGINT) };
        cleanup.processes[0].wait().unwrap();

        let recorded = read_wav(&record_wav, 2);
        let raw_env = envelope(&recorded[0], 48000);
        let clean = envelope(&recorded[1], 48000);
        let near = envelope(&right, RATE);
        let delay_of = |signal: &[f32]| {
            (0..200)
                .max_by(|&a, &b| {
                    correlation(&near, signal, 23, 29, a)
                        .total_cmp(&correlation(&near, signal, 23, 29, b))
                })
                .unwrap()
        };
        let (raw_delay, delay) = (delay_of(&raw_env), delay_of(&clean));

        for (name, from, to) in [("convergence", 2, 6), ("speaker only", 6, 11)] {
            let (r, c) = (
                level(&raw_env, from, to, raw_delay),
                level(&clean, from, to, raw_delay),
            );
            println!(
                "{name}: raw {r:.1} dBFS, clean {c:.1} dBFS, reduction {:.1} dB",
                r - c
            );
        }
        let reduction = level(&raw_env, 6, 11, raw_delay) - level(&clean, 6, 11, raw_delay);
        let mut measures = Vec::new();
        for (name, from, to) in [("double talk", 13, 22), ("near end only", 23, 29)] {
            let original = level(&near, from, to, 0);
            let gain = level(&clean, from, to, delay) - original;
            let similarity = tracking(&near, &clean, from, to);
            let before_aec = tracking(&near, &raw_env, from, to);
            println!(
                "{name}: original voice {original:.1} dBFS, after AEC {gain:+.1} dB; envelope \
                 correlation with the voice: raw mic {before_aec:.2}, clean {similarity:.2}"
            );
            measures.push((gain, similarity));
        }

        drop(canceller);
        drop(cleanup);
        wait_for("the test nodes to go away", || {
            !list_ports("-io").unwrap().contains(P)
        });
        assert_eq!(before, defaults(), "the default devices changed");

        assert!(reduction > 20.0, "echo reduction: {reduction:.1} dB");
        // The raw microphone alone must match the voice, or samples were lost.
        let raw = tracking(&near, &raw_env, 23, 29);
        assert!(
            raw > 0.9,
            "invalid measurement (capture glitches, correlation {raw:.2}); run again"
        );
        let (gain, similarity) = measures[0];
        assert!(gain > -12.0, "voice lost in double talk: {gain:.1} dB");
        assert!(
            similarity > 0.5,
            "voice unrecognizable in double talk: {similarity:.2}"
        );
    }
}
