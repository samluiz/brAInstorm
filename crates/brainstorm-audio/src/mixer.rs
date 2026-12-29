//! What one AI hears: every voice it is allowed to hear, one at a time, each announced by
//! a spoken cue when the speaker changes. Pure signal logic, so it can be tested alone.
//!
//! The cue takes time, so whoever speaks is delayed by it; the delay is won back by
//! speaking faster and shortening the pauses. Once the listener has answered, an unannounced
//! voice is a new message of the user's, so the user needs no cue then.
use crate::stretch;
use brainstorm_core::Source;
use std::collections::VecDeque;
use std::sync::Arc;

pub(crate) const RATE: u32 = 48_000;
/// Samples in a 10 ms block.
const BLOCK: usize = RATE as usize / 100;
/// All the durations below are in blocks.
const HOLD: u32 = 90;
/// The user must keep talking this long to take the floor: a cough or a burst of echo
/// must not cut an AI short.
const USER_ATTACK: u32 = 15;
const AI_ATTACK: u32 = 2;
/// The listener talking this long has answered what it heard.
const ANSWER_ATTACK: u32 = 10;
/// A gap this long starts the attack over.
const ATTACK_GAP: u32 = 10;
/// Speech kept from before the voice was let in.
const PREROLL: usize = 150;
/// Quiet kept before the first word.
const LEAD_IN: usize = 5;
/// Gathered before playing, against jitter: at least this, and one block more than is asked
/// for at a time.
const PREBUFFER: usize = 2;
/// With more than this waiting, the voice is behind: it is played faster and long pauses are
/// shortened, until no more than `CAUGHT_UP` is left.
const LAG: usize = 8;
const CAUGHT_UP: usize = 4;
const SPEED: f32 = 1.35;
/// The longest pause when on time, and when behind.
const PAUSE: u32 = 20;
const PAUSE_BEHIND: u32 = 12;
const MAX_WAITING: usize = 6_000;

struct Block {
    samples: Box<[f32]>,
    loud: bool,
    /// Our own announcement: survives the user cutting in.
    notice: bool,
    /// Someone's voice, which may be played faster; our own announcements may not.
    voice: bool,
}

struct Lane {
    source: Source,
    cue: Arc<[f32]>,
    open: bool,
    partial: Vec<f32>,
    recent: VecDeque<Block>,
    loud_run: u32,
    quiet_run: u32,
    talking: bool,
}

pub(crate) struct Mixer {
    threshold: f32,
    lanes: Vec<Lane>,
    /// The lane being passed on.
    holder: Option<usize>,
    /// Who the listener believes is speaking; None right after a briefing.
    last: Option<usize>,
    waiting: VecDeque<Block>,
    /// Taken from `waiting` to be cut, and ready to be heard.
    ahead: VecDeque<f32>,
    out: VecDeque<f32>,
    behind: bool,
    /// Samples to pass on as they are before the next cut.
    plain: usize,
    filling: bool,
    quiet_out: u32,
    /// The listener's own voice, and whether others can hear it.
    audible: bool,
    own: Vec<f32>,
    own_loud_run: u32,
    own_quiet_run: u32,
}

fn is_user(source: &Source) -> bool {
    *source == Source::User
}

fn blocks(samples: &[f32], notice: bool) -> impl Iterator<Item = Block> {
    samples.chunks(BLOCK).map(move |chunk| {
        let mut samples = chunk.to_vec();
        samples.resize(BLOCK, 0.0);
        Block {
            samples: samples.into(),
            loud: true,
            notice,
            voice: false,
        }
    })
}

impl Mixer {
    /// `sources` are the voices that may be heard, with the cue that announces each.
    pub fn new(threshold: f32, sources: Vec<(Source, Arc<[f32]>)>) -> Self {
        let lanes: Vec<Lane> = sources
            .into_iter()
            .map(|(source, cue)| Lane {
                source,
                cue,
                open: false,
                partial: Vec::with_capacity(BLOCK),
                recent: VecDeque::new(),
                loud_run: 0,
                quiet_run: 0,
                talking: false,
            })
            .collect();
        Self {
            threshold,
            // Without an announcement, a voice is the user's.
            last: lanes.iter().position(|l| is_user(&l.source)),
            lanes,
            holder: None,
            waiting: VecDeque::new(),
            ahead: VecDeque::new(),
            out: VecDeque::new(),
            behind: false,
            plain: 0,
            filling: true,
            quiet_out: 0,
            audible: false,
            own: Vec::with_capacity(BLOCK),
            own_loud_run: 0,
            own_quiet_run: 0,
        }
    }

