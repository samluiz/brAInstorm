//! What a snapshot means on screen, free of GTK so it can be tested.
use crate::i18n::mark;
use brainstorm_protocol::{Snapshot, Turn, VoiceLink};
use std::time::{Duration, Instant};

pub const USER: &str = "user";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    Speaking,
    HasTurn,
    Listening,
    NotListening,
    HeldBack,
    /// The user, with no link to anyone.
    MicOff,
    WaitingForApp,
    Offline,
}

impl Status {
    /// In English, like `text_for`: to be translated where it is shown.
    pub fn text(self) -> &'static str {
        match self {
            Self::Speaking => mark("Speaking"),
            Self::HasTurn => mark("Has the floor"),
            Self::Listening => mark("Listening"),
            Self::NotListening => mark("Not listening"),
            Self::HeldBack => mark("Held back"),
            Self::MicOff => mark("Mic off"),
            Self::WaitingForApp => mark("Waiting for voice mode"),
            Self::Offline => mark("Not connected"),
        }
    }

    /// `in_view`: the app is on screen inside its block, so the next step is there.
    pub fn text_for(self, in_view: bool) -> &'static str {
        match self {
            Self::WaitingForApp if in_view => mark("Turn on voice mode"),
            _ => self.text(),
        }
    }
}

/// What one block shows, apart from the level.
#[derive(Clone, Debug, PartialEq)]
pub struct BlockState {
    pub id: String,
    pub name: String,
    pub is_ai: bool,
    pub status: Status,
    pub speaking: bool,
    pub has_turn: bool,
    pub show_open_app: bool,
    /// Both of its streams are ours: voice mode is on. Always true for the user.
    pub in_voice: bool,
    pub can_give_turn: bool,
    pub online: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Arrow {
    pub from: String,
    pub to: String,
    /// False for the dim hint of a user link that does not exist.
    pub live: bool,
    /// Voice is passing through it.
    pub active: bool,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Scene {
    pub blocks: Vec<BlockState>,
    pub arrows: Vec<Arrow>,
    /// A conversation is under way: the user has spoken in it.
    pub talked: bool,
}

fn holds_turn(turn: &Turn, id: &str) -> bool {
    match turn {
        Turn::User { target } => target.as_deref() == Some(id),
        Turn::All { leader } => leader.as_deref() == Some(id),
        Turn::Conversation { floor, .. } => floor.as_deref() == Some(id),
    }
}

impl Scene {
    pub fn new(snapshot: &Snapshot) -> Self {
        let has =
            |from: &str, to: &str| snapshot.links.iter().any(|l| l.from == from && l.to == to);
        let blocks: Vec<BlockState> = snapshot
            .participants
            .iter()
            .map(|p| {
                let is_ai = p.id != USER;
                let has_turn = is_ai && holds_turn(&snapshot.turn, &p.id);
                let status = if !p.audible && p.speaking {
                    Status::HeldBack
                } else if p.speaking {
                    Status::Speaking
                } else if is_ai && !(p.output_captured && p.mic_captured) {
                    Status::WaitingForApp
                } else if has_turn {
                    Status::HasTurn
                } else if !is_ai && !snapshot.links.iter().any(|l| l.from == p.id) {
                    Status::MicOff
                } else if !is_ai || snapshot.links.iter().any(|l| l.to == p.id) {
                    Status::Listening
                } else {
                    Status::NotListening
                };
                // Asking again for the turn it already has would do nothing.
                let is_target =
                    matches!(&snapshot.turn, Turn::User { target: Some(t) } if *t == p.id);
                BlockState {
                    id: p.id.clone(),
                    name: p.name.clone(),
                    is_ai,
                    status,
                    speaking: p.speaking,
                    has_turn,
                    show_open_app: is_ai && !p.output_captured && !p.mic_captured,
                    in_voice: p.output_captured && p.mic_captured,
                    can_give_turn: is_ai && snapshot.ready && !is_target,
                    online: true,
                }
            })
            .collect();

        let known = |id: &str| blocks.iter().any(|b| b.id == id);
        let speaking = |id: &str| blocks.iter().any(|b| b.id == id && b.speaking);
        let mut arrows: Vec<Arrow> = snapshot
            .links
            .iter()
            .filter(|VoiceLink { from, to }| from != to && known(from) && known(to))
            .map(|l| Arrow {
                from: l.from.clone(),
                to: l.to.clone(),
                live: true,
                active: speaking(&l.from),
            })
            .collect();
        if known(USER) {
            arrows.extend(
                blocks
                    .iter()
                    .filter(|b| b.is_ai && !has(USER, &b.id))
                    .map(|b| Arrow {
                        from: USER.into(),
                        to: b.id.clone(),
                        live: false,
                        active: false,
                    }),
            );
        }
        // Dim first, active last: what matters is drawn on top.
        arrows.sort_by_key(|a| (a.live, a.active));
        let talked = matches!(snapshot.turn, Turn::Conversation { started: true, .. });
        Self {
            blocks,
            arrows,
            talked,
        }
    }

    /// The daemon is gone: the same blocks, inactive, and no live link.
    pub fn offline(&self) -> Self {
        let blocks = self
            .blocks
            .iter()
            .map(|b| BlockState {
                status: Status::Offline,
                speaking: false,
                has_turn: false,
                show_open_app: false,
                in_voice: false,
                can_give_turn: false,
                online: false,
                ..b.clone()
            })
            .collect();
        let arrows = self
            .blocks
            .iter()
            .filter(|b| b.is_ai && self.blocks.iter().any(|u| !u.is_ai))
            .map(|b| Arrow {
                from: USER.into(),
                to: b.id.clone(),
                live: false,
                active: false,
            })
            .collect();
        Self {
            blocks,
            arrows,
            talked: false,
        }
    }
}

/// Notices when an app enters voice mode, which is when its window is no longer needed.
#[derive(Debug, Default)]
pub struct VoiceWatch {
    on: bool,
    off_since: Option<Instant>,
    /// Voice mode has begun and the block has not been asked to shrink yet.
    pending: bool,
}

impl VoiceWatch {
    /// Apps replace their streams in the middle of a conversation. A shorter absence is
    /// that, and must not shrink an app the user has brought back.
    const BREAK: Duration = Duration::from_secs(5);

    /// True when the block should shrink soon: ask `settled` after a moment.
    pub fn update(&mut self, in_voice: bool, now: Instant) -> bool {
        if in_voice == self.on {
            return false;
        }
        self.on = in_voice;
        if !in_voice {
            self.off_since = Some(now);
            return false;
        }
        let long = |since| now.duration_since(since) >= Self::BREAK;
        self.pending |= self.off_since.is_none_or(long);
        self.pending
    }

    /// Whether voice mode has lasted, true once each time it begins.
    pub fn settled(&mut self) -> bool {
        self.on && std::mem::take(&mut self.pending)
    }
}

/// Position of a level on the meter, from 0 (-60 dBFS or less) to 1 (0 dBFS).
pub fn meter_fraction(dbfs: f32) -> f64 {
    if dbfs.is_nan() {
        return 0.0;
    }
    f64::from((dbfs + 60.0) / 60.0).clamp(0.0, 1.0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use brainstorm_protocol::Participant;

    fn participant(id: &str) -> Participant {
        Participant {
            id: id.into(),
            name: id.to_uppercase(),
            level: -120.0,
            speaking: false,
            output_captured: true,
            mic_captured: true,
            audible: true,
        }
    }

    fn snapshot(turn: Turn, links: &[(&str, &str)]) -> Snapshot {
        Snapshot {
            ready: true,
            echo_cancel: true,
            turn,
            participants: ["user", "claude", "gpt"].map(participant).to_vec(),
            links: links
                .iter()
                .map(|(from, to)| VoiceLink {
                    from: (*from).into(),
                    to: (*to).into(),
                })
                .collect(),
        }
    }

    fn statuses(s: &Scene) -> Vec<Status> {
        s.blocks.iter().map(|b| b.status).collect()
    }

    #[test]
    fn user_talking_to_one_ai() {
        let target = Some("claude".to_string());
        let mut s = snapshot(Turn::User { target }, &[("user", "claude")]);
        s.participants[0].speaking = true;
        let scene = Scene::new(&s);
        use Status::*;
        assert_eq!(statuses(&scene), [Speaking, HasTurn, NotListening]);
        assert!(!scene.blocks[1].can_give_turn && scene.blocks[2].can_give_turn);
        let arrows: Vec<_> = scene
            .arrows
            .iter()
            .map(|a| (a.to.as_str(), a.live, a.active))
            .collect();
        assert_eq!(arrows, [("gpt", false, false), ("claude", true, true)]);
    }

    #[test]
    fn conversation_marks_the_speaker_and_lets_the_other_listen() {
        let turn = Turn::Conversation {
            floor: Some("claude".into()),
            started: true,
        };
        let links = [("user", "claude"), ("user", "gpt"), ("claude", "gpt")];
        let mut s = snapshot(turn, &links);
        s.participants[1].speaking = true;
        s.participants[2].audible = false;
        let scene = Scene::new(&s);
        use Status::*;
        assert_eq!(statuses(&scene), [Listening, Speaking, Listening]);
        assert!(scene.blocks[1].has_turn && scene.blocks[1].can_give_turn);
        assert!(scene.arrows.iter().any(|a| a.from == "claude" && a.active));
        assert!(!scene.arrows.iter().any(|a| a.from == "gpt"));
    }

    #[test]
    fn held_back_wins_over_speaking() {
        let leader = Some("claude".to_string());
        let mut s = snapshot(Turn::All { leader }, &[("user", "claude"), ("user", "gpt")]);
        s.participants[2].speaking = true;
        s.participants[2].audible = false;
        assert_eq!(Scene::new(&s).blocks[2].status, Status::HeldBack);
    }

    #[test]
    fn open_app_only_while_no_stream_is_captured() {
        let mut s = snapshot(Turn::User { target: None }, &[]);
        s.participants[1].output_captured = false;
        s.participants[2].output_captured = false;
        s.participants[2].mic_captured = false;
        let scene = Scene::new(&s);
        assert_eq!(scene.blocks[1].status, Status::WaitingForApp);
        assert!(!scene.blocks[1].show_open_app && scene.blocks[2].show_open_app);
    }

    #[test]
    fn nothing_is_active_without_the_daemon() {
        let mut s = snapshot(Turn::All { leader: None }, &[("user", "gpt")]);
        s.participants[0].speaking = true;
        let off = Scene::new(&s).offline();
        assert!(off.blocks.iter().all(|b| !b.online && !b.can_give_turn));
        assert!(off.arrows.iter().all(|a| !a.live && !a.active));
        assert_eq!(off.arrows.len(), 2);
    }

    #[test]
    fn give_turn_waits_for_the_audio_graph() {
        let mut s = snapshot(Turn::User { target: None }, &[]);
        s.ready = false;
        assert!(Scene::new(&s).blocks.iter().all(|b| !b.can_give_turn));
    }

    #[test]
    fn voice_mode_begins_once_until_it_really_ends() {
        let start = Instant::now();
        let at = |seconds| start + Duration::from_secs(seconds);
        let mut watch = VoiceWatch::default();
        assert!(!watch.update(false, at(0)));
        assert!(watch.update(true, at(1)) && !watch.update(true, at(1)));
        // Gone before it settled: it is asked again when it comes back.
        watch.update(false, at(2));
        assert!(!watch.settled());
        assert!(watch.update(true, at(3)));
        assert!(watch.settled() && !watch.settled());
        // A replaced stream is not a new voice mode, a real pause is.
        watch.update(false, at(10));
        assert!(!watch.update(true, at(12)) && !watch.settled());
        watch.update(false, at(20));
        assert!(watch.update(true, at(30)) && watch.settled());
    }

    #[test]
    fn meter_covers_sixty_decibels() {
        assert_eq!(meter_fraction(-120.0), 0.0);
        assert_eq!(meter_fraction(-30.0), 0.5);
        assert_eq!(meter_fraction(3.0), 1.0);
        assert_eq!(meter_fraction(f32::NAN), 0.0);
    }
}
