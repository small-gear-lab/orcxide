// The sources the name of a new workspace searches, their tabs and their words follow Orca
// (https://github.com/stablyai/orca), commit 544803b9c:
//   src/renderer/src/components/new-workspace/name-field/smart-workspace-name-field-copy.ts
//   src/renderer/src/components/new-workspace/source-search/smart-workspace-localized-options.tsx
//   src/renderer/src/components/new-workspace/source-search/SmartWorkspaceSourceResultList.tsx
//   src/renderer/src/components/new-workspace/source-search/smart-workspace-source-row-content.tsx
// and, for a link to another repository, at commit 219953a35ee6:
//   src/renderer/src/components/new-workspace/name-field/smart-workspace-cross-repo-dialog.tsx
//   src/renderer/src/components/new-workspace/source-search/smart-workspace-github-direct-link.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! The name field of a new workspace also searches pull requests, issues, branches, Linear and Jira: what is taken
//! from there names the workspace, is kept as its link and, for a pull request, is what it starts from.

use std::path::{Path, PathBuf};
use std::time::Duration;

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use orcxide_core::{Link, LinkSource, NewWorktree, parse_reference};
use serde_json::Value;

use super::Workbench;
use super::dialog::button;
use super::palette_tasks::{origin_of, pasted, remote_of, repository_key};
use crate::backend::Change;
use crate::github::Gh;
use crate::github::items::{self, fetch_pull};
use crate::github::trackers::{self, Tracker};
use crate::i18n::{tr, trf};

/// How long nothing has to be typed before the sources are asked.
const WAIT: Duration = Duration::from_millis(300);
/// The most that each source gives, and the most rows that are listed.
const EACH: &str = "12";
const MOST: usize = 8;

/// Where the name field looks.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(super) enum Mode {
    #[default]
    Smart,
    Github,
    Linear,
    Jira,
    Gitlab,
    Branches,
    /// Nowhere: what is typed is the name.
    Text,
}

impl Mode {
    const fn label(self) -> &'static str {
        match self {
            Self::Smart => "Smart",
            Self::Github => "GitHub",
            Self::Linear => "Linear",
            Self::Jira => "Jira",
            Self::Gitlab => "GitLab",
            Self::Branches => "Branch",
            Self::Text => "Name",
        }
    }

    const fn placeholder(self) -> &'static str {
        match self {
            Self::Smart => "Type a name, #1234, branch, GitHub/GitLab, Linear, or Jira URL",
            Self::Github => "Search GitHub PRs and issues",
            Self::Gitlab => "Search GitLab MRs and issues",
            Self::Branches => "Search branches",
            Self::Linear => "Search Linear issues",
            Self::Jira => "Search Jira issues or paste an issue URL",
            Self::Text => "Workspace name",
        }
    }
}

/// A link to another repository of GitHub than the one of the project of the dialog, which is asked about.
#[derive(Debug, Clone)]
struct Elsewhere {
    link: Link,
    title: String,
    /// `owner/repo` of the link.
    slug: String,
    /// The project of the list that is that repository.
    matching: Option<(PathBuf, String)>,
}

/// The dialog of a workspace to come back to once the project of a pasted link is added.
pub(super) struct Returning {
    repository: PathBuf,
    typed: String,
    prompt: SharedString,
    note: SharedString,
    agent: Option<String>,
}

/// What to do about such a link.
enum Answer {
    Cancel,
    Keep,
    Switch(PathBuf),
    Add,
}

/// Something to make the workspace for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Row {
    Link { link: Link, title: String },
    Branch(String),
}

#[derive(Default)]
pub(super) struct NameSearch {
    pub(super) mode: Mode,
    pub(super) rows: Vec<Row>,
    /// The row the arrows are on.
    chosen: Option<usize>,
    /// What was taken, and the name it gave.
    pub(super) picked: Option<(Link, String)>,
    /// Whether the forge of the project is a GitLab; nothing where it has none.
    pub(super) forge: Option<bool>,
    /// Why a source could not be searched.
    said: Option<SharedString>,
    asking: Option<Task<()>>,
    /// The name for which the rows are.
    sought: String,
    elsewhere: Option<Elsewhere>,
    /// What was typed when the question about another repository was turned down.
    refused: Option<String>,
    /// The address of a pull request that was kept for a project of another repository: nothing of it is fetched.
    foreign: Option<String>,
}