    pub fn set_cue(&mut self, source: &Source, cue: Arc<[f32]>) {
        if let Some(lane) = self.lanes.iter_mut().find(|l| &l.source == source) {
            lane.cue = cue;
        }
    }

    /// Lets in only the voices accepted by `open`.
    pub fn set_open(&mut self, open: impl Fn(&Source) -> bool) {
        for lane in &mut self.lanes {
            lane.open = open(&lane.source);
        }
        if self.lanes.iter().all(|l| !l.open) {
            self.waiting.clear();
            self.ahead.clear();
            self.out.clear();
        }
        if self.holder.is_some_and(|i| !self.lanes[i].open) {
            // What it has already said is still played.
            self.holder = None;
        }
        if self.holder.is_none() {
            self.holder = self.last.filter(|&i| {
                let lane = &self.lanes[i];
                lane.open && is_user(&lane.source)
            });
        }
    }

    /// Whether the listener itself is being heard by the others now, rather than held back.
    pub fn set_audible(&mut self, audible: bool) {
        self.audible = audible;
    }

    /// Says something of our own before anything else that comes.
    pub fn brief(&mut self, clip: &[f32]) {
        self.waiting.extend(blocks(clip, true));
        self.last = None;
        self.holder = None;
    }

    /// A voice of the room. One without a lane is the listener's own, which it never hears.
    pub fn push(&mut self, source: &Source, samples: impl Iterator<Item = f32>) {
        let Some(i) = self.lanes.iter().position(|l| &l.source == source) else {
            self.hear_own(samples);
            return;
        };
        for sample in samples {
            self.lanes[i].partial.push(sample);
            if self.lanes[i].partial.len() == BLOCK {
                let samples: Box<[f32]> = self.lanes[i].partial.drain(..).collect();
                self.block(i, samples);
            }
        }
    }

    fn hear_own(&mut self, samples: impl Iterator<Item = f32>) {
        for sample in samples {
            self.own.push(sample);
            if self.own.len() < BLOCK {
                continue;
            }
            if loud(&self.own, self.threshold) {
                self.own_loud_run += 1;
                self.own_quiet_run = 0;
            } else {
                self.own_quiet_run += 1;
                if self.own_quiet_run >= ATTACK_GAP {
                    self.own_loud_run = 0;
                }
            }
            self.own.clear();
            if self.audible && self.own_loud_run >= ANSWER_ATTACK {
                self.answered();
            }
        }
    }

    /// The listener has taken its turn: the user's next words are a new message to it, to be
    /// passed on at once and without a cue.
    fn answered(&mut self) {
        let Some(user) = self.lanes.iter().position(|l| is_user(&l.source)) else {
            return;
        };
        if self
            .holder
            .is_some_and(|h| h != user && self.lanes[h].talking)
        {
            return;
        }
        self.last = Some(user);
        if self.lanes[user].open && self.holder != Some(user) {
            self.holder = Some(user);
            self.lanes[user].recent.clear();
        }
    }

    fn block(&mut self, i: usize, samples: Box<[f32]>) {
        let loud = loud(&samples, self.threshold);
        let lane = &mut self.lanes[i];
        if loud {
            lane.loud_run += 1;
            lane.quiet_run = 0;
        } else {
            lane.quiet_run += 1;
            if lane.quiet_run >= ATTACK_GAP {
                lane.loud_run = 0;
            }
        }
        let attack = if is_user(&lane.source) {
            USER_ATTACK
        } else {
            AI_ATTACK
        };
        if lane.loud_run >= attack {
            lane.talking = true;
        } else if lane.quiet_run >= HOLD {
            lane.talking = false;
        }
        let block = Block {
            samples,
            loud,
            notice: false,
            voice: true,
        };
        if self.holder == Some(i) {
            self.waiting.push_back(block);
            while self.waiting.len() > MAX_WAITING {
                self.waiting.pop_front();
            }
            return;
        }
        lane.recent.push_back(block);
        // A first word too short to take the floor is kept for when the rest comes.
        let keep = if lane.quiet_run >= HOLD {
            LEAD_IN
        } else {
            PREROLL
        };
        while lane.recent.len() > keep {
            lane.recent.pop_front();
        }
        if self.may_take(i) {
            self.take(i);
        }
    }

