//! The details of a task as places that Back and Forward go to, as in Orca.
// Ported from src/renderer/src/store/slices/ui/workspace-navigation-history.ts of Orca
// (https://github.com/stablyai/orca), commit 219953a35ee.
// Copyright (c) 2026 Lovecast Inc., MIT License: see licenses/orca-MIT.txt.

use std::path::PathBuf;

use gpui_kit::{Context, Window};

use super::{Overlay, Visit, Workbench};
use crate::github::hosted::item::Reference;
use crate::github::item::Target;
use crate::github::trackers::Tracker;

/// What is open on the Tasks page.
#[derive(Debug, Clone)]
pub(super) enum Place {
    /// An issue or a pull request of GitHub.
    Item(Target, PathBuf),
    /// An issue of Linear or Jira.
    Ticket(Tracker, String),
    /// A merge request or an issue of GitLab.
    GitLab(Reference, Option<String>, PathBuf),
}

impl PartialEq for Place {
    fn eq(&self, other: &Self) -> bool {
        // The directory that one is asked from does not make it another one.
        match (self, other) {
            (Self::Item(one, _), Self::Item(two, _)) => one == two,
            (Self::Ticket(one, a), Self::Ticket(two, b)) => one == two && a == b,
            (Self::GitLab(one, a, _), Self::GitLab(two, b, _)) => one == two && a == b,
            _ => false,
        }
    }
}

impl Eq for Place {}

impl Workbench {
    fn task_place(&self) -> Option<Place> {
        let review = &self.review;
        let gitlab = review.gitlab.as_ref().map(|page| {
            Place::GitLab(page.reference, page.project.clone(), page.directory.clone())
        });
        let ticket = review.ticket.as_ref();
        let ticket = ticket.map(|shown| Place::Ticket(shown.tracker, shown.key.clone()));
        let item = review.open.as_ref();
        let item = item.map(|open| Place::Item(open.target.clone(), open.directory.clone()));
        gitlab.or(ticket).or(item)
    }

    /// Record what is open on the Tasks page, when that has changed.
    pub(super) fn note_task_place(&mut self) {
        if self.overlay != Some(Overlay::Tasks) {
            return;
        }
        let now = self
            .task_place()
            .map_or(Visit::Page(Overlay::Tasks), |place| {
                Visit::Task(Box::new(place))
            });
        let (places, at) = &mut self.switching.history;
        let Some(current) = places.get(*at) else {
            return;
        };
        if !current.is_on(Overlay::Tasks) || *current == now {
            return;
        }
        // Going back to the list by hand steps back, so that Forward still leads to what was left.
        if matches!(now, Visit::Page(_)) && *at > 0 && places[*at - 1] == now {
            *at -= 1;
            return;
        }
        self.record_visit(now);
    }

    /// Show the list of the Tasks page, or what was open on it.
    pub(super) fn show_task_place(
        &mut self,
        place: Option<Place>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.overlay == Some(Overlay::Tasks) {
            // An issue of Linear keeps what was typed when it is left, and may ask about that first.
            if self.review.ticket.is_some() {
                self.close_ticket(window, cx);
                if self.review.ticket.is_some() {
                    return;
                }
            }
            self.review.open = None;
            self.review.gitlab = None;
            self.review.said = None;
        } else {
            // Opening the page records it, which would drop what lies ahead.
            let kept = self.switching.history.clone();
            self.toggle_tasks(window, cx);
            self.switching.history = kept;
        }
        match place {
            None => self.focus_active(window, cx),
            Some(Place::Item(target, directory)) => {
                self.open_item(target, directory, window, cx);
            }
            Some(Place::Ticket(tracker, key)) => self.open_ticket(tracker, key, window, cx),
            Some(Place::GitLab(reference, project, directory)) => {
                self.open_gitlab(reference, project, directory, window, cx);
            }
        }
    }
}
