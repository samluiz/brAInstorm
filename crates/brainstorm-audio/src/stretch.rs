//! Faster speech at the same pitch: now and then a short stretch is cut out, where the signal
//! repeats itself, and the two ends are cross-faded (synchronized overlap and add). What is
//! not next to a cut is left as it was, bit by bit.
use std::collections::VecDeque;

/// Shortest and longest cut: at least one period of any speaking voice (67 to 400 Hz).
const SHORTEST: usize = 240;
const LONGEST: usize = 720;
/// Length of the cross-fade.
const FADE: usize = 480;
/// Samples that have to be at hand for a cut.
pub(crate) const WINDOW: usize = LONGEST + FADE;
/// The search looks at every fourth cut first, then around the best one.
const COARSE: usize = 4;

/// How alike the signal is with itself `cut` samples later, from -1 to 1; 0 in silence.
fn likeness(x: &[f32], cut: usize) -> f32 {
    let (mut ab, mut aa, mut bb) = (0.0, 0.0, 0.0);
    for i in (0..FADE).step_by(2) {
        let (a, b) = (x[i], x[i + cut]);
        ab += a * b;
        aa += a * a;
        bb += b * b;
    }
    if aa * bb > 1e-12 {
        ab / (aa * bb).sqrt()
    } else {
        0.0
    }
}

/// The best of `cuts`; the longest one if there is nothing to choose, as in silence.
fn best(x: &[f32], cuts: impl Iterator<Item = usize>) -> usize {
    cuts.map(|cut| (cut, likeness(x, cut)))
        .max_by(|a, b| a.1.total_cmp(&b.1))
        .map_or(LONGEST, |b| b.0)
}

/// Takes one cut out of `input`, which holds at least `WINDOW` samples, and moves the
/// cross-fade to `out`. Returns how many of the next samples are to be left alone so that,
/// overall, `input` goes by `speed` times faster.
pub(crate) fn splice(input: &mut VecDeque<f32>, out: &mut VecDeque<f32>, speed: f32) -> usize {
    let x = &input.make_contiguous()[..WINDOW];
    let coarse = best(x, (SHORTEST..=LONGEST).step_by(COARSE));
    let around = coarse.saturating_sub(COARSE - 1)..=coarse + COARSE - 1;
    let cut = best(x, around.filter(|c| (SHORTEST..=LONGEST).contains(c)));
    out.extend((0..FADE).map(|i| {
        let w = (i as f32 + 0.5) / FADE as f32;
        x[i] + (x[i + cut] - x[i]) * w
    }));
    input.drain(..cut + FADE);
    ((cut as f32 / (speed - 1.0)) as usize).saturating_sub(FADE)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Runs a whole signal through, as the mixer does when far behind.
    fn hurry(signal: &[f32], speed: f32) -> Vec<f32> {
        let mut input: VecDeque<f32> = signal.iter().copied().collect();
        let mut out = VecDeque::new();
        while input.len() >= WINDOW {
            let plain = splice(&mut input, &mut out, speed).min(input.len());
            out.extend(input.drain(..plain));
        }
        out.extend(input);
        out.into()
    }

    fn tone(pitch: f32, seconds: f32) -> Vec<f32> {
        (0..(seconds * 48_000.0) as usize)
            .map(|i| 0.3 * (std::f32::consts::TAU * pitch * i as f32 / 48_000.0).sin())
            .collect()
    }

    #[test]
    fn shorter_by_the_speed_asked_at_the_same_pitch_and_without_clicks() {
        for pitch in [90.0, 137.0, 220.0, 310.0] {
            let out = hurry(&tone(pitch, 4.0), 1.35);
            let ratio = 4.0 * 48_000.0 / out.len() as f32;
            assert!((1.32..1.36).contains(&ratio), "{pitch} Hz: {ratio}");
            // Same pitch: as many cycles per second as before.
            let cycles = out.windows(2).filter(|w| w[0] < 0.0 && w[1] >= 0.0).count();
            let heard = cycles as f32 * 48_000.0 / out.len() as f32;
            assert!((heard / pitch - 1.0).abs() < 0.02, "{pitch} Hz: {heard}");
            // No step larger than the tone itself takes.
            let step = 0.3 * std::f32::consts::TAU * pitch / 48_000.0;
            let worst = out.windows(2).fold(0f32, |m, w| m.max((w[1] - w[0]).abs()));
            assert!(worst < step * 1.5, "{pitch} Hz: step {worst}, {step}");
        }
    }

    #[test]
    fn what_is_not_next_to_a_cut_is_untouched() {
        // A period of 320 samples, so the cut is a whole number of them.
        let signal = tone(150.0, 0.1);
        let mut input: VecDeque<f32> = signal.iter().copied().collect();
        let mut out = VecDeque::new();
        splice(&mut input, &mut out, 1.35);
        let cut = signal.len() - input.len() - FADE;
        assert_eq!(cut % 320, 0, "{cut}");
        assert!(input.iter().eq(&signal[cut + FADE..]));
    }

    #[test]
    fn silence_is_cut_as_much_as_possible() {
        let mut input: VecDeque<f32> = vec![0.0; WINDOW].into();
        splice(&mut input, &mut VecDeque::new(), 1.35);
        assert!(input.is_empty());
    }
}