    fn may_take(&self, i: usize) -> bool {
        let lane = &self.lanes[i];
        if !lane.open || !lane.talking {
            return false;
        }
        let user_talking = self
            .lanes
            .iter()
            .any(|l| l.open && l.talking && is_user(&l.source));
        is_user(&lane.source)
            || !user_talking
                && self
                    .holder
                    .is_none_or(|h| is_user(&self.lanes[h].source) || !self.lanes[h].talking)
    }

    /// Lane `i` starts being passed on, announced if the listener expects someone else.
    fn take(&mut self, i: usize) {
        if is_user(&self.lanes[i].source) {
            // The user cuts in: what an AI still had to say is dropped.
            self.waiting.retain(|b| b.notice);
        }
        if self.last != Some(i) {
            let cue = self.lanes[i].cue.clone();
            self.waiting.extend(blocks(&cue, false));
        }
        let mut recent = std::mem::take(&mut self.lanes[i].recent);
        let first = recent.iter().position(|b| b.loud).unwrap_or(0);
        recent.drain(..first.saturating_sub(LEAD_IN));
        self.waiting.extend(recent);
        self.last = Some(i);
        self.holder = Some(i);
    }

    /// Fills `out` with what the listener hears next; silence if there is nothing.
    pub fn pull(&mut self, out: &mut [f32]) {
        let prebuffer = (out.len() / BLOCK + 1).max(PREBUFFER);
        if self.filling && self.waiting.len() < prebuffer {
            out.fill(0.0);
            return;
        }
        self.filling = false;
        for sample in out {
            if self.out.is_empty() && !self.filling {
                self.filling = !self.produce();
            }
            *sample = self.out.pop_front().unwrap_or(0.0);
        }
    }

    /// Puts some more in `out`; false if there is nothing left.
    fn produce(&mut self) -> bool {
        let lag = self.waiting.len() + self.ahead.len() / BLOCK;
        if lag > LAG {
            self.behind = true;
        } else if lag <= CAUGHT_UP {
            self.behind = false;
            self.plain = 0;
        }
        if self.behind && self.plain == 0 {
            while self.ahead.len() < stretch::WINDOW
                && self.waiting.front().is_some_and(|b| b.voice)
            {
                let Some(block) = self.next() else { break };
                self.ahead.extend(block.samples.iter());
            }
            if self.ahead.len() >= stretch::WINDOW {
                self.plain = stretch::splice(&mut self.ahead, &mut self.out, SPEED);
                return true;
            }
        }
        if self.ahead.is_empty() {
            let Some(block) = self.next() else {
                return false;
            };
            self.ahead.extend(block.samples.iter());
        }
        let n = self.ahead.len().min(BLOCK);
        self.plain = self.plain.saturating_sub(n);
        self.out.extend(self.ahead.drain(..n));
        true
    }

    /// The next block to be heard, skipping what of a pause is too much.
    fn next(&mut self) -> Option<Block> {
        let (pause, lag) = if self.behind {
            (PAUSE_BEHIND, CAUGHT_UP)
        } else {
            (PAUSE, LAG)
        };
        while let Some(block) = self.waiting.pop_front() {
            self.quiet_out = if block.loud { 0 } else { self.quiet_out + 1 };
            if self.quiet_out <= pause || self.waiting.len() <= lag {
                return Some(block);
            }
        }
        None
    }
}

fn loud(block: &[f32], threshold: f32) -> bool {
    let energy: f32 = block.iter().map(|v| v * v).sum::<f32>() / BLOCK as f32;
    10.0 * energy.log10() >= threshold
}

#[cfg(test)]
mod tests {
    use super::*;
    use brainstorm_core::AiId;

    const USER: f32 = 0.2;
    const GPT: f32 = 0.3;
    const CUE_USER: f32 = 0.7;
    const CUE_GPT: f32 = 0.8;
    const BRIEF: f32 = 0.9;

    fn gpt() -> Source {
        Source::Ai(AiId("gpt".into()))
    }

    fn clip(value: f32, count: usize) -> Arc<[f32]> {
        vec![value; count * BLOCK].into()
    }

    /// The microphone of Claude, whose voices are constant values that tell them apart.
    struct Bench {
        mixer: Mixer,
        heard: Vec<f32>,
    }