/// The name of a workspace for an item: what it is, its number or key, and the first words of its title.
pub(super) fn name_for(link: &Link, title: &str) -> String {
    let words: Vec<&str> = title.split_whitespace().take(6).collect();
    let number = link.key.trim_start_matches(['#', '!']);
    let kind = match link.source {
        LinkSource::Pull if link.url.contains("/-/merge_requests/") => "mr",
        LinkSource::Pull => "pr",
        LinkSource::Issue => "issue",
        LinkSource::Linear | LinkSource::Jira => "",
    };
    format!("{kind} {number} {}", words.join(" "))
        .trim()
        .to_owned()
}

/// What a `gh` or `glab` answer lists, or the one thing it says.
pub(super) fn rows_of(answer: &Value, source: LinkSource) -> Vec<Row> {
    let one = answer.is_object().then_some(answer);
    let listed = answer.as_array().into_iter().flatten().chain(one);
    listed
        .filter_map(|item| {
            let number = item["number"].as_u64().or_else(|| item["iid"].as_u64())?;
            let url = item["url"].as_str().or_else(|| item["web_url"].as_str())?;
            // Asked for one by its number, a pull request answers as an issue too.
            let source = if url.contains("/pull/") {
                LinkSource::Pull
            } else {
                source
            };
            Some(Row::Link {
                title: item["title"].as_str()?.to_owned(),
                link: Link {
                    source,
                    key: format!("#{number}"),
                    url: url.to_owned(),
                },
            })
        })
        .collect()
}

/// The pull requests and issues of the forge that have `sought`; `#12` is that one.
pub(super) fn search_forge(gh: &Gh, gitlab: bool, sought: &str) -> Result<Vec<Row>, String> {
    let fields = "number,title,url";
    if let Some(number) = sought
        .strip_prefix('#')
        .filter(|n| n.parse::<u64>().is_ok())
    {
        let answer = if gitlab {
            gh.json(&["issue", "view", number, "--output", "json"])
        } else {
            gh.json(&["issue", "view", number, "--json", fields])
        };
        return answer.map(|answer| rows_of(&answer, LinkSource::Issue));
    }
    let mut rows = Vec::new();
    for (noun, source) in [
        (if gitlab { "mr" } else { "pr" }, LinkSource::Pull),
        ("issue", LinkSource::Issue),
    ] {
        let mut arguments = vec![noun, "list"];
        if !sought.is_empty() {
            arguments.extend(["--search", sought]);
        }
        if gitlab {
            arguments.extend(["--per-page", EACH, "--output", "json"]);
        } else {
            arguments.extend(["--limit", EACH, "--json", fields]);
        }
        rows.extend(rows_of(&gh.json(&arguments)?, source));
    }
    Ok(rows)
}

/// The assigned issues of a tracker that have `sought`.
fn search_tracker(
    wanted: Tracker,
    env: &dyn Fn(&str) -> Option<String>,
    sought: &str,
) -> (Vec<Row>, Vec<String>) {
    let (tickets, errors) = trackers::list(env, trackers::Preset::Assigned);
    let sought = sought.to_lowercase();
    let has = |text: &str| text.to_lowercase().contains(&sought);
    let rows = tickets
        .into_iter()
        .filter(|t| t.tracker == wanted && (has(&t.title) || has(&t.key)))
        .map(|ticket| Row::Link {
            title: ticket.title,
            link: Link {
                source: match wanted {
                    Tracker::Linear => LinkSource::Linear,
                    Tracker::Jira => LinkSource::Jira,
                },
                key: ticket.key,
                url: ticket.url,
            },
        })
        .collect();
    (rows, errors)
}

