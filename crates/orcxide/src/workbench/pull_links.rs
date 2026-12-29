// What a terminal shows of pull requests is linked to its workspace, with the terminal it was seen in, as in Orca
// (https://github.com/stablyai/orca), commit ac959917b:
//   src/renderer/src/store/slices/worktrees/session/worktree-terminal-reference.ts
//   src/renderer/src/lib/workspace/attachments/workspace-attachment-observed-origin.ts
//   src/renderer/src/components/sidebar/workspace-card/review/WorkspaceAttachmentOrigins.tsx
//   src/renderer/src/components/sidebar/workspace-card/metadata/WorktreeLinkedItemRow.tsx
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! Pull requests that a terminal showed: they are linked to its workspace once GitHub says they are of its branch,
//! and each link says which terminals showed it.

use std::collections::{HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::LazyLock;
use std::time::{SystemTime, UNIX_EPOCH};

use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::hover_card::HoverCard;
use gpui_kit::component::{ActiveTheme as _, Sizable as _};
use gpui_kit::*;
use orcxide_core::{Link, LinkSource, Origin};
use orcxide_terminal::PullLink;
use serde_json::Value;

use super::Workbench;
use crate::backend::Backend;
use crate::github::Gh;
use crate::i18n::{tr, trf};
use crate::layout::Id;

/// The most pull requests that are asked about at once.
const AT_ONCE: usize = 3;

/// Tells the terminals of this run of the program from those of another, without a daemon to number them.
static RUN: LazyLock<String> = LazyLock::new(|| {
    let now = SystemTime::now().duration_since(UNIX_EPOCH);
    format!("{}-{}", std::process::id(), now.map_or(0, |d| d.as_nanos()))
});

/// What one terminal showed.
#[derive(Clone)]
struct Seen {
    path: PathBuf,
    url: String,
    number: u64,
    origin: Origin,
    /// The workspace had the link when it was shown.
    was_linked: bool,
}

#[derive(Default)]
pub(super) struct Watched {
    /// What is being asked about or waits for that, so that it is asked once.
    pending: HashSet<(PathBuf, String, String)>,
    waiting: VecDeque<Seen>,
    asking: usize,
}

/// What git says is checked out in a worktree.
#[derive(Debug, Default, PartialEq, Eq)]
struct Checkout {
    branch: Option<String>,
    head: Option<String>,
    /// The branch on the remote that it is pushed to.
    push: Option<String>,
}

fn git(path: &Path, arguments: &[&str]) -> Option<String> {
    let output = Command::new("git")
        .args(arguments)
        .current_dir(path)
        .output()
        .ok()?;
    let said = String::from_utf8_lossy(&output.stdout).trim().to_owned();
    (output.status.success() && !said.is_empty()).then_some(said)
}

impl Checkout {
    fn read(path: &Path) -> Self {
        let push = git(path, &["rev-parse", "--abbrev-ref", concat!("@", "{push}")]);
        Self {
            branch: git(path, &["symbolic-ref", "--quiet", "--short", "HEAD"]),
            head: git(path, &["rev-parse", "--verify", "--quiet", "HEAD"]),
            push: push.and_then(|push| Some(push.split_once('/')?.1.to_owned())),
        }
    }
}

/// Whether the pull request at `url` is that of what is checked out, as far as GitHub says.
fn confirmed(gh: &Gh, checkout: &Checkout, url: &str, number: u64, was_linked: bool) -> bool {
    let same = |view: &Value| view["number"].as_u64() == Some(number) && view["url"] == *url;
    let fields = "number,url,headRefName,headRefOid";
    if !was_linked && let Ok(exact) = gh.json(&["pr", "view", url, "--json", fields]) {
        let text = |field: &str| exact[field].as_str().filter(|text| !text.is_empty());
        let branch = text("headRefName");
        let head = text("headRefOid");
        let of_branch = |branch: &str| {
            Some(branch) == checkout.branch.as_deref() || Some(branch) == checkout.push.as_deref()
        };
        if !same(&exact)
            || branch.is_some_and(|branch| !of_branch(branch))
            || head.is_some_and(|head| Some(head) != checkout.head.as_deref())
        {
            return false;
        }
        if branch.is_some() && head.is_some() {
            return true;
        }
    }
    // What says less of its head is confirmed by the pull request of the branch.
    let linked = number.to_string();
    let mut arguments = vec!["pr", "view"];
    if was_linked {
        arguments.push(&linked);
    }
    arguments.extend(["--json", "number,url"]);
    gh.json(&arguments).is_ok_and(|view| same(&view))
}

fn linked<'a>(links: &'a [Link], url: &str, number: u64) -> Option<&'a Link> {
    let key = format!("#{number}");
    links.iter().find(|link| {
        link.source == LinkSource::Pull
            && link.key == key
            && (link.url.is_empty() || link.url == url)
    })
}

