// Ported from Orca (https://github.com/stablyai/orca), commit 544803b9c:
//   src/renderer/src/components/right-sidebar/checks-panel/presentation/triage-strip.tsx
//   src/renderer/src/components/right-sidebar/checks-panel/review-actions/use-fix-checks-with-ai.ts
//   src/renderer/src/components/right-sidebar/checks-panel/review-actions/use-checks-panel-ai-queue.tsx
//   src/renderer/src/components/right-sidebar/checks-panel/comments/comments-list-header-controls.tsx
//   src/renderer/src/components/editor/review-note-delivery/SendNotesButton.tsx
// and, for the button of one check (commit 219953a35e):
//   src/renderer/src/components/editor/check-details/actions/check-run-details-fix-with-ai.ts
//   src/renderer/src/components/editor/check-details/panel/CheckRunDetailsPanel.tsx
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! An agent for the broken checks of a pull request, and for what its reviewers said.

use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Icon, Selectable as _, Sizable as _,
};
use gpui_kit::*;
use orcxide_core::review_conflict_prompt;
use orcxide_core::source_ai::{
    ActionId, BrokenCheck, CHECKS_WITH_LOGS, CommentThread, Review, Said, broken_checks_prompt,
    review_comments_prompt,
};

use crate::github::branch::{self, Check, Pull, State};
use crate::github::hosted::{self, Provider};
use crate::github::merge_state::Standing;
use crate::i18n::{tr, trf};
use crate::workbench::Workbench;
use crate::workbench::source_ai::After;

/// A conversation or a comment that waits to be sent to an agent.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Queued {
    Thread(String),
    /// By its place among the comments on the pull request.
    Comment(usize),
}

/// A line of what stands in the way, with what can be done about it.
fn strip(
    icon: Icon,
    said: String,
    hint: &'static str,
    action: Button,
    cx: &Context<Workbench>,
) -> Div {
    div()
        .flex()
        .items_center()
        .gap_2()
        .child(icon)
        .child(
            div()
                .flex_1()
                .min_w_0()
                .child(div().truncate().font_weight(FontWeight::MEDIUM).child(said))
                .child(
                    div()
                        .text_xs()
                        .truncate()
                        .text_color(cx.theme().muted_foreground)
                        .child(hint),
                ),
        )
        .child(action)
}

const fn broken(check: &Check) -> bool {
    matches!(check.state, State::Failed | State::Cancelled)
}

/// The threads and the comments that are sent: those of `queued`, or all that are not resolved.
fn chosen(pull: &Pull, queued: Option<&[Queued]>) -> (Vec<CommentThread>, Vec<Said>) {
    let wanted = |one: &Queued| queued.is_none_or(|queued| queued.contains(one));
    let threads = pull
        .threads
        .iter()
        .filter(|thread| !thread.resolved && wanted(&Queued::Thread(thread.id.clone())))
        .map(|thread| CommentThread {
            id: thread.id.clone(),
            path: thread.path.clone(),
            line: thread.line,
            outdated: thread.outdated,
            comments: thread
                .comments
                .iter()
                .enumerate()
                // A hidden one counts as resolved, as in Orca.
                .filter(|(at, _)| !thread.hidden.contains_key(at))
                .map(|(at, (author, body))| Said {
                    id: (at == 0 && thread.root > 0).then_some(thread.root),
                    author: author.clone(),
                    body: body.clone(),
                })
                .collect(),
        })
        .collect();
    let comments = pull
        .comments
        .iter()
        .enumerate()
        .filter(|(at, entry)| entry.hidden.is_none() && wanted(&Queued::Comment(*at)))
        .map(|(_, entry)| Said {
            id: None,
            author: entry.author.clone(),
            body: entry.body.clone(),
        })
        .collect();
    (threads, comments)
}

const fn kind(pull: &Pull) -> (&'static str, bool) {
    match pull.provider {
        Provider::GitLab => ("MR", true),
        _ => ("PR", false),
    }
}

impl Workbench {
    /// That conflicts block the pull request, and the button that has an agent resolve them.
    pub(super) fn conflict_strip(&self, pull: &Pull, cx: &Context<Self>) -> Option<Div> {
        let conflicting = pull.standing.as_ref().is_some_and(Standing::conflicting);
        if !conflicting || !self.checks_ai_offered() {
            return None;
        }
        let resolve = Button::new("checks-resolve-conflicts")
            .debug_selector(|| "checks-resolve-conflicts".to_owned())
            .primary()
            .xsmall()
            .icon(IconName::Sparkles)
            .label(tr("Resolve"))
            .on_click(cx.listener(|this, _, window, cx| this.resolve_conflicts_of(window, cx)));
        let theme = cx.theme();
        Some(strip(
            Icon::new(IconName::TriangleAlert)
                .size_3p5()
                .flex_none()
                .text_color(theme.warning),
            tr("Conflicts block this PR").to_owned(),
            tr("Resolve conflicts before checks and merge can complete."),
            resolve,
            cx,
        ))
    }

