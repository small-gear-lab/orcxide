// What the list to jump with searches, its sections, their words and how many of each are listed before anything is
// typed, follow Orca (https://github.com/stablyai/orca), commit f1b33602821c:
//   src/renderer/src/components/worktree-jump/results/use-worktree-jump-palette-list-entries.ts
//   src/renderer/src/components/cmd-j/palette-section-render-cap.ts
//   src/renderer/src/components/bots/bot-palette-source.tsx
//   src/renderer/src/lib/workspace/search/worktrees/worktree-palette-search.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! What can be jumped to: workspaces, tabs, bots, projects, settings and actions.

use std::path::PathBuf;

use gpui_kit::{App, Context, Window};
use orcxide_core::{Project, Removal, TEMPLATES, Worktree, rank};

use super::Workbench;
use super::details::name_of;
use super::palette::Target;
use super::palette_actions::Do;
use crate::i18n::{tr, trf};
use crate::layout::Direction;

/// The most that a section lists of what was found.
const FOUND: usize = 50;
/// How many are listed before anything is typed: tabs, workspaces, the two together, and bots.
const RECENT_TABS: usize = 6;
const RECENT_WORKSPACES: usize = 5;
const RECENT: usize = 10;
const RECENT_BOTS: usize = 3;

/// The sections, in the order of what is found.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Part {
    Workspaces,
    /// The bot templates, which are found and not listed.
    Templates,
    Tabs,
    Bots,
    Projects,
    Actions,
    /// Pages of the browser and issues of the sources, which are added to what `find` finds.
    History,
    Tasks,
}

impl Part {
    const ALL: [Self; 6] = [
        Self::Workspaces,
        Self::Templates,
        Self::Tabs,
        Self::Bots,
        Self::Projects,
        Self::Actions,
    ];

    /// The heading, which before anything is typed says that these are the recent ones.
    pub(super) const fn heading(self, typed: bool) -> &'static str {
        match self {
            Self::Workspaces if typed => "Workspaces",
            Self::Workspaces => "Recent Workspaces",
            Self::Templates => "Bot templates",
            Self::Tabs if typed => "Open Tabs",
            Self::Tabs => "Recent Chats & Terminals",
            Self::Bots => "Bots",
            Self::Projects => "Projects",
            Self::Actions => "Actions & Settings",
            Self::History => "Browser History",
            Self::Tasks => "Tasks",
        }
    }
}