impl Workbench {
    /// What the terminal of `pane` is known by, while it lives.
    fn terminal_mark(&self, pane: Id) -> String {
        let session = self.panes.get(&pane).and_then(|pane| pane.session);
        match (&self.backend, session) {
            (Backend::Daemon(client), Some(session)) => {
                format!("daemon:{}:{session}", client.since)
            }
            _ => format!("window:{}:{}:{pane}", *RUN, self.windows.number),
        }
    }

    /// The workspace, tab and pane of the terminal that `mark` names, in the workspace at `path`.
    fn pane_marked(&self, path: &Path, mark: &str) -> Option<(usize, usize, Id)> {
        let at = self
            .workspaces
            .iter()
            .position(|w| w.path.as_deref() == Some(path))?;
        let tabs = self.workspaces[at].tabs.iter().enumerate();
        tabs.into_iter().find_map(|(index, tab)| {
            let panes = tab.layout.panes().into_iter();
            let mut marked = panes.filter(|&pane| self.terminal_mark(pane) == mark);
            marked.next().map(|pane| (at, index, pane))
        })
    }

    /// A terminal showed the address of a pull request.
    pub(super) fn pull_link_shown(
        &mut self,
        pane: Id,
        link: PullLink,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        let found = self.workspaces.iter().find_map(|workspace| {
            let tabs = workspace.tabs.iter().enumerate();
            let (index, tab) = tabs
                .into_iter()
                .find(|(_, tab)| tab.layout.panes().contains(&pane))?;
            Some((workspace.path.clone()?, index, tab))
        });
        let Some((path, index, tab)) = found else {
            return;
        };
        // Only a checkout of a repository has pull requests.
        let of_git = self.sidebar.projects.iter().any(|project| {
            let mut worktrees = project.worktrees.iter();
            !project.repository.folder && worktrees.any(|w| w.path == path && !w.bare && !w.missing)
        });
        if !of_git {
            return;
        }
        let details = self.details_of(&path);
        let any_pull = details.links.iter().any(|l| l.source == LinkSource::Pull);
        if !any_pull && details.unlinked_pull == Some(link.number) {
            return;
        }
        let origin = Origin {
            terminal: self.terminal_mark(pane),
            host: tab.host.as_ref().map(|on| on.host.clone()),
            label: Some(self.tab_title(tab, index, cx)),
            agent: tab
                .agent
                .clone()
                .or_else(|| self.recognised_name(tab).map(str::to_owned)),
            conversation: self.conversation_of(pane),
        };
        let had = linked(&details.links, &link.url, link.number);
        let was_linked = had.is_some();
        let same_address = had.is_some_and(|had| had.url == link.url);
        let seen = Seen {
            path,
            url: link.url,
            number: link.number,
            origin,
            was_linked,
        };
        if same_address {
            return self.keep_seen(&seen, window, cx);
        }
        let key = (
            seen.path.clone(),
            seen.url.clone(),
            seen.origin.terminal.clone(),
        );
        if self.pulls.shown.pending.insert(key) {
            self.pulls.shown.waiting.push_back(seen);
            self.confirm_shown(window, cx);
        }
    }

    /// Ask about what waits, a few at a time.
    fn confirm_shown(&mut self, window: &Window, cx: &Context<Self>) {
        while self.pulls.shown.asking < AT_ONCE {
            let Some(seen) = self.pulls.shown.waiting.pop_front() else {
                return;
            };
            self.pulls.shown.asking += 1;
            let gh = self.gh_at(seen.path.clone());
            cx.spawn_in(window, async move |this, cx| {
                let asked = seen.clone();
                let confirmed = cx
                    .background_spawn(async move {
                        let before = Checkout::read(&asked.path);
                        confirmed(&gh, &before, &asked.url, asked.number, asked.was_linked)
                            // Another branch may have been checked out meanwhile.
                            && Checkout::read(&asked.path) == before
                    })
                    .await;
                let _ = this.update_in(cx, |this, window, cx| {
                    this.pulls.shown.asking -= 1;
                    this.pulls.shown.pending.remove(&(
                        seen.path.clone(),
                        seen.url.clone(),
                        seen.origin.terminal.clone(),
                    ));
                    if confirmed {
                        this.keep_seen(&seen, window, cx);
                    }
                    this.confirm_shown(window, cx);
                });
            })
            .detach();
        }
    }

