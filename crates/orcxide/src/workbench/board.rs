// The board where a card is dragged to another column, or to the target that pins it, follows Orca
// (https://github.com/stablyai/orca), commit f1b336028:
//   src/renderer/src/components/sidebar/workspace-board/drag/WorkspaceKanbanPinDropTarget.tsx
//   src/renderer/src/components/sidebar/workspace-board/drag/use-workspace-kanban-card-pointer-drag.ts
//   src/renderer/src/components/sidebar/workspace-board/viewport/WorkspaceKanbanStatusLane.tsx
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! Every workspace as a card, in a column for its status.

use crate::config::BoardConfig;
use std::path::PathBuf;

use gpui_kit::assets::IconName;
use gpui_kit::component::{ActiveTheme as _, Icon};
use gpui_kit::*;
use orcxide_core::{Details, Status};

use super::Workbench;
use super::details::name_of;
use super::tours::TourTarget;
use crate::backend::Change;
use crate::i18n::tr;

/// The column a card goes to from that of `status`, `step` columns further, if there is one.
fn beside(board: &BoardConfig, status: Status, step: isize) -> Option<Status> {
    let status = board.column(status);
    let at = board.statuses.iter().position(|s| s.id == status)?;
    let at = at.checked_add_signed(step)?;
    board.statuses.get(at).map(|s| s.id)
}

struct Card {
    path: PathBuf,
    title: String,
    comment: Option<String>,
    pinned: bool,
}

/// A card while it is dragged; it is drawn under the pointer.
#[derive(Clone)]
struct DraggedCard {
    path: PathBuf,
    title: SharedString,
}

impl Render for DraggedCard {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .p_2()
            .rounded_md()
            .border_1()
            .border_color(cx.theme().border)
            .bg(cx.theme().background)
            .text_sm()
            .child(self.title.clone())
    }
}

impl Workbench {
    #[cfg(test)]
    pub(super) fn status_of(&self, path: &PathBuf) -> Option<Status> {
        let mut projects = self.sidebar.projects.iter();
        projects.find_map(|project| project.details.get(path).map(|d| d.status))
    }

