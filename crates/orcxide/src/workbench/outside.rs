// The notices under a project, the list of what is hidden, the question before the notices are turned off, and their
// words follow Orca (https://github.com/stablyai/orca), commit 544803b9c:
//   src/shared/worktree/visibility/external-worktree-inbox.ts
//   src/shared/worktree/visibility/external-worktree-visibility.ts
//   src/renderer/src/components/sidebar/worktree-list/listing/ImportedWorktreesVisibilityLine.tsx
//   src/renderer/src/components/sidebar/worktree-list/listing/NewExternalWorktreesInboxLine.tsx
//   src/renderer/src/components/sidebar/worktree-list/listing/SuppressExternalWorktreeInboxDialog.tsx
//   src/renderer/src/components/sidebar/worktree-list/listing/imported-worktrees-card-actions.ts
//   src/renderer/src/components/sidebar/workspace-visibility/dialog/WorktreeVisibilityDialogBody.tsx
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! The worktrees that were made outside orcxide and are left out of the sidebar: saying so for each project, and
//! letting them be shown, kept hidden or chosen one by one.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::{ActiveTheme as _, Icon, Sizable as _};
use gpui_kit::*;
use orcxide_core::{OutsideWorktrees, Worktree};

use super::Workbench;
use super::sidebar::small;
use crate::backend::Change;
use crate::i18n::{tr, trf};

/// How many places the unfolded notice names, how many worktrees of each, and from how many there is a search.
const PLACES: usize = 5;
const PREVIEW: usize = 3;
const SEARCHED: usize = 10;

#[derive(Default)]
pub(super) struct Outside {
    /// What is left out of each project.
    pub(super) hidden: BTreeMap<PathBuf, Vec<Worktree>>,
    /// The projects whose notice is unfolded, and the places of it that are shown in full.
    unfolded: BTreeSet<PathBuf>,
    full: BTreeSet<PathBuf>,
    /// The project whose list of worktrees is open, with its search.
    pub(super) list: Option<(PathBuf, Entity<InputState>, FocusHandle)>,
    /// The project whose notices are about to be turned off.
    pub(super) suppressing: Option<PathBuf>,
}

/// What a project says of its hidden worktrees.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Notice {
    None,
    /// The first time: all of them, to show or keep hidden.
    Found(usize),
    /// Later: those that were made since.
    New(usize),
}

pub(super) fn notice(said: &OutsideWorktrees, hidden: &[Worktree]) -> Notice {
    let new = if said.dismissed {
        hidden
            .iter()
            .filter(|w| !said.seen.contains(&w.path))
            .count()
    } else {
        hidden.len()
    };
    match new {
        0 => Notice::None,
        _ if said.suppressed => Notice::None,
        count if said.dismissed => Notice::New(count),
        count => Notice::Found(count),
    }
}

/// What a worktree is called: its branch, else its directory.
fn name_of(worktree: &Worktree) -> String {
    worktree.branch.clone().map_or_else(
        || super::removal::file_name(&worktree.path),
        |branch| {
            branch
                .strip_prefix("refs/heads/")
                .map_or_else(|| branch.clone(), str::to_owned)
        },
    )
}

/// The worktrees by the directory they are in.
fn by_place(worktrees: &[Worktree]) -> Vec<(PathBuf, Vec<&Worktree>)> {
    let mut places: BTreeMap<PathBuf, Vec<&Worktree>> = BTreeMap::new();
    for worktree in worktrees {
        let place = worktree.path.parent().unwrap_or(&worktree.path);
        places.entry(place.to_owned()).or_default().push(worktree);
    }
    places.into_iter().collect()
}

impl Workbench {
    /// Change what was said about the outside worktrees of a project, and list again.
    fn say_outside(
        &mut self,
        repository: &Path,
        say: impl FnOnce(&mut OutsideWorktrees),
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        let Some(project) = self.project_at(repository) else {
            return;
        };
        let name = project.repository.name.clone();
        let mut settings = project.repository.settings.clone();
        say(&mut settings.outside);
        let change = Change::Configure {
            repository: repository.to_owned(),
            name,
            settings: Box::new(settings),
        };
        self.change(change, window, cx, |_, _, _, _| {});
    }

    /// Whether the worktrees made outside are shown for this project.
    fn shows_outside(&self, repository: &Path) -> bool {
        let said = self
            .project_at(repository)
            .and_then(|p| p.repository.settings.outside.show);
        said.unwrap_or_else(|| self.external_places().is_none_or(|(hide, _)| !hide))
    }