/// Something that is found by its title, or by what else is known of it.
#[derive(Debug, Clone)]
pub(super) struct Entry {
    pub(super) part: Part,
    pub(super) title: String,
    /// What else is searched, each with what it is.
    pub(super) known: Vec<(&'static str, String)>,
    pub(super) target: Target,
    /// Listed before anything is typed.
    pub(super) recent: bool,
}

/// A row of what was found.
#[derive(Debug, Clone)]
pub(super) struct Found {
    pub(super) part: Option<Part>,
    pub(super) title: String,
    /// Why it was found, when not by its title.
    pub(super) why: Option<String>,
    pub(super) target: Target,
}

/// The entries that fit `query`, section by section: those found by their title first, then those of which each word
/// is somewhere in what is known.
pub(super) fn find(entries: &[Entry], query: &str) -> Vec<Found> {
    let words: Vec<String> = query
        .to_lowercase()
        .split_whitespace()
        .map(str::to_owned)
        .collect();
    let mut found = Vec::new();
    let mut recent = 0;
    for part in order(words.is_empty()) {
        let of: Vec<&Entry> = entries.iter().filter(|e| e.part == part).collect();
        // An action that was not found by other words says what it does.
        let row = |entry: &Entry, why: Option<String>| Found {
            part: Some(part),
            title: entry.title.clone(),
            why: why.or_else(|| description(entry)),
            target: entry.target.clone(),
        };
        if words.is_empty() {
            let most = match part {
                Part::Tabs => RECENT_TABS,
                Part::Workspaces => RECENT_WORKSPACES.min(RECENT - recent),
                Part::Bots => RECENT_BOTS,
                Part::Templates | Part::Projects | Part::Actions | Part::History | Part::Tasks => {
                    FOUND
                }
            };
            let listed = of.into_iter().filter(|e| e.recent).take(most);
            let before = found.len();
            found.extend(listed.map(|entry| row(entry, None)));
            if part == Part::Tabs {
                recent = found.len() - before;
            }
            continue;
        }
        // A single letter is in the name of too many projects.
        if part == Part::Projects && query.chars().count() < 2 {
            continue;
        }
        let titles: Vec<String> = of.iter().map(|e| e.title.clone()).collect();
        let by_title = rank(query, &titles);
        let ahead = found.len();
        found.extend(by_title.iter().map(|&at| row(of[at], None)));
        for (at, entry) in of.iter().enumerate() {
            if by_title.contains(&at) {
                continue;
            }
            if let Some(why) = why(entry, &words) {
                // Words that only say what an action is for are not shown.
                found.push(row(entry, Some(why).filter(|why| !why.is_empty())));
            }
        }
        found.truncate(ahead + FOUND);
    }
    found
}

/// The bots and group chats that fit `query`, all of them before anything is typed: what an `@` narrows the palette
/// to.
pub(super) fn find_bots(entries: &[Entry], query: &str) -> Vec<Found> {
    let bots = entries.iter().filter(|e| e.part == Part::Bots);
    if query.trim().is_empty() {
        return bots
            .map(|entry| Found {
                part: Some(Part::Bots),
                title: entry.title.clone(),
                why: None,
                target: entry.target.clone(),
            })
            .collect();
    }
    find(&bots.cloned().collect::<Vec<_>>(), query)
}

/// The line under an action of those that come with the window, as in Orca.
fn description(entry: &Entry) -> Option<String> {
    let said = match &entry.target {
        Target::Template(_) => "Bot template",
        Target::NewTab => "Open a terminal tab in the active workspace.",
        Target::NewPage => "Open a browser tab in the active workspace.",
        Target::AskWorktree(_) => "Start a new worktree.",
        Target::Remove { .. } => "Delete the current worktree.",
        Target::Do(Do::BrowserSplit) => "Open a browser tab in a new split to the right.",
        Target::Do(Do::NewMarkdown) => "Create an untitled markdown file in the active workspace.",
        Target::Do(Do::SplitChat(Direction::Right)) => "Split Right",
        Target::Do(Do::SplitChat(Direction::Down)) => "Split Down",
        Target::Do(Do::Reload(_)) => "Read the active file from disk and reload it if it changed.",
        Target::Do(Do::QuickCommand) => "Create a saved terminal command.",
        Target::Do(Do::NewFile { plugin, .. }) => return Some(trf("{} plugin command", &[plugin])),
        // The title of what a plugin adds starts with the name of the plugin.
        Target::PluginCommand(_) | Target::PluginPanel(_) => {
            let plugin = entry.title.split(": ").next()?;
            return Some(trf("{} plugin command", &[plugin]));
        }
        _ => return None,
    };
    Some(tr(said).to_owned())
}

/// Before anything is typed, the tabs lead.
const fn order(nothing: bool) -> [Part; 6] {
    let mut parts = Part::ALL;
    if nothing {
        parts.swap(0, 2);
    }
    parts
}

/// What of `entry` has the words that its title lacks, when each of them is somewhere.
fn why(entry: &Entry, words: &[String]) -> Option<String> {
    let title = entry.title.to_lowercase();
    let known: Vec<String> = entry.known.iter().map(|k| k.1.to_lowercase()).collect();
    let mut first = None;
    for word in words {
        if title.contains(word) {
            continue;
        }
        let at = known.iter().position(|value| value.contains(word))?;
        first = first.or(Some(at));
    }
    let (what, value) = &entry.known[first?];
    if what.is_empty() {
        return Some(String::new());
    }
    let value = value.lines().next().unwrap_or_default();
    Some(format!("{}: {value}", tr(what)))
}

impl Workbench {
    /// Everything that can be jumped to. The workspaces and the tabs of those used last come first.
    pub(super) fn jump_entries(&self, cx: &App) -> Vec<Entry> {
        let mut entries = self.workspace_entries();
        entries.extend(self.host_entries());
        entries.extend(self.tab_entries(cx));
        entries.extend(self.bot_entries());
        entries.extend(self.template_entries());
        entries.extend(self.project_entries_to_jump());
        entries.extend(self.action_entries());
        entries.extend(self.palette_actions(cx));
        entries
    }

