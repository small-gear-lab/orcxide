// What can be done with the pull request from the panel follows Orca (https://github.com/stablyai/orca), commit
// 9e2ada721b08:
//   src/renderer/src/components/right-sidebar/checks-panel/presentation/review-header.tsx
//   src/renderer/src/components/github-item-dialog/inspect-pull-request/checks-tab-header.tsx
//   src/main/github/client/check/rerun-pr-checks.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! Running checks again, changing the title and linking another pull request.

use gpui_kit::component::input::InputState;
use gpui_kit::*;
use orcxide_core::{Link, LinkSource};

use crate::backend::Change;
use crate::github::branch::{Pull, State};
use crate::github::hosted::{self, Provider};
use crate::github::item::Target;
use crate::github::write::Write;
use crate::i18n::{tr, trf};
use crate::workbench::Workbench;
use crate::workbench::confirm::{Choice, Confirmation, Line};
use crate::workbench::write::Field;

/// The runs and check runs that running again would start, of all checks or of those that did not pass.
pub(super) fn to_rerun(pull: &Pull, failed: bool) -> (Vec<u64>, Vec<u64>) {
    let (mut runs, mut checks) = (Vec::new(), Vec::new());
    for check in &pull.checks {
        if failed && !matches!(check.state, State::Failed | State::Cancelled) {
            continue;
        }
        match (check.run, check.job) {
            (Some(run), _) if !runs.contains(&run) => runs.push(run),
            (None, Some(job)) => checks.push(job),
            _ => {}
        }
    }
    (runs, checks)
}

/// The pull request of `target`'s repository that `typed` names: a number, with or without `#`, or its address.
fn named(typed: &str, target: &Target) -> Option<Target> {
    let typed = typed.trim();
    let number = typed.strip_prefix('#').unwrap_or(typed);
    if let Ok(number) = number.parse() {
        return (number > 0).then(|| Target {
            number,
            pull: true,
            ..target.clone()
        });
    }
    Target::of(typed.trim_end_matches('/')).filter(|found| {
        found.pull
            && found
                .repository()
                .eq_ignore_ascii_case(&target.repository())
    })
}

fn address(target: &Target) -> String {
    format!(
        "https://{}/{}/{}/pull/{}",
        target.host, target.owner, target.name, target.number
    )
}

impl Workbench {
    /// The address of the pull request of GitHub that the workspace of the panel was linked to.
    pub(super) fn linked_pull(&self) -> Option<String> {
        let path = self.workspace().path.as_ref()?;
        if *path != self.checks.directory {
            return None;
        }
        let details = self.details_of(path);
        let pulls = details.links.into_iter();
        let mut pulls = pulls.filter(|link| link.source == LinkSource::Pull);
        pulls.find_map(|link| Target::of(&link.url).map(|_| link.url))
    }

    /// The address of the merge request of GitLab that the workspace of the panel was linked to.
    pub(super) fn linked_merge_request(&self) -> Option<String> {
        let path = self.workspace().path.as_ref()?;
        if *path != self.checks.directory {
            return None;
        }
        let links = self.details_of(path).links.into_iter();
        links
            .filter(|link| link.source == LinkSource::Pull)
            .map(|link| link.url)
            .find(|url| url.contains("/-/merge_requests/"))
    }

    pub(super) fn ask_rerun(&mut self, failed: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(pull) = self.shown_pull() else {
            return;
        };
        let (runs, checks) = to_rerun(pull, failed);
        let target = pull.target.clone();
        if runs.is_empty() && checks.is_empty() {
            let said = if failed {
                tr("No failed checks to rerun")
            } else {
                tr("No checks can be rerun")
            };
            return self.tell(said, cx);
        }
        let write = Write::Rerun {
            target,
            runs,
            checks,
            failed,
        };
        self.ask_write(write, self.checks.directory.clone(), window, cx);
    }

    /// Show the field with the title, to be changed.
    pub(super) fn rename_pull(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(pull) = self.shown_pull() else {
            return;
        };
        let (target, title) = (pull.target.clone(), pull.title.clone());
        let input = self.line_field(Field::PullTitle(target), window, cx);
        input.update(cx, |input: &mut InputState, cx| {
            input.set_value(title, window, cx);
            input.focus(window, cx);
        });
        self.checks.renaming = true;
        cx.notify();
    }

    pub(super) fn ask_rename(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(pull) = self.shown_pull() else {
            return;
        };
        let (target, was) = (pull.target.clone(), pull.title.clone());
        let now = self.written(&Field::PullTitle(target.clone()), cx);
        let now = now.trim().to_owned();
        if now.is_empty() {
            return self.tell(tr("Write a title first"), cx);
        }
        if now == was {
            self.checks.renaming = false;
            return cx.notify();
        }
        let write = Write::Edit {
            target,
            title: Some((was, now)),
            body: None,
        };
        self.ask_write(write, self.checks.directory.clone(), window, cx);
    }

    pub(super) fn show_link(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let input = self.line_field(Field::LinkPull, window, cx);
        input.update(cx, |input, cx| input.focus(window, cx));
        self.checks.linking = true;
        cx.notify();
    }