impl Workbench {
    fn name_text(&self, cx: &App) -> String {
        let field = self.sidebar.field.as_ref();
        field.map_or_default(|f| f.input.read(cx).value().trim().to_owned())
    }

    fn search_of(&mut self) -> Option<&mut NameSearch> {
        let work = self.sidebar.field.as_mut()?.work.as_mut()?;
        Some(&mut work.search)
    }

    fn search(&self) -> Option<&NameSearch> {
        let work = self.sidebar.field.as_ref()?.work.as_ref()?;
        Some(&work.search)
    }

    /// Learn which forge the project of the dialog has, and say in the name field what it searches.
    pub(super) fn ready_name_search(
        &self,
        repository: &Path,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        let Some(field) = &self.sidebar.field else {
            return;
        };
        let name = field.input.clone();
        let asking = name.clone();
        let asked = repository.to_owned();
        let reading = cx.background_spawn(async move {
            let origin = origin_of(&asked)?;
            let host = origin.split('/').next().unwrap_or_default();
            (host.contains("gitlab") || host.contains("github")).then(|| host.contains("gitlab"))
        });
        cx.spawn_in(window, async move |this, cx| {
            let forge = reading.await;
            let _ = this.update_in(cx, |this, window, cx| {
                // The dialog may be another one by now.
                if this
                    .sidebar
                    .field
                    .as_ref()
                    .is_some_and(|f| f.input == asking)
                    && let Some(search) = this.search_of()
                {
                    search.forge = forge;
                    let placeholder = tr(search.mode.placeholder());
                    asking.update(cx, |name, cx| name.set_placeholder(placeholder, window, cx));
                    this.search_names(window, cx);
                }
            });
        })
        .detach();
        cx.subscribe_in(&name, window, |this, name, event, window, cx| {
            if matches!(event, gpui_kit::component::input::InputEvent::Change) {
                let typed = name.read(cx).value().trim().to_owned();
                if this.search().is_some_and(|s| s.sought != typed) {
                    this.search_names(window, cx);
                }
            }
        })
        .detach();
    }

    /// Look for what is typed where the tab says, after a moment without typing.
    fn search_names(&mut self, window: &Window, cx: &mut Context<Self>) {
        let typed = self.name_text(cx);
        let Some(repository) = self
            .sidebar
            .field
            .as_ref()
            .and_then(|field| field.repository())
            .map(Path::to_path_buf)
        else {
            return;
        };
        let sources = self.settings.integrations.sources;
        let variables = self.tracker_variables();
        let gh = self.gh_at(repository.clone());
        let glab = self.glab_at(repository);
        let branches = self.branch_rows(&typed);
        let Some(search) = self.search_of() else {
            return;
        };
        search.sought.clone_from(&typed);
        search.chosen = None;
        search.said = None;
        search.asking = None;
        search.rows.clear();
        search.elsewhere = None;
        let mode = search.mode;
        // What was taken is what the name is of: nothing else is offered until it is let go.
        if search.picked.is_some() || mode == Mode::Text {
            cx.notify();
            return;
        }
        if self.search_link(&typed, cx) {
            return;
        }
        let Some(search) = self.search_of() else {
            return;
        };
        if matches!(mode, Mode::Smart | Mode::Branches)
            && !(mode == Mode::Smart && typed.is_empty())
        {
            search.rows = branches;
        }
        // Nothing is asked of a service before something is typed or its tab is chosen.
        let idle = mode == Mode::Branches || (mode == Mode::Smart && typed.chars().count() < 2);
        let forge = search.forge.filter(|gitlab| {
            let wanted = if *gitlab {
                sources.gitlab
            } else {
                sources.github
            };
            wanted && matches!(mode, Mode::Smart | Mode::Github | Mode::Gitlab)
        });
        let tracked: Vec<Tracker> = [
            (Tracker::Linear, Mode::Linear, sources.linear),
            (Tracker::Jira, Mode::Jira, sources.jira),
        ]
        .into_iter()
        .filter(|(_, own, on)| *on && (mode == Mode::Smart || mode == *own))
        .map(|(tracker, ..)| tracker)
        .collect();
        cx.notify();
        if idle || (forge.is_none() && tracked.is_empty()) {
            return;
        }
        search.asking = Some(cx.spawn_in(window, async move |this, cx| {
            cx.background_executor().timer(WAIT).await;
            let (rows, failed) = cx
                .background_spawn(async move {
                    let mut rows = Vec::new();
                    let mut failed = Vec::new();
                    if let Some(gitlab) = forge {
                        let asked = if gitlab { &glab } else { &gh };
                        match search_forge(asked, gitlab, &typed) {
                            Ok(found) => rows.extend(found),
                            Err(error) => failed.push(error),
                        }
                    }
                    for tracker in tracked {
                        // Only the one that is asked for: without its token the other is not asked.
                        let env = |name: &str| {
                            let other = match tracker {
                                Tracker::Linear => "ORCXIDE_JIRA_API_TOKEN",
                                Tracker::Jira => "ORCXIDE_LINEAR_API_KEY",
                            };
                            (name != other).then(|| variables(name)).flatten()
                        };
                        let (found, errors) = search_tracker(tracker, &env, &typed);
                        rows.extend(found);
                        failed.extend(errors);
                    }
                    (rows, failed)
                })
                .await;
            let _ = this.update(cx, |this, cx| {
                if let Some(search) = this.search_of() {
                    search.rows.extend(rows);
                    search.said = (!failed.is_empty()).then(|| failed.join("\n").into());
                    cx.notify();
                }
            });
        }));
    }