    /// How long ago the workspace of `path` was used, as a place in that order.
    fn used_before(&self, path: Option<&PathBuf>) -> usize {
        path.and_then(|path| self.recent.iter().position(|p| p == path))
            .unwrap_or(usize::MAX)
    }

    fn workspace_entries(&self) -> Vec<Entry> {
        let mut entries = Vec::new();
        for project in self.picker_projects(self.workspace().path.as_deref()) {
            for worktree in &project.worktrees {
                // The one that is shown is not somewhere to go.
                if Some(&worktree.path) == self.workspace().path.as_ref() {
                    continue;
                }
                let name = &project.repository.name;
                let shown = name_of(project, worktree);
                let title = if shown == *name {
                    shown
                } else {
                    format!("{name}/{shown}")
                };
                entries.push((
                    self.used_before(Some(&worktree.path)),
                    Entry {
                        part: Part::Workspaces,
                        title,
                        known: self.known_of(project, worktree),
                        target: Target::Workspace(worktree.path.clone()),
                        recent: true,
                    },
                ));
            }
        }
        entries.sort_by_key(|(age, _)| *age);
        entries.into_iter().map(|(_, entry)| entry).collect()
    }

    /// The branch, the notes, the pull request, the issue and the ports of a workspace.
    fn known_of(&self, project: &Project, worktree: &Worktree) -> Vec<(&'static str, String)> {
        let details = project.details.get(&worktree.path);
        let mut known = Vec::new();
        known.extend(worktree.branch.clone().map(|branch| ("Branch", branch)));
        known.push(("Project", project.repository.name.clone()));
        known.extend(
            details
                .and_then(|d| d.comment.clone())
                .map(|c| ("Notes", c)),
        );
        let pull = self.pull_title(&project.repository.path, worktree);
        known.extend(pull.map(|pull| ("PR", pull)));
        let links = details.into_iter().flat_map(|d| &d.links);
        known.extend(links.map(|link| ("Issue", format!("{} {}", link.key, link.url))));
        let ports = self.usage.ports_of(&worktree.path);
        known.extend(ports.map(|ports| ("Ports", ports)));
        known
    }

    /// The worktrees on SSH hosts.
    fn host_entries(&self) -> Vec<Entry> {
        let listed = self.hosts.listed.iter().filter_map(|(remote, listed)| {
            let worktrees = listed.as_ref().ok()?;
            Some(worktrees.iter().map(move |worktree| (remote, worktree)))
        });
        listed
            .flatten()
            .map(|(remote, worktree)| {
                // A copy of a project is found by the name of the project.
                let here = self.project_of_remote(remote).and_then(|path| {
                    let mut projects = self.sidebar.projects.iter();
                    projects.find(|project| project.repository.path == path)
                });
                let path = worktree.path.to_string_lossy().into_owned();
                let project = here.map_or_else(|| path.clone(), |p| p.repository.name.clone());
                let name = worktree.branch.clone().unwrap_or_else(|| path.clone());
                Entry {
                    part: Part::Workspaces,
                    title: format!("{}: {name}", remote.host),
                    known: vec![("Host", remote.host.clone()), ("Project", project)],
                    target: Target::Host {
                        remote: remote.clone(),
                        path: worktree.path.clone(),
                    },
                    recent: false,
                }
            })
            .collect()
    }

