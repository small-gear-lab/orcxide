// The issues and pull requests of the list to jump with, found by what is typed or by a pasted address, what is
// searched, how much of it and the words for it follow Orca (https://github.com/stablyai/orca), commit 2f15851a3:
//   src/renderer/src/components/cmd-j/task-search-requests.ts
//   src/renderer/src/components/cmd-j/task-search-results.ts
//   src/renderer/src/components/cmd-j/PaletteCreateWorktreeRow.tsx
//   src/renderer/src/components/worktree-jump/tasks/use-worktree-jump-palette-task-search.ts
//   src/renderer/src/lib/workspace/search/worktrees/worktree-palette-task-url-match.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! Issues and pull requests in the list to jump with, and the workspaces that are made for them.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use gpui_kit::{AppContext as _, Context, Window};
use orcxide_core::{Link, LinkSource, parse_reference};

use super::jump::{Found, Part};
use super::palette::{Kind, Target};
use super::ssh_hosts::items::ForHost;
use super::{Overlay, Workbench};
use crate::github::Gh;
use crate::github::hosted::item::Reference;
use crate::github::trackers::{self, Tracker};
use crate::i18n::{tr, trf};

/// The most that one source gives, and that all of them list.
const EACH: &str = "12";
const MOST: usize = 30;
/// How long nothing has to be typed before the sources are asked.
const WAIT: Duration = Duration::from_millis(600);

/// What an address is the address of.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Of {
    GithubPull,
    GithubIssue,
    GitlabMerge,
    GitlabIssue,
    Linear,
    Jira,
}

impl Of {
    fn read(link: &Link) -> Option<Self> {
        let url = &link.url;
        match link.source {
            LinkSource::Linear => Some(Self::Linear),
            LinkSource::Jira => Some(Self::Jira),
            LinkSource::Pull if url.contains("/-/merge_requests/") => Some(Self::GitlabMerge),
            LinkSource::Pull if url.contains("/pull/") => Some(Self::GithubPull),
            LinkSource::Issue if url.contains("/-/issues/") => Some(Self::GitlabIssue),
            LinkSource::Issue if url.contains("/issues/") => Some(Self::GithubIssue),
            _ => None,
        }
    }

    const fn name(self) -> &'static str {
        match self {
            Self::GithubPull => "GitHub pull request",
            Self::GithubIssue => "GitHub issue",
            Self::GitlabMerge => "GitLab merge request",
            Self::GitlabIssue => "GitLab issue",
            Self::Linear => "Linear issue",
            Self::Jira => "Jira issue",
        }
    }
}

/// `host/owner/repo` of the address of a remote or of a page of it, in small letters.
pub(super) fn repository_key(address: &str) -> Option<String> {
    let address = address.trim();
    let (host, path) = if let Some((_, rest)) = address.split_once("://") {
        rest.split_once('/')?
    } else {
        // As `git@host:owner/repo`.
        address.split_once(':')?
    };
    let host = host.rsplit('@').next()?.split(':').next()?;
    let path = ["/-/", "/pull/", "/issues/"]
        .iter()
        .filter_map(|mark| path.find(mark))
        .min()
        .map_or(path, |end| &path[..end]);
    let path = path.trim_matches('/').trim_end_matches(".git");
    (!host.is_empty() && !path.is_empty()).then(|| format!("{host}/{path}").to_lowercase())
}

pub(super) fn origin_of(repository: &Path) -> Option<String> {
    remote_of(repository, "origin")
}

/// The [`repository_key`] of the remote `name`.
pub(super) fn remote_of(repository: &Path, name: &str) -> Option<String> {
    let output = Command::new("git")
        .args(["remote", "get-url", name])
        .current_dir(repository)
        .output()
        .ok()?;
    repository_key(&String::from_utf8_lossy(&output.stdout))
}

fn number_of(link: &Link) -> Option<u64> {
    link.key.trim_start_matches(['#', '!']).parse().ok()
}

/// A row that makes a workspace for what `link` names.
const fn row(part: Option<Part>, title: String, why: Option<String>, link: Link) -> Found {
    Found {
        part,
        title,
        why,
        target: Target::Task(link),
    }
}

/// The row for a pasted address of an issue or a review.
pub(super) fn pasted(query: &str) -> Option<Found> {
    let link = parse_reference(query).ok()?;
    let of = Of::read(&link)?;
    let title = match of {
        Of::Linear => trf("Create worktree from Linear issue {}", &[&link.key]),
        Of::Jira => trf("Create worktree from Jira issue {}", &[&link.key]),
        _ => {
            let key = repository_key(&link.url)?;
            let name = key.rsplit('/').next()?;
            let number = number_of(&link)?.to_string();
            trf(
                "Create worktree from {} {}#{}",
                &[tr(of.name()), name, &number],
            )
        }
    };
    let why = Some(link.url.clone());
    Some(row(None, title, why, link))
}

