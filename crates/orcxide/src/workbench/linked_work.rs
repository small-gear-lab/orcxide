// The linked work of a workspace in its details, and its words, follow Orca
// (https://github.com/stablyai/orca), commit ac959917b:
//   src/renderer/src/components/sidebar/workspace-card/metadata/WorktreeLinkedItemsField.tsx
//   src/renderer/src/components/sidebar/workspace-card/metadata/WorktreeLinkedItemRow.tsx
//   src/renderer/src/components/sidebar/workspace-card/review/WorkspaceAttachmentSearch.tsx
//   src/renderer/src/lib/workspace/references/worktree-attachment-editing.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! "Linked work" in "Edit Details…": the issues, reviews and tasks of a workspace, found by what is typed or pasted,
//! opened and unlinked.

use std::collections::HashSet;
use std::time::Duration;

use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::{ActiveTheme as _, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use orcxide_core::{Link, LinkSource, parse_reference, reference_identity};

use super::Workbench;
use super::name_search::{Row, search_forge};
use super::palette_tasks::{origin_of, repository_key};
use crate::github::trackers::{self, Tracker};
use crate::i18n::{tr, trf};

/// How long nothing has to be typed before the sources are asked.
const WAIT: Duration = Duration::from_millis(300);
/// The most that is offered.
const MOST: usize = 6;

pub(super) struct Linked {
    pub(super) input: Entity<InputState>,
    /// What can be added, each with its title.
    found: Vec<(Link, String)>,
    /// Why nothing was added, or why a source could not be searched.
    said: Option<SharedString>,
    asking: Option<Task<()>>,
    /// What was last looked for, so that the same words said again keep what is shown.
    sought: String,
    /// The links whose terminals are listed.
    open: HashSet<String>,
    _events: Subscription,
}

/// What a link is called: `PR #12`, `MR !3`, `Issue #4`, or its key.
pub(super) fn label(link: &Link) -> String {
    let number = link.key.trim_start_matches(['#', '!']);
    match link.source {
        LinkSource::Pull if link.url.contains("/-/merge_requests/") => trf("MR !{}", &[number]),
        LinkSource::Pull => trf("PR #{}", &[number]),
        LinkSource::Issue => trf("Issue #{}", &[number]),
        LinkSource::Linear | LinkSource::Jira => link.key.clone(),
    }
}

/// What can be linked for `typed`: a number asks the forge for that one, other words are searched there and among
/// the tasks.
fn find(
    forge: Option<(crate::github::Gh, bool)>,
    variables: &dyn Fn(&str) -> Option<String>,
    tracked: &[Tracker],
    typed: &str,
) -> (Vec<(Link, String)>, Vec<String>) {
    let mut rows = Vec::new();
    let mut failed = Vec::new();
    let number = typed.trim_start_matches(['#', '!']);
    let numbered = !number.is_empty() && number.parse::<u64>().is_ok();
    if let Some((asked, gitlab)) = forge {
        if numbered {
            // A GitLab counts its merge requests apart from its issues.
            if gitlab && !typed.starts_with('#') {
                match asked.json(&["mr", "view", number, "--output", "json"]) {
                    Ok(answer) => {
                        rows.extend(super::name_search::rows_of(&answer, LinkSource::Pull));
                    }
                    Err(error) => failed.push(error),
                }
            }
            if !(gitlab && typed.starts_with('!')) {
                match search_forge(&asked, gitlab, &format!("#{number}")) {
                    Ok(found) => rows.extend(found),
                    Err(error) => failed.push(error),
                }
            }
        } else {
            match search_forge(&asked, gitlab, typed) {
                Ok(found) => rows.extend(found),
                Err(error) => failed.push(error),
            }
        }
    }
    // One of the two numbers of a GitLab need not be there.
    if !rows.is_empty() {
        failed.clear();
    }
    let mut found: Vec<(Link, String)> = rows
        .into_iter()
        .filter_map(|row| match row {
            Row::Link { link, title } => Some((link, title)),
            Row::Branch(_) => None,
        })
        .collect();
    if !tracked.is_empty() && !numbered {
        let (tickets, errors) = trackers::list(variables, trackers::Preset::Assigned);
        failed.extend(errors);
        let sought = typed.to_lowercase();
        let has = |text: &str| text.to_lowercase().contains(&sought);
        found.extend(
            tickets
                .into_iter()
                .filter(|t| tracked.contains(&t.tracker) && (has(&t.title) || has(&t.key)))
                .map(|ticket| {
                    let source = match ticket.tracker {
                        Tracker::Linear => LinkSource::Linear,
                        Tracker::Jira => LinkSource::Jira,
                    };
                    let link = Link {
                        source,
                        key: ticket.key,
                        url: ticket.url,
                    };
                    (link, ticket.title)
                }),
        );
    }
    (found, failed)
}

/// Why `link` cannot be added to a workspace of the repository at `primary`.
fn refused(links: &[Link], link: &Link, origin: Option<&str>) -> Option<&'static str> {
    let of_the_forge = matches!(link.source, LinkSource::Issue | LinkSource::Pull);
    if of_the_forge && origin.is_some() && repository_key(&link.url).as_deref() != origin {
        return Some(if link.source == LinkSource::Issue {
            "This issue belongs to another repository. Add issues from this workspace’s repository."
        } else {
            "This review belongs to another repository. Add reviews from this workspace’s repository."
        });
    }
    let identity = reference_identity(link);
    links
        .iter()
        .any(|have| reference_identity(have) == identity)
        .then_some("This link is already attached.")
}

