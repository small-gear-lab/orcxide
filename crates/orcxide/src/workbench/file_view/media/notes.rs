//! Notes at moments of a video: a numbered pin or box on a frame, and the words they reach an agent as.
//!
//! Ported from `components/native-chat/media/notes/native-chat-media-notes.ts`,
//! `components/native-chat/media/notes/video/video-tab-notes-text.ts`,
//! `components/native-chat/media/notes/video/native-chat-video-frames.ts` and
//! `components/native-chat/media/notes/video/native-chat-video-seek.ts` under `src/renderer/src` of Orca, at commit
//! `ac959917b`. Copyright (c) 2026 Lovecast Inc., MIT license: see `licenses/orca-MIT.txt`.

use std::fmt::Write as _;

/// Characters one note may hold.
pub const LONGEST: usize = 2000;
/// From here on a note says how long it is.
pub const LONG: usize = LONGEST - 200;
/// Frames of a video that may have notes.
pub const MOST_FRAMES: usize = 8;
/// A drag shorter than this, of the width and height of the picture, is a pin.
const SHORTEST_BOX: f32 = 0.01;
/// A seek this close to a noted frame lands on it: about one frame of 30 a second.
const ONE_FRAME: f64 = 1.0 / 30.0;
/// A drag snaps to a noted frame from at most this far, however long the video.
const FARTHEST_SNAP: f64 = 0.5;
/// A drag that lands this many pixels from a tick lands on its frame.
const TICK_SNAP: f64 = 6.0;

/// Where on the picture, from its left top, as parts of its width and height.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Mark {
    Pin {
        x: f32,
        y: f32,
    },
    Box {
        x: f32,
        y: f32,
        width: f32,
        height: f32,
    },
}

impl Mark {
    /// The mark of a press at `from` that was let go at `to`.
    pub fn dragged(from: (f32, f32), to: (f32, f32)) -> Self {
        let clamped = |value: f32| value.clamp(0.0, 1.0);
        let (x, y) = (clamped(from.0.min(to.0)), clamped(from.1.min(to.1)));
        let width = clamped(from.0.max(to.0)) - x;
        let height = clamped(from.1.max(to.1)) - y;
        if width < SHORTEST_BOX && height < SHORTEST_BOX {
            Self::Pin {
                x: clamped(from.0),
                y: clamped(from.1),
            }
        } else {
            Self::Box {
                x,
                y,
                width,
                height,
            }
        }
    }

    pub const fn corner(self) -> (f32, f32) {
        match self {
            Self::Pin { x, y } | Self::Box { x, y, .. } => (x, y),
        }
    }