/// What is asked of one repository.
struct Asked {
    directory: PathBuf,
    gh: Gh,
    glab: Gh,
}

fn found(source: LinkSource, key: &str, url: &str, title: &str, state: &str) -> Found {
    let link = Link {
        source,
        key: key.to_owned(),
        url: url.to_owned(),
    };
    let why = Some(format!("{key} · {state}"));
    row(Some(Part::Tasks), title.to_owned(), why, link)
}

/// The open issues of the repositories that have `query`, as their `gh` or `glab` finds them.
fn search_repositories(
    asked: &[Asked],
    query: &str,
    github: bool,
    gitlab: bool,
) -> (Vec<Found>, Vec<&'static str>) {
    let mut all = Vec::new();
    let mut failed = BTreeSet::new();
    for one in asked {
        // Without an `origin` at one of the two there is nothing to ask about.
        let Some(origin) = origin_of(&one.directory) else {
            continue;
        };
        let host = origin.split('/').next().unwrap_or_default();
        let is_gitlab = host.contains("gitlab");
        if !is_gitlab && !host.contains("github") {
            continue;
        }
        let (name, answer) = if is_gitlab && gitlab {
            let arguments = [
                "issue",
                "list",
                "--search",
                query,
                "--per-page",
                EACH,
                "--output",
                "json",
            ];
            ("GitLab", one.glab.json(&arguments))
        } else if !is_gitlab && github {
            let sought = format!("is:issue is:open {query}");
            let arguments = [
                "issue",
                "list",
                "--search",
                &sought,
                "--limit",
                EACH,
                "--json",
                "number,title,url,state",
            ];
            ("GitHub", one.gh.json(&arguments))
        } else {
            continue;
        };
        let Ok(answer) = answer else {
            failed.insert(name);
            continue;
        };
        all.extend(answer.as_array().into_iter().flatten().filter_map(|item| {
            let number = item["number"].as_u64().or_else(|| item["iid"].as_u64())?;
            let url = item["url"].as_str().or_else(|| item["web_url"].as_str())?;
            let state = item["state"].as_str()?.to_lowercase();
            Some(found(
                LinkSource::Issue,
                &format!("#{number}"),
                url,
                item["title"].as_str()?,
                &state,
            ))
        }));
    }
    (all, failed.into_iter().collect())
}

impl Workbench {
    /// Ask the sources for issues that have `query`, after a moment without typing, and list them under what was
    /// found here.
    pub(super) fn search_tasks(&mut self, query: &str, cx: &Context<Self>) {
        let query = query.to_owned();
        let not_searched = query.chars().count() < 2
            || query.len() > 2048
            || query.contains("://")
            || parse_reference(&query).is_ok();
        let repositories = self.task_repositories();
        let asked: Vec<Asked> = repositories
            .into_iter()
            .map(|directory| Asked {
                gh: self.gh_at(directory.clone()),
                glab: self.glab_at(directory.clone()),
                directory,
            })
            .collect();
        let sources = self.settings.integrations.sources;
        let variables = self.tracker_variables();
        let Some(palette) = self.palette.as_mut().filter(|_| !not_searched) else {
            return;
        };
        palette.searching = Some(cx.spawn(async move |this, cx| {
            // The one before is given up when more is typed.
            cx.background_executor().timer(WAIT).await;
            let _ = this.update(cx, |this, cx| {
                this.say_in_palette(Some(tr("Searching tasks…").into()), cx);
            });
            let (mut rows, failed) = cx
                .background_spawn(async move {
                    let (mut rows, mut failed) =
                        search_repositories(&asked, &query, sources.github, sources.gitlab);
                    let env = |name: &str| {
                        let hidden = (!sources.linear && name == "ORCXIDE_LINEAR_API_KEY")
                            || (!sources.jira && name == "ORCXIDE_JIRA_API_TOKEN");
                        (!hidden).then(|| variables(name)).flatten()
                    };
                    let (tickets, errors) = trackers::list(&env, trackers::Preset::Assigned);
                    let sought = query.to_lowercase();
                    let has = |text: &str| text.to_lowercase().contains(&sought);
                    rows.extend(
                        tickets
                            .into_iter()
                            .filter(|ticket| has(&ticket.title) || has(&ticket.key))
                            .map(|ticket| {
                                let source = match ticket.tracker {
                                    Tracker::Linear => LinkSource::Linear,
                                    Tracker::Jira => LinkSource::Jira,
                                };
                                found(
                                    source,
                                    &ticket.key,
                                    &ticket.url,
                                    &ticket.title,
                                    &ticket.state,
                                )
                            }),
                    );
                    if !errors.is_empty() {
                        failed.push("Linear / Jira");
                    }
                    (rows, failed)
                })
                .await;
            // One repository can be listed twice, as two checkouts of it.
            let mut seen = BTreeSet::new();
            rows.retain(|found| match &found.target {
                Target::Task(link) => seen.insert(link.url.clone()),
                _ => true,
            });
            rows.sort_by_key(|found| found.title.to_lowercase());
            rows.truncate(MOST);
            let note = (!failed.is_empty()).then(|| {
                let said = tr("Some task sources could not be searched");
                format!("{said}: {}", failed.join(", ")).into()
            });
            let _ = this.update(cx, |this, cx| {
                this.add_to_palette(rows, cx);
                this.say_in_palette(note, cx);
            });
        }));
    }