    /// The words of the entry of a project's menu that opens the list.
    pub(super) fn outside_menu_label(&self, repository: &Path) -> &'static str {
        if self.shows_outside(repository) {
            "Hide non-orcxide worktrees"
        } else {
            "Show hidden worktrees"
        }
    }

    pub(super) fn open_outside_list(
        &mut self,
        repository: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let search = cx.new(|cx| InputState::new(window, cx));
        // The list takes the keys, or its search where there is one: Escape closes it.
        let focus = cx.focus_handle();
        let count = self
            .sidebar
            .outside
            .hidden
            .get(&repository)
            .map_or(0, Vec::len);
        if count >= SEARCHED {
            search.update(cx, |search, cx| search.focus(window, cx));
        } else {
            focus.focus(window, cx);
        }
        self.sidebar.outside.list = Some((repository, search, focus));
        cx.notify();
    }

    fn close_outside(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.sidebar.outside.list = None;
        self.sidebar.outside.suppressing = None;
        self.focus_active(window, cx);
        cx.notify();
    }

    /// Keep them hidden: only those made from now on are spoken of.
    fn keep_outside_hidden(&mut self, repository: &Path, window: &Window, cx: &mut Context<Self>) {
        let hidden = self.sidebar.outside.hidden.get(repository);
        let seen: Vec<PathBuf> =
            hidden.map_or_default(|h| h.iter().map(|w| w.path.clone()).collect());
        self.say_outside(
            repository,
            |said| {
                said.dismissed = true;
                said.see(seen);
            },
            window,
            cx,
        );
    }

    /// The notice under the row of a project.
    pub(super) fn outside_notice(&self, number: usize, cx: &Context<Self>) -> Option<AnyElement> {
        let repository = &self.sidebar.projects[number].repository;
        let hidden = self.sidebar.outside.hidden.get(&repository.path)?;
        match notice(&repository.settings.outside, hidden) {
            Notice::None => None,
            Notice::Found(_) => Some(self.found_card(number, repository.path.clone(), hidden, cx)),
            Notice::New(count) => Some(Self::new_line(number, repository.path.clone(), count, cx)),
        }
    }

    fn found_card(
        &self,
        number: usize,
        repository: PathBuf,
        hidden: &[Worktree],
        cx: &Context<Self>,
    ) -> AnyElement {
        let theme = cx.theme();
        let open = self.sidebar.outside.unfolded.contains(&repository);
        let count = hidden.len().to_string();
        let words = if hidden.len() == 1 {
            trf("Hiding {} discovered worktree", &[&count])
        } else {
            trf("Hiding {} discovered worktrees", &[&count])
        };
        let chevron = if open {
            IconName::ChevronDown
        } else {
            IconName::ChevronRight
        };
        let toggled = repository.clone();
        let kept = repository.clone();
        let head = div()
            .flex()
            .items_center()
            .gap_1()
            .child(div().min_w_0().truncate().child(words))
            .child(
                small(("outside-open", number), chevron)
                    .debug_selector(move || format!("outside-open-{number}"))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        let unfolded = &mut this.sidebar.outside.unfolded;
                        if !unfolded.remove(&toggled) {
                            unfolded.insert(toggled.clone());
                        }
                        cx.notify();
                    })),
            )
            .child(div().flex_1())
            .child(small(("outside-keep", number), IconName::X).on_click(
                cx.listener(move |this, _, window, cx| this.keep_outside_hidden(&kept, window, cx)),
            ));
        div()
            .debug_selector(move || format!("outside-found-{number}"))
            .flex()
            .flex_col()
            .flex_none()
            .pl_6()
            .pr_3()
            .text_xs()
            .text_color(theme.muted_foreground)
            .child(head)
            .children(open.then(|| self.found_places(number, repository, hidden, cx)))
            .into_any_element()
    }

    /// The unfolded part of the first notice: where they are, and what to do.
    fn found_places(
        &self,
        number: usize,
        repository: PathBuf,
        hidden: &[Worktree],
        cx: &Context<Self>,
    ) -> Div {
        let places = by_place(hidden);
        let more = places.len().saturating_sub(PLACES);
        let listed = places
            .into_iter()
            .take(PLACES)
            .enumerate()
            .map(|(at, (place, worktrees))| self.found_place((number, at), &place, &worktrees, cx));
        let kept = repository.clone();
        let keep = Button::new(("outside-keep-hidden", number))
            .outline()
            .xsmall()
            .label(tr("Keep hidden"))
            .on_click(cx.listener(move |this, _, window, cx| {
                this.keep_outside_hidden(&kept, window, cx);
            }));
        let show = Button::new(("outside-show", number))
            .outline()
            .xsmall()
            .label(tr("Show worktree"))
            .on_click(cx.listener(move |this, _, window, cx| {
                this.say_outside(&repository, |said| said.show = Some(true), window, cx);
            }));
        div()
            .flex()
            .flex_col()
            .gap_1()
            .pl_2()
            .border_l_1()
            .border_color(cx.theme().border)
            .children(listed)
            .children((more > 0).then(|| {
                let count = more.to_string();
                if more == 1 {
                    trf("+ {} more location", &[&count])
                } else {
                    trf("+ {} more locations", &[&count])
                }
            }))
            .child(tr("Change this later from the project menu."))
            .child(
                div().flex().gap_2().child(keep).child(
                    div()
                        .debug_selector(move || format!("outside-show-{number}"))
                        .child(show),
                ),
            )
    }

    fn found_place(
        &self,
        id: (usize, usize),
        place: &Path,
        worktrees: &[&Worktree],
        cx: &Context<Self>,
    ) -> Div {
        let full = self.sidebar.outside.full.contains(place);
        let over = worktrees.len().saturating_sub(PREVIEW);
        let shown = if full { worktrees.len() } else { PREVIEW };
        let toggled = place.to_owned();
        div()
            .flex()
            .flex_col()
            .child(
                div()
                    .flex()
                    .gap_2()
                    .child(div().flex_1().min_w_0().child(place.display().to_string()))
                    .child(worktrees.len().to_string()),
            )
            .children(
                worktrees
                    .iter()
                    .take(shown)
                    .map(|w| div().pl_3().truncate().child(name_of(w))),
            )
            .children((over > 0).then(|| {
                let words = if full {
                    tr("Show fewer").to_owned()
                } else {
                    trf("Show {} more", &[&over.to_string()])
                };
                div()
                    .id(SharedString::from(format!(
                        "outside-full-{}-{}",
                        id.0, id.1
                    )))
                    .pl_3()
                    .cursor_pointer()
                    .child(words)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        let full = &mut this.sidebar.outside.full;
                        if !full.remove(&toggled) {
                            full.insert(toggled.clone());
                        }
                        cx.notify();
                    }))
            }))
    }

    /// The line that says that there are new ones.
    fn new_line(
        number: usize,
        repository: PathBuf,
        count: usize,
        cx: &Context<Self>,
    ) -> AnyElement {
        let theme = cx.theme();
        let words = if count == 1 {
            tr("hidden worktree")
        } else {
            tr("hidden worktrees")
        };
        let reviewed = repository.clone();
        div()
            .id(("outside-new", number))
            .debug_selector(move || format!("outside-new-{number}"))
            .flex()
            .flex_none()
            .items_center()
            .gap_2()
            .ml_6()
            .mr_3()
            .px_2()
            .py_1()
            .rounded_md()
            .border_1()
            .border_color(theme.border)
            .cursor_pointer()
            .text_xs()
            .text_color(theme.muted_foreground)
            .child(
                div()
                    .px_1p5()
                    .rounded_full()
                    .border_1()
                    .border_color(theme.border)
                    .child(count.to_string()),
            )
            .child(div().flex_1().min_w_0().truncate().child(words))
            .child(Icon::new(IconName::ChevronRight).size_3())
            .child(
                small(("outside-suppress", number), IconName::X)
                    .debug_selector(move || format!("outside-suppress-{number}"))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.sidebar.outside.suppressing = Some(repository.clone());
                        cx.notify();
                    })),
            )
            .on_click(cx.listener(move |this, _, window, cx| {
                this.open_outside_list(reviewed.clone(), window, cx);
            }))
            .into_any_element()
    }

    /// The question before the notices of a project are turned off.
    pub(super) fn suppress_view(&self, cx: &Context<Self>) -> Option<AnyElement> {
        let repository = self.sidebar.outside.suppressing.clone()?;
        let name = self.project_at(&repository)?.repository.name.clone();
        let settings = repository.clone();
        let link = Button::new("outside-settings")
            .link()
            .small()
            .label(tr("Worktree settings"))
            .on_click(cx.listener(move |this, _, window, cx| {
                this.sidebar.outside.suppressing = None;
                this.open_outside_list(settings.clone(), window, cx);
            }));
        let cancel = Button::new("outside-cancel")
            .ghost()
            .small()
            .label(tr("Cancel"))
            .on_click(cx.listener(|this, _, window, cx| this.close_outside(window, cx)));
        let hide = Button::new("outside-suppress")
            .primary()
            .small()
            .label(tr("Hide external worktrees"))
            .on_click(cx.listener(move |this, _, window, cx| {
                this.say_outside(&repository, |said| said.suppressed = true, window, cx);
                this.close_outside(window, cx);
            }));
        let content = div()
            .flex()
            .flex_col()
            .gap_3()
            .child(trf(
                "External worktrees will not be shown in the sidebar or this list anymore for {}, including ones created later.",
                &[&name],
            ))
            .child(tr("You can turn this back on later from project settings."))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(link)
                    .child(div().flex_1())
                    .child(cancel)
                    .child(
                        div()
                            .debug_selector(|| "outside-suppress-yes".to_owned())
                            .child(hide),
                    ),
            );
        Some(content.into_any_element())
    }

    /// The list of the hidden worktrees of a project, each to be shown.
    pub(super) fn outside_list_view(&self, cx: &Context<Self>) -> Option<AnyElement> {
        let (repository, search, focus) = self.sidebar.outside.list.as_ref()?;
        let name = self.project_at(repository)?.repository.name.clone();
        let hidden = self.sidebar.outside.hidden.get(repository);
        let count = hidden.map_or(0, Vec::len);
        let sought = search.read(cx).value().trim().to_lowercase();
        let muted = cx.theme().muted_foreground;
        let rows: Vec<_> = hidden
            .into_iter()
            .flatten()
            .filter(|w| {
                w.path
                    .display()
                    .to_string()
                    .to_lowercase()
                    .contains(&sought)
                    || name_of(w).to_lowercase().contains(&sought)
            })
            .enumerate()
            .map(|(at, worktree)| Self::outside_row(at, repository.clone(), worktree, cx))
            .collect();
        let none = match (count, rows.len()) {
            (0, _) => Some(tr("No non-orcxide worktrees found")),
            (_, 0) => Some(tr("No matching worktrees")),
            _ => None,
        };
        let shows = self.shows_outside(repository);
        let toggled = repository.clone();
        let others = div()
            .id("outside-others")
            .debug_selector(|| "outside-others".to_owned())
            .flex()
            .items_center()
            .gap_2()
            .cursor_pointer()
            .child(
                div()
                    .flex_1()
                    .child(tr("Other locations"))
                    .child(div().text_color(muted).child(tr("Outside listed sources"))),
            )
            .child(super::settings::switch(shows, cx))
            .on_click(cx.listener(move |this, _, window, cx| {
                this.say_outside(&toggled, |said| said.show = Some(!shows), window, cx);
            }));
        let counted = trf("{} hidden", &[&count.to_string()]);
        let content = div()
            .debug_selector(|| "outside-list".to_owned())
            .track_focus(focus)
            .flex()
            .flex_col()
            .gap_3()
            .capture_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                if event.keystroke.key == "escape" {
                    cx.stop_propagation();
                    this.close_outside(window, cx);
                }
            }))
            .child(div().text_color(muted).child(format!("{name} · {counted}")))
            .children((count >= SEARCHED || !sought.is_empty()).then(|| Input::new(search).small()))
            .children(none.map(|words| div().text_color(muted).child(words)))
            .children(rows)
            .child(others)
            .child(
                div().flex().justify_end().child(
                    Button::new("outside-close")
                        .ghost()
                        .small()
                        .label(tr("Close"))
                        .on_click(
                            cx.listener(|this, _, window, cx| this.close_outside(window, cx)),
                        ),
                ),
            );
        Some(content.into_any_element())
    }

    fn outside_row(at: usize, repository: PathBuf, worktree: &Worktree, cx: &Context<Self>) -> Div {
        let path = worktree.path.clone();
        let show = Button::new(("outside-import", at))
            .outline()
            .xsmall()
            .label(tr("Show"))
            .on_click(cx.listener(move |this, _, window, cx| {
                let path = path.clone();
                this.say_outside(
                    &repository,
                    |said| {
                        said.see([path.clone()]);
                        said.shown.insert(path);
                    },
                    window,
                    cx,
                );
            }));
        div()
            .flex()
            .items_center()
            .gap_2()
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(div().truncate().child(name_of(worktree)))
                    .child(
                        div()
                            .truncate()
                            .text_xs()
                            .text_color(cx.theme().muted_foreground)
                            .child(worktree.path.display().to_string()),
                    ),
            )
            .child(
                div()
                    .debug_selector(move || format!("outside-import-{at}"))
                    .child(show),
            )
    }
}