    impl Bench {
        fn new() -> Self {
            let sources = vec![
                (Source::User, clip(CUE_USER, 50)),
                (gpt(), clip(CUE_GPT, 50)),
            ];
            let mut mixer = Mixer::new(-45.0, sources);
            mixer.set_open(|_| true);
            Self {
                mixer,
                heard: Vec::new(),
            }
        }

        /// Ten milliseconds at a time, as in real life.
        fn run(&mut self, user: f32, gpt_level: f32, count: usize) {
            for _ in 0..count {
                self.mixer.push(&Source::User, [user; BLOCK].into_iter());
                self.mixer.push(&gpt(), [gpt_level; BLOCK].into_iter());
                let mut out = [0.0; BLOCK];
                self.mixer.pull(&mut out);
                self.heard.push(out[BLOCK / 2]);
            }
        }

        /// Checks who was heard, in order, and that each was heard whole: `count` blocks, or
        /// down to `count / SPEED` for a voice hurried to catch up.
        fn assert_story(&self, expected: &[(f32, usize)]) {
            let story = self.story();
            let values = |s: &[(f32, usize)]| s.iter().map(|p| p.0).collect::<Vec<_>>();
            assert_eq!(values(&story), values(expected), "{story:?}");
            for (heard, sent) in story.iter().zip(expected) {
                let hurried = (sent.1 as f32 / SPEED) as usize;
                assert!((hurried..=sent.1).contains(&heard.1), "{story:?}");
            }
        }

        /// The sequence heard, without silence, and how many blocks of each.
        fn story(&self) -> Vec<(f32, usize)> {
            let mut story: Vec<(f32, usize)> = Vec::new();
            for &v in self.heard.iter().filter(|v| **v != 0.0) {
                match story.last_mut() {
                    Some((last, n)) if *last == v => *n += 1,
                    _ => story.push((v, 1)),
                }
            }
            story
        }
    }

    #[test]
    fn the_user_alone_is_passed_on_at_once_and_unannounced() {
        let mut b = Bench::new();
        b.run(0.0, 0.0, 20);
        b.run(USER, 0.0, 50);
        b.run(0.0, 0.0, 20);
        assert_eq!(b.story(), [(USER, 50)]);
        assert!(b.heard[20 + PREBUFFER - 1] == USER, "delayed");
    }

    #[test]
    fn a_change_of_speaker_is_announced_and_no_word_is_lost() {
        let mut b = Bench::new();
        b.run(USER, 0.0, 50);
        b.run(0.0, 0.0, 150);
        b.run(0.0, GPT, 100);
        b.run(0.0, 0.0, 150);
        b.run(USER, 0.0, 60);
        b.run(0.0, 0.0, 100);
        let expected = [
            (USER, 50),
            (CUE_GPT, 50),
            (GPT, 100),
            (CUE_USER, 50),
            (USER, 60),
        ];
        b.assert_story(&expected);
    }

    #[test]
    fn a_voice_let_in_late_keeps_its_first_words() {
        let mut b = Bench::new();
        b.mixer.set_open(is_user);
        b.run(0.0, 0.0, 100);
        b.run(0.0, GPT, 60);
        b.mixer.set_open(|_| true);
        b.run(0.0, GPT, 60);
        b.mixer.set_open(is_user);
        b.run(0.0, 0.0, 200);
        b.assert_story(&[(CUE_GPT, 50), (GPT, 120)]);
    }

    #[test]
    fn the_user_cuts_an_ai_short() {
        let mut b = Bench::new();
        b.run(0.0, 0.0, 10);
        b.run(0.0, GPT, 100);
        b.run(USER, GPT, 100);
        b.run(0.0, 0.0, 100);
        let story = b.story();
        let values: Vec<f32> = story.iter().map(|s| s.0).collect();
        assert_eq!(values, [CUE_GPT, GPT, CUE_USER, USER]);
        assert!(story[1].1 < 100, "the rest of the AI should be dropped");
        assert!((74..=100).contains(&story[3].1), "{story:?}");
    }

    #[test]
    fn a_cough_does_not_cut_an_ai_short() {
        let mut b = Bench::new();
        b.run(0.0, 0.0, 10);
        b.run(0.0, GPT, 100);
        b.run(USER, GPT, USER_ATTACK as usize - 5);
        b.run(0.0, GPT, 100);
        b.run(0.0, 0.0, 200);
        b.assert_story(&[(CUE_GPT, 50), (GPT, 210)]);
    }