    fn resolve_conflicts_of(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(pull) = self.shown_pull() else {
            return;
        };
        let found = pull.conflicts.as_ref();
        let base = found
            .map(|found| (found.remote.as_str(), found.base_ref.as_str()))
            .or_else(|| (!pull.base.is_empty()).then_some(("origin", pull.base.as_str())));
        let files = found.map_or_default(|found| found.files.clone());
        let directory = self.checks.directory.clone();
        let (_, merge_request) = kind(pull);
        let prompt = review_conflict_prompt(merge_request, base, &files, &directory);
        self.start_saved_or_ask(ActionId::ResolveConflicts, directory, prompt, window, cx);
        self.retitle_asked(tr("Resolve Review Conflicts With AI"));
    }

    /// What is broken, and the button that has an agent fix it.
    pub(super) fn fix_checks_strip(&self, pull: &Pull, cx: &Context<Self>) -> Option<Div> {
        let failing = pull
            .checks
            .iter()
            .filter(|c| c.state == State::Failed)
            .count();
        let count = pull.checks.iter().filter(|check| broken(check)).count();
        if count == 0 || !self.checks_ai_offered() {
            return None;
        }
        let running = pull
            .checks
            .iter()
            .filter(|check| check.state == State::Running)
            .count();
        let said = match (failing, running) {
            (0, 0) => tr("Cancelled").to_owned(),
            (0, 1) => trf("{} check pending", &["1"]),
            (0, more) => trf("{} checks pending", &[&more.to_string()]),
            (1, _) => trf("{} failing check", &["1"]),
            (more, _) => trf("{} failing checks", &[&more.to_string()]),
        };
        let theme = cx.theme();
        let fix = Button::new("checks-fix")
            .debug_selector(|| "checks-fix".to_owned())
            .outline()
            .xsmall()
            .icon(IconName::Sparkles)
            .label(tr("Fix"))
            .disabled(self.checks.fixing)
            .on_click(cx.listener(|this, _, window, cx| this.fix_checks(None, window, cx)));
        Some(strip(
            Icon::new(IconName::CircleX)
                .size_3p5()
                .flex_none()
                .text_color(theme.danger),
            said,
            tr("Inspect details or start an AI fix pass."),
            fix,
            cx,
        ))
    }

