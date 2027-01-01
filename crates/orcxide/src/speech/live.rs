// How the audio of a dictation is cut into phrases and into bounded parts, and how their texts are joined, are ported
// from Orca (https://github.com/stablyai/orca), commit 219953a35ee6:
//   src/main/speech/stt-offline-audio-chunker.ts
//   src/main/speech/stt-vad-pause-segmenter.ts
//   src/shared/speech/dictation/dictation-transcript-spacing.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! The phrases of a dictation, for the text that is shown while one speaks.

use std::time::Instant;

use super::{Meter, RATE, meter::WINDOW};

/// A part that is decoded at once is no longer than this: thirty seconds.
pub const BOUND: usize = RATE * 30;
/// The last five seconds of a part are searched for the quietest place to cut at.
const SPLIT_SEARCH: usize = RATE * 5;
/// The energy of a tenth of a second says how quiet a place is.
const SPLIT_WINDOW: usize = RATE / 10;
/// A pause of 0.6 s ends the phrase before it.
const PAUSE_WINDOWS: usize = (RATE * 6 / 10).div_ceil(WINDOW);
/// A click or a cough alone, shorter than 0.25 s, does not end a phrase.
const SPEECH_WINDOWS: usize = (RATE / 4).div_ceil(WINDOW);
/// The silence that is kept ahead of speech, so that a soft first syllable is not clipped: 0.4 s.
const PREROLL: usize = RATE * 4 / 10;

/// Where to cut samples longer than [`BOUND`]: the quietest place near its end.
fn quiet_split(samples: &[f32]) -> usize {
    let limit = BOUND.min(samples.len());
    let mut best = (f32::INFINITY, limit);
    let mut start = limit.saturating_sub(SPLIT_SEARCH);
    while start + SPLIT_WINDOW <= limit {
        let energy: f32 = samples[start..start + SPLIT_WINDOW]
            .iter()
            .map(|sample| sample * sample)
            .sum();
        if energy < best.0 {
            best = (energy, start + SPLIT_WINDOW / 2);
        }
        start += SPLIT_WINDOW / 2;
    }
    best.1.max(1)
}

/// The whole recording in parts that the model decodes one at a time.
pub fn parts(mut samples: &[f32]) -> Vec<&[f32]> {
    let mut parts = Vec::new();
    while samples.len() > BOUND {
        let (part, rest) = samples.split_at(quiet_split(samples));
        parts.push(part);
        samples = rest;
    }
    if !samples.is_empty() {
        parts.push(samples);
    }
    parts
}

/// Cuts what is being said at its pauses.
#[derive(Default)]
pub struct Phrases {
    meter: Meter,
    /// Not yet a whole window.
    unscored: Vec<f32>,
    /// The phrase that is open, or else the silence kept ahead of one.
    held: Vec<f32>,
    speech: usize,
    silence: usize,
}

impl Phrases {
    /// Whether speech was heard whose text is not there yet.
    pub const fn pending(&self) -> bool {
        self.speech >= SPEECH_WINDOWS
    }

    /// Take in what was heard since the last time; what comes back are the phrases that ended.
    pub fn push(&mut self, samples: &[f32]) -> Vec<Vec<f32>> {
        self.unscored.extend_from_slice(samples);
        let whole = self.unscored.len() - self.unscored.len() % WINDOW;
        let scored: Vec<f32> = self.unscored.drain(..whole).collect();
        let mut ended = Vec::new();
        for window in scored.chunks(WINDOW) {
            self.meter.hear(window, Instant::now());
            self.held.extend_from_slice(window);
            if self.meter.loud {
                self.speech += 1;
                self.silence = 0;
            } else if self.speech > 0 {
                self.silence += 1;
            } else if self.held.len() > PREROLL {
                self.held.drain(..self.held.len() - PREROLL);
            }
            if self.pending() && self.silence >= PAUSE_WINDOWS {
                ended.push(std::mem::take(&mut self.held));
                self.speech = 0;
                self.silence = 0;
            } else if self.held.len() >= BOUND {
                let rest = self.held.split_off(quiet_split(&self.held));
                ended.push(std::mem::replace(&mut self.held, rest));
            }
        }
        ended
    }
}

/// Chinese and Japanese do not space words, nor after their full-width punctuation.
const fn unspaced(character: char) -> bool {
    matches!(character,
        '\u{3000}'..='\u{303f}'
        | '\u{3040}'..='\u{30ff}'
        | '\u{3400}'..='\u{4dbf}'
        | '\u{4e00}'..='\u{9fff}'
        | '\u{f900}'..='\u{faff}'
        | '\u{ff00}'..='\u{ff9f}'
        | '\u{ffe0}'..='\u{ffef}'
        | '\u{20000}'..='\u{3ffff}')
}

/// Put `text` after `before`, with the space that dictation has between them.
pub fn append(before: &mut String, text: &str) {
    if let (Some(last), Some(first)) = (before.chars().next_back(), text.chars().next())
        && !(last.is_whitespace()
            || first.is_whitespace()
            || unspaced(last)
            || unspaced(first)
            || ",.;:!?%)]}\u{201d}\u{2019}\u{bb}".contains(first)
            || "([{\u{201c}\u{2018}\u{ab}\u{201e}".contains(last))
    {
        before.push(' ');
    }
    before.push_str(text);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pause_after_speech_ends_a_phrase() {
        let mut phrases = Phrases::default();
        // A second of silence is not a phrase.
        assert_eq!(phrases.push(&vec![0.0; RATE]).len(), 0);
        assert!(!phrases.pending());
        assert_eq!(phrases.push(&vec![0.5; RATE]).len(), 0);
        assert!(phrases.pending());
        let ended = phrases.push(&vec![0.0; RATE * 2]);
        assert_eq!(ended.len(), 1);
        // The speech, the silence kept ahead of it, and the pause that ended it.
        assert!(ended[0].len() > RATE && ended[0].len() < RATE * 3);
        assert!(!phrases.pending());
        // A click alone waits for the speech after it.
        assert_eq!(phrases.push(&vec![0.5; WINDOW]).len(), 0);
        assert_eq!(phrases.push(&vec![0.0; RATE * 2]).len(), 0);
    }

    #[test]
    fn a_long_recording_is_cut_at_its_quietest_places() {
        let mut samples = vec![0.5; BOUND * 2];
        let quiet = BOUND - RATE;
        samples[quiet..quiet + SPLIT_WINDOW].fill(0.0);
        let parts = parts(&samples);
        assert_eq!(parts.len(), 3);
        assert!(parts[0].len().abs_diff(quiet + SPLIT_WINDOW / 2) <= SPLIT_WINDOW);
        assert!(parts.iter().all(|part| part.len() <= BOUND));
        assert_eq!(
            parts.iter().map(|part| part.len()).sum::<usize>(),
            samples.len()
        );
    }

    #[test]
    fn words_are_spaced_but_not_japanese() {
        let mut text = String::new();
        for part in ["Hello", "there", ".", "これは", "テスト"] {
            append(&mut text, part);
        }
        assert_eq!(text, "Hello there.これはテスト");
    }
}