    /// The repositories of this computer that the filter lets through.
    fn task_repositories(&self) -> Vec<PathBuf> {
        let filter = self
            .palette
            .as_ref()
            .filter(|palette| palette.kind == Kind::Jump)
            .map(|palette| &palette.filter);
        let kept = self.sidebar.projects.iter().filter(|project| {
            let first = project.worktrees.first();
            let target = first.map(|worktree| Target::Workspace(worktree.path.clone()));
            let scope = target.and_then(|target| self.scope_of(&target));
            !project.repository.folder && filter.is_some_and(|filter| filter.keeps(scope.as_ref()))
        });
        kept.map(|project| project.repository.path.clone())
            .collect()
    }

    /// The dialog of a new workspace of `repository`, with `name` in it.
    pub(super) fn compose_worktree(
        &mut self,
        repository: PathBuf,
        name: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.ask_worktree(repository, window, cx);
        if let Some(field) = &self.sidebar.field {
            let input = field.input.clone();
            input.update(cx, |input, cx| input.set_value(name, window, cx));
        }
    }

    /// A task of the list, as Orca takes it: the workspace that has it, else its page; the dialog of a new workspace
    /// for a pasted address, and where `composer` asks for it. `listed` is its title where a search found it.
    pub(super) fn take_task(
        &mut self,
        link: Link,
        listed: Option<String>,
        composer: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if listed.is_some()
            && !composer
            && let Some(path) = self.workspace_for(&link)
        {
            self.show_workspace(Some(path), window, cx);
            return;
        }
        self.open_task(link, listed, composer, window, cx);
    }

    /// The workspace that was made for what `link` names, or was linked to it.
    fn workspace_for(&self, link: &Link) -> Option<PathBuf> {
        let mut projects = self.sidebar.projects.iter();
        projects.find_map(|project| {
            let mut details = project.details.iter();
            details
                .find(|(_, details)| details.links.iter().any(|kept| kept.url == link.url))
                .map(|(path, _)| path.clone())
        })
    }

