//! Recorded announcements (see cues/README.md): raw mono s16le at 24 kHz.
use brainstorm_core::{AiId, Language, Source};
use std::sync::Arc;

macro_rules! clip {
    ($name:literal) => {
        include_bytes!(concat!("../cues/", $name, ".s16")).as_slice()
    };
}

/// "Claude says:". Empty for whoever has no recording, which means no announcement.
pub(crate) fn speaker(language: Language, source: &Source) -> Arc<[f32]> {
    let id = match source {
        Source::User => "user",
        Source::Ai(ai) => ai.0.as_str(),
    };
    decode(match (language, id) {
        (Language::English, "user") => clip!("user.en"),
        (Language::English, "claude") => clip!("claude.en"),
        (Language::English, "gpt") => clip!("gpt.en"),
        (Language::Portuguese, "user") => clip!("user.pt"),
        (Language::Portuguese, "claude") => clip!("claude.pt"),
        (Language::Portuguese, "gpt") => clip!("gpt.pt"),
        _ => &[],
    })
}

/// Tells an AI what kind of conversation it is in.
pub(crate) fn briefing(language: Language, ai: &AiId) -> Arc<[f32]> {
    decode(match (language, ai.0.as_str()) {
        (Language::English, "claude") => clip!("brief-claude.en"),
        (Language::English, "gpt") => clip!("brief-gpt.en"),
        (Language::Portuguese, "claude") => clip!("brief-claude.pt"),
        (Language::Portuguese, "gpt") => clip!("brief-gpt.pt"),
        _ => &[],
    })
}

/// To 48 kHz, by linear interpolation.
fn decode(bytes: &[u8]) -> Arc<[f32]> {
    let samples: Vec<f32> = bytes
        .chunks_exact(2)
        .map(|b| f32::from(i16::from_le_bytes([b[0], b[1]])) / 32768.0)
        .collect();
    let next = samples.iter().skip(1).chain(samples.last());
    samples
        .iter()
        .zip(next)
        .flat_map(|(a, b)| [*a, (a + b) / 2.0])
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_provider_has_recordings_of_a_sensible_length() {
        let seconds = |clip: Arc<[f32]>| clip.len() as f32 / 48_000.0;
        for language in [Language::English, Language::Portuguese] {
            for id in ["claude", "gpt"] {
                let ai = AiId(id.into());
                assert!((5.0..=10.0).contains(&seconds(briefing(language, &ai))));
                assert!((0.4..1.0).contains(&seconds(speaker(language, &Source::Ai(ai)))));
            }
            assert!((0.4..1.0).contains(&seconds(speaker(language, &Source::User))));
        }
        let other = Source::Ai(AiId("other".into()));
        assert!(speaker(Language::English, &other).is_empty());
    }
}