/// The links to keep: those of now, with what the form added and without what it took away.
pub(super) fn merged(opened: &[Link], edited: &[Link], now: &[Link]) -> Vec<Link> {
    let mut links: Vec<Link> = now
        .iter()
        .filter(|link| !opened.contains(link) || edited.contains(link))
        .cloned()
        .collect();
    let added = edited
        .iter()
        .filter(|link| !opened.contains(link) && !links.contains(link))
        .cloned()
        .collect::<Vec<_>>();
    links.extend(added);
    links
}

impl Workbench {
    pub(super) fn linked_field(window: &mut Window, cx: &mut Context<Self>) -> Linked {
        let input = cx.new(|cx| {
            InputState::new(window, cx).placeholder(tr("Search reviews and tasks, or paste a link"))
        });
        let events = cx.subscribe_in(&input, window, |this, _, event, window, cx| match event {
            InputEvent::Change => this.seek_reference(cx),
            InputEvent::PressEnter { .. } => {
                let first = this.form.as_ref().and_then(|f| f.linked.found.first());
                if let Some((link, _)) = first.cloned() {
                    this.add_reference(link, window, cx);
                }
            }
            _ => {}
        });
        Linked {
            input,
            found: Vec::new(),
            said: None,
            asking: None,
            sought: String::new(),
            open: HashSet::new(),
            _events: events,
        }
    }

