//! Every workspace as a card, in a column for its status.

use std::path::PathBuf;

use gpui_kit::*;
use orcxide_core::{Details, Status};

use super::Workbench;
use super::details::{arrange, name_of};
use crate::backend::Change;

/// The column a card goes to from `status`, `step` columns further, if there is one.
fn beside(status: Status, step: isize) -> Option<Status> {
    let at = Status::ALL.iter().position(|s| *s == status)?;
    Status::ALL.get(at.checked_add_signed(step)?).copied()
}

struct Card {
    path: PathBuf,
    title: String,
    comment: Option<String>,
}

impl Workbench {
    #[cfg(test)]
    pub(super) fn status_of(&self, path: &PathBuf) -> Option<Status> {
        let mut projects = self.sidebar.projects.iter();
        projects.find_map(|project| project.details.get(path).map(|d| d.status))
    }

    fn cards(&self, status: Status) -> Vec<Card> {
        self.sidebar
            .projects
            .iter()
            .flat_map(|project| {
                arrange(project, self.sidebar.filter(), self.sidebar.sort())
                    .into_iter()
                    .filter_map(move |(_, worktree)| {
                        let details = project.details.get(&worktree.path);
                        if details.map_or_default(|d| d.status) != status {
                            return None;
                        }
                        Some(Card {
                            path: worktree.path.clone(),
                            title: format!(
                                "{} — {}",
                                name_of(project, worktree),
                                project.repository.name
                            ),
                            comment: details.and_then(|d| d.comment.clone()),
                        })
                    })
            })
            .collect()
    }

    /// Move a workspace to the column beside its own.
    pub(super) fn move_card(
        &mut self,
        path: PathBuf,
        step: isize,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        let details = self
            .sidebar
            .projects
            .iter()
            .find_map(|project| project.details.get(&path))
            .cloned()
            .unwrap_or_default();
        let Some(status) = beside(details.status, step) else {
            return;
        };
        let change = Change::Details {
            path,
            details: Details { status, ..details },
        };
        self.change(change, window, cx, |_, _, _, _| {});
    }

    pub(super) fn board(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let mut number = 0;
        let columns = Status::ALL.map(|status| {
            let cards: Vec<AnyElement> = self
                .cards(status)
                .into_iter()
                .map(|card| {
                    number += 1;
                    Self::card(number, status, card, cx)
                })
                .collect();
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap_2()
                .child(div().font_weight(FontWeight::BOLD).child(status.label()))
                .children(cards)
        });
        div()
            .id("board")
            .track_focus(&self.overlay_focus)
            .size_full()
            .p_2()
            .flex()
            .gap_2()
            .text_sm()
            .overflow_y_scroll()
            .children(columns)
    }

    fn card(number: usize, status: Status, card: Card, cx: &Context<Self>) -> AnyElement {
        let arrow = |id: &'static str, label: &'static str, step: isize| {
            let path = card.path.clone();
            beside(status, step).map(|_| {
                div()
                    .id((id, number))
                    .px_2()
                    .child(label)
                    .on_click(cx.listener(move |this, _, window, cx| {
                        cx.stop_propagation();
                        this.move_card(path.clone(), step, window, cx);
                    }))
            })
        };
        let arrows = div()
            .flex()
            .justify_between()
            .children([arrow("left", "‹", -1), arrow("right", "›", 1)].map(|a| div().children(a)));
        let path = card.path;
        div()
            .id(("card", number))
            .p_2()
            .rounded_md()
            .border_1()
            .flex()
            .flex_col()
            .child(card.title)
            .children(card.comment.map(|comment| div().text_xs().child(comment)))
            .child(arrows)
            .on_click(cx.listener(move |this, _, window, cx| {
                this.show_workspace(Some(path.clone()), window, cx);
            }))
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use orcxide_core::Status;

    use super::beside;

    #[test]
    fn a_card_stays_on_the_board() {
        assert_eq!(beside(Status::Todo, -1), None);
        assert_eq!(beside(Status::Todo, 1), Some(Status::InProgress));
        assert_eq!(beside(Status::Done, 1), None);
    }
}
