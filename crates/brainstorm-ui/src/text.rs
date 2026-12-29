//! What the pill says about the room.
use crate::i18n::{all_of, fill, tr};
use brainstorm_protocol::{Participant, Snapshot, Turn};

fn name<'a>(snapshot: &'a Snapshot, id: &'a str) -> &'a str {
    snapshot
        .participants
        .iter()
        .find(|p| p.id == id)
        .map_or(id, |p| p.name.as_str())
}

/// What has to happen before the AIs can talk, if anything. `live`: the AIs whose app is
/// running inside the room.
fn next_step(snapshot: &Snapshot, live: &[String]) -> Option<String> {
    let named = |wanted: &dyn Fn(&Participant) -> bool| -> Vec<&str> {
        snapshot
            .participants
            .iter()
            .filter(|p| p.id != "user" && wanted(p))
            .map(|p| p.name.as_str())
            .collect()
    };
    let closed = named(&|p| !p.output_captured && !p.mic_captured && !live.contains(&p.id));
    if !closed.is_empty() {
        return Some(fill(tr("Open {}"), &[&all_of(&closed)]));
    }
    let silent = named(&|p| !(p.output_captured && p.mic_captured));
    (!silent.is_empty()).then(|| fill(tr("Turn on voice mode in {}"), &[&all_of(&silent)]))
}

/// One short sentence saying who hears the user now, or what to do next.
pub fn state_text(snapshot: &Snapshot, live: &[String]) -> String {
    if !snapshot.ready {
        return tr("Preparing the audio…").into();
    }
    let idle = matches!(
        snapshot.turn,
        Turn::User { target: None } | Turn::Conversation { started: false, .. }
    );
    if idle && let Some(step) = next_step(snapshot, live) {
        return step;
    }
    let user_speaks = snapshot
        .participants
        .iter()
        .any(|p| p.id == "user" && p.speaking);
    match &snapshot.turn {
        Turn::User { target: Some(id) } => fill(tr("Only {} can hear you"), &[name(snapshot, id)]),
        Turn::User { target: None } => tr("Nobody can hear you").into(),
        Turn::All { leader: None } => tr("They hear you, not each other").into(),
        Turn::All { leader: Some(id) } => fill(
            tr("{} is talking. They don't hear each other"),
            &[name(snapshot, id)],
        ),
        Turn::Conversation { started: false, .. } => tr("Say something to start").into(),
        Turn::Conversation {
            floor: Some(id), ..
        } => fill(tr("{} has the floor"), &[name(snapshot, id)]),
        Turn::Conversation { floor: None, .. } if user_speaks => tr("Listening to you").into(),
        Turn::Conversation { floor: None, .. } => tr("Everyone is listening").into(),
    }
}

/// What the pill's one button offers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Offer {
    /// Nothing yet: the next step is elsewhere, and the conversation starts by itself.
    Nothing,
    Start,
    Stop,
}

pub fn offer(snapshot: &Snapshot) -> Offer {
    if !matches!(snapshot.turn, Turn::User { target: None }) {
        Offer::Stop
    } else if snapshot.ready && next_step(snapshot, &[]).is_none() {
        Offer::Start
    } else {
        Offer::Nothing
    }
}

/// The question asked before closing a window with apps inside.
pub fn closing_question(apps: &[String]) -> String {
    let template = if apps.len() == 1 {
        tr("{} is open inside brAInstorm and will close too.")
    } else {
        tr("{} are open inside brAInstorm and will close too.")
    };
    let names: Vec<&str> = apps.iter().map(String::as_str).collect();
    fill(template, &[&all_of(&names)])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn snapshot(turn: Turn) -> Snapshot {
        let participant = |id: &str, name: &str| Participant {
            id: id.into(),
            name: name.into(),
            level: -120.0,
            speaking: false,
            output_captured: true,
            mic_captured: true,
            audible: true,
        };
        Snapshot {
            ready: true,
            echo_cancel: true,
            turn,
            participants: vec![
                participant("user", "You"),
                participant("claude", "Claude"),
                participant("gpt", "ChatGPT"),
            ],
            links: Vec::new(),
        }
    }

    fn text(turn: Turn) -> String {
        state_text(&snapshot(turn), &[])
    }

    #[test]
    fn sentences_follow_the_language() {
        crate::i18n::set_language("pt");
        let mut s = snapshot(Turn::User { target: None });
        for p in &mut s.participants[1..] {
            p.mic_captured = false;
        }
        let said = state_text(&s, &[]);
        crate::i18n::set_language("en");
        assert_eq!(said, "Ligue o modo de voz em Claude e ChatGPT");
    }

    #[test]
    fn every_turn_has_a_sentence() {
        let claude = || Some("claude".to_string());
        assert_eq!(
            text(Turn::User { target: claude() }),
            "Only Claude can hear you"
        );
        assert_eq!(text(Turn::User { target: None }), "Nobody can hear you");
        assert_eq!(
            text(Turn::All { leader: None }),
            "They hear you, not each other"
        );
        assert_eq!(
            text(Turn::All { leader: claude() }),
            "Claude is talking. They don't hear each other"
        );
        let conversation =
            |floor: Option<String>, started| text(Turn::Conversation { floor, started });
        assert_eq!(conversation(None, false), "Say something to start");
        assert_eq!(conversation(claude(), true), "Claude has the floor");
        assert_eq!(conversation(None, true), "Everyone is listening");
    }

    #[test]
    fn the_next_step_is_said_first() {
        let mut s = snapshot(Turn::User { target: None });
        for p in &mut s.participants[1..] {
            (p.output_captured, p.mic_captured) = (false, false);
        }
        assert_eq!(state_text(&s, &[]), "Open Claude and ChatGPT");
        let live = ["claude".to_string()];
        assert_eq!(state_text(&s, &live), "Open ChatGPT");
        s.participants[2].output_captured = true;
        assert_eq!(
            state_text(&s, &live),
            "Turn on voice mode in Claude and ChatGPT"
        );
    }

    #[test]
    fn start_waits_for_voice_mode_and_stop_never_does() {
        let idle = || Turn::User { target: None };
        let mut s = snapshot(idle());
        assert_eq!(offer(&s), Offer::Start, "after a Stop");
        s.participants[1].mic_captured = false;
        assert_eq!(offer(&s), Offer::Nothing);
        s.turn = Turn::All { leader: None };
        assert_eq!(offer(&s), Offer::Stop);
        s.turn = Turn::Conversation {
            floor: None,
            started: false,
        };
        assert_eq!(offer(&s), Offer::Stop);
    }

    #[test]
    fn the_apps_that_will_close_are_named() {
        let names = ["Claude".to_string(), "ChatGPT".to_string()];
        assert_eq!(
            closing_question(&names),
            "Claude and ChatGPT are open inside brAInstorm and will close too."
        );
        assert_eq!(
            closing_question(&names[..1]),
            "Claude is open inside brAInstorm and will close too."
        );
    }

    #[test]
    fn audio_not_ready_and_unknown_participant() {
        let mut s = snapshot(Turn::User {
            target: Some("other".into()),
        });
        assert_eq!(state_text(&s, &[]), "Only other can hear you");
        s.ready = false;
        assert_eq!(state_text(&s, &[]), "Preparing the audio…");
    }
}