    /// A pasted address is looked up itself. Whether one was typed.
    fn search_link(&mut self, typed: &str, cx: &mut Context<Self>) -> bool {
        let Ok(link) = parse_reference(typed) else {
            return false;
        };
        let Some(search) = self.search_of().filter(|_| pasted(typed).is_some()) else {
            return false;
        };
        if search.refused.as_deref() != Some(typed) {
            // Its title is not known before it is asked for.
            search.rows = vec![Row::Link {
                link: link.clone(),
                title: String::new(),
            }];
            self.resolve_link(link, cx);
        }
        cx.notify();
        true
    }

    /// Ask GitHub for the title of a pasted link, and see whether it is of the repository of the project.
    fn resolve_link(&mut self, link: Link, cx: &Context<Self>) {
        let Some(repository) = self
            .sidebar
            .field
            .as_ref()
            .and_then(|field| field.repository())
            .map(Path::to_path_buf)
        else {
            return;
        };
        let Some(key) = repository_key(&link.url) else {
            return;
        };
        let host = key.split('/').next().unwrap_or_default();
        if !matches!(link.source, LinkSource::Pull | LinkSource::Issue) || !host.contains("github")
        {
            return;
        }
        // Asked of the backend: a project that was just added may not be in the sidebar yet.
        let repositories = self.backend.repositories();
        let gh = self.gh_at(repository.clone());
        let noun = if link.source == LinkSource::Pull {
            "pr"
        } else {
            "issue"
        };
        let address = link.url.clone();
        let asking = cx.background_spawn(async move {
            let item = gh.json(&[noun, "view", &address, "--json", "title"]);
            let title = item.ok().and_then(|item| {
                let title = item["title"].as_str();
                title.map(str::to_owned)
            });
            let of = |path: &Path| {
                [origin_of(path), remote_of(path, "upstream")]
                    .into_iter()
                    .flatten()
                    .collect::<Vec<_>>()
            };
            let own = of(&repository);
            // A project without a remote says nothing of which repository it is.
            let elsewhere = (!own.is_empty() && !own.contains(&key)).then(|| {
                let listed = repositories.list().into_iter();
                let found = listed
                    .filter(|p| !p.repository.folder)
                    .map(|p| (p.repository.path, p.repository.name))
                    .find(|(path, _)| of(path).contains(&key));
                let slug = key.split_once('/').map_or(key.as_str(), |(_, slug)| slug);
                (slug.to_owned(), found)
            });
            (title.unwrap_or_default(), elsewhere)
        });
        let resolving = cx.spawn(async move |this, cx| {
            let (title, elsewhere) = asking.await;
            let _ = this.update(cx, |this, cx| {
                let Some(search) = this.search_of() else {
                    return;
                };
                if let Some((slug, matching)) = elsewhere {
                    search.rows.clear();
                    search.chosen = None;
                    search.elsewhere = Some(Elsewhere {
                        link,
                        title,
                        slug,
                        matching,
                    });
                } else {
                    search.rows = vec![Row::Link { link, title }];
                }
                cx.notify();
            });
        });
        if let Some(search) = self.search_of() {
            search.asking = Some(resolving);
        }
    }

