//! Logic of the daemon loop: events and requests become plans. No real I/O,
//! so it can be tested with fake audio.
use crate::cli::Request;
use anyhow::Result;
use brainstorm_audio::{AudioEvent, Direction};
use brainstorm_core::{
    AiId, Language, Link, Profile, RoutingPlan, Source, SpeechDetector, Target, TurnCommand,
    TurnError, TurnMachine, TurnState,
};
use brainstorm_protocol::{Participant, Snapshot, Turn, VoiceLink};
use std::collections::{BTreeMap, BTreeSet};
use std::io::Write;
use std::time::Duration;

const SILENCE: f32 = -120.0;
/// The user takes the floor from the AIs, so a cough or a burst of echo must not count.
const USER_ATTACK: Duration = Duration::from_millis(200);
/// Longer than any briefing.
const BRIEFING: Duration = Duration::from_secs(11);

/// Level of a source for the snapshots.
#[derive(Clone, Copy)]
struct Level {
    last: f32,
    /// Peak of the current window; None if no block arrived in it.
    peak: Option<f32>,
}

/// The part of the audio the controller uses.
pub trait AudioBackend {
    fn set_plan(&mut self, plan: RoutingPlan) -> Result<()>;
    /// Tells an AI what kind of conversation it is in.
    fn brief(&mut self, ai: AiId) -> Result<()>;
    /// Language of the announcements the AIs hear.
    fn set_language(&mut self, language: Language) -> Result<()>;
}

pub struct Controller<A, W> {
    pub audio: A,
    output: W,
    machine: TurnMachine,
    detectors: BTreeMap<Source, SpeechDetector>,
    /// AIs in rotation order, with their display names.
    ais: Vec<(AiId, String)>,
    levels: BTreeMap<Source, Level>,
    /// Last plan handed to the audio; None before the first one.
    applied: Option<RoutingPlan>,
    ready: bool,
    /// Whether echo cancellation is up; informational only.
    pub echo_cancel_active: bool,
    captured: BTreeSet<(AiId, &'static str, u32)>,
    /// Microphone streams whose AI already knows about the conversation, and since when.
    /// A new stream is a new voice session, which knows nothing.
    briefed: BTreeMap<u32, Duration>,
    /// Nobody has chosen a mode yet: the conversation starts by itself.
    untouched: bool,
    now: Duration,
}

impl<A: AudioBackend, W: Write> Controller<A, W> {
    pub fn new(
        audio: A,
        output: W,
        profiles: &[Profile],
        threshold: f32,
        hangover: Duration,
    ) -> Self {
        let ais: Vec<AiId> = profiles.iter().map(|p| p.id.clone()).collect();
        let detectors = ais
            .iter()
            .cloned()
            .map(Source::Ai)
            .chain([Source::User])
            .map(|s| {
                let attack = match s {
                    Source::User => USER_ATTACK,
                    Source::Ai(_) => Duration::ZERO,
                };
                let detector = SpeechDetector::new(threshold, hangover).with_attack(attack);
                (s, detector)
            })
            .collect();
        Self {
            audio,
            output,
            machine: TurnMachine::new(ais),
            detectors,
            ais: profiles
                .iter()
                .map(|p| (p.id.clone(), p.name.clone()))
                .collect(),
            levels: BTreeMap::new(),
            applied: None,
            ready: false,
            echo_cancel_active: false,
            captured: BTreeSet::new(),
            briefed: BTreeMap::new(),
            untouched: true,
            now: Duration::ZERO,
        }
    }

    pub fn ready(&self) -> bool {
        self.ready
    }

    fn announce(&mut self, text: &str) {
        // A closed output (broken pipe) must not bring the daemon down.
        let _ = writeln!(self.output, "{text}").and_then(|()| self.output.flush());
    }