    /// The button that has an agent fix the check at `index` alone, shown with what was read of a broken one.
    pub(super) fn fix_check_button(
        &self,
        index: usize,
        check: &Check,
        cx: &Context<Self>,
    ) -> Option<Button> {
        (broken(check) && self.checks_ai_offered()).then(|| {
            Button::new(("check-fix", index))
                .debug_selector(move || format!("check-fix-{index}"))
                .primary()
                .xsmall()
                .icon(IconName::Sparkles)
                .label(tr("Fix with AI"))
                .tooltip(tr("Start the default AI agent to fix this check"))
                .disabled(self.checks.fixing)
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.fix_checks(Some(index), window, cx);
                }))
        })
    }

    fn checks_ai_offered(&self) -> bool {
        let repository = self.sidebar.repository_holding(&self.checks.directory);
        self.ai.config.enabled_in(repository.as_deref())
    }

    /// Read the logs of the broken checks, or of the one at `only`, and start the agent of "Fix broken checks" on
    /// them.
    fn fix_checks(&mut self, only: Option<usize>, window: &Window, cx: &mut Context<Self>) {
        let Some(pull) = self.shown_pull().cloned() else {
            return;
        };
        let checks: Vec<Check> = pull
            .checks
            .iter()
            .enumerate()
            .filter(|(at, check)| only.is_none_or(|only| only == *at) && broken(check))
            .map(|(_, check)| check.clone())
            .collect();
        if checks.is_empty() {
            self.sidebar
                .report(tr("No broken checks to fix.").to_owned());
            cx.notify();
            return;
        }
        self.checks.fixing = true;
        cx.notify();
        let directory = self.checks.directory.clone();
        let gh = self.gh_at(directory.clone());
        let glab = self.glab_at(directory.clone());
        let vars = self.forge_vars.clone();
        let target = pull.target.clone();
        let reading = cx.background_spawn(async move {
            let place = hosted::place(&glab, &vars);
            let mut read = 0;
            checks
                .into_iter()
                .map(|check| {
                    let job = check.job.filter(|_| read < CHECKS_WITH_LOGS);
                    let log = job.and_then(|job| {
                        read += 1;
                        let details = place.as_ref().map_or_else(
                            || branch::details(&gh, &target, job),
                            |place| hosted::details(place, job),
                        );
                        // A log that cannot be read leaves the check by its name and address.
                        details.ok().and_then(|details| details.log)
                    });
                    let status = if check.state == State::Cancelled {
                        "Cancelled"
                    } else {
                        "Failed"
                    };
                    BrokenCheck {
                        name: check.name,
                        status: status.to_owned(),
                        job: check.job,
                        run: check.run,
                        url: check.url,
                        log,
                    }
                })
                .collect::<Vec<_>>()
        });
        cx.spawn_in(window, async move |this, cx| {
            let checks = reading.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.checks.fixing = false;
                cx.notify();
                // Another workspace is shown by now.
                let elsewhere = this
                    .workspace()
                    .path
                    .as_ref()
                    .is_some_and(|path| *path != directory);
                if this.checks.directory != directory || elsewhere {
                    return;
                }
                let (_, merge_request) = kind(&pull);
                let review = Review {
                    merge_request,
                    number: pull.target.number,
                    title: &pull.title,
                    url: &pull.url,
                };
                let prompt = broken_checks_prompt(review, &checks);
                this.start_saved_or_default(ActionId::FixChecks, &directory, &prompt, window, cx);
            });
        })
        .detach();
    }

    /// The heading of the comments, with what sends them to an agent.
    pub(super) fn comments_heading(&self, pull: &Pull, cx: &Context<Self>) -> Div {
        let (threads, comments) = chosen(pull, None);
        let offered = self.checks_ai_offered() && !(threads.is_empty() && comments.is_empty());
        let queued = self.checks.queued.len();
        let (name, _) = kind(pull);
        let send = (offered && queued > 0).then(|| {
            let label = if queued == 1 {
                trf("Send {} comment", &["1"])
            } else {
                trf("Send {} comments", &[&queued.to_string()])
            };
            Button::new("comments-send")
                .debug_selector(|| "comments-send".to_owned())
                .primary()
                .xsmall()
                .label(label)
                .on_click(cx.listener(|this, _, window, cx| {
                    let queued: Vec<Queued> = this.checks.queued.iter().cloned().collect();
                    this.resolve_comments(Some(&queued), window, cx);
                }))
        });
        let all = offered.then(|| {
            Button::new("comments-send-all")
                .debug_selector(|| "comments-send-all".to_owned())
                .ghost()
                .xsmall()
                .icon(IconName::Sparkles)
                .tooltip(trf("Send unresolved {} comments", &[name]))
                .on_click(cx.listener(|this, _, window, cx| {
                    this.resolve_comments(None, window, cx);
                }))
        });
        let clear = (offered && queued > 0).then(|| {
            Button::new("comments-clear")
                .ghost()
                .xsmall()
                .icon(IconName::X)
                .tooltip(tr("Clear queued comments"))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.checks.queued.clear();
                    cx.notify();
                }))
        });
        div()
            .pt_2()
            .flex()
            .items_center()
            .gap_2()
            .child(
                div()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(tr("Comments")),
            )
            .children(
                (!pull.threads.is_empty() || !pull.comments.is_empty())
                    .then(|| self.comment_view_menu(cx)),
            )
            .children(send)
            .child(div().flex_1())
            .children(all)
            .children(clear)
    }

    /// The button that puts a conversation or a comment among those to be sent.
    pub(super) fn queue_button(
        &self,
        at: usize,
        one: Queued,
        cx: &Context<Self>,
    ) -> Option<Button> {
        if !self.checks_ai_offered() {
            return None;
        }
        let selector = match one {
            Queued::Thread(_) => "queue-thread",
            Queued::Comment(_) => "queue-comment",
        };
        let queued = self.checks.queued.contains(&one);
        Some(
            Button::new((selector, at))
                .debug_selector(move || format!("{selector}-{at}"))
                .ghost()
                .xsmall()
                .selected(queued)
                .icon(IconName::Sparkles)
                .tooltip(tr("Queue for agent"))
                .on_click(cx.listener(move |this, _, _, cx| {
                    cx.stop_propagation();
                    if !this.checks.queued.remove(&one) {
                        this.checks.queued.insert(one.clone());
                    }
                    cx.notify();
                })),
        )
    }

    /// Ask an agent about the comments of `queued`, or all that are not resolved. The threads that are sent are
    /// resolved once the agent has them.
    fn resolve_comments(
        &mut self,
        queued: Option<&[Queued]>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(pull) = self.shown_pull() else {
            return;
        };
        let (threads, comments) = chosen(pull, queued);
        if threads.is_empty() && comments.is_empty() {
            return;
        }
        let directory = self.checks.directory.clone();
        let (name, merge_request) = kind(pull);
        let review = Review {
            merge_request,
            number: pull.target.number,
            title: &pull.title,
            url: &pull.url,
        };
        let prompt = review_comments_prompt(
            review,
            &threads,
            &comments,
            &directory.display().to_string(),
        );
        let title = trf("Resolve {} Comments With AI", &[name]);
        let after = After::Resolve {
            target: pull.target.clone(),
            threads: threads.into_iter().map(|thread| thread.id).collect(),
        };
        self.start_comments(directory, prompt, title, after, window, cx);
    }
}