    /// Link the pull request that was typed to the workspace, asking first when another one is linked.
    pub(super) fn link_pull(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let typed = self.written(&Field::LinkPull, cx);
        if self.checks.provider == Provider::GitLab {
            return self.link_merge_request(&typed, window, cx);
        }
        // Without a pull request the repository is not known: only an address says it then.
        let found = self.shown_pull().map_or_else(
            || Target::of(typed.trim().trim_end_matches('/')).filter(|found| found.pull),
            |pull| named(&typed, &pull.target),
        );
        let Some(found) = found else {
            return self.tell(
                tr("Enter the number or address of a pull request of this repository"),
                cx,
            );
        };
        let link = Link {
            source: LinkSource::Pull,
            key: format!("#{}", found.number),
            url: address(&found),
        };
        let Some(was) = self.linked_pull().filter(|was| *was != link.url) else {
            return self.keep_link(Some(link), window, cx);
        };
        let lines = vec![
            Line::Warning(trf(
                "The workspace no longer references {}. Nothing on GitHub changes.",
                &[&was],
            )),
            Line::Item(link.url.clone()),
        ];
        let replace = Choice::new("send", "Replace", false, move |this, window, cx| {
            this.keep_link(Some(link.clone()), window, cx);
        });
        let ticket = self.next_id();
        let title = tr("Replace the linked pull request?").to_owned();
        let asked = Confirmation::new(title, lines, vec![replace], ticket, cx);
        self.ask_confirmation(asked, window, cx);
    }

    fn link_merge_request(&mut self, typed: &str, window: &mut Window, cx: &mut Context<Self>) {
        let glab = self.glab_at(self.checks.directory.clone());
        let place = hosted::place(&glab, &self.forge_vars);
        let number = place
            .as_ref()
            .and_then(|place| place.merge_request_of(typed));
        let (Some(place), Some(number)) = (place, number) else {
            return self.tell(
                tr("Enter the number or address of a merge request of this project"),
                cx,
            );
        };
        let link = Link {
            source: LinkSource::Pull,
            key: format!("!{number}"),
            url: format!("https://{}/-/merge_requests/{number}", place.repository()),
        };
        let Some(was) = self.linked_merge_request().filter(|was| *was != link.url) else {
            return self.keep_link(Some(link), window, cx);
        };
        let lines = vec![
            Line::Warning(trf(
                "The workspace no longer references {}. Nothing on GitLab changes.",
                &[&was],
            )),
            Line::Item(link.url.clone()),
        ];
        let replace = Choice::new("send", "Replace", false, move |this, window, cx| {
            this.keep_link(Some(link.clone()), window, cx);
        });
        let ticket = self.next_id();
        let title = tr("Replace the linked merge request?").to_owned();
        let asked = Confirmation::new(title, lines, vec![replace], ticket, cx);
        self.ask_confirmation(asked, window, cx);
    }

    pub(super) fn ask_unlink(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let gitlab = self.checks.provider == Provider::GitLab;
        let was = if gitlab {
            self.linked_merge_request()
        } else {
            self.linked_pull()
        };
        let Some(was) = was else {
            return;
        };
        let said = if gitlab {
            "The workspace no longer references {}. Nothing on GitLab changes."
        } else {
            "The workspace no longer references {}. Nothing on GitHub changes."
        };
        let lines = vec![Line::Warning(trf(said, &[&was]))];
        let remove = Choice::new("send", "Remove link", true, |this, window, cx| {
            this.keep_link(None, window, cx);
        });
        let ticket = self.next_id();
        let title = if gitlab {
            tr("Remove the link to the merge request?")
        } else {
            tr("Remove the link to the pull request?")
        }
        .to_owned();
        let asked = Confirmation::new(title, lines, vec![remove], ticket, cx);
        self.ask_confirmation(asked, window, cx);
    }

    /// Keep `link` as the pull request of the workspace, or none, and read it.
    fn keep_link(&mut self, link: Option<Link>, window: &Window, cx: &mut Context<Self>) {
        let path = self.checks.directory.clone();
        if self.workspace().path.as_ref() != Some(&path) {
            return self.tell(tr("Choose a workspace of a repository first"), cx);
        }
        let mut details = self.details_of(&path);
        // Unlinking a pull request keeps a terminal that shows it from linking it again.
        if link.is_none() && self.checks.provider == Provider::GitHub {
            let was = self.linked_pull();
            let was = was.as_deref().and_then(Target::of);
            details.unlinked_pull = was.map(|was| was.number);
        }
        details.links.retain(|old| {
            old.source != LinkSource::Pull
                || (Target::of(&old.url).is_none() && !old.url.contains("/-/merge_requests/"))
        });
        details.links.extend(link);
        self.checks.linking = false;
        self.review.said = None;
        let change = Change::Details { path, details };
        self.change(change, window, cx, |this, _, window, cx| {
            this.read_checks(window, cx);
        });
    }
}

#[cfg(test)]
mod tests {
    use super::{Target, named};

    #[test]
    fn a_pull_request_is_named_by_its_number_or_address() {
        let here = Target::of("https://github.com/o/n/pull/7").expect("a pull request");
        for typed in ["12", " #12 ", "https://github.com/O/N/pull/12/"] {
            assert_eq!(named(typed, &here).map(|found| found.number), Some(12));
        }
        for other in [
            "0",
            "x",
            "https://github.com/o/other/pull/12",
            "https://github.com/o/n/issues/12",
        ] {
            assert_eq!(named(other, &here), None, "{other}");
        }
    }
}