    /// The words for where it is.
    fn words(self) -> String {
        let point = |x: f32, y: f32| {
            format!(
                "({}%, {}%)",
                (f64::from(x) * 100.0).round(),
                (f64::from(y) * 100.0).round()
            )
        };
        match self {
            Self::Pin { x, y } => format!("pin at {}", point(x, y)),
            Self::Box {
                x,
                y,
                width,
                height,
            } => format!(
                "box from {} to {}",
                point(x, y),
                point(x + width, y + height)
            ),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Note {
    pub id: u64,
    pub text: String,
    pub mark: Mark,
    /// Seconds into the video.
    pub time: f64,
}

/// A time to the millisecond, so that the same paused frame always matches.
#[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
pub fn milliseconds(time: f64) -> u64 {
    (time * 1000.0).round().max(0.0) as u64
}

pub fn same_frame(one: f64, other: f64) -> bool {
    milliseconds(one) == milliseconds(other)
}

/// The times of the noted frames, in order.
pub fn frames(notes: &[Note]) -> Vec<f64> {
    let mut times: Vec<f64> = notes.iter().map(|note| note.time).collect();
    times.sort_by(f64::total_cmp);
    times.dedup_by(|one, other| same_frame(*one, *other));
    times
}

/// Whether a note at `time` would be of one frame too many.
pub fn frame_too_many(notes: &[Note], time: f64) -> bool {
    let frames = frames(notes);
    frames.len() >= MOST_FRAMES && !frames.iter().any(|&at| same_frame(at, time))
}

/// "0:02", "0:02.4", "0:02.41" or "0:02.413": the time cut, not rounded, to `digits` after the second.
pub fn time_text(time: f64, digits: usize) -> String {
    let all = milliseconds(time);
    let whole = all / 1000;
    let mut text = format!("{}:{:02}", whole / 60, whole % 60);
    if digits > 0 {
        let fraction = format!("{:03}", all % 1000);
        let _ = write!(text, ".{}", &fraction[..digits.min(3)]);
    }
    text
}

/// The fewest digits that give every noted frame its own time.
pub fn time_digits(notes: &[Note]) -> usize {
    let times: Vec<u64> = frames(notes).into_iter().map(milliseconds).collect();
    (0..3)
        .find(|&digits| {
            let unit = 10_u64.pow(3 - digits);
            let mut shown: Vec<u64> = times.iter().map(|time| time / unit).collect();
            shown.dedup();
            shown.len() == times.len()
        })
        .map_or(3, |digits| digits as usize)
}

/// A name as one line, so that it can never start a line of its own.
fn one_line(name: &str) -> String {
    let mut line = String::new();
    let mut controls = false;
    for letter in name.chars() {
        if letter.is_control() {
            if !controls {
                line.push(' ');
            }
            controls = true;
        } else {
            controls = false;
            line.push(letter);
        }
    }
    line
}

/// The words the agent receives: each noted frame in time order with its notes, which keep their numbers, their
/// places among all notes.
pub fn text(file: &str, notes: &[Note]) -> String {
    if notes.is_empty() {
        return String::new();
    }
    let digits = time_digits(notes);
    let mut text = format!("Notes on {}:", one_line(file));
    for time in frames(notes) {
        let _ = write!(text, "\nAt {}:", time_text(time, digits));
        for (at, note) in notes.iter().enumerate() {
            if same_frame(note.time, time) {
                let words = note.text.trim().replace("\r\n", " ").replace('\n', " ");
                let _ = write!(text, "\n{}. [{}] {words}", at + 1, note.mark.words());
            }
        }
    }
    text
}

/// Where a drag to `to` puts the playhead of a video of `duration` seconds, on a bar of `track` pixels: on a noted
/// frame within a tick's reach of it, else where it was dragged. Keys never snap.
pub fn drag_target(to: f64, noted: &[f64], duration: f64, track: f64) -> f64 {
    let per_pixel = if track > 0.0 && duration > 0.0 {
        duration / track
    } else {
        0.0
    };
    let reach = (per_pixel * TICK_SNAP).clamp(ONE_FRAME, FARTHEST_SNAP);
    noted
        .iter()
        .copied()
        .map(|at| (at, (at - to).abs()))
        .filter(|&(_, gap)| gap <= reach)
        .min_by(|one, other| one.1.total_cmp(&other.1))
        .map_or(to, |(at, _)| at)
}

/// Where a key moves the playhead: a second, with Shift a tenth; the Page keys ten seconds; Home and End the ends.
pub fn key_target(key: &str, shift: bool, time: f64, duration: f64) -> Option<f64> {
    let step = if shift { 0.1 } else { 1.0 };
    let to = match key {
        "left" | "down" => time - step,
        "right" | "up" => time + step,
        "pagedown" => time - 10.0,
        "pageup" => time + 10.0,
        "home" => 0.0,
        "end" => duration,
        _ => return None,
    };
    Some(to.clamp(0.0, duration.max(0.0)))
}

/// Steps that can be undone.
const MOST_STEPS: usize = 50;

/// The notes of one video, where each change can be undone and redone.
#[derive(Debug, Default)]
pub struct Book {
    notes: Vec<Note>,
    past: Vec<Vec<Note>>,
    future: Vec<Vec<Note>>,
    next: u64,
}

impl Book {
    pub fn notes(&self) -> &[Note] {
        &self.notes
    }

    fn step(&mut self) {
        if self.past.len() == MOST_STEPS {
            self.past.remove(0);
        }
        self.past.push(self.notes.clone());
        self.future.clear();
    }

    /// An id for a note that is being made.
    pub const fn new_id(&mut self) -> u64 {
        self.next += 1;
        self.next
    }

    /// Add `note`, or change the one that has its id. Nothing when it is as it was.
    pub fn put(&mut self, note: Note) {
        let at = self.notes.iter().position(|other| other.id == note.id);
        if at.is_some_and(|at| self.notes[at] == note) {
            return;
        }
        self.step();
        match at {
            Some(at) => self.notes[at] = note,
            None => self.notes.push(note),
        }
    }

    pub fn remove(&mut self, id: u64) {
        if self.notes.iter().any(|note| note.id == id) {
            self.step();
            self.notes.retain(|note| note.id != id);
        }
    }

    pub const fn can_undo(&self) -> bool {
        !self.past.is_empty()
    }

    pub fn undo(&mut self) {
        if let Some(before) = self.past.pop() {
            self.future.push(std::mem::replace(&mut self.notes, before));
        }
    }

    pub fn redo(&mut self) {
        if let Some(after) = self.future.pop() {
            self.past.push(std::mem::replace(&mut self.notes, after));
        }
    }

    /// Forget all of them, as when they arrived where they were sent.
    pub fn clear(&mut self) {
        self.notes.clear();
        self.past.clear();
        self.future.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn note(text: &str, mark: Mark, time: f64) -> Note {
        Note {
            id: 0,
            text: text.to_owned(),
            mark,
            time,
        }
    }

    #[test]
    fn a_short_drag_is_a_pin() {
        assert_eq!(
            Mark::dragged((0.5, 0.5), (0.505, 0.5)),
            Mark::Pin { x: 0.5, y: 0.5 }
        );
        assert_eq!(
            Mark::dragged((0.75, 0.5), (0.25, 1.5)),
            Mark::Box {
                x: 0.25,
                y: 0.5,
                width: 0.5,
                height: 0.5
            }
        );
    }

    #[test]
    fn the_notes_reach_the_agent_by_frame_in_time_order() {
        let pin = Mark::Pin { x: 0.1, y: 0.25 };
        let boxed = Mark::Box {
            x: 0.0,
            y: 0.0,
            width: 0.5,
            height: 0.5,
        };
        let notes = [
            note("later", pin, 62.5),
            note(" two\nlines ", boxed, 2.4),
            note("same frame", pin, 2.4),
        ];
        assert_eq!(
            text("demo\n.mp4", &notes),
            "Notes on demo .mp4:\nAt 0:02:\n2. [box from (0%, 0%) to (50%, 50%)] two lines\n\
             3. [pin at (10%, 25%)] same frame\nAt 1:02:\n1. [pin at (10%, 25%)] later"
        );
        assert_eq!(text("demo.mp4", &[]), "");
    }

    #[test]
    fn times_take_as_many_digits_as_tell_the_frames_apart() {
        let pin = Mark::Pin { x: 0.0, y: 0.0 };
        let notes = [note("a", pin, 2.41), note("b", pin, 2.47)];
        assert_eq!(time_digits(&notes), 2);
        assert_eq!(time_text(2.479, 2), "0:02.47");
        assert_eq!(time_digits(&notes[..1]), 0);
    }

    #[test]
    fn a_drag_near_a_tick_lands_on_it_and_a_key_does_not() {
        assert!((drag_target(10.2, &[10.0], 100.0, 500.0) - 10.0).abs() < f64::EPSILON);
        assert!((drag_target(11.0, &[10.0], 100.0, 500.0) - 11.0).abs() < f64::EPSILON);
        assert_eq!(key_target("right", true, 1.0, 1.05), Some(1.05));
        assert_eq!(key_target("home", false, 1.0, 2.0), Some(0.0));
        assert_eq!(key_target("a", false, 1.0, 2.0), None);
    }

    #[test]
    fn a_note_that_was_removed_or_changed_comes_back() {
        let pin = Mark::Pin { x: 0.0, y: 0.0 };
        let mut book = Book::default();
        let mut first = note("a", pin, 1.0);
        first.id = book.new_id();
        book.put(first.clone());
        book.put(first.clone());
        first.text = "b".to_owned();
        book.put(first.clone());
        book.remove(first.id);
        assert_eq!(book.notes().len(), 0);
        book.undo();
        assert_eq!(book.notes()[0].text, "b");
        book.undo();
        assert_eq!(book.notes()[0].text, "a");
        book.redo();
        assert_eq!(book.notes()[0].text, "b");
        book.undo();
        book.undo();
        assert!(book.notes().is_empty() && !book.can_undo());
    }
}
