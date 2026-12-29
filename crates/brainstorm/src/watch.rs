//! Snapshots for the watchers. The daemon loop decides what to send and leaves it in a
//! one-line mailbox; a thread per watcher writes it, so a slow one only loses old lines.
use crate::controller::{AudioBackend, Controller};
use brainstorm_protocol::Snapshot;
use std::io::{ErrorKind, Read, Write};
use std::net::Shutdown;
use std::os::unix::net::UnixStream;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::Duration;

/// At most 30 snapshots per second.
const INTERVAL: Duration = Duration::from_millis(34);
/// A watcher that accepts nothing for this long is dropped.
const WRITE_TIMEOUT: Duration = Duration::from_secs(2);
/// Levels below this are sent as silence.
const QUIET: f32 = -70.0;
/// Smallest level change worth sending, in dB.
const STEP: f32 = 1.0;
const SILENCE: f32 = -120.0;

#[derive(Default)]
struct Mailbox {
    state: Mutex<State>,
    filled: Condvar,
}

#[derive(Default)]
struct State {
    line: Option<String>,
    closed: bool,
}

impl Mailbox {
    fn lock(&self) -> MutexGuard<'_, State> {
        // The state is valid after any partial update.
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn close(&self) {
        self.lock().closed = true;
        self.filled.notify_all();
    }

    /// Waits for the next line; None once closed.
    fn take(&self) -> Option<String> {
        let mut state = self
            .filled
            .wait_while(self.lock(), |s| !s.closed && s.line.is_none())
            .unwrap_or_else(PoisonError::into_inner);
        if state.closed {
            None
        } else {
            state.line.take()
        }
    }
}

/// The daemon loop's end of a watcher; dropping it closes the connection.
pub struct Subscriber(Arc<Mailbox>);

impl Subscriber {
    /// Never blocks on the watcher: an unsent line is replaced.
    pub fn send(&self, line: String) {
        self.0.lock().line = Some(line);
        self.0.filled.notify_all();
    }

    fn closed(&self) -> bool {
        self.0.lock().closed
    }
}

impl Drop for Subscriber {
    fn drop(&mut self) {
        self.0.close();
    }
}

/// Serves a watcher on the current thread until either side gives up.
pub fn stream(mut connection: UnixStream, subscribe: impl FnOnce(Subscriber)) {
    let mailbox = Arc::new(Mailbox::default());
    let configured = connection
        .set_read_timeout(None)
        .and_then(|()| connection.set_write_timeout(Some(WRITE_TIMEOUT)))
        .and_then(|()| connection.try_clone());
    let Ok(mut incoming) = configured else {
        return;
    };
    // With nothing to write, only reading tells that the watcher left. It is not
    // expected to send anything, so any result ends the connection.
    let reader_mailbox = mailbox.clone();
    let reader = thread::spawn(move || {
        while matches!(incoming.read(&mut [0]), Err(e) if e.kind() == ErrorKind::Interrupted) {}
        reader_mailbox.close();
    });
    subscribe(Subscriber(mailbox.clone()));
    while let Some(line) = mailbox.take() {
        if connection.write_all(line.as_bytes()).is_err() {
            break;
        }
    }
    mailbox.close();
    // Also unblocks the reader.
    let _ = connection.shutdown(Shutdown::Both);
    let _ = reader.join();
}

struct Watcher {
    subscriber: Subscriber,
    sent: Snapshot,
    /// Earliest time of the next snapshot.
    not_before: Duration,
}

impl Watcher {
    fn send(&mut self, snapshot: Snapshot, now: Duration) {
        if let Ok(mut line) = serde_json::to_string(&snapshot) {
            line.push('\n');
            self.subscriber.send(line);
        }
        self.sent = snapshot;
        self.not_before = now + INTERVAL;
    }
}

/// Lives on the daemon loop. Times are relative to any fixed origin.
#[derive(Default)]
pub struct Publisher {
    watchers: Vec<Watcher>,
    /// Something happened that has not been looked at yet.
    pending: bool,
    next: Duration,
}

impl Publisher {
    /// Sends the current state to the new watcher at once.
    pub fn add<A: AudioBackend, W: Write>(
        &mut self,
        subscriber: Subscriber,
        controller: &mut Controller<A, W>,
        now: Duration,
    ) {
        // With nobody watching, the window has been open for an arbitrary time.
        if self.watchers.is_empty() {
            controller.reset_peaks();
        }
        let snapshot = quieten(controller.snapshot());
        let mut watcher = Watcher {
            subscriber,
            sent: snapshot.clone(),
            not_before: now,
        };
        watcher.send(snapshot, now);
        self.watchers.push(watcher);
    }