    fn answer_elsewhere(&mut self, answer: Answer, window: &mut Window, cx: &mut Context<Self>) {
        let typed = self.name_text(cx);
        let Some(asked) = self.search_of().and_then(|s| s.elsewhere.take()) else {
            return;
        };
        match answer {
            Answer::Cancel => {
                if let Some(search) = self.search_of() {
                    search.refused = Some(typed);
                }
            }
            Answer::Keep => {
                if let Some(search) = self.search_of() {
                    search.foreign = Some(asked.link.url.clone());
                }
                self.take_item(asked.link, asked.title, window, cx);
            }
            Answer::Switch(repository) => {
                self.switch_project(repository, window, cx);
                self.take_item(asked.link, asked.title, window, cx);
            }
            Answer::Add => self.add_and_return(typed, window, cx),
        }
        cx.notify();
    }

    /// Add the project of a link, and come back to the dialog of the workspace with the link and what was written
    /// there, as Orca does. It is asked about again then, now that the project may be in the list.
    fn add_and_return(&mut self, typed: String, window: &mut Window, cx: &mut Context<Self>) {
        let field = self.sidebar.field.as_ref();
        let repository = field.and_then(|f| f.repository()).map(Path::to_path_buf);
        let (prompt, note) = self.prompt_and_note(cx);
        self.close_field(window, cx);
        self.ask_repository(window, cx);
        self.sidebar.returning = repository.map(|repository| {
            Box::new(Returning {
                repository,
                typed,
                prompt,
                note,
                agent: self.sidebar.agent.clone(),
            })
        });
    }

    /// The first prompt and the note of the dialog.
    fn prompt_and_note(&self, cx: &App) -> (SharedString, SharedString) {
        let work = self.sidebar.field.as_ref().and_then(|f| f.work.as_ref());
        work.map_or_default(|work| {
            let prompt = work.prompt.read(cx).value();
            (prompt, work.note.read(cx).value())
        })
    }

    /// Open the dialog that a project was added for, as it was left.
    pub(super) fn return_to_workspace(
        &mut self,
        returning: Returning,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.ask_worktree(returning.repository, window, cx);
        self.sidebar.agent = returning.agent;
        self.write_again(returning.prompt, returning.note, window, cx);
        let Some(input) = self.sidebar.field.as_ref().map(|f| f.input.clone()) else {
            return;
        };
        input.update(cx, |input, cx| input.set_value(returning.typed, window, cx));
        self.search_names(window, cx);
    }

    fn write_again(
        &self,
        prompt: SharedString,
        note: SharedString,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let work = self.sidebar.field.as_ref().and_then(|f| f.work.as_ref());
        if let Some(work) = work {
            let (to_prompt, to_note) = (work.prompt.clone(), work.note.clone());
            to_prompt.update(cx, |input, cx| input.set_value(prompt, window, cx));
            to_note.update(cx, |input, cx| input.set_value(note, window, cx));
        }
    }

    /// Ask for the workspace in another project, with what was written for it.
    fn switch_project(&mut self, repository: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        let (prompt, note) = self.prompt_and_note(cx);
        let agent = self.sidebar.agent.clone();
        self.ask_worktree(repository, window, cx);
        self.sidebar.agent = agent;
        self.write_again(prompt, note, window, cx);
    }