    /// An error here is fatal: the daemon must shut down.
    pub fn event(&mut self, event: AudioEvent, now: Duration) -> Result<()> {
        self.now = now;
        match event {
            AudioEvent::Ready => {
                self.ready = true;
                self.announce("ready");
                let state = describe_state(self.machine.state());
                self.announce(&format!("state: {state}"));
                self.apply()?;
            }
            AudioEvent::Level { source, dbfs } => {
                let level = self.levels.entry(source.clone()).or_insert(Level {
                    last: SILENCE,
                    peak: None,
                });
                level.last = dbfs;
                level.peak = Some(level.peak.map_or(dbfs, |p| p.max(dbfs)));
                let Some(detector) = self.detectors.get_mut(&source) else {
                    return Ok(());
                };
                let lull = detector.lull();
                let changed = detector.level(dbfs, now);
                let deeper = detector.lull();
                if changed.is_some() || deeper != lull {
                    let before = self.machine.state().clone();
                    if let Some(speaking) = changed {
                        self.machine.speech(&source, speaking);
                    }
                    self.machine.lull(&source, deeper);
                    self.announce_state(&before);
                    self.apply()?;
                }
            }
            AudioEvent::StreamCaptured {
                ai,
                direction,
                node_id,
            } => {
                let text = describe_stream(&ai, direction_name(direction), node_id);
                self.announce(&format!("stream captured: {text}"));
                self.captured
                    .insert((ai, direction_name(direction), node_id));
                self.start_by_itself()?;
                self.brief()?;
            }
            AudioEvent::StreamGone {
                ai,
                direction,
                node_id,
            } => {
                let text = describe_stream(&ai, direction_name(direction), node_id);
                self.announce(&format!("stream gone: {text}"));
                self.captured
                    .remove(&(ai, direction_name(direction), node_id));
                self.briefed.remove(&node_id);
            }
            AudioEvent::Error(e) => anyhow::bail!("audio error: {e}"),
        }
        Ok(())
    }

    /// State of the room, with the peak levels of the current window.
    pub fn snapshot(&self) -> Snapshot {
        // Before the first plan is applied, what is going to be.
        let planned;
        let plan = match &self.applied {
            Some(plan) => plan,
            None => {
                planned = self.machine.plan();
                &planned
            }
        };
        let participant = |source: Source, name: &str| {
            let ai = match &source {
                Source::User => None,
                Source::Ai(ai) => Some(ai),
            };
            let captured = |direction| {
                ai.is_none_or(|ai| {
                    self.captured
                        .iter()
                        .any(|(a, d, _)| a == ai && *d == direction_name(direction))
                })
            };
            Participant {
                id: source_name(&source),
                name: name.into(),
                level: self
                    .levels
                    .get(&source)
                    .map_or(SILENCE, |l| l.peak.unwrap_or(l.last)),
                speaking: self.detectors.get(&source).is_some_and(|d| d.speaking()),
                output_captured: captured(Direction::Output),
                mic_captured: captured(Direction::Microphone),
                audible: ai.is_none_or(|ai| {
                    plan.contains(&Link {
                        from: Source::Ai(ai.clone()),
                        to: Target::Speakers,
                    })
                }),
            }
        };
        let id = |ai: &AiId| ai.0.clone();
        let turn = match self.machine.state() {
            TurnState::User { target } => Turn::User {
                target: target.as_ref().map(id),
            },
            TurnState::All { leader } => Turn::All {
                leader: leader.as_ref().map(id),
            },
            TurnState::Conversation { floor, started } => Turn::Conversation {
                floor: floor.as_ref().map(id),
                started: *started,
            },
        };
        let ais = self
            .ais
            .iter()
            .map(|(ai, name)| participant(Source::Ai(ai.clone()), name));
        let links = self.applied.iter().flatten();
        Snapshot {
            ready: self.ready,
            echo_cancel: self.echo_cancel_active,
            turn,
            participants: std::iter::once(participant(Source::User, "You"))
                .chain(ais)
                .collect(),
            links: links
                .filter_map(|link| match &link.to {
                    Target::Mic(ai) => Some(VoiceLink {
                        from: source_name(&link.from),
                        to: id(ai),
                    }),
                    Target::Speakers => None,
                })
                .collect(),
        }
    }

    /// Starts a new window for the peak levels.
    pub fn reset_peaks(&mut self) {
        for level in self.levels.values_mut() {
            level.peak = None;
        }
    }