    /// Find the repository of a task, then show its page or the dialog of a new workspace for it.
    fn open_task(
        &self,
        link: Link,
        listed: Option<String>,
        composer: bool,
        window: &Window,
        cx: &Context<Self>,
    ) {
        let Some(of) = Of::read(&link) else {
            return;
        };
        let shown = self.sidebar.repository_of(self.workspace().path.as_ref());
        let others = self.sidebar.projects.iter();
        let others = others.filter(|project| !project.repository.folder);
        let mut repositories: Vec<PathBuf> = shown.iter().cloned().collect();
        repositories.extend(others.map(|project| project.repository.path.clone()));
        let gh_program = self.gh_program.clone();
        let wanted = link.clone();
        let page = listed.is_some() && !composer;
        let preparing = cx.background_spawn(async move {
            if matches!(of, Of::Linear | Of::Jira) {
                let repository = shown
                    .ok_or_else(|| tr("Choose a workspace of a repository first").to_owned())?;
                return Ok((repository, listed.unwrap_or_default()));
            }
            let sought = repository_key(&wanted.url);
            let repository = repositories
                .into_iter()
                .find(|repository| sought.is_some() && origin_of(repository) == sought)
                .ok_or_else(|| trf("No project here has {} as its origin.", &[&wanted.url]))?;
            let number =
                number_of(&wanted).ok_or_else(|| tr("Couldn't create the worktree.").to_owned())?;
            let verb = match of {
                Of::GithubPull => "pr",
                Of::GitlabMerge => "mr",
                _ => "issue",
            };
            // The title names the workspace; without it the number does.
            let title = listed
                .or_else(|| {
                    matches!(of, Of::GithubPull | Of::GithubIssue)
                        .then(|| {
                            let number = number.to_string();
                            let gh = Gh::new(&gh_program, repository.clone());
                            let said = gh.json(&[verb, "view", &number, "--json", "title"]).ok()?;
                            said["title"].as_str().map(str::to_owned)
                        })
                        .flatten()
                })
                .unwrap_or_default();
            Ok::<_, String>((repository, title))
        });
        cx.spawn_in(window, async move |this, cx| {
            let prepared = preparing.await;
            let _ = this.update_in(cx, |this, window, cx| match prepared {
                Ok((repository, _)) if page => {
                    this.show_task_page(of, &link, repository, window, cx);
                }
                Ok((repository, title)) => {
                    if let Some(remote) = this.preferred_remote(&repository) {
                        let draft = link.url.clone();
                        let item = ForHost { link, title, draft };
                        this.ask_host_item(remote, item, window, cx);
                    } else {
                        this.ask_worktree(repository, window, cx);
                        this.take_item(link, title, window, cx);
                    }
                }
                Err(error) => {
                    this.sidebar.report(error);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// The page of a task among the tasks.
    fn show_task_page(
        &mut self,
        of: Of,
        link: &Link,
        repository: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.overlay != Some(Overlay::Tasks) {
            self.toggle_tasks(window, cx);
        }
        match of {
            Of::Linear => self.open_ticket(Tracker::Linear, link.key.clone(), window, cx),
            Of::Jira => self.open_ticket(Tracker::Jira, link.key.clone(), window, cx),
            Of::GithubPull | Of::GithubIssue => {
                if let Some(target) = crate::github::item::Target::of(&link.url) {
                    self.open_item(target, repository, window, cx);
                }
            }
            Of::GitlabMerge | Of::GitlabIssue => {
                if let Some(number) = number_of(link) {
                    let at = Reference {
                        merge_request: of == Of::GitlabMerge,
                        number,
                    };
                    self.open_gitlab(at, None, repository, window, cx);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::process::Command;
    use std::time::{Duration, Instant};

    use gpui_kit::{Entity, TestAppContext, VisualTestContext};
    use orcxide_core::{Project, Repository, RepositorySettings};

    use super::super::tests::workbench;
    use super::{WAIT, Workbench, pasted, repository_key};
    use crate::i18n::tr;

    #[test]
    fn a_remote_and_a_page_of_it_are_the_same_repository() {
        let key = Some("github.com/acme/web".to_owned());
        for address in [
            "git@github.com:Acme/web.git",
            "https://github.com/acme/web",
            "ssh://git@github.com:22/acme/web.git\n",
            "https://github.com/acme/web/pull/7",
            "https://github.com/acme/web/issues/7",
        ] {
            assert_eq!(repository_key(address), key, "{address}");
        }
        assert_eq!(
            repository_key("https://gitlab.com/a/b/c/-/merge_requests/2").as_deref(),
            Some("gitlab.com/a/b/c")
        );
        assert_eq!(repository_key("nonsense"), None);
    }

    #[test]
    fn a_pasted_address_offers_a_workspace() {
        let title = |url: &str| pasted(url).map(|found| found.title);
        assert_eq!(
            title("https://github.com/acme/web/pull/7").as_deref(),
            Some("Create worktree from GitHub pull request web#7")
        );
        assert_eq!(
            title("https://gitlab.com/a/web/-/issues/3").as_deref(),
            Some("Create worktree from GitLab issue web#3")
        );
        assert_eq!(
            title("https://linear.app/acme/issue/ENG-4/a-title").as_deref(),
            Some("Create worktree from Linear issue ENG-4")
        );
        assert_eq!(title("https://example.com/about"), None);
        assert_eq!(title("fix the crash"), None);
    }

    fn until(
        view: &Entity<Workbench>,
        cx: &mut VisualTestContext,
        done: impl Fn(&[String], Option<&str>) -> bool,
    ) -> Vec<String> {
        let deadline = Instant::now() + Duration::from_secs(20);
        loop {
            cx.run_until_parked();
            let (titles, said) = view.update(cx, |workbench, _| {
                let said = workbench.sidebar.problem().map(str::to_owned);
                (workbench.palette_titles(), said)
            });
            if done(&titles, said.as_deref()) {
                return titles;
            }
            assert!(Instant::now() < deadline, "never: {titles:?} {said:?}");
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    #[gpui_kit::test]
    fn the_list_moves_by_the_keys_of_orca(cx: &mut TestAppContext) {
        let (view, cx) = workbench(cx);
        cx.simulate_keystrokes("ctrl-k");
        cx.simulate_input("e");
        cx.run_until_parked();
        let rows = view.update(cx, |this, _| this.palette_titles().len());
        assert!(rows > 2, "{rows}");
        let at = |cx: &mut VisualTestContext| view.update(cx, |this, _| this.palette_row());
        for (keys, row) in [
            ("ctrl-n", Some(1)),
            ("ctrl-j", Some(2)),
            ("ctrl-p", Some(1)),
            ("ctrl-k", Some(0)),
            ("end", Some(rows - 1)),
            ("home", Some(0)),
        ] {
            cx.simulate_keystrokes(keys);
            assert_eq!(at(cx), row, "{keys}");
        }
    }

    #[gpui_kit::test]
    fn the_actions_of_orca_are_found_by_their_words(cx: &mut TestAppContext) {
        let (view, cx) = workbench(cx);
        cx.simulate_keystrokes("ctrl-k");
        for (typed, title) in [("restart", "Restart orcxide"), ("welcome", "Onboarding")] {
            cx.simulate_keystrokes("ctrl-a");
            cx.simulate_input(typed);
            cx.run_until_parked();
            let titles = view.update(cx, |this, _| this.palette_titles());
            assert!(
                titles.iter().any(|found| found.starts_with(title)),
                "{titles:?}"
            );
        }
    }

    #[gpui_kit::test]
    fn issues_are_searched_after_a_pause_and_a_strange_address_is_refused(cx: &mut TestAppContext) {
        let root =
            std::env::temp_dir().join(format!("orcxide-palette-tasks-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let repository = root.join("web");
        std::fs::create_dir_all(&repository).expect("directory");
        for arguments in [
            &["init", "-q"][..],
            &["remote", "add", "origin", "git@github.com:acme/web.git"],
        ] {
            let done = Command::new("git")
                .args(arguments)
                .current_dir(&repository)
                .status();
            assert!(done.expect("git").success());
        }
        // Stands in for `gh`, and notes what it was asked.
        let gh = root.join("gh");
        std::fs::write(
            &gh,
            format!(
                "echo \"$*\" >> {}/asked\necho '[{{\"number\":5,\"title\":\"Segfault on start\",\
                 \"url\":\"https://github.com/acme/web/issues/5\",\"state\":\"OPEN\"}}]'\n",
                root.display()
            ),
        )
        .expect("script");
        let (view, cx) = workbench(cx);
        cx.update(|_, cx| {
            view.update(cx, |workbench, _| {
                workbench.gh_program = vec!["sh".to_owned(), gh.to_string_lossy().into_owned()];
                workbench.sidebar.projects = vec![Project {
                    repository: Repository {
                        path: repository.clone(),
                        name: "web".to_owned(),
                        folder: false,
                        settings: RepositorySettings::default(),
                    },
                    worktrees: Vec::new(),
                    details: std::collections::BTreeMap::new(),
                    problem: None,
                    task_folders: std::collections::BTreeMap::default(),
                }];
            });
        });
        cx.simulate_keystrokes("ctrl-k");
        cx.simulate_input("segfault");
        cx.run_until_parked();
        assert!(!root.join("asked").exists());
        cx.executor().advance_clock(WAIT);
        let titles = until(&view, cx, |titles, _| {
            titles.iter().any(|title| title == "Segfault on start")
        });
        assert!(titles.len() == 1, "{titles:?}");
        let asked = std::fs::read_to_string(root.join("asked")).expect("asked");
        assert!(
            asked.contains("--search is:issue is:open segfault --limit 12"),
            "{asked}"
        );

        // An address of a repository that no project here has makes nothing.
        cx.simulate_keystrokes("escape ctrl-k");
        cx.simulate_input("https://github.com/other/thing/issues/1");
        cx.run_until_parked();
        cx.simulate_keystrokes("enter");
        let wanted = tr("No project here has {} as its origin.")
            .replace("{}", "https://github.com/other/thing/issues/1");
        until(&view, cx, |_, said| said == Some(wanted.as_str()));
        let _ = std::fs::remove_dir_all(&root);
    }
}