    pub fn changed(&mut self) {
        self.pending = true;
    }

    /// How long until there is something to look at.
    pub fn due(&self, now: Duration) -> Option<Duration> {
        (self.pending && !self.watchers.is_empty()).then(|| self.next.saturating_sub(now))
    }

    pub fn publish<A: AudioBackend, W: Write>(
        &mut self,
        controller: &mut Controller<A, W>,
        now: Duration,
    ) {
        self.watchers.retain(|w| !w.subscriber.closed());
        if !self.pending || self.watchers.is_empty() || now < self.next {
            return;
        }
        let snapshot = quieten(controller.snapshot());
        // When the first of those that cannot be sent to yet will be able to.
        let mut held: Option<Duration> = None;
        for watcher in &mut self.watchers {
            if now < watcher.not_before {
                held = Some(held.map_or(watcher.not_before, |t| t.min(watcher.not_before)));
            } else if differs(&watcher.sent, &snapshot) {
                watcher.send(snapshot.clone(), now);
            }
        }
        self.pending = held.is_some();
        self.next = held.unwrap_or(now + INTERVAL);
        // Someone still has to see this window.
        if held.is_none() {
            controller.reset_peaks();
        }
    }
}

fn quieten(mut snapshot: Snapshot) -> Snapshot {
    for p in &mut snapshot.participants {
        if p.level < QUIET {
            p.level = SILENCE;
        }
    }
    snapshot
}