    /// Link the pull request, when it is not yet, and say which terminal showed it.
    fn keep_seen(&mut self, seen: &Seen, window: &Window, cx: &mut Context<Self>) {
        let mut details = self.details_of(&seen.path);
        let before = details.clone();
        match linked(&details.links, &seen.url, seen.number) {
            Some(had) if had.url.is_empty() => {
                let key = had.key.clone();
                for link in &mut details.links {
                    if link.source == LinkSource::Pull && link.key == key && link.url.is_empty() {
                        link.url.clone_from(&seen.url);
                    }
                }
            }
            Some(_) => {}
            // Unlinked while it was asked about.
            None if seen.was_linked => return,
            None => {
                let any = details.links.iter().any(|l| l.source == LinkSource::Pull);
                if !any && details.unlinked_pull == Some(seen.number) {
                    return;
                }
                details.links.push(Link {
                    source: LinkSource::Pull,
                    key: format!("#{}", seen.number),
                    url: seen.url.clone(),
                });
            }
        }
        details.saw(&seen.url, seen.origin.clone());
        details.tidy();
        if details == before {
            return;
        }
        // At once, so that what is shown next is added to this and not to what was there before it.
        for project in &mut self.sidebar.projects {
            if project.worktrees.iter().any(|w| w.path == seen.path) {
                project.details.insert(seen.path.clone(), details.clone());
            }
        }
        let change = crate::backend::Change::Details {
            path: seen.path.clone(),
            details,
        };
        self.change(change, window, cx, |_, _, _, _| {});
    }

    /// The title of the tab that has the terminal of `origin` now, in any window.
    fn tab_that_showed(&self, path: &Path, origin: &Origin, cx: &App) -> Option<String> {
        let of = |workbench: &Self| {
            let (at, index, _) = workbench.pane_marked(path, &origin.terminal)?;
            let tab = &workbench.workspaces[at].tabs[index];
            Some(workbench.tab_title(tab, index, cx))
        };
        of(self).or_else(|| {
            let others = self.other_windows(cx).into_iter();
            others
                .into_iter()
                .find_map(|other| of(other.workbench.read(cx)))
        })
    }

    /// Bring the pane of the terminal that `mark` names to the front, in the window that has it.
    fn show_terminal_marked(
        &mut self,
        path: &Path,
        mark: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let show = |this: &mut Self, window: &mut Window, cx: &mut Context<Self>| {
            let Some((at, index, pane)) = this.pane_marked(path, mark) else {
                return false;
            };
            let path = this.workspaces[at].path.clone();
            this.form = None;
            this.show_workspace(path, window, cx);
            this.show_tab(index, window, cx);
            if let Some(tab) = this.tab_mut() {
                tab.active = pane;
            }
            this.focus_active(window, cx);
            cx.notify();
            true
        };
        if show(self, window, cx) {
            return;
        }
        for other in self.other_windows(cx) {
            let shown = other.window.update(cx, |_, window, cx| {
                other.workbench.update(cx, |this, cx| {
                    let shown = show(this, window, cx);
                    if shown {
                        window.activate_window();
                    }
                    shown
                })
            });
            if shown.unwrap_or_default() {
                return;
            }
        }
    }