    fn cards(&self, status: Status, cx: &App) -> Vec<Card> {
        self.groups(cx)
            .iter()
            .flat_map(|group| &group.entries)
            .filter_map(|entry| {
                let project = &self.sidebar.projects[entry.project];
                let worktree = &project.worktrees[entry.place];
                let details = project.details.get(&worktree.path);
                let own = details.map_or_default(|d| d.status);
                if self.prefs.board.column(own) != status {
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
                    pinned: details.is_some_and(|d| d.pinned),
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
        let details = self.details_of(&path);
        let Some(status) = beside(&self.prefs.board, details.status, step) else {
            return;
        };
        self.keep_details(path, Details { status, ..details }, window, cx);
    }

    /// A card that was let go over the column of `status`.
    fn drop_in_column(
        &mut self,
        path: PathBuf,
        status: Status,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        let details = self.details_of(&path);
        if details.status != status {
            self.keep_details(path, Details { status, ..details }, window, cx);
        }
    }

    /// A card that was let go over the target that pins; its status stays.
    fn drop_on_pin(&mut self, path: PathBuf, window: &Window, cx: &mut Context<Self>) {
        let details = self.details_of(&path);
        if !details.pinned {
            let pinned = true;
            self.keep_details(path, Details { pinned, ..details }, window, cx);
        }
    }

    pub(super) fn details_of(&self, path: &PathBuf) -> Details {
        self.sidebar
            .projects
            .iter()
            .find_map(|project| project.details.get(path))
            .cloned()
            .unwrap_or_default()
    }

    fn keep_details(
        &mut self,
        path: PathBuf,
        details: Details,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        let change = Change::Details { path, details };
        self.change(change, window, cx, |_, _, _, _| {});
    }

    pub(super) fn board(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let mut number = 0;
        let board = &self.prefs.board;
        let columns = board.statuses.iter().map(|defined| {
            let status = defined.id;
            let cards: Vec<AnyElement> = self
                .cards(status, cx)
                .into_iter()
                .map(|card| {
                    number += 1;
                    Self::card(number, board, status, card, cx)
                })
                .collect();
            let column = Self::column(status, board.name_of(status), cards, cx);
            if status == Status::DONE {
                return div()
                    .relative()
                    .flex()
                    .flex_1()
                    .min_w_0()
                    .child(column)
                    .child(self.tour_anchor(TourTarget::BoardDone))
                    .into_any_element();
            }
            column
        });
        let columns: Vec<AnyElement> = columns.collect();
        let pin = div()
            .id("board-pin")
            .debug_selector(|| "board-pin".to_owned())
            .flex()
            .flex_none()
            .items_center()
            .gap_2()
            .px_3()
            .py_1()
            .rounded_md()
            .border_1()
            .border_dashed()
            .border_color(cx.theme().border)
            .text_xs()
            .text_color(cx.theme().muted_foreground)
            .drag_over::<DraggedCard>(Self::drop_mark)
            .on_drop(cx.listener(|this, card: &DraggedCard, window, cx| {
                this.drop_on_pin(card.path.clone(), window, cx);
            }))
            .child(Icon::new(IconName::Pin).size_3p5())
            .child(div().font_weight(FontWeight::MEDIUM).child(tr("Pinned")))
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .child(tr("Drop here to pin without changing status.")),
            );
        div()
            .id("board")
            .track_focus(&self.overlay_focus)
            .size_full()
            .p_2()
            .flex()
            .flex_col()
            .gap_2()
            .text_sm()
            .child(pin)
            .child(
                div()
                    .relative()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_h_0()
                    .child(
                        div()
                            .id("board-columns")
                            .flex_1()
                            .min_h_0()
                            .flex()
                            .gap_2()
                            .overflow_y_scroll()
                            .children(columns),
                    )
                    .child(self.tour_anchor(TourTarget::BoardColumns)),
            )
    }

    /// How the place under a dragged card is marked.
    fn drop_mark(
        style: StyleRefinement,
        _: &DraggedCard,
        _: &mut Window,
        cx: &mut App,
    ) -> StyleRefinement {
        style
            .bg(cx.theme().drop_target)
            .border_color(cx.theme().ring)
    }

    fn column(
        status: Status,
        name: String,
        cards: Vec<AnyElement>,
        cx: &Context<Self>,
    ) -> AnyElement {
        let empty = cards.is_empty().then(|| {
            div()
                .py_4()
                .text_center()
                .text_xs()
                .text_color(cx.theme().muted_foreground)
                .child(tr("Empty"))
        });
        div()
            .id(SharedString::from(status.id().to_owned()))
            .debug_selector(move || format!("column-{}", status.id()))
            .flex_1()
            .min_w_0()
            .min_h_full()
            .flex()
            .flex_col()
            .gap_2()
            .p_1()
            .rounded_md()
            .border_1()
            .border_color(transparent_black())
            .drag_over::<DraggedCard>(Self::drop_mark)
            .on_drop(cx.listener(move |this, card: &DraggedCard, window, cx| {
                this.drop_in_column(card.path.clone(), status, window, cx);
            }))
            .child(div().font_weight(FontWeight::BOLD).child(name))
            .children(cards)
            .children(empty)
            .into_any_element()
    }

    fn card(
        number: usize,
        board: &BoardConfig,
        status: Status,
        card: Card,
        cx: &Context<Self>,
    ) -> AnyElement {
        let arrow = |id: &'static str, label: &'static str, step: isize| {
            let path = card.path.clone();
            beside(board, status, step).map(|_| {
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
        let dragged = DraggedCard {
            path: card.path.clone(),
            title: card.title.clone().into(),
        };
        let pinned = card.pinned.then(|| Icon::new(IconName::Pin).size_3());
        let path = card.path;
        div()
            .id(("card", number))
            .debug_selector(move || format!("card-{number}"))
            .p_2()
            .rounded_md()
            .border_1()
            .border_color(cx.theme().border)
            .flex()
            .flex_col()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_1()
                    .children(pinned)
                    .child(div().min_w_0().child(card.title)),
            )
            .children(card.comment.map(|comment| div().text_xs().child(comment)))
            .child(arrows)
            .on_drag(dragged, |dragged, _, _, cx| cx.new(|_| dragged.clone()))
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
    use crate::config::BoardConfig;

    #[test]
    fn a_card_stays_on_the_board() {
        let board = BoardConfig::default();
        assert_eq!(beside(&board, Status::TODO, -1), None);
        assert_eq!(beside(&board, Status::TODO, 1), Some(Status::IN_PROGRESS));
        assert_eq!(beside(&board, Status::DONE, 1), None);
    }
}