    /// The inner value is the reply to the client; an outer error is fatal.
    pub fn request(&mut self, request: Request) -> Result<Result<String, String>> {
        let command = match request {
            Request::Status => return Ok(Ok(self.status())),
            Request::Language(language) => {
                self.audio.set_language(language)?;
                let name = match language {
                    Language::English => "English",
                    Language::Portuguese => "Portuguese",
                };
                return Ok(Ok(format!("announcements in {name}")));
            }
            Request::Command(c) => c,
        };
        let stop = command == TurnCommand::Stop;
        let before = self.machine.state().clone();
        if let Err(e) = self.machine.command(command) {
            return Ok(Err(describe_error(&e)));
        }
        self.untouched = false;
        self.announce_state(&before);
        self.apply()?;
        if stop {
            // Whoever was cut short hears it again next time.
            let now = self.now;
            self.briefed
                .retain(|_, since| now.saturating_sub(*since) >= BRIEFING);
        }
        self.brief()?;
        Ok(Ok(describe_state(self.machine.state())))
    }

    /// Hands-free: once every app is in voice mode there is nothing to press.
    fn start_by_itself(&mut self) -> Result<()> {
        let in_voice_mode = |ai: &AiId| {
            [Direction::Output, Direction::Microphone]
                .map(direction_name)
                .iter()
                .all(|d| self.captured.iter().any(|(a, e, _)| a == ai && e == d))
        };
        if !self.untouched || !self.ais.iter().all(|(ai, _)| in_voice_mode(ai)) {
            return Ok(());
        }
        self.untouched = false;
        let before = self.machine.state().clone();
        // Refused only when there are not two AIs to talk to each other.
        let _ = self.machine.command(TurnCommand::Conversation);
        self.announce_state(&before);
        self.apply()
    }

    /// In a conversation, briefs the AIs that have not been told about it.
    fn brief(&mut self) -> Result<()> {
        if !self.ready || !matches!(self.machine.state(), TurnState::Conversation { .. }) {
            return Ok(());
        }
        let mut new = BTreeSet::new();
        for (ai, direction, node) in &self.captured {
            if *direction == direction_name(Direction::Microphone)
                && !self.briefed.contains_key(node)
            {
                self.briefed.insert(*node, self.now);
                new.insert(ai.clone());
            }
        }
        for ai in new {
            self.audio.brief(ai)?;
        }
        Ok(())
    }

    fn announce_state(&mut self, before: &TurnState) {
        if self.machine.state() != before {
            let state = describe_state(self.machine.state());
            self.announce(&format!("state: {state}"));
        }
    }

    fn apply(&mut self) -> Result<()> {
        if !self.ready {
            return Ok(());
        }
        let plan = self.machine.plan();
        if self.applied.as_ref() != Some(&plan) {
            self.audio.set_plan(plan.clone())?;
            self.applied = Some(plan);
        }
        Ok(())
    }

    fn status(&self) -> String {
        let speaking = self
            .detectors
            .iter()
            .filter(|(_, d)| d.speaking())
            .map(|(s, _)| source_name(s));
        let links = self.applied.iter().flatten().map(describe_link);
        let captured = self
            .captured
            .iter()
            .map(|(ai, direction, id)| describe_stream(ai, direction, *id));
        let mut text = format!(
            "state: {}\nlinks: {}\nspeaking: {}\ncaptured streams: {}",
            describe_state(self.machine.state()),
            join_or_none(links),
            join_or_none(speaking),
            join_or_none(captured),
        );
        text.push_str(if self.echo_cancel_active {
            "\necho cancellation: on"
        } else {
            "\necho cancellation: off"
        });
        if !self.ready {
            text.push_str("\naudio: waiting for PipeWire");
        }
        text
    }
}

fn join_or_none(items: impl Iterator<Item = String>) -> String {
    let items: Vec<String> = items.collect();
    if items.is_empty() {
        "none".into()
    } else {
        items.join(", ")
    }
}

fn source_name(source: &Source) -> String {
    match source {
        Source::User => "user".into(),
        Source::Ai(ai) => ai.0.clone(),
    }
}

fn describe_link(link: &Link) -> String {
    let to = match &link.to {
        Target::Mic(ai) => format!("mic-{}", ai.0),
        Target::Speakers => "speakers".into(),
    };
    format!("{}→{to}", source_name(&link.from))
}

fn direction_name(direction: Direction) -> &'static str {
    match direction {
        Direction::Output => "output",
        Direction::Microphone => "microphone",
    }
}