    /// "Seen in …" for each terminal that showed the link at `url` of the workspace at `path`; with `compact` each is
    /// a mark with those words over it.
    pub(super) fn seen_in(
        &self,
        path: &Path,
        url: &str,
        compact: bool,
        cx: &Context<Self>,
    ) -> Vec<AnyElement> {
        let details = self.details_of(&path.to_path_buf());
        let origins = details.seen.get(url).into_iter().flatten();
        origins
            .enumerate()
            .map(|(at, origin)| {
                let live = self.tab_that_showed(path, origin, cx);
                let label = live
                    .clone()
                    .or_else(|| origin.label.clone())
                    .or_else(|| origin.agent.clone())
                    .unwrap_or_else(|| tr("Terminal").to_owned());
                let mut said = trf("Seen in {}", &[&label]);
                if live.is_none() {
                    said = format!("{said} · {}", tr("Tab unavailable"));
                }
                let selector = SharedString::from(format!("seen-{at}"));
                let place = div().debug_selector(move || selector.to_string());
                if !compact && live.is_none() {
                    return place
                        .text_xs()
                        .text_color(cx.theme().muted_foreground)
                        .child(said)
                        .into_any_element();
                }
                let button = Button::new(("seen-in", at)).ghost().xsmall();
                let button = if compact {
                    button.icon(IconName::SquareTerminal).tooltip(said)
                } else {
                    let tooltip = origin.conversation.as_ref().map_or_else(
                        || said.clone(),
                        |conversation| format!("{said} · {conversation}"),
                    );
                    button.label(said).tooltip(tooltip)
                };
                let (path, mark) = (path.to_path_buf(), origin.terminal.clone());
                let button = button.on_click(cx.listener(move |this, _, window, cx| {
                    cx.stop_propagation();
                    this.show_terminal_marked(&path, &mark, window, cx);
                }));
                place.child(button).into_any_element()
            })
            .collect()
    }

    /// `mark`, the badge of a linked review on a card, with a card over it that names the terminals that showed it.
    pub(super) fn with_seen_in(
        &self,
        id: String,
        path: &Path,
        url: &str,
        mark: Stateful<Div>,
        cx: &Context<Self>,
    ) -> AnyElement {
        let details = self.details_of(&path.to_path_buf());
        if details.seen.get(url).is_none_or(Vec::is_empty) {
            return mark.into_any_element();
        }
        let (workbench, path, url) = (cx.weak_entity(), path.to_path_buf(), url.to_owned());
        HoverCard::new(SharedString::from(id))
            .trigger(mark)
            .content(move |_, _, cx| {
                let card = workbench.upgrade().map(|this| {
                    this.update(cx, |this, cx| {
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .text_xs()
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .child(url.clone())
                            .children(this.seen_in(&path, &url, true, cx))
                    })
                });
                div().children(card)
            })
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::os::unix::fs::PermissionsExt as _;

    use super::{Checkout, Gh, confirmed};

    /// An empty directory of this test.
    fn temporary(name: &str) -> std::path::PathBuf {
        let directory =
            std::env::temp_dir().join(format!("orcxide-pull-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&directory);
        fs::create_dir_all(&directory).expect("a directory");
        directory
    }

    /// A `gh` that answers `exact` when an address is asked for and `branch` otherwise.
    fn stand_in(directory: &std::path::Path, exact: &str, branch: &str) -> Gh {
        let script = format!(
            "#!/bin/sh\ncase \"$3\" in http*) echo '{exact}';; *) echo '{branch}';; esac\n"
        );
        let program = directory.join("gh");
        fs::write(&program, script).expect("the stand-in");
        fs::set_permissions(&program, fs::Permissions::from_mode(0o755)).expect("executable");
        Gh::new(
            &[program.to_string_lossy().into_owned()],
            directory.to_owned(),
        )
    }

    #[test]
    fn only_a_pull_request_of_what_is_checked_out_is_confirmed() {
        let url = "https://github.com/o/r/pull/4";
        let checkout = Checkout {
            branch: Some("topic".to_owned()),
            head: Some("abc".to_owned()),
            push: None,
        };
        let view = |branch: &str, head: &str| {
            format!(
                r#"{{"number":4,"url":"{url}","headRefName":"{branch}","headRefOid":"{head}"}}"#
            )
        };
        let other = r#"{"number":9,"url":"u"}"#;
        let said = |exact: &str, branch: &str, was_linked: bool| {
            let directory = temporary("confirm");
            let gh = stand_in(&directory, exact, branch);
            let said = confirmed(&gh, &checkout, url, 4, was_linked);
            let _ = fs::remove_dir_all(&directory);
            said
        };
        assert!(said(&view("topic", "abc"), other, false));
        assert!(!said(&view("main", "abc"), &view("topic", "abc"), false));
        assert!(!said(&view("topic", "old"), &view("topic", "abc"), false));
        // Without the head, the pull request of the branch has to be that one.
        assert!(said(&view("topic", ""), &view("topic", ""), false));
        assert!(!said(&view("topic", ""), other, false));
        // A link that is there is confirmed by its number alone.
        assert!(said("{}", &view("", ""), true));
    }
}