    fn tab_entries(&self, cx: &App) -> Vec<Entry> {
        let mut entries = Vec::new();
        for (at, workspace) in self.workspaces.iter().enumerate() {
            let location = workspace
                .path
                .as_ref()
                .and_then(|path| path.file_name())
                .map_or_default(|name| format!(" — {}", name.to_string_lossy()));
            for (index, tab) in workspace.tabs.iter().enumerate() {
                let shown = at == self.active && index == workspace.current;
                let age = self.used_before(workspace.path.as_ref());
                entries.push((
                    age,
                    Entry {
                        part: Part::Tabs,
                        title: format!("{}{location}", self.tab_title(tab, index, cx)),
                        known: Vec::new(),
                        target: Target::Tab {
                            workspace: at,
                            tab: index,
                        },
                        recent: !shown,
                    },
                ));
            }
        }
        entries.sort_by_key(|(age, _)| *age);
        entries.into_iter().map(|(_, entry)| entry).collect()
    }

    fn bot_entries(&self) -> Vec<Entry> {
        if self.bots.shown().is_none() {
            return Vec::new();
        }
        self.bots
            .list
            .iter()
            .map(|bot| Entry {
                part: Part::Bots,
                title: bot.name.clone(),
                known: self
                    .bots
                    .purposes
                    .get(&bot.folder)
                    .map(|purpose| ("Purpose", purpose.clone()))
                    .into_iter()
                    .collect(),
                target: Target::Bot(bot.folder.clone()),
                recent: true,
            })
            .chain(self.bots.groups.iter().map(|group| Entry {
                part: Part::Bots,
                title: group.name.clone(),
                known: Vec::new(),
                target: Target::Group(group.id),
                recent: true,
            }))
            .collect()
    }

    /// The bot templates, which a typed query finds, in the language of the window and in English.
    fn template_entries(&self) -> Vec<Entry> {
        if self.bots.shown().is_none() {
            return Vec::new();
        }
        TEMPLATES
            .iter()
            .map(|template| Entry {
                part: Part::Templates,
                title: tr(template.name).to_owned(),
                known: [tr(template.line), template.name, template.line]
                    .map(|word| ("", word.to_owned()))
                    .into(),
                target: Target::Template(template.id),
                recent: false,
            })
            .collect()
    }

    fn project_entries_to_jump(&self) -> Vec<Entry> {
        self.sidebar
            .projects
            .iter()
            .filter_map(|project| {
                let first = project.worktrees.first()?;
                Some(Entry {
                    part: Part::Projects,
                    title: project.repository.name.clone(),
                    known: Vec::new(),
                    target: Target::Workspace(first.path.clone()),
                    recent: false,
                })
            })
            .collect()
    }

    /// What can be done from here, and the settings. Only what plugins add is listed before anything is typed.
    fn action_entries(&self) -> Vec<Entry> {
        let action = |title: &'static str, words: &[&str], target| Entry {
            part: Part::Actions,
            title: tr(title).to_owned(),
            known: vec![("", words.join(" "))],
            target,
            recent: false,
        };
        let mut entries = vec![
            action(
                "New Terminal Tab",
                &["open", "add", "shell"],
                Target::NewTab,
            ),
            action(
                "New Browser Tab",
                &["open", "add", "web", "page"],
                Target::NewPage,
            ),
        ];
        // As in Orca, the way to the templates while there is no bot.
        if self.bots.shown().is_some() && self.bots.list.is_empty() {
            entries.push(action(
                "Browse templates",
                &["new", "bot"],
                Target::Templates,
            ));
        }
        let path = self.workspace().path.as_ref();
        if let Some(repository) = self.sidebar.repository_of(path) {
            let create = Target::AskWorktree(repository.clone());
            entries.push(action(
                "Create Worktree",
                &["new", "add", "workspace"],
                create,
            ));
            // The primary checkout cannot be removed.
            if let Some(path) = path.filter(|path| **path != repository) {
                let delete = Target::Remove {
                    repository,
                    path: path.clone(),
                };
                entries.push(action("Delete Worktree", &["remove", "workspace"], delete));
            }
        }
        entries.extend(
            Self::settings_places()
                .into_iter()
                .map(|(title, page, section)| Entry {
                    part: Part::Actions,
                    title,
                    known: vec![("Settings", page)],
                    target: Target::Settings(section),
                    recent: false,
                }),
        );
        entries.extend(
            super::palette::plugin_actions()
                .into_iter()
                .map(|(title, target)| Entry {
                    part: Part::Actions,
                    title,
                    known: Vec::new(),
                    target,
                    recent: true,
                }),
        );
        entries
    }