    #[test]
    fn a_short_first_word_is_heard_with_the_rest() {
        let mut b = Bench::new();
        b.run(0.0, 0.0, 10);
        b.run(0.0, GPT, 100);
        b.run(USER, 0.0, 10);
        b.run(0.0, 0.0, 30);
        b.run(USER, 0.0, 50);
        b.run(0.0, 0.0, 150);
        let last = b.story().pop().unwrap();
        assert!(last.0 == USER && (44..=60).contains(&last.1), "{last:?}");
    }

    #[test]
    fn pauses_are_shortened_to_catch_up() {
        let mut b = Bench::new();
        b.run(0.0, 0.0, 10);
        b.run(0.0, GPT, 50);
        b.run(0.0, 0.0, 80);
        b.run(0.0, GPT, 50);
        b.run(0.0, 0.0, 10);
        let last = b.heard.iter().rposition(|v| *v == GPT).unwrap();
        assert!(last < 10 + 50 + 80 + 50 + LAG + 1, "still late: {last}");
        b.assert_story(&[(CUE_GPT, 50), (GPT, 100)]);
    }

    #[test]
    fn a_briefing_is_heard_whole_and_then_everyone_is_announced() {
        let mut b = Bench::new();
        b.mixer.brief(&clip(BRIEF, 100));
        b.run(0.0, 0.0, 20);
        b.run(USER, 0.0, 50);
        b.run(0.0, 0.0, 200);
        b.assert_story(&[(BRIEF, 100), (CUE_USER, 50), (USER, 50)]);
    }

    #[test]
    fn a_long_reply_ends_on_time_and_then_passes_untouched() {
        let mut b = Bench::new();
        b.run(0.0, GPT, 500);
        b.run(0.0, 0.0, 1);
        let last = b.heard.iter().rposition(|v| *v == GPT).unwrap();
        assert!(last < 500 + CAUGHT_UP, "still late: {last}");
        b.assert_story(&[(CUE_GPT, 50), (GPT, 500)]);
        // Caught up: what comes out is what went in.
        let mut ramp = 0.0f32;
        let mut sent = Vec::new();
        let mut got = Vec::new();
        for _ in 0..50 {
            let block: Vec<f32> = (0..BLOCK)
                .map(|_| {
                    ramp += 1e-6;
                    0.3 + ramp
                })
                .collect();
            b.mixer.push(&gpt(), block.iter().copied());
            sent.extend(block);
            let mut out = [0.0; BLOCK];
            b.mixer.pull(&mut out);
            got.extend(out);
        }
        let start = got.iter().position(|v| *v == sent[0]).unwrap();
        assert_eq!(got[start..], sent[..sent.len() - start]);
    }

    #[test]
    fn the_user_needs_no_cue_after_the_listener_has_answered() {
        let mut b = Bench::new();
        b.run(0.0, GPT, 100);
        b.run(0.0, 0.0, 200);
        // Claude answers: GPT is closed to it and its own voice is heard by the others.
        b.mixer.set_open(is_user);
        b.mixer.set_audible(true);
        for _ in 0..100 {
            let claude = Source::Ai(AiId("claude".into()));
            b.mixer.push(&claude, [0.4; BLOCK].into_iter());
            b.run(0.0, 0.0, 1);
        }
        b.heard.clear();
        b.run(USER, 0.0, 50);
        assert_eq!(b.story(), [(USER, 50 - PREBUFFER + 1)]);
        assert!(b.heard[1] == USER, "delayed");
    }

    #[test]
    fn an_answer_nobody_hears_does_not_count() {
        let mut b = Bench::new();
        b.run(0.0, GPT, 100);
        b.run(0.0, 0.0, 200);
        // A false start of Claude's, held back.
        let claude = Source::Ai(AiId("claude".into()));
        b.mixer.push(&claude, [0.4; 50 * BLOCK].into_iter());
        b.heard.clear();
        b.run(USER, 0.0, 50);
        b.run(0.0, 0.0, 100);
        b.assert_story(&[(CUE_USER, 50), (USER, 50)]);
    }

    #[test]
    fn closing_everything_is_immediate() {
        let mut b = Bench::new();
        b.mixer.brief(&clip(BRIEF, 100));
        b.run(0.0, 0.0, 20);
        b.mixer.set_open(|_| false);
        b.heard.clear();
        b.run(USER, GPT, 50);
        assert!(b.story().is_empty());
    }
}
