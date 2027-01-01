// How loud the microphone is and when somebody speaks is ported from Orca (https://github.com/stablyai/orca),
// commit 219953a35ee6:
//   src/shared/speech/dictation/dictation-audio-meter.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! The level of what the microphone hears.

use std::time::Instant;

/// The length of what the level is measured over, in samples at 16 kHz: 50 ms.
pub const WINDOW: usize = 800;

#[derive(Debug, Clone, Copy)]
pub struct Meter {
    /// From 0 to 1, smoothed.
    pub level: f32,
    pub speaking: bool,
    /// Whether the window that was heard last was speech by itself, without the smoothing.
    pub loud: bool,
    /// When speech was last heard.
    pub spoke: Option<Instant>,
    noise_floor: f32,
}

impl Default for Meter {
    fn default() -> Self {
        Self {
            level: 0.0,
            speaking: false,
            loud: false,
            spoke: None,
            noise_floor: 0.008,
        }
    }
}

impl Meter {
    /// Take in the samples of one window, heard at `now`.
    pub fn hear(&mut self, samples: &[f32], now: Instant) {
        if samples.is_empty() {
            return;
        }
        #[allow(clippy::cast_precision_loss)]
        let rms = (samples.iter().map(|s| s * s).sum::<f32>() / samples.len() as f32).sqrt();
        let peak = samples
            .iter()
            .fold(0.0_f32, |peak, s| peak.max(s.abs()))
            .min(1.0);
        let floor = self.noise_floor;
        self.noise_floor = floor.mul_add(0.96, rms.min(floor * 2.0) * 0.04).max(0.004);
        let raw = ((rms - self.noise_floor) / 0.16).clamp(0.0, 1.0);
        let smoothing = if raw > self.level { 0.58 } else { 0.2 };
        self.level = (raw - self.level).mul_add(smoothing, self.level);
        self.speaking = self.level >= 0.1 || peak >= 0.18;
        self.loud = raw >= 0.1 || peak >= 0.18;
        if self.speaking {
            self.spoke = Some(now);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::time::Instant;

    use super::{Meter, WINDOW};

    #[test]
    fn speech_is_told_from_silence() {
        let mut meter = Meter::default();
        let now = Instant::now();
        meter.hear(&[0.001; WINDOW], now);
        assert!(!meter.speaking && meter.spoke.is_none());
        meter.hear(&[0.5; WINDOW], now);
        assert!(meter.speaking && meter.spoke == Some(now) && meter.level > 0.5);
    }
}