    /// Do one of the actions of the list.
    pub(super) fn jump_action(
        &mut self,
        target: Target,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match target {
            Target::NewTab => self.open_shell_tab(window, cx),
            Target::NewPage => self.open_browser_tab(window, cx),
            Target::Templates => {
                self.ask_new_bot(window, cx);
                self.browse_templates(window, cx);
            }
            Target::Template(id) => {
                self.ask_new_bot(window, cx);
                self.browse_templates(window, cx);
                self.pick_template(id, cx);
            }
            Target::GoTo(url) => self.open_in_browser(url, window, cx),
            Target::Do(action) => self.do_from_palette(action, window, cx),
            Target::AskWorktree(repository) => self.ask_worktree(repository, window, cx),
            Target::Remove { repository, path } => {
                self.ask_removal(repository, path, Removal::default(), window, cx);
            }
            Target::Settings(section) => self.open_settings_at(section, window, cx),
            Target::Bot(folder) => self.open_bot(&folder, window, cx),
            Target::Group(id) => self.open_group(id, window, cx),
            Target::Host { remote, path } => self.open_on_host(&remote, &path, window, cx),
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Entry, Part, Target, find};

    fn entry(part: Part, title: &str, known: &[(&'static str, &str)], recent: bool) -> Entry {
        Entry {
            part,
            title: title.to_owned(),
            known: known.iter().map(|&(k, v)| (k, v.to_owned())).collect(),
            // One that says nothing of itself.
            target: Target::Templates,
            recent,
        }
    }

    fn titles(entries: &[Entry], query: &str) -> Vec<String> {
        find(entries, query)
            .into_iter()
            .map(|found| match found.why {
                Some(why) => format!("{} ({why})", found.title),
                None => found.title,
            })
            .collect()
    }

    #[test]
    fn what_is_not_in_the_title_says_where_it_was_found() {
        let entries = [
            entry(
                Part::Workspaces,
                "web/a",
                &[("Notes", "the login\nmore")],
                true,
            ),
            entry(Part::Workspaces, "web/login", &[], true),
            entry(Part::Projects, "web", &[], false),
        ];
        assert_eq!(
            titles(&entries, "login"),
            ["web/login", "web/a (Notes: the login)"]
        );
        assert_eq!(titles(&entries, "web login").len(), 2);
        assert_eq!(titles(&entries, "nothing"), Vec::<String>::new());
        // Projects take two letters.
        assert!(!titles(&entries, "w").contains(&"web".to_owned()));
        assert!(titles(&entries, "we").contains(&"web".to_owned()));
    }

    #[test]
    fn a_template_is_found_by_a_typed_query_after_the_workspaces() {
        let entries = [
            entry(Part::Bots, "Release bot", &[], true),
            entry(Part::Templates, "Release notes", &[], false),
            entry(Part::Workspaces, "web/release", &[], true),
        ];
        assert_eq!(
            titles(&entries, "release"),
            ["web/release", "Release notes", "Release bot"]
        );
        assert_eq!(titles(&entries, ""), ["web/release", "Release bot"]);
    }

    #[test]
    fn before_anything_is_typed_a_few_recent_tabs_and_workspaces_are_listed() {
        let many = |part, name: &str, count: usize| {
            (0..count)
                .map(|n| entry(part, &format!("{name}{n}"), &[], true))
                .collect::<Vec<_>>()
        };
        let mut entries = many(Part::Workspaces, "w", 8);
        entries.extend(many(Part::Tabs, "t", 8));
        entries.extend(many(Part::Bots, "b", 5));
        entries.push(entry(Part::Actions, "typed only", &[], false));
        let listed = titles(&entries, "");
        assert_eq!(listed.len(), 6 + 4 + 3);
        assert_eq!(
            (&listed[0], &listed[6], &listed[10]),
            (&"t0".to_owned(), &"w0".to_owned(), &"b0".to_owned())
        );
    }
}