fn describe_stream(ai: &AiId, direction: &str, node_id: u32) -> String {
    format!("{} {direction} (node {node_id})", ai.0)
}

fn describe_state(state: &TurnState) -> String {
    match state {
        TurnState::User { target: Some(ai) } => format!("you are talking to {}", ai.0),
        TurnState::User { target: None } => "you have no target".into(),
        TurnState::All { leader: Some(ai) } => format!("all, leader {}", ai.0),
        TurnState::All { leader: None } => "all, no leader".into(),
        TurnState::Conversation { started: false, .. } => {
            "conversation, waiting for you to start".into()
        }
        TurnState::Conversation {
            floor: Some(ai), ..
        } => {
            format!("conversation, floor: {}", ai.0)
        }
        TurnState::Conversation { floor: None, .. } => "conversation, floor: open".into(),
    }
}

fn describe_error(error: &TurnError) -> String {
    match error {
        TurnError::UnknownAi(ai) => format!("unknown AI: {}", ai.0),
        TurnError::ConversationNeedsTwoAis => "a conversation needs two AIs".into(),
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use crate::cli::{DEFAULT_HANGOVER, DEFAULT_THRESHOLD, profiles};
    use std::sync::{Arc, Mutex};

    /// Stores the plans and briefings received; clones share the record.
    #[derive(Clone, Default)]
    pub struct FakeAudio(pub Arc<Mutex<Vec<RoutingPlan>>>, Arc<Mutex<Vec<AiId>>>);

    impl AudioBackend for FakeAudio {
        fn set_plan(&mut self, plan: RoutingPlan) -> Result<()> {
            self.0.lock().unwrap().push(plan);
            Ok(())
        }

        fn brief(&mut self, ai: AiId) -> Result<()> {
            self.1.lock().unwrap().push(ai);
            Ok(())
        }

        fn set_language(&mut self, _: Language) -> Result<()> {
            Ok(())
        }
    }

    pub fn fake_controller() -> Controller<FakeAudio, Vec<u8>> {
        Controller::new(
            FakeAudio::default(),
            Vec::new(),
            &profiles(),
            DEFAULT_THRESHOLD,
            DEFAULT_HANGOVER,
        )
    }

    fn ai(id: &str) -> AiId {
        AiId(id.into())
    }

    fn level(id: &str, dbfs: f32) -> AudioEvent {
        AudioEvent::Level {
            source: Source::Ai(ai(id)),
            dbfs,
        }
    }

    fn ms(n: u64) -> Duration {
        Duration::from_millis(n)
    }

    fn plans(c: &Controller<FakeAudio, Vec<u8>>) -> Vec<RoutingPlan> {
        c.audio.0.lock().unwrap().clone()
    }

    fn command(c: &mut Controller<FakeAudio, Vec<u8>>, command: TurnCommand) -> String {
        c.request(Request::Command(command)).unwrap().unwrap()
    }

    #[test]
    fn does_not_apply_before_ready_and_does_not_repeat_plan() {
        let mut c = fake_controller();
        command(&mut c, TurnCommand::GiveTurn(ai("claude")));
        assert!(plans(&c).is_empty());
        c.event(AudioEvent::Ready, ms(0)).unwrap();
        assert_eq!(plans(&c).len(), 1);
        command(&mut c, TurnCommand::GiveTurn(ai("claude")));
        c.event(level("claude", -120.0), ms(10)).unwrap();
        assert_eq!(plans(&c).len(), 1);
        assert!(plans(&c)[0].contains(&Link {
            from: Source::User,
            to: Target::Mic(ai("claude")),
        }));
    }

    #[test]
    fn initial_state_without_target_links_no_microphone() {
        let mut c = fake_controller();
        c.event(AudioEvent::Ready, ms(0)).unwrap();
        let plan = &plans(&c)[0];
        assert!(plan.iter().all(|k| k.to == Target::Speakers));
        assert_eq!(plan.len(), 2);
    }

    fn user(dbfs: f32) -> AudioEvent {
        AudioEvent::Level {
            source: Source::User,
            dbfs,
        }
    }

    fn stream(id: &str, direction: Direction, node_id: u32) -> AudioEvent {
        AudioEvent::StreamCaptured {
            ai: ai(id),
            direction,
            node_id,
        }
    }

    /// Both apps turn on voice mode.
    fn voice_mode(c: &mut Controller<FakeAudio, Vec<u8>>) {
        for (id, node) in [("claude", 10), ("gpt", 20)] {
            c.event(stream(id, Direction::Microphone, node), ms(1))
                .unwrap();
            c.event(stream(id, Direction::Output, node + 1), ms(1))
                .unwrap();
        }
    }

    fn briefed(c: &Controller<FakeAudio, Vec<u8>>) -> Vec<String> {
        let ais = c.audio.1.lock().unwrap();
        ais.iter().map(|ai| ai.0.clone()).collect()
    }

    #[test]
    fn a_whole_conversation_without_touching_anything() {
        let mut c = fake_controller();
        c.event(AudioEvent::Ready, ms(0)).unwrap();
        voice_mode(&mut c);
        assert_eq!(briefed(&c), ["claude", "gpt"]);
        assert!(c.status().contains("waiting for you to start"));

        // A cough is not the user speaking; a sentence is.
        c.event(user(-10.0), ms(10)).unwrap();
        c.event(user(-120.0), ms(1100)).unwrap();
        assert!(c.status().contains("waiting for you to start"));
        for t in (2000..2500).step_by(10) {
            c.event(user(-10.0), ms(t)).unwrap();
        }
        c.event(user(-120.0), ms(4000)).unwrap();
        c.event(level("claude", -10.0), ms(4100)).unwrap();
        assert!(c.status().contains("floor: claude"), "{}", c.status());
        let heard = |c: &Controller<_, _>, from: &str, to: &str| {
            plans(c).last().unwrap().contains(&Link {
                from: Source::Ai(ai(from)),
                to: Target::Mic(ai(to)),
            })
        };
        assert!(heard(&c, "claude", "gpt"));
        c.event(level("claude", -120.0), ms(6000)).unwrap();
        c.event(level("gpt", -10.0), ms(7000)).unwrap();
        assert!(heard(&c, "gpt", "claude") && !heard(&c, "claude", "gpt"));
    }

    #[test]
    fn a_choice_of_the_user_is_never_overridden() {
        let mut c = fake_controller();
        c.event(AudioEvent::Ready, ms(0)).unwrap();
        command(&mut c, TurnCommand::GiveTurn(ai("claude")));
        voice_mode(&mut c);
        assert!(c.status().contains("you are talking to claude"));
        assert!(briefed(&c).is_empty());
    }

    #[test]
    fn a_briefing_is_not_repeated_unless_cut_short_or_in_a_new_session() {
        let conversation = || TurnCommand::Conversation;
        let mut c = fake_controller();
        c.event(AudioEvent::Ready, ms(0)).unwrap();
        voice_mode(&mut c);
        command(&mut c, TurnCommand::Stop);
        command(&mut c, conversation());
        assert_eq!(briefed(&c).len(), 4);
        c.event(user(-120.0), ms(60_000)).unwrap();
        command(&mut c, TurnCommand::Stop);
        command(&mut c, conversation());
        assert_eq!(briefed(&c).len(), 4);
        c.event(stream("gpt", Direction::Microphone, 30), ms(60_001))
            .unwrap();
        assert_eq!(briefed(&c).len(), 5);
    }

    #[test]
    fn captured_streams_show_in_status() {
        let mut c = fake_controller();
        let stream = |captured: bool| {
            let (ai, direction, node_id) = (ai("gpt"), Direction::Microphone, 42);
            if captured {
                AudioEvent::StreamCaptured {
                    ai,
                    direction,
                    node_id,
                }
            } else {
                AudioEvent::StreamGone {
                    ai,
                    direction,
                    node_id,
                }
            }
        };
        c.event(stream(true), ms(0)).unwrap();
        assert!(c.status().contains("gpt microphone (node 42)"));
        c.event(stream(false), ms(1)).unwrap();
        assert!(c.status().contains("captured streams: none"));
    }

    #[test]
    fn audio_error_is_fatal() {
        let mut c = fake_controller();
        assert!(c.event(AudioEvent::Error("dropped".into()), ms(0)).is_err());
    }
}
