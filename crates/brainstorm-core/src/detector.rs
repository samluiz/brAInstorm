use std::time::Duration;

/// A dip this short does not start the attack over.
const ATTACK_GAP: Duration = Duration::from_millis(100);
/// Quiet for this long while speaking: a gap between words.
const HUSH: Duration = Duration::from_millis(100);
/// Quiet for this long while speaking: the sentence may be over.
const PAUSE: Duration = Duration::from_millis(300);

/// How quiet someone is who still counts as speaking.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Lull {
    /// Making sound, or not speaking at all.
    #[default]
    None,
    Hush,
    Pause,
}

/// Level-based speech detector with attack and hangover. Time comes from outside.
pub struct SpeechDetector {
    threshold: f32,
    /// How long the level must stay up to count as speech.
    attack: Duration,
    hangover: Duration,
    speaking: bool,
    lull: Lull,
    /// Start of the current run above the threshold.
    since: Option<Duration>,
    /// Instant of the last block above the threshold.
    last_above: Option<Duration>,
}

impl SpeechDetector {
    pub fn new(threshold_dbfs: f32, hangover: Duration) -> Self {
        Self {
            threshold: threshold_dbfs,
            attack: Duration::ZERO,
            hangover,
            speaking: false,
            lull: Lull::None,
            since: None,
            last_above: None,
        }
    }

    pub fn with_attack(mut self, attack: Duration) -> Self {
        self.attack = attack;
        self
    }

    /// Takes the level of a block; returns Some(speaking) only when the state changes.
    pub fn level(&mut self, dbfs: f32, now: Duration) -> Option<bool> {
        if dbfs >= self.threshold {
            let continued = self
                .last_above
                .is_some_and(|t| now.saturating_sub(t) <= ATTACK_GAP);
            let since = self.since.filter(|_| continued).unwrap_or(now);
            self.since = Some(since);
            self.last_above = Some(now);
            self.lull = Lull::None;
            if self.speaking || now.saturating_sub(since) < self.attack {
                return None;
            }
            self.speaking = true;
            return Some(true);
        }
        let quiet = self.last_above.map(|t| now.saturating_sub(t));
        let quiet = quiet.filter(|_| self.speaking)?;
        if quiet >= self.hangover {
            self.speaking = false;
            self.lull = Lull::None;
            return Some(false);
        }
        self.lull = match quiet {
            q if q >= PAUSE => Lull::Pause,
            q if q >= HUSH => Lull::Hush,
            _ => Lull::None,
        };
        None
    }

    pub fn speaking(&self) -> bool {
        self.speaking
    }

    /// As of the last block.
    pub fn lull(&self) -> Lull {
        self.lull
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ms(n: u64) -> Duration {
        Duration::from_millis(n)
    }

    fn detector() -> SpeechDetector {
        SpeechDetector::new(-40.0, ms(300))
    }

    #[test]
    fn first_block_above_turns_on_and_repeats_do_not_emit() {
        let mut d = detector();
        assert_eq!(d.level(-20.0, ms(0)), Some(true));
        assert_eq!(d.level(-20.0, ms(20)), None);
        assert!(d.speaking());
    }

    #[test]
    fn equal_to_threshold_counts_as_speech() {
        let mut d = detector();
        assert_eq!(d.level(-40.0, ms(0)), Some(true));
    }

    #[test]
    fn silence_without_speech_does_not_emit() {
        let mut d = detector();
        assert_eq!(d.level(-60.0, ms(0)), None);
        assert_eq!(d.level(-60.0, ms(500)), None);
        assert!(!d.speaking());
    }

    #[test]
    fn below_within_hangover_does_not_turn_off() {
        let mut d = detector();
        d.level(-20.0, ms(0));
        assert_eq!(d.level(-60.0, ms(299)), None);
        assert!(d.speaking());
    }

    #[test]
    fn turns_off_once_hangover_elapses() {
        let mut d = detector();
        d.level(-20.0, ms(0));
        assert_eq!(d.level(-60.0, ms(300)), Some(false));
        assert!(!d.speaking());
        assert_eq!(d.level(-60.0, ms(900)), None);
    }

    #[test]
    fn block_above_restarts_hangover() {
        let mut d = detector();
        d.level(-20.0, ms(0));
        assert_eq!(d.level(-60.0, ms(200)), None);
        assert_eq!(d.level(-20.0, ms(250)), None);
        assert_eq!(d.level(-60.0, ms(400)), None);
        assert_eq!(d.level(-60.0, ms(550)), Some(false));
    }

    #[test]
    fn lulls_deepen_until_sound_comes_back_or_speech_ends() {
        let mut d = SpeechDetector::new(-40.0, ms(900));
        d.level(-20.0, ms(0));
        let mut at = |dbfs, t| {
            d.level(dbfs, ms(t));
            d.lull()
        };
        assert_eq!(at(-60.0, 99), Lull::None);
        assert_eq!(at(-60.0, 100), Lull::Hush);
        assert_eq!(at(-60.0, 300), Lull::Pause);
        assert_eq!(at(-20.0, 400), Lull::None);
        assert_eq!(at(-60.0, 750), Lull::Pause);
        assert_eq!(at(-60.0, 1300), Lull::None);
    }

    #[test]
    fn a_short_noise_is_not_speech_with_an_attack() {
        let mut d = detector().with_attack(ms(200));
        assert_eq!(d.level(-20.0, ms(0)), None);
        assert_eq!(d.level(-20.0, ms(150)), None);
        // Too long a gap: it starts over.
        assert_eq!(d.level(-20.0, ms(300)), None);
        // A short dip does not.
        assert_eq!(d.level(-60.0, ms(350)), None);
        assert_eq!(d.level(-20.0, ms(400)), None);
        assert_eq!(d.level(-20.0, ms(500)), Some(true));
    }
}