    /// The question about a link to another repository.
    fn elsewhere_card(&self, asked: &Elsewhere, cx: &Context<Self>) -> Div {
        let current = self.sidebar.field.as_ref().and_then(|f| f.repository());
        let current = current.and_then(|path| self.project_at(path));
        let current = current.map_or_else(
            || tr("current project").to_owned(),
            |project| project.repository.name.clone(),
        );
        let keep = button("cross-repo-keep", trf("Keep {}", &[&current]), false, cx)
            .debug_selector(|| "cross-repo-keep".to_owned())
            .on_click(cx.listener(|this, _, window, cx| {
                this.answer_elsewhere(Answer::Keep, window, cx);
            }));
        let other = match &asked.matching {
            Some((path, name)) => {
                let path = path.clone();
                button("cross-repo-switch", trf("Switch to {}", &[name]), true, cx)
                    .debug_selector(|| "cross-repo-switch".to_owned())
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.answer_elsewhere(Answer::Switch(path.clone()), window, cx);
                    }))
            }
            None => button("cross-repo-add", tr("Add project..."), true, cx)
                .debug_selector(|| "cross-repo-add".to_owned())
                .on_click(cx.listener(|this, _, window, cx| {
                    this.answer_elsewhere(Answer::Add, window, cx);
                })),
        };
        let cancel = button("cross-repo-cancel", tr("Cancel"), false, cx)
            .debug_selector(|| "cross-repo-cancel".to_owned())
            .on_click(cx.listener(|this, _, window, cx| {
                this.answer_elsewhere(Answer::Cancel, window, cx);
            }));
        div()
            .debug_selector(|| "cross-repo".to_owned())
            .flex()
            .flex_col()
            .gap_1()
            .p_2()
            .border_1()
            .border_color(cx.theme().border)
            .rounded_md()
            .child(
                div()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(tr("Switch project?")),
            )
            .child(div().text_color(cx.theme().muted_foreground).child(trf(
                "The GitHub URL points to {}, which is different from the selected project.",
                &[&asked.slug],
            )))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .justify_end()
                    .gap_2()
                    .child(cancel)
                    .child(keep)
                    .child(other),
            )
    }

    /// The branches that have what is typed.
    fn branch_rows(&self, typed: &str) -> Vec<Row> {
        let work = self.sidebar.field.as_ref().and_then(|f| f.work.as_ref());
        let typed = typed.to_lowercase();
        let branches = work.map(|w| w.branches.iter()).into_iter().flatten();
        branches
            .filter(|b| b.name.to_lowercase().contains(&typed))
            .take(MOST)
            .map(|b| Row::Branch(b.name.clone()))
            .collect()
    }

    pub(super) fn choose_name_mode(
        &mut self,
        mode: Mode,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(field) = &self.sidebar.field else {
            return;
        };
        let name = field.input.clone();
        name.update(cx, |input, cx| {
            input.set_placeholder(tr(mode.placeholder()), window, cx);
            input.focus(window, cx);
        });
        if let Some(search) = self.search_of() {
            search.mode = mode;
        }
        self.search_names(window, cx);
    }

    /// Move among the rows with the arrows. Whether there are rows to move among.
    pub(super) fn move_in_names(&mut self, down: bool, cx: &mut Context<Self>) -> bool {
        let Some(search) = self.search_of().filter(|s| !s.rows.is_empty()) else {
            return false;
        };
        let count = search.rows.len().min(MOST);
        search.chosen = Some(match (search.chosen, down) {
            (None, true) => 0,
            (None, false) => count - 1,
            (Some(at), true) => (at + 1) % count,
            (Some(at), false) => (at + count - 1) % count,
        });
        cx.notify();
        true
    }

    /// Take the row the arrows are on, for the return key. Whether there was one.
    pub(super) fn take_chosen_name(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(row) = self.search().and_then(|s| s.rows.get(s.chosen?)).cloned() else {
            return false;
        };
        self.take_row(row, window, cx);
        true
    }

    /// Take an item that was chosen elsewhere into the name, as the composer of Orca is opened with it.
    pub(super) fn take_item(
        &mut self,
        link: Link,
        title: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.take_row(Row::Link { link, title }, window, cx);
    }

    fn take_row(&mut self, row: Row, window: &mut Window, cx: &mut Context<Self>) {
        let Some(field) = &self.sidebar.field else {
            return;
        };
        let name = field.input.clone();
        let base = field.work.as_ref().map(|work| work.branch.clone());
        let (value, picked) = match row {
            Row::Link { link, title } => {
                let value = name_for(&link, &title);
                (value.clone(), Some((link, value)))
            }
            // The workspace starts from it, and is called by the end of its name.
            Row::Branch(branch) => {
                if let Some(base) = base {
                    base.update(cx, |base, cx| base.set_value(branch.clone(), window, cx));
                }
                let leaf = branch.rsplit('/').next().unwrap_or(&branch);
                (leaf.to_owned(), None)
            }
        };
        if let Some(search) = self.search_of() {
            search.sought.clone_from(&value);
            search.picked = picked;
            search.rows.clear();
            search.chosen = None;
            search.asking = None;
        }
        name.update(cx, |input, cx| {
            input.set_value(value, window, cx);
            input.focus(window, cx);
        });
        cx.notify();
    }

    fn let_go_of_name(&mut self, window: &Window, cx: &mut Context<Self>) {
        if let Some(search) = self.search_of() {
            search.picked = None;
        }
        self.search_names(window, cx);
    }

    /// Where the pull request that was taken is fetched first, as the workspace starts from it. Whether it is.
    pub(super) fn fetch_picked(
        &mut self,
        repository: &Path,
        wanted: &NewWorktree,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some((link, _)) = self.search().and_then(|s| s.picked.clone()) else {
            return false;
        };
        // Its number is of another repository than the one it would be fetched from.
        if self
            .search()
            .is_some_and(|s| s.foreign.as_ref() == Some(&link.url))
        {
            return false;
        }
        let number = link.key.trim_start_matches(['#', '!']).parse::<u64>().ok();
        let Some(number) = number.filter(|_| {
            link.source == LinkSource::Pull && wanted.start.is_none() && wanted.branch.is_none()
        }) else {
            return false;
        };
        let kind = if link.url.contains("/-/merge_requests/") {
            items::Kind::MergeRequest
        } else {
            items::Kind::Pull
        };
        let Some(field) = &mut self.sidebar.field else {
            return false;
        };
        field.waiting = true;
        field.error = None;
        let name = field.input.clone();
        let (repository, mut wanted) = (repository.to_owned(), wanted.clone());
        let at: PathBuf = repository.clone();
        let fetching = cx.background_spawn(async move { fetch_pull(&at, kind, number) });
        cx.spawn_in(window, async move |this, cx| {
            let fetched = fetching.await;
            let _ = this.update_in(cx, |this, window, cx| {
                // Put away meanwhile, and nothing is made.
                let Some(field) = this.sidebar.field.as_mut().filter(|f| f.input == name) else {
                    return;
                };
                match fetched {
                    Ok(start) => {
                        wanted.start = Some(start);
                        this.submit(Change::Create { repository, wanted }, window, cx);
                    }
                    Err(error) => {
                        field.waiting = false;
                        field.error = Some(error.into());
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
        true
    }

    /// The link that the new workspace keeps.
    pub(super) fn picked_link(&self) -> Option<Link> {
        let (link, _) = self.search()?.picked.as_ref()?;
        Some(link.clone())
    }

    /// The tabs under the name field, and what they found.
    pub(super) fn name_sources(&self, cx: &Context<Self>) -> Option<Div> {
        let work = self.sidebar.field.as_ref()?.work.as_ref()?;
        let search = &work.search;
        let sources = self.settings.integrations.sources;
        let forge = |gitlab: bool| search.forge == Some(gitlab);
        let modes = [
            (Mode::Smart, true),
            (Mode::Github, forge(false) && sources.github),
            (Mode::Linear, sources.linear),
            (Mode::Jira, sources.jira),
            (Mode::Gitlab, forge(true) && sources.gitlab),
            (Mode::Branches, !work.folder),
            (Mode::Text, true),
        ];
        let tabs = modes
            .into_iter()
            .filter(|(_, shown)| *shown)
            .map(|(mode, _)| {
                div()
                    .id(("name-mode", mode as usize))
                    .debug_selector(move || format!("name-mode-{}", mode.label()))
                    .px_2()
                    .rounded_md()
                    .cursor_pointer()
                    .when(search.mode == mode, |tab| tab.bg(cx.theme().secondary))
                    .child(tr(mode.label()))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.choose_name_mode(mode, window, cx);
                    }))
            });
        let rows = search.rows.iter().take(MOST).enumerate().map(|(at, row)| {
            let (key, title) = match row {
                Row::Link { link, title } if title.is_empty() => {
                    (link.key.clone(), link.url.clone())
                }
                Row::Link { link, title } => (link.key.clone(), title.clone()),
                Row::Branch(branch) => (tr("Branch").to_owned(), branch.clone()),
            };
            let row = row.clone();
            div()
                .id(("name-row", at))
                .debug_selector(move || format!("name-row-{at}"))
                .flex()
                .gap_2()
                .px_2()
                .rounded_md()
                .cursor_pointer()
                .when(search.chosen == Some(at), |row| {
                    row.bg(cx.theme().secondary)
                })
                .hover(|row| row.bg(cx.theme().secondary))
                .child(div().text_color(cx.theme().muted_foreground).child(key))
                .child(div().flex_1().min_w_0().truncate().child(title))
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.take_row(row.clone(), window, cx);
                }))
        });
        let picked = search.picked.as_ref().map(|(link, _)| {
            div()
                .flex()
                .gap_2()
                .text_color(cx.theme().muted_foreground)
                .child(trf("Linked: {}", &[&link.key]))
                .child(
                    div()
                        .id("name-unlink")
                        .debug_selector(|| "name-unlink".to_owned())
                        .cursor_pointer()
                        .child("×")
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.let_go_of_name(window, cx);
                        })),
                )
        });
        Some(
            div()
                .flex()
                .flex_col()
                .gap_1()
                .child(div().flex().flex_wrap().gap_1().children(tabs))
                .children(picked)
                .children(rows)
                .children((search.elsewhere.as_ref()).map(|asked| self.elsewhere_card(asked, cx)))
                .children(
                    search
                        .said
                        .clone()
                        .map(|said| div().text_color(cx.theme().danger).truncate().child(said)),
                ),
        )
    }
}

#[cfg(test)]
mod tests {
    use orcxide_core::{Link, LinkSource};
    use serde_json::json;

    use super::{Row, name_for, rows_of};

    #[test]
    fn what_a_forge_lists_names_a_workspace() {
        let answer = json!([{"number": 7, "title": "Fix the thing", "url": "https://github.com/a/b/pull/7"}]);
        let link = Link {
            source: LinkSource::Pull,
            key: "#7".to_owned(),
            url: "https://github.com/a/b/pull/7".to_owned(),
        };
        // Asked as an issue, a pull request is still one.
        let rows = rows_of(&answer[0], LinkSource::Issue);
        let title = "Fix the thing".to_owned();
        assert_eq!(
            rows,
            [Row::Link {
                link: link.clone(),
                title
            }]
        );
        assert_eq!(name_for(&link, "Fix the thing"), "pr 7 Fix the thing");
        let ticket = Link {
            source: LinkSource::Linear,
            key: "ENG-1".to_owned(),
            url: String::new(),
        };
        assert_eq!(name_for(&ticket, "Do it"), "ENG-1 Do it");
    }
}