/// Whether `new` is worth sending to who has `old`.
fn differs(old: &Snapshot, new: &Snapshot) -> bool {
    let moved = old
        .participants
        .iter()
        .zip(&new.participants)
        .any(|(a, b)| (a.level.max(QUIET) - b.level.max(QUIET)).abs() >= STEP);
    let without_levels = |s: &Snapshot| {
        let mut s = s.clone();
        s.participants.iter_mut().for_each(|p| p.level = SILENCE);
        s
    };
    moved || without_levels(old) != without_levels(new)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cli::Request;
    use crate::controller::tests::{FakeAudio, fake_controller};
    use brainstorm_audio::{AudioEvent, Direction};
    use brainstorm_core::{AiId, Source, TurnCommand};
    use brainstorm_protocol::{Turn, VoiceLink};
    use std::time::Instant;

    struct Room {
        controller: Controller<FakeAudio, Vec<u8>>,
        publisher: Publisher,
        mailbox: Arc<Mailbox>,
        now: Duration,
    }

    fn ms(n: u64) -> Duration {
        Duration::from_millis(n)
    }

    fn ai(id: &str) -> AiId {
        AiId(id.into())
    }

    fn read(mailbox: &Mailbox) -> Option<Snapshot> {
        let line = mailbox.lock().line.take()?;
        Some(serde_json::from_str(&line).unwrap())
    }

    impl Room {
        fn new() -> Self {
            let mut controller = fake_controller();
            controller.event(AudioEvent::Ready, ms(0)).unwrap();
            let mut publisher = Publisher::default();
            let mailbox = Arc::new(Mailbox::default());
            publisher.add(Subscriber(mailbox.clone()), &mut controller, ms(0));
            Self {
                controller,
                publisher,
                mailbox,
                now: ms(0),
            }
        }

        fn event(&mut self, event: AudioEvent) {
            self.controller.event(event, self.now).unwrap();
            self.publisher.changed();
        }

        fn level(&mut self, id: &str, dbfs: f32) {
            self.event(AudioEvent::Level {
                source: Source::Ai(ai(id)),
                dbfs,
            });
        }

        fn command(&mut self, command: TurnCommand) {
            let request = Request::Command(command);
            self.controller.request(request).unwrap().unwrap();
            self.publisher.changed();
        }

        /// Advances the clock, publishes and returns what reached the watcher.
        fn after(&mut self, millis: u64) -> Option<Snapshot> {
            self.now += ms(millis);
            self.publisher.publish(&mut self.controller, self.now);
            read(&self.mailbox)
        }
    }

    #[test]
    fn first_snapshot_at_once() {
        let room = Room::new();
        let first = read(&room.mailbox).unwrap();
        assert!(first.ready);
        assert_eq!(first.turn, Turn::User { target: None });
        let ids: Vec<&str> = first.participants.iter().map(|p| p.id.as_str()).collect();
        assert_eq!(ids, ["user", "claude", "gpt"]);
        assert!(first.links.is_empty());
        let user = &first.participants[0];
        assert!(user.audible && user.output_captured && user.mic_captured);
        assert!(!first.participants[1].output_captured);
        assert_eq!(first.participants[1].level, SILENCE);
    }

    #[test]
    fn links_and_captured_streams() {
        let mut room = Room::new();
        room.event(AudioEvent::StreamCaptured {
            ai: ai("gpt"),
            direction: Direction::Microphone,
            node_id: 7,
        });
        room.command(TurnCommand::GiveTurn(ai("gpt")));
        let snapshot = room.after(40).unwrap();
        let gpt = &snapshot.participants[2];
        assert!(gpt.mic_captured && !gpt.output_captured);
        let link = VoiceLink {
            from: "user".into(),
            to: "gpt".into(),
        };
        assert_eq!(snapshot.links, [link]);
    }

    #[test]
    fn throttled_with_the_peak_of_the_window() {
        let mut room = Room::new();
        read(&room.mailbox);
        room.level("claude", -30.0);
        assert_eq!(room.after(10), None, "too soon after the first one");
        assert_eq!(room.publisher.due(room.now), Some(ms(24)));
        room.level("claude", -12.0);
        room.level("claude", -40.0);
        let snapshot = room.after(24).unwrap();
        assert_eq!(snapshot.participants[1].level, -12.0);
        assert!(snapshot.participants[1].speaking);
        // The next window starts afresh.
        room.level("claude", -40.0);
        assert_eq!(room.after(34).unwrap().participants[1].level, -40.0);

        let mut sent = 0;
        for i in 0..200 {
            room.level("claude", if i % 2 == 0 { -10.0 } else { -40.0 });
            room.level("gpt", -50.0 + (i % 40) as f32);
            sent += usize::from(room.after(5).is_some());
        }
        assert!((20..=30).contains(&sent), "{sent} snapshots in one second");
    }

    #[test]
    fn nothing_while_nothing_changes() {
        let mut room = Room::new();
        read(&room.mailbox);
        for i in 0..100 {
            room.level("claude", -120.0);
            room.level("gpt", -100.0 + (i % 29) as f32);
            assert_eq!(room.after(10), None);
        }
        room.level("gpt", -30.0);
        assert!(room.after(40).is_some());
        for i in 0..100 {
            room.level("gpt", -30.0 + 0.4 * (i % 3) as f32);
            assert_eq!(room.after(40), None, "less than 1 dB");
        }
        // Silence after a steady level is a change.
        room.level("gpt", -90.0);
        assert_eq!(room.after(40).unwrap().participants[2].level, SILENCE);
        // Without new blocks the level stays where it was.
        room.publisher.changed();
        assert_eq!(room.after(1000), None);
        assert_eq!(room.publisher.due(room.now), None);
    }

    #[test]
    fn held_back_ai_is_not_audible() {
        let mut room = Room::new();
        room.command(TurnCommand::All);
        let all = room.after(40).unwrap();
        assert!(all.participants.iter().all(|p| p.audible));
        room.level("gpt", -10.0);
        let led = room.after(40).unwrap();
        assert_eq!(
            led.turn,
            Turn::All {
                leader: Some("gpt".into())
            }
        );
        let audible: Vec<bool> = led.participants.iter().map(|p| p.audible).collect();
        assert_eq!(audible, [true, false, true]);
        assert!(led.links.iter().all(|l| l.from == "user"));
    }

    #[test]
    fn stalled_watcher_blocks_nothing_and_is_dropped() {
        let (ours, theirs) = UnixStream::pair().unwrap();
        let (sender, receiver) = std::sync::mpsc::channel();
        let writer = thread::spawn(move || stream(ours, |s| sender.send(s).unwrap()));
        let subscriber = receiver.recv().unwrap();
        // Larger than the socket buffer, and never read.
        let started = Instant::now();
        for _ in 0..50 {
            subscriber.send("x".repeat(1 << 20));
        }
        assert!(started.elapsed() < WRITE_TIMEOUT);
        writer.join().unwrap();
        assert!(subscriber.closed());
        drop(theirs);
    }

    #[test]
    fn disconnected_watcher_is_forgotten() {
        let mut room = Room::new();
        let (ours, theirs) = UnixStream::pair().unwrap();
        let (sender, receiver) = std::sync::mpsc::channel();
        let writer = thread::spawn(move || stream(ours, |s| sender.send(s).unwrap()));
        let subscriber = receiver.recv().unwrap();
        room.publisher
            .add(subscriber, &mut room.controller, room.now);
        assert_eq!(room.publisher.watchers.len(), 2);
        // Nothing is being written: the departure is noticed anyway.
        drop(theirs);
        writer.join().unwrap();
        room.after(40);
        assert_eq!(room.publisher.watchers.len(), 1);
    }
}
