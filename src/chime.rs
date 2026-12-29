//! The three sounds, made from a few sine partials so there are no files to ship.

use rune::{AudioOutput, AudioOutputSpec, SampleFormat};
use std::time::Duration;

const RATE: u32 = 48_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Chime {
    /// Two notes down: put the work aside.
    Break,
    /// Two notes up: back to it.
    Work,
    /// Three notes up: finished.
    Done,
}

impl Chime {
    pub const fn notes(self) -> &'static [f32] {
        match self {
            Self::Break => &[659.26, 493.88],
            Self::Work => &[493.88, 659.26],
            Self::Done => &[493.88, 659.26, 830.61],
        }
    }

    /// Mono samples: a soft mallet, each note ringing under the next.
    pub fn samples(self) -> Vec<f32> {
        const GAP: f32 = 0.24;
        let notes = self.notes();
        let secs = GAP * notes.len() as f32 + 1.4;
        let mut out = vec![0.0_f32; (secs * RATE as f32) as usize];
        for (i, &freq) in notes.iter().enumerate() {
            let from = (i as f32 * GAP * RATE as f32) as usize;
            for (n, s) in out[from..].iter_mut().enumerate() {
                let t = n as f32 / RATE as f32;
                let attack = (t / 0.006).min(1.0);
                for (ratio, level, decay) in [(1.0, 0.20, 3.4), (2.0, 0.05, 6.0), (3.01, 0.02, 11.0)] {
                    *s += (std::f32::consts::TAU * freq * ratio * t).sin() * level * attack * (-decay * t).exp();
                }
            }
        }
        // End in silence instead of a click.
        let tail = RATE as usize / 20;
        let start = out.len() - tail;
        for (n, s) in out[start..].iter_mut().enumerate() {
            *s *= 1.0 - n as f32 / tail as f32;
        }
        out
    }

    /// Plays without holding up the caller.
    pub fn play(self) {
        std::thread::spawn(move || {
            if let Err(e) = self.play_now() {
                eprintln!("rounds: no sound: {e}");
            }
        });
    }

    fn play_now(self) -> Result<(), String> {
        let samples = self.samples();
        let length = Duration::from_secs_f64(samples.len() as f64 / f64::from(RATE));
        let spec = AudioOutputSpec::new(SampleFormat::F32, RATE, 1)
            .buffer_duration(length + Duration::from_millis(500))
            .app_name("Rounds")
            .stream_name("Chime");
        let out = AudioOutput::open(spec).map_err(|e| e.to_string())?;
        let mut sent = 0;
        out.play();
        while sent < samples.len() {
            match out.push_f32(&samples[sent..]) {
                Ok(n) => sent += n,
                Err(rune::AudioPushError::Full) => std::thread::sleep(Duration::from_millis(10)),
                Err(e) => return Err(e.to_string()),
            }
        }
        out.finish();
        // The stream stops when dropped, so stay until it has been heard.
        std::thread::sleep(length + Duration::from_millis(400));
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chimes_are_audible_never_clip_and_end_quietly() {
        for c in [Chime::Break, Chime::Work, Chime::Done] {
            let s = c.samples();
            let peak = s.iter().fold(0.0_f32, |m, v| m.max(v.abs()));
            assert!((0.15..0.8).contains(&peak), "{c:?} peaks at {peak}");
            assert!(s.last().unwrap().abs() < 0.001);
        }
    }
}
