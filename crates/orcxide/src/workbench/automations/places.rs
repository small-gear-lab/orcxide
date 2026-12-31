//! The sub-pages of Automations as places that Back and Forward go to, as in Orca.
// Ported from src/renderer/src/store/slices/ui/automations-page-history.ts of Orca
// (https://github.com/stablyai/orca), commit 219953a35e.
// Copyright (c) 2026 Lovecast Inc., MIT License: see licenses/orca-MIT.txt.

use gpui_kit::{Context, Window};

use super::super::{Overlay, Visit, Workbench};
use crate::automations::Run;

/// The runs of one automation, or of all, on their page, listed, or with one of them open.
#[derive(Debug, Clone)]
pub(in crate::workbench) struct Place {
    of: Option<String>,
    listed: bool,
    opened: Option<(String, Run)>,
}

/// The automation, the id and the time of a run.
type Named<'a> = (&'a str, &'a str, i64);

impl Place {
    /// What makes it another place: a run that goes on is still the same one.
    fn key(&self) -> (Option<&str>, bool, Option<Named<'_>>) {
        let opened = self.opened.as_ref();
        let opened = opened.map(|(name, run)| (name.as_str(), run.id.as_str(), run.at));
        (self.of.as_deref(), self.listed, opened)
    }
}

impl PartialEq for Place {
    fn eq(&self, other: &Self) -> bool {
        self.key() == other.key()
    }
}

impl Eq for Place {}

impl Visit {
    /// Whether this is `page` or a place on it.
    pub(in crate::workbench) fn is_on(&self, page: Overlay) -> bool {
        match self {
            Self::Page(shown) => *shown == page,
            Self::Runs(_) => page == Overlay::Automations,
            Self::Task(_) => page == Overlay::Tasks,
            Self::Workspace(_) => false,
        }
    }

    /// How far down the page of Automations it is.
    fn depth(&self) -> u8 {
        match self {
            Self::Runs(place) => 1 + u8::from(place.listed) + u8::from(place.opened.is_some()) * 2,
            _ => 0,
        }
    }
}

impl Workbench {
    /// Record where the page of Automations is, when that has changed.
    pub(in crate::workbench) fn note_automations_place(&mut self) {
        if self.overlay != Some(Overlay::Automations) || self.automations.form.is_some() {
            return;
        }
        let now =
            self.automations
                .shown
                .as_ref()
                .map_or(Visit::Page(Overlay::Automations), |shown| {
                    Visit::Runs(Box::new(Place {
                        of: shown.of.clone(),
                        listed: shown.listed,
                        opened: shown.opened_run(),
                    }))
                });
        let (places, at) = &mut self.switching.history;
        let Some(current) = places.get(*at) else {
            return;
        };
        if !current.is_on(Overlay::Automations) || *current == now {
            return;
        }
        // Going up to where one came from steps back, so that Forward still leads to what was left.
        if now.depth() < current.depth() && *at > 0 && places[*at - 1] == now {
            *at -= 1;
            return;
        }
        self.record_visit(now);
    }

    /// Show a place on the page of Automations, or its list.
    pub(in crate::workbench) fn show_automations_place(
        &mut self,
        place: Option<Place>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.overlay != Some(Overlay::Automations) {
            // Opening the page records it, which would drop what lies ahead.
            let kept = self.switching.history.clone();
            self.toggle_automations(window, cx);
            self.switching.history = kept;
        }
        let Some(place) = place else {
            self.automations.shown = None;
            self.read_automations();
            return;
        };
        let opened = place.opened.as_ref();
        self.show_runs(place.of, opened.map(|(name, run)| (name.as_str(), run)), cx);
        if let Some(shown) = &mut self.automations.shown {
            shown.listed = place.listed;
        }
    }

    /// Back and Forward do not lead to an automation that was deleted.
    pub(in crate::workbench) fn forget_automation_places(&mut self, name: &str) {
        let (places, at) = &mut self.switching.history;
        let gone = |visit: &Visit| {
            matches!(visit, Visit::Runs(place) if place.of.as_deref() == Some(name)
                || place.opened.as_ref().is_some_and(|(of, _)| of == name))
        };
        let before = places.iter().take(*at + 1).filter(|v| gone(v)).count();
        places.retain(|visit| !gone(visit));
        *at = at
            .saturating_sub(before)
            .min(places.len().saturating_sub(1));
    }
}
