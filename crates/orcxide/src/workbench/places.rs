//! The places that the cursor left, for going back and forward. A list for each workspace.
//!
//! Ported from Orca (<https://github.com/stablyai/orca>), commit 482c3f763:
//!   src/renderer/src/lib/editor/navigation/navigation-history.ts
//! Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

use std::path::PathBuf;

/// The most places that are kept each way.
const MOST: usize = 60;
/// A move of so few lines in a file is not a place that was left.
const NEAR: u32 = 8;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Place {
    pub(super) path: PathBuf,
    /// Both counted from 1.
    pub(super) line: u32,
    pub(super) column: u32,
}

#[derive(Default)]
pub(super) struct Places {
    back: Vec<Place>,
    forward: Vec<Place>,
    current: Option<Place>,
}

fn push(list: &mut Vec<Place>, place: Place) {
    list.push(place);
    if list.len() > MOST {
        list.remove(0);
    }
}

impl Places {
    /// The cursor is here now.
    pub(super) fn record(&mut self, place: &Place) {
        let Some(before) = self.current.replace(place.clone()) else {
            return;
        };
        if &before == place || before.path == place.path && before.line.abs_diff(place.line) <= NEAR
        {
            return;
        }
        push(&mut self.back, before);
        self.forward.clear();
    }

    /// Where to go back to from `here`, which is what is looked at.
    pub(super) fn back(&mut self, here: Option<Place>) -> Option<Place> {
        // Another file was chosen without the cursor being there yet: its place is returned to first.
        let elsewhere = here
            .as_ref()
            .zip(self.current.as_ref())
            .is_some_and(|(here, current)| here.path != current.path);
        let target = if elsewhere {
            self.current.clone()?
        } else {
            self.back.pop()?
        };
        if let Some(from) = here.or_else(|| self.current.clone()) {
            push(&mut self.forward, from);
        }
        self.current = Some(target.clone());
        Some(target)
    }

    pub(super) fn forward(&mut self, here: Option<Place>) -> Option<Place> {
        let target = self.forward.pop()?;
        if let Some(from) = here.or_else(|| self.current.clone()) {
            push(&mut self.back, from);
        }
        self.current = Some(target.clone());
        Some(target)
    }
}

#[cfg(test)]
mod tests {
    use super::{Place, Places};

    fn at(file: &str, line: u32) -> Place {
        Place {
            path: file.into(),
            line,
            column: 1,
        }
    }

    #[test]
    fn places_far_apart_are_returned_to_and_near_ones_are_one() {
        let mut places = Places::default();
        for place in [at("a", 1), at("a", 5), at("a", 40), at("b", 2)] {
            places.record(&place);
        }
        assert_eq!(places.back(Some(at("b", 2))), Some(at("a", 40)));
        assert_eq!(places.back(Some(at("a", 40))), Some(at("a", 5)));
        assert_eq!(places.back(Some(at("a", 5))), None);
        assert_eq!(places.forward(Some(at("a", 5))), Some(at("a", 40)));
        // A new place ends the way forward.
        places.record(&at("c", 1));
        assert_eq!(places.forward(Some(at("c", 1))), None);
        assert_eq!(places.back(Some(at("d", 3))), Some(at("c", 1)));
    }
}