    /// Look for what is typed, after a moment without typing.
    fn seek_reference(&mut self, cx: &mut Context<Self>) {
        let sources = self.settings.integrations.sources;
        let variables = self.tracker_variables();
        let Some(form) = &self.form else {
            return;
        };
        let typed = form.linked.input.read(cx).value().trim().to_owned();
        if typed == form.linked.sought {
            return;
        }
        let primary = form.primary.clone();
        let gh = primary.clone().map(|at| self.gh_at(at));
        let glab = primary.clone().map(|at| self.glab_at(at));
        let Some(form) = &mut self.form else {
            return;
        };
        form.linked.sought.clone_from(&typed);
        form.linked.found.clear();
        form.linked.said = None;
        form.linked.asking = None;
        cx.notify();
        if typed.is_empty() {
            return;
        }
        // A pasted address names one thing, and nothing is asked.
        if let Ok(link) = parse_reference(&typed) {
            let title = link.url.clone();
            form.linked.found = vec![(link, title)];
            return;
        }
        let tracked: Vec<Tracker> = [
            (Tracker::Linear, sources.linear),
            (Tracker::Jira, sources.jira),
        ]
        .into_iter()
        .filter_map(|(tracker, on)| on.then_some(tracker))
        .collect();
        form.linked.asking = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(WAIT).await;
            let (found, failed) = cx
                .background_spawn(async move {
                    let origin = primary.as_deref().and_then(origin_of).unwrap_or_default();
                    let host = origin.split('/').next().unwrap_or_default();
                    let forge = if host.contains("gitlab") {
                        glab.filter(|_| sources.gitlab).map(|glab| (glab, true))
                    } else if host.contains("github") {
                        gh.filter(|_| sources.github).map(|gh| (gh, false))
                    } else {
                        None
                    };
                    find(forge, &variables, &tracked, &typed)
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                if let Some(form) = &mut this.form {
                    form.linked.said = if !failed.is_empty() {
                        Some(failed.join("\n").into())
                    } else if found.is_empty() {
                        Some(tr("No matching references. Try a title, number, or URL.").into())
                    } else {
                        None
                    };
                    form.linked.found = found;
                    cx.notify();
                }
            });
        }));
    }

    fn add_reference(&mut self, link: Link, window: &mut Window, cx: &mut Context<Self>) {
        let Some(form) = &mut self.form else {
            return;
        };
        let origin = form.primary.as_deref().and_then(origin_of);
        if let Some(why) = refused(&form.details.links, &link, origin.as_deref()) {
            form.linked.said = Some(tr(why).into());
        } else {
            form.details.links.push(link);
            let input = form.linked.input.clone();
            form.linked.found.clear();
            form.linked.said = None;
            form.linked.sought.clear();
            input.update(cx, |input, cx| input.set_value("", window, cx));
        }
        cx.notify();
    }

    /// "Linked work": the search, what it found, and the links of the workspace.
    pub(super) fn linked_view(&self, cx: &Context<Self>) -> Option<Div> {
        let form = self.form.as_ref()?;
        let links = &form.details.links;
        let muted = cx.theme().muted_foreground;
        let heading = div()
            .flex()
            .justify_between()
            .child(
                div()
                    .font_weight(FontWeight::MEDIUM)
                    .child(tr("Linked work")),
            )
            .child(
                div()
                    .text_color(muted)
                    .child(trf("{} linked", &[&links.len().to_string()])),
            );
        let found = form.linked.found.iter().take(MOST).enumerate();
        let found = found.map(|(at, (link, title))| {
            let identity = reference_identity(link);
            let linked = links.iter().any(|l| reference_identity(l) == identity);
            let said = if linked {
                tr("Linked").to_owned()
            } else {
                trf("Add {}", &[&label(link)])
            };
            let link = link.clone();
            div()
                .id(("reference-found", at))
                .debug_selector(move || format!("reference-found-{at}"))
                .flex()
                .gap_2()
                .px_2()
                .rounded_md()
                .cursor_pointer()
                .hover(|row| row.bg(cx.theme().secondary))
                .child(div().flex_none().child(said))
                .child(div().flex_1().min_w_0().truncate().child(title.clone()))
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.add_reference(link.clone(), window, cx);
                }))
        });
        let groups = [("Reviews", true), ("Issues & tasks", false)];
        let groups = groups.into_iter().filter_map(|(name, reviews)| {
            let of_group = |link: &&Link| (link.source == LinkSource::Pull) == reviews;
            let count = links.iter().filter(of_group).count();
            (count > 0).then(|| {
                let rows = links.iter().enumerate().filter(|(_, l)| of_group(l));
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(
                        div()
                            .text_xs()
                            .text_color(muted)
                            .child(format!("{} · {count}", tr(name))),
                    )
                    .children(rows.map(|(at, link)| self.linked_row(at, link, cx)))
            })
        });
        Some(
            div()
                .flex()
                .flex_col()
                .gap_1()
                .child(heading)
                .child(Input::new(&form.linked.input))
                .children(found)
                .children(form.linked.said.clone().map(|said| {
                    div()
                        .debug_selector(|| "reference-said".to_owned())
                        .text_color(cx.theme().danger)
                        .child(said)
                }))
                .children(links.is_empty().then(|| {
                    div().text_xs().text_color(muted).child(tr(
                        "Keep every review and task for this workspace together.",
                    ))
                }))
                .children(groups),
        )
    }

    /// "Sessions & terminals": how many showed the link, and, once pressed, each of them.
    fn linked_sessions(&self, at: usize, link: &Link, cx: &Context<Self>) -> Option<(Div, Div)> {
        let form = self.form.as_ref()?;
        let count = form.details.seen.get(&link.url).map_or(0, Vec::len);
        if count == 0 {
            return None;
        }
        let url = link.url.clone();
        let toggle = Button::new(("reference-sessions", at))
            .ghost()
            .xsmall()
            .icon(IconName::SquareTerminal)
            .label(count.to_string())
            .tooltip(tr("Sessions & terminals"))
            .on_click(cx.listener(move |this, _, _, cx| {
                if let Some(form) = &mut this.form
                    && !form.linked.open.remove(&url)
                {
                    form.linked.open.insert(url.clone());
                }
                cx.notify();
            }));
        let toggle = div()
            .debug_selector(move || format!("reference-sessions-{at}"))
            .child(toggle);
        let listed = form.linked.open.contains(&link.url);
        let list = div().flex().flex_wrap().items_center().gap_1().pl_5();
        let list = list.when(listed, |list| {
            list.children(self.seen_in(&form.path, &link.url, false, cx))
        });
        Some((toggle, list))
    }

    fn linked_row(&self, at: usize, link: &Link, cx: &Context<Self>) -> Div {
        let label = label(link);
        let (toggle, sessions) = self.linked_sessions(at, link, cx).unzip();
        let act = |what: &'static str, icon: IconName, said: String| {
            let button = Button::new((what, at))
                .ghost()
                .xsmall()
                .icon(icon)
                .tooltip(said);
            (div().debug_selector(move || format!("{what}-{at}")), button)
        };
        let address = link.url.clone();
        let open = (!link.url.is_empty()).then(|| {
            let (place, button) = act(
                "reference-open",
                IconName::ExternalLink,
                trf("Open {}", &[&label]),
            );
            place.child(button.on_click(move |_, _, cx| cx.open_url(&address)))
        });
        let (place, unlink) = act(
            "reference-unlink",
            IconName::X,
            tr("Unlink from workspace").to_owned(),
        );
        let unlink = unlink.on_click(cx.listener(move |this, _, _, cx| {
            if let Some(form) = &mut this.form
                && at < form.details.links.len()
            {
                form.details.links.remove(at);
                cx.notify();
            }
        }));
        let row = div()
            .debug_selector(move || format!("reference-{at}"))
            .flex()
            .items_center()
            .gap_2()
            .child(
                div()
                    .flex_none()
                    .font_weight(FontWeight::MEDIUM)
                    .child(label),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_color(cx.theme().muted_foreground)
                    .child(link.url.clone()),
            )
            .children(toggle)
            .children(open)
            .child(place.child(unlink));
        div().flex().flex_col().child(row).children(sessions)
    }
}

