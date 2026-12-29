use std::collections::BTreeSet;

use crate::{AiId, Link, Lull, RoutingPlan, Source, Target};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TurnCommand {
    GiveTurn(AiId),
    All,
    Conversation,
    Stop,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TurnState {
    /// The user talks to the target; None = no microphone linked (state after Stop).
    User { target: Option<AiId> },
    /// leader = AI let through to the speakers; None = nobody has spoken yet.
    All { leader: Option<AiId> },
    /// Everyone hears everyone and the floor moves by itself, until the user steps in.
    Conversation {
        /// The AI being heard; None = open to whoever speaks first.
        floor: Option<AiId>,
        /// False until the user speaks for the first time.
        started: bool,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TurnError {
    UnknownAi(AiId),
    ConversationNeedsTwoAis,
}

pub struct TurnMachine {
    ais: Vec<AiId>,
    state: TurnState,
    /// AIs with speech in progress, according to the changes filtered by the SpeechDetector.
    speaking: BTreeSet<AiId>,
    user_speaking: bool,
    /// The silence the floor holder is in, if any.
    silence: Option<Silence>,
}

struct Silence {
    /// AIs that were already speaking when it began: false starts, which have to wait for
    /// the holder to be done.
    babbling: BTreeSet<AiId>,
    /// Long enough for whoever starts answering to take the floor.
    open: bool,
}

impl TurnMachine {
    /// The order of `ais` is the order of preference when several speak at once.
    pub fn new(ais: Vec<AiId>) -> Self {
        Self {
            ais,
            state: TurnState::User { target: None },
            speaking: BTreeSet::new(),
            user_speaking: false,
            silence: None,
        }
    }

    pub fn command(&mut self, c: TurnCommand) -> Result<(), TurnError> {
        match c {
            TurnCommand::GiveTurn(id) => {
                if !self.ais.contains(&id) {
                    return Err(TurnError::UnknownAi(id));
                }
                self.state = TurnState::User { target: Some(id) };
            }
            TurnCommand::All => {
                if !matches!(self.state, TurnState::All { .. }) {
                    let leader = self.first_speaking();
                    self.state = TurnState::All { leader };
                }
            }
            TurnCommand::Conversation => {
                if self.ais.len() < 2 {
                    return Err(TurnError::ConversationNeedsTwoAis);
                }
                // Asked again, it changes nothing: nobody is cut short.
                if !matches!(self.state, TurnState::Conversation { .. }) {
                    self.state = TurnState::Conversation {
                        floor: None,
                        started: self.user_speaking,
                    };
                }
            }
            TurnCommand::Stop => self.state = TurnState::User { target: None },
        }
        self.silence = None;
        Ok(())
    }

    /// Speech change already filtered by the SpeechDetector.
    pub fn speech(&mut self, source: &Source, speaking: bool) {
        match source {
            Source::User => self.user_speech(speaking),
            Source::Ai(x) if self.ais.contains(x) => self.ai_speech(x, speaking),
            Source::Ai(_) => {}
        }
    }

    /// How quiet `source` is while still speaking, as the SpeechDetector sees it. A floor
    /// holder that pauses leaves the floor to an AI that starts answering from then on,
    /// without waiting for the speech to be declared over.
    pub fn lull(&mut self, source: &Source, lull: Lull) {
        let (
            Source::Ai(x),
            TurnState::Conversation {
                floor,
                started: true,
            },
        ) = (source, &self.state)
        else {
            return;
        };
        if self.user_speaking || floor.as_ref() != Some(x) {
            return;
        }
        if lull == Lull::None {
            self.silence = None;
            return;
        }
        let babbling = || self.speaking.iter().filter(|y| *y != x).cloned().collect();
        let silence = self.silence.get_or_insert_with(|| Silence {
            babbling: babbling(),
            open: false,
        });
        if lull == Lull::Pause && !silence.open {
            silence.open = true;
            let answer = self
                .ais
                .iter()
                .find(|y| *y != x && self.speaking.contains(*y) && !silence.babbling.contains(*y))
                .cloned();
            if answer.is_some() {
                self.take_floor(answer);
            }
        }
    }

    fn take_floor(&mut self, floor: Option<AiId>) {
        self.silence = None;
        self.state = TurnState::Conversation {
            floor,
            started: true,
        };
    }

    fn user_speech(&mut self, speaking: bool) {
        self.user_speaking = speaking;
        if !matches!(self.state, TurnState::Conversation { .. }) {
            return;
        }
        // The user takes the floor from anyone. An AI that did not let itself be
        // interrupted, or that has already started to answer, has it afterwards.
        let floor = if speaking {
            None
        } else {
            self.first_speaking()
        };
        self.take_floor(floor);
    }

    fn ai_speech(&mut self, x: &AiId, speaking: bool) {
        let changed = if speaking {
            self.speaking.insert(x.clone())
        } else {
            self.speaking.remove(x)
        };
        if !changed {
            return;
        }
        // Once it stops, what it says next is a new start.
        if !speaking && let Some(silence) = &mut self.silence {
            silence.babbling.remove(x);
        }
        match &self.state {
            TurnState::All { leader } => {
                let leader = match leader {
                    None if speaking => Some(x.clone()),
                    Some(l) if l == x && !speaking => self.first_speaking(),
                    same => same.clone(),
                };
                self.state = TurnState::All { leader };
            }
            TurnState::Conversation {
                floor,
                started: true,
            } if !self.user_speaking => {
                match floor {
                    None if speaking => self.take_floor(Some(x.clone())),
                    // An AI may have started to answer during the final silence.
                    Some(f) if f == x && !speaking => self.take_floor(self.first_speaking()),
                    Some(f)
                        if f != x && speaking && self.silence.as_ref().is_some_and(|s| s.open) =>
                    {
                        self.take_floor(Some(x.clone()));
                    }
                    _ => {}
                }
            }
            _ => {}
        }
    }

    pub fn state(&self) -> &TurnState {
        &self.state
    }

    pub fn plan(&self) -> RoutingPlan {
        let mut plan = RoutingPlan::new();
        let mut link = |from: Source, to: Target| {
            plan.insert(Link { from, to });
        };
        let ai = |x: &AiId| Source::Ai(x.clone());
        let mic = |x: &AiId| Target::Mic(x.clone());
        // AIs let through to the speakers: one, or everyone but those in `held`.
        let mut only: Option<&AiId> = None;
        let mut held: Option<&BTreeSet<AiId>> = None;
        match &self.state {
            TurnState::User { target } => {
                if let Some(x) = target {
                    link(Source::User, mic(x));
                }
            }
            TurnState::All { leader } => {
                for y in &self.ais {
                    link(Source::User, mic(y));
                }
                only = leader.as_ref();
            }
            TurnState::Conversation { floor, .. } => {
                for y in &self.ais {
                    link(Source::User, mic(y));
                    if let Some(x) = floor
                        && x != y
                    {
                        link(ai(x), mic(y));
                    }
                }
                only = floor.as_ref();
                // Open in a pause: linked ahead, so an answer is heard from its first sound.
                if let Some(silence) = self.silence.as_ref().filter(|s| s.open) {
                    only = None;
                    held = Some(&silence.babbling);
                }
            }
        }
        for x in &self.ais {
            if only.is_none_or(|o| o == x) && !held.is_some_and(|h| h.contains(x)) {
                link(ai(x), Target::Speakers);
            }
        }
        plan
    }

    /// First AI in the rotation that is speaking now.
    fn first_speaking(&self) -> Option<AiId> {
        self.ais
            .iter()
            .find(|i| self.speaking.contains(*i))
            .cloned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn id(s: &str) -> AiId {
        AiId(s.to_string())
    }

    fn ai(s: &str) -> Source {
        Source::Ai(id(s))
    }

    fn machine(ns: &[&str]) -> TurnMachine {
        TurnMachine::new(ns.iter().map(|s| id(s)).collect())
    }

    fn user_to(s: &str) -> Link {
        Link {
            from: Source::User,
            to: Target::Mic(id(s)),
        }
    }

    fn spk(s: &str) -> Link {
        Link {
            from: ai(s),
            to: Target::Speakers,
        }
    }

    fn xy(from: &str, to: &str) -> Link {
        Link {
            from: ai(from),
            to: Target::Mic(id(to)),
        }
    }

    fn plan_of(links: Vec<Link>) -> RoutingPlan {
        links.into_iter().collect()
    }

    fn user_state(target: Option<&str>) -> TurnState {
        TurnState::User {
            target: target.map(id),
        }
    }

    fn conversation(floor: Option<&str>, started: bool) -> TurnState {
        TurnState::Conversation {
            floor: floor.map(id),
            started,
        }
    }

    #[test]
    fn user_with_target_links_only_target_mic_and_all_to_speakers() {
        let mut m = machine(&["claude", "gpt"]);
        m.command(TurnCommand::GiveTurn(id("claude"))).unwrap();
        assert_eq!(
            m.plan(),
            plan_of(vec![user_to("claude"), spk("claude"), spk("gpt")])
        );
    }

    #[test]
    fn user_with_target_among_three_ais() {
        let mut m = machine(&["claude", "gpt", "gemini"]);
        m.command(TurnCommand::GiveTurn(id("gpt"))).unwrap();
        assert_eq!(
            m.plan(),
            plan_of(vec![
                user_to("gpt"),
                spk("claude"),
                spk("gpt"),
                spk("gemini")
            ])
        );
    }

    #[test]
    fn user_without_target_links_no_mic() {
        let mut m = machine(&["claude", "gpt"]);
        assert_eq!(m.plan(), plan_of(vec![spk("claude"), spk("gpt")]));
        m.command(TurnCommand::GiveTurn(id("claude"))).unwrap();
        m.command(TurnCommand::Stop).unwrap();
        assert_eq!(m.state(), &user_state(None));
        assert_eq!(m.plan(), plan_of(vec![spk("claude"), spk("gpt")]));
    }

    #[test]
    fn unknown_give_turn_does_not_change_state() {
        let mut m = machine(&["claude", "gpt"]);
        m.command(TurnCommand::GiveTurn(id("claude"))).unwrap();
        let before = m.state().clone();
        assert_eq!(
            m.command(TurnCommand::GiveTurn(id("x"))),
            Err(TurnError::UnknownAi(id("x")))
        );
        assert_eq!(m.state(), &before);
    }

    #[test]
    fn all_without_leader_lets_every_ai_to_speakers() {
        let mut m = machine(&["claude", "gpt"]);
        m.command(TurnCommand::All).unwrap();
        assert_eq!(m.state(), &TurnState::All { leader: None });
        assert_eq!(
            m.plan(),
            plan_of(vec![
                user_to("claude"),
                user_to("gpt"),
                spk("claude"),
                spk("gpt")
            ])
        );
    }

    #[test]
    fn all_leader_is_first_to_speak() {
        let mut m = machine(&["claude", "gpt"]);
        m.command(TurnCommand::All).unwrap();
        m.speech(&ai("gpt"), true);
        assert_eq!(
            m.state(),
            &TurnState::All {
                leader: Some(id("gpt"))
            }
        );
        assert_eq!(
            m.plan(),
            plan_of(vec![user_to("claude"), user_to("gpt"), spk("gpt")])
        );
        m.speech(&ai("claude"), true);
        assert_eq!(
            m.state(),
            &TurnState::All {
                leader: Some(id("gpt"))
            }
        );
    }

    #[test]
    fn all_when_leader_stops_moves_to_first_in_rotation_still_speaking() {
        let mut m = machine(&["a", "b", "c"]);
        m.command(TurnCommand::All).unwrap();
        m.speech(&ai("c"), true);
        m.speech(&ai("a"), true);
        m.speech(&ai("b"), true);
        m.speech(&ai("c"), false);
        assert_eq!(
            m.state(),
            &TurnState::All {
                leader: Some(id("a"))
            }
        );
        m.speech(&ai("a"), false);
        assert_eq!(
            m.state(),
            &TurnState::All {
                leader: Some(id("b"))
            }
        );
        m.speech(&ai("b"), false);
        assert_eq!(m.state(), &TurnState::All { leader: None });
        assert_eq!(m.plan().len(), 6);
    }

    #[test]
    fn all_initial_leader_is_whoever_is_already_speaking() {
        let mut m = machine(&["claude", "gpt"]);
        m.speech(&ai("gpt"), true);
        m.command(TurnCommand::All).unwrap();
        assert_eq!(
            m.state(),
            &TurnState::All {
                leader: Some(id("gpt"))
            }
        );
    }

    /// A conversation of Claude and ChatGPT in which the user has just finished speaking.
    fn talking() -> TurnMachine {
        let mut m = machine(&["claude", "gpt"]);
        m.command(TurnCommand::Conversation).unwrap();
        m.speech(&Source::User, true);
        m.speech(&Source::User, false);
        m
    }

    fn reply(m: &mut TurnMachine, who: &str) {
        m.speech(&ai(who), true);
        m.speech(&ai(who), false);
    }

    #[test]
    fn conversation_waits_for_the_user_to_speak_first() {
        let mut m = machine(&["claude", "gpt"]);
        m.command(TurnCommand::Conversation).unwrap();
        // Answers to the briefing: audible, but nobody's turn.
        reply(&mut m, "claude");
        assert_eq!(m.state(), &conversation(None, false));
        assert_eq!(
            m.plan(),
            plan_of(vec![
                user_to("claude"),
                user_to("gpt"),
                spk("claude"),
                spk("gpt")
            ])
        );
        m.speech(&Source::User, true);
        assert_eq!(m.state(), &conversation(None, true));
    }

    #[test]
    fn conversation_first_to_answer_is_heard_by_everyone_and_the_other_is_held_back() {
        let mut m = talking();
        m.speech(&ai("gpt"), true);
        m.speech(&ai("claude"), true);
        assert_eq!(m.state(), &conversation(Some("gpt"), true));
        assert_eq!(
            m.plan(),
            plan_of(vec![
                user_to("claude"),
                user_to("gpt"),
                xy("gpt", "claude"),
                spk("gpt")
            ])
        );
        // Claude hears ChatGPT, gives up, and answers later.
        m.speech(&ai("claude"), false);
        assert_eq!(m.state(), &conversation(Some("gpt"), true));
        m.speech(&ai("gpt"), false);
        assert_eq!(m.state(), &conversation(None, true));
        m.speech(&ai("claude"), true);
        assert_eq!(m.state(), &conversation(Some("claude"), true));
        assert!(m.plan().contains(&xy("claude", "gpt")));
    }

    #[test]
    fn conversation_an_answer_begun_during_the_final_silence_takes_the_floor() {
        let mut m = talking();
        m.speech(&ai("claude"), true);
        m.speech(&ai("gpt"), true);
        m.speech(&ai("claude"), false);
        assert_eq!(m.state(), &conversation(Some("gpt"), true));
    }

    #[test]
    fn conversation_an_answer_started_in_a_pause_takes_the_floor_at_once() {
        let mut m = talking();
        m.speech(&ai("claude"), true);
        m.lull(&ai("claude"), Lull::Hush);
        assert!(!m.plan().contains(&spk("gpt")));
        m.lull(&ai("claude"), Lull::Pause);
        assert_eq!(m.state(), &conversation(Some("claude"), true));
        // Linked before it says anything, so nothing of the answer is lost.
        assert!(m.plan().contains(&spk("gpt")) && m.plan().contains(&spk("claude")));
        m.speech(&ai("gpt"), true);
        assert_eq!(m.state(), &conversation(Some("gpt"), true));
        assert!(!m.plan().contains(&spk("claude")));
        // Claude had only paused: it is held back now.
        m.lull(&ai("claude"), Lull::None);
        assert_eq!(m.state(), &conversation(Some("gpt"), true));
    }

    #[test]
    fn conversation_an_answer_started_as_the_silence_began_takes_the_floor_at_the_pause() {
        let mut m = talking();
        m.speech(&ai("claude"), true);
        m.lull(&ai("claude"), Lull::Hush);
        m.speech(&ai("gpt"), true);
        assert_eq!(m.state(), &conversation(Some("claude"), true));
        m.lull(&ai("claude"), Lull::Pause);
        assert_eq!(m.state(), &conversation(Some("gpt"), true));
    }

    #[test]
    fn conversation_a_false_start_does_not_get_the_floor_in_a_pause() {
        let mut m = talking();
        m.speech(&ai("claude"), true);
        m.speech(&ai("gpt"), true);
        m.lull(&ai("claude"), Lull::Hush);
        m.lull(&ai("claude"), Lull::Pause);
        assert_eq!(m.state(), &conversation(Some("claude"), true));
        assert!(!m.plan().contains(&spk("gpt")));
        // It gives up and starts again: that one counts.
        m.speech(&ai("gpt"), false);
        m.speech(&ai("gpt"), true);
        assert_eq!(m.state(), &conversation(Some("gpt"), true));
    }

    #[test]
    fn conversation_a_holder_that_resumes_keeps_the_floor() {
        let mut m = talking();
        m.speech(&ai("claude"), true);
        m.lull(&ai("claude"), Lull::Pause);
        m.lull(&ai("claude"), Lull::None);
        m.speech(&ai("gpt"), true);
        assert_eq!(m.state(), &conversation(Some("claude"), true));
    }

    #[test]
    fn conversation_goes_on_until_the_user_steps_in() {
        let mut m = talking();
        for _ in 0..50 {
            reply(&mut m, "claude");
            assert_eq!(m.state(), &conversation(None, true));
            m.speech(&ai("gpt"), true);
            assert_eq!(m.state(), &conversation(Some("gpt"), true));
            m.speech(&ai("gpt"), false);
        }
    }

    #[test]
    fn conversation_the_user_interrupts_and_the_floor_is_open() {
        let mut m = talking();
        m.speech(&ai("claude"), true);
        m.speech(&Source::User, true);
        assert_eq!(m.state(), &conversation(None, true));
        assert!(!m.plan().contains(&xy("claude", "gpt")));
        m.speech(&ai("claude"), false);
        m.speech(&Source::User, false);
        assert_eq!(m.state(), &conversation(None, true));
        m.speech(&ai("gpt"), true);
        assert_eq!(m.state(), &conversation(Some("gpt"), true));
    }

    #[test]
    fn conversation_an_ai_that_goes_on_through_a_noise_keeps_the_floor() {
        let mut m = talking();
        m.speech(&ai("claude"), true);
        m.speech(&Source::User, true);
        m.speech(&Source::User, false);
        assert_eq!(m.state(), &conversation(Some("claude"), true));
    }

    #[test]
    fn conversation_asked_again_changes_nothing() {
        let mut m = talking();
        m.speech(&ai("claude"), true);
        m.command(TurnCommand::Conversation).unwrap();
        assert_eq!(m.state(), &conversation(Some("claude"), true));
    }

    #[test]
    fn conversation_needs_two_ais() {
        let mut m = machine(&["claude"]);
        assert_eq!(
            m.command(TurnCommand::Conversation),
            Err(TurnError::ConversationNeedsTwoAis)
        );
        assert_eq!(m.state(), &user_state(None));
    }

    #[test]
    fn conversation_with_three_ais_lets_all_the_others_hear() {
        let mut m = machine(&["a", "b", "c"]);
        m.command(TurnCommand::Conversation).unwrap();
        m.speech(&Source::User, true);
        m.speech(&Source::User, false);
        m.speech(&ai("b"), true);
        let plan = m.plan();
        assert!(plan.contains(&xy("b", "a")) && plan.contains(&xy("b", "c")));
        assert!(plan.contains(&spk("b")) && !plan.contains(&spk("a")));
    }

    #[test]
    fn user_speech_does_not_change_other_modes() {
        let mut m = machine(&["claude", "gpt"]);
        m.command(TurnCommand::All).unwrap();
        let before = m.state().clone();
        m.speech(&Source::User, true);
        m.speech(&Source::User, false);
        assert_eq!(m.state(), &before);
    }

    #[test]
    fn never_x_to_mic_x_in_generated_sequences() {
        let sets: [&[&str]; 2] = [&["claude", "gpt"], &["claude", "gpt", "gemini"]];
        for ns in sets {
            let names: Vec<AiId> = ns.iter().map(|s| id(s)).collect();
            for seed in 1..=40u64 {
                let mut s = seed;
                let mut m = TurnMachine::new(names.clone());
                for _ in 0..2000 {
                    if draw(&mut s, 4) == 0 {
                        let c = match draw(&mut s, 8) {
                            0 => TurnCommand::All,
                            1 => TurnCommand::Stop,
                            2 | 3 => TurnCommand::Conversation,
                            4 | 5 => {
                                TurnCommand::GiveTurn(names[draw(&mut s, names.len())].clone())
                            }
                            _ => TurnCommand::GiveTurn(id("unknown")),
                        };
                        let before = m.state().clone();
                        if m.command(c).is_err() {
                            assert_eq!(m.state(), &before);
                        }
                    } else {
                        let k = draw(&mut s, names.len() + 1);
                        let source = if k == names.len() {
                            Source::User
                        } else {
                            Source::Ai(names[k].clone())
                        };
                        let speaking = draw(&mut s, 2) == 0;
                        m.speech(&source, speaking);
                        let lulls = [Lull::None, Lull::Hush, Lull::Pause];
                        m.lull(&source, lulls[draw(&mut s, lulls.len())]);
                    }
                    for link in m.plan() {
                        if let (Source::Ai(from), Target::Mic(to)) = (&link.from, &link.to) {
                            assert_ne!(from, to, "X→mic-X found: {link:?}");
                            assert!(matches!(m.state(), TurnState::Conversation { .. }));
                        }
                    }
                }
            }
        }
    }

    /// Draw from a simple LCG, no dependencies: returns a value in 0..n.
    fn draw(s: &mut u64, n: usize) -> usize {
        *s = s
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        ((*s >> 33) as usize) % n
    }
}