#[cfg(test)]
mod tests {
    use orcxide_core::{Link, LinkSource};

    use super::{merged, refused};

    fn pull(number: u32, repository: &str) -> Link {
        Link {
            source: LinkSource::Pull,
            key: format!("#{number}"),
            url: format!("https://github.com/{repository}/pull/{number}"),
        }
    }

    #[test]
    fn a_link_of_another_repository_or_a_second_time_is_not_added() {
        let (own, other) = (pull(1, "a/b"), pull(2, "c/d"));
        let origin = Some("github.com/a/b");
        assert_eq!(refused(&[], &own, origin), None);
        assert!(refused(&[], &other, origin).is_some_and(|why| why.contains("another repository")));
        assert_eq!(
            refused(std::slice::from_ref(&own), &own, origin),
            Some("This link is already attached.")
        );
        // Without a repository to compare with, as in a folder, it is added.
        assert_eq!(refused(&[], &other, None), None);
    }

    #[test]
    fn what_was_linked_meanwhile_stays() {
        let [a, b, c, d] = [1, 2, 3, 4].map(|n| pull(n, "a/b"));
        // The form took `b` away and added `c`; `d` was linked from the command line meanwhile.
        let kept = merged(
            &[a.clone(), b.clone()],
            &[a.clone(), c.clone()],
            &[a.clone(), b, d.clone()],
        );
        assert_eq!(kept, [a, d, c]);
    }
}
