// The tools and skills of a bot in its settings follow Orca (https://github.com/stablyai/orca), commit f1b33602821c:
//   src/renderer/src/components/settings/bots/BotToolsSection.tsx
//   src/renderer/src/components/settings/bots/BotSkillsSection.tsx
//   src/renderer/src/components/bots/BotProjectPicker.tsx
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! The tools (MCP servers) of one bot, its own skills and the projects whose skills it uses. Removing asks first.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::{ActiveTheme as _, IconName, Sizable as _};
use gpui_kit::*;
use orcxide_core::{Bot, Skill};

use super::Workbench;
use super::bot_page::BotPage;
use super::confirm::{Choice, Confirmation, Line};
use super::mcp_servers::status;
use crate::bot_tool_oauth::Status;
use crate::i18n::{tr, trf};
use crate::mcp::{self, Connection, McpServer};
use crate::{bot_tool_paste, bot_tools};

/// What the settings of a bot show of its tools and skills.
pub(super) struct Extras {
    /// Its own tools, or why they cannot be read.
    pub(super) tools: Result<Vec<McpServer>, String>,
    skills: Vec<Skill>,
    /// The projects it links, each with the skills it has.
    projects: Vec<(PathBuf, Vec<Skill>)>,
    /// Whether the projects that can be linked are listed.
    picking: bool,
    /// The names of the tools that it gets from its owner's own configuration of its agent.
    inherited: Vec<String>,
    /// What the last check found of each tool by name; `None` while it runs.
    pub(super) checked: BTreeMap<String, Option<Connection>>,
    /// What the last paste of a tool came to, beside the field.
    pub(super) said: Option<String>,
    /// The tool that is being changed.
    pub(super) editing: Option<super::bot_tool_edit::Editing>,
    /// The tools that orcxide signs in to, and how that stands.
    pub(super) sign_ins: BTreeMap<String, Status>,
    /// The sign-ins that run, by the name of the tool.
    pub(super) signing: BTreeMap<String, super::bot_tool_sign_in::Signing>,
    /// The apps that can be added, while they are listed.
    pub(super) apps: Option<super::bot_apps::Catalog>,
}

impl Extras {
    /// How many tools wait for their owner to sign in.
    pub(super) fn needing_sign_in(&self) -> usize {
        let owed = |status: &&Status| matches!(status, Status::SignedOut | Status::Lost);
        self.sign_ins.values().filter(owed).count()
    }
}

impl Default for Extras {
    fn default() -> Self {
        Self {
            tools: Ok(Vec::new()),
            skills: Vec::new(),
            projects: Vec::new(),
            picking: false,
            inherited: Vec::new(),
            checked: BTreeMap::new(),
            said: None,
            editing: None,
            sign_ins: BTreeMap::new(),
            signing: BTreeMap::new(),
            apps: None,
        }
    }
}

/// What is taken away, once agreed.
#[derive(Clone)]
enum Taken {
    Tool(String),
    Skill(Skill),
    Project(PathBuf),
}

fn named(path: &Path) -> String {
    path.file_name()
        .unwrap_or(path.as_os_str())
        .to_string_lossy()
        .into_owned()
}

/// The names of the servers that Codex is configured with. A tool of the same name would be merged into one of them,
/// which stops every conversation from starting when one is a URL and the other a command.
fn codex_names(config: &Path) -> Vec<String> {
    let text = fs::read_to_string(config).unwrap_or_default();
    let table = text.parse::<toml::Table>().unwrap_or_default();
    let servers = table.get("mcp_servers").and_then(toml::Value::as_table);
    servers
        .into_iter()
        .flatten()
        .map(|(name, _)| name.clone())
        .collect()
}

fn heading(text: &'static str, cx: &App) -> Div {
    div()
        .text_xs()
        .font_weight(FontWeight::MEDIUM)
        .text_color(cx.theme().muted_foreground)
        .child(tr(text))
}

fn small(text: impl Into<SharedString>, cx: &App) -> Div {
    div()
        .text_xs()
        .text_color(cx.theme().muted_foreground)
        .child(text.into())
}

/// One thing the bot has, with a button that takes it away.
fn row(
    id: (&'static str, usize),
    title: String,
    detail: String,
    taken: Taken,
    edit: Option<String>,
    cx: &Context<Workbench>,
) -> Div {
    let (kind, at) = id;
    let remove = Button::new((kind, at))
        .icon(IconName::Close)
        .xsmall()
        .debug_selector(move || format!("{kind}-{at}"))
        .on_click(cx.listener(move |this, _, window, cx| {
            this.ask_taking(taken.clone(), window, cx);
        }));
    let edit = edit.map(|name| {
        Button::new(("edit-tool", at))
            .icon(IconName::Settings)
            .xsmall()
            .debug_selector(move || format!("edit-tool-{at}"))
            .on_click(cx.listener(move |this, _, window, cx| this.edit_tool(&name, window, cx)))
    });
    div()
        .flex()
        .items_center()
        .gap_2()
        .px_2()
        .child(
            div()
                .flex_1()
                .min_w_0()
                .child(div().truncate().child(title))
                .child(small(detail, cx).truncate()),
        )
        .children(edit)
        .child(remove)
}

impl Workbench {
    pub(super) fn read_extras(&mut self, bot: &Bot) {
        let inherited = self.inherited_tools(bot);
        let Some(page) = self.bots.pages.get_mut(&bot.folder) else {
            return;
        };
        let tools = bot_tools::read(&bot.home);
        // What was found of a tool says nothing of one that was changed.
        if page.extras.tools != tools {
            page.extras.checked.clear();
        }
        page.extras.tools = tools;
        page.extras.sign_ins = bot_tools::sign_ins(&bot.home);
        page.extras.inherited = inherited;
        page.extras.skills = orcxide_core::own_skills(&bot.home);
        page.extras.projects = orcxide_core::linked_projects(&bot.home)
            .into_iter()
            .map(|path| {
                let skills = orcxide_core::project_skills(&path);
                (path, skills)
            })
            .collect();
    }

    /// The names of the servers that the agent of `bot` is configured with, which its chats load too. One of the
    /// name of a tool of the bot's own gives way to it.
    fn inherited_tools(&self, bot: &Bot) -> Vec<String> {
        let own = bot_tools::read(&bot.home).unwrap_or_default();
        let found = self.agent_servers(&bot.home).into_iter();
        let mut names: Vec<String> = found
            .filter(|found| match bot.settings.agent.as_str() {
                "claude" => found.source != "codex",
                "codex" => found.source == "codex",
                _ => false,
            })
            .map(|found| found.server.name)
            .filter(|name| own.iter().all(|tool| tool.name != *name))
            .collect();
        names.sort();
        names.dedup();
        names
    }

    /// Start or reach each tool of the bot, as its chats would, and say in its row what came of it.
    fn check_bot_tools(&mut self, window: &Window, cx: &mut Context<Self>) {
        let Some(bot) = self.bot_here().cloned() else {
            return;
        };
        let tools = bot_tools::read(&bot.home).unwrap_or_default();
        let program = std::env::current_exe().map_or_else(
            |_| "orcxide".to_owned(),
            |program| program.display().to_string(),
        );
        for tool in tools {
            let Some(page) = self.page_mut() else {
                return;
            };
            if page.extras.checked.get(&tool.name) == Some(&None) {
                continue;
            }
            page.extras.checked.insert(tool.name.clone(), None);
            let (name, home, folder) = (tool.name.clone(), bot.home.clone(), bot.folder.clone());
            let of_bot = bot.clone();
            // One at a URL is asked directly, with its headers, so that a refusal is told apart.
            let (server, headers) = if tool.url.is_some() {
                let headers = bot_tools::values(&home, &name).unwrap_or_default();
                (tool, headers.into_iter().collect::<Vec<_>>())
            } else {
                (bot_tools::handed(&home, tool, &program), Vec::new())
            };
            let found = cx.background_spawn(async move {
                mcp::check_connection(&server, &headers, Some(&home), &["curl"])
            });
            cx.spawn_in(window, async move |this, cx| {
                let found = found.await;
                let _ = this.update_in(cx, |this, window, cx| {
                    if found == Connection::NeedsSignIn {
                        this.find_sign_in(&of_bot, &name, window, cx);
                    }
                    if let Some(page) = this.bots.pages.get_mut(&folder) {
                        page.extras.checked.insert(name, Some(found));
                        cx.notify();
                    }
                });
            })
            .detach();
        }
        cx.notify();
    }

    /// The links and the preamble of the bot follow what was changed, for the chats that are open.
    pub(super) fn after_extras(
        &mut self,
        bot: &Bot,
        said: Result<(), String>,
        cx: &mut Context<Self>,
    ) {
        let store = self.bots.store.as_ref();
        let followed = said.and_then(|()| {
            let Some(store) = store else {
                return Ok(());
            };
            store.sync_skills(bot).map_err(|error| error.to_string())?;
            store
                .refresh_preamble(bot)
                .map_err(|error| error.to_string())
        });
        self.read_extras(bot);
        if let Some(page) = self.page_mut() {
            page.problem = followed.err();
        }
        cx.notify();
    }

    pub(super) fn add_bot_tool(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((bot, page)) = self.page_here() else {
            return;
        };
        let (bot, input) = (bot.clone(), page.tool_input.clone());
        let source = input.read(cx).value().trim().to_string();
        if source.is_empty() {
            return;
        }
        let taken = self.codex_taken();
        let added = bot_tool_paste::add(&bot.home, &source, None, &taken, true);
        let said = match &added {
            Ok(added) if added.variables.is_empty() => None,
            Ok(added) => Some(trf(
                "Set in your environment: {}",
                &[&added.variables.join(", ")],
            )),
            Err(why) => Some(why.clone()),
        };
        if added.is_ok() {
            input.update(cx, |input, cx| input.set_value("", window, cx));
        }
        let names = added
            .as_ref()
            .map_or_else(|_| Vec::new(), |added| added.names.clone());
        self.after_extras(&bot, added.map(|_| ()), cx);
        // One at a URL without headers is asked whether it wants a sign-in.
        for name in names {
            if bot_tools::values(&bot.home, &name).is_ok_and(|values| values.is_empty()) {
                self.find_sign_in(&bot, &name, window, cx);
            }
        }
        if let Some(page) = self.page_mut() {
            // Beside the field, where it is seen; the foot of the page is far down.
            if page.problem == said {
                page.problem = None;
            }
            page.extras.said = said;
        }
    }

    /// The names that a tool reached at a URL cannot have.
    pub(super) fn codex_taken(&self) -> Vec<String> {
        let roots = self.session_roots.as_ref();
        roots.map_or_default(|r| codex_names(&r.codex.join("config.toml")))
    }

    fn ask_taking(&mut self, taken: Taken, window: &mut Window, cx: &mut Context<Self>) {
        let Some(bot) = self.bot_here().cloned() else {
            return;
        };
        let (title, lines) = match &taken {
            Taken::Tool(name) => {
                let mut lines = vec![Line::Text(trf("{} no longer gets it.", &[&bot.name]))];
                let kept = bot_tools::values(&bot.home, name).unwrap_or_default();
                if !kept.is_empty() {
                    let names: Vec<&str> = kept.keys().map(String::as_str).collect();
                    let tools = bot_tools::read(&bot.home).unwrap_or_default();
                    let remote = tools.iter().any(|t| t.name == *name && t.url.is_some());
                    let message = if remote {
                        "The saved values of these headers are lost: {}"
                    } else {
                        "The saved values of these variables are lost: {}"
                    };
                    lines.push(Line::Warning(trf(message, &[&names.join(", ")])));
                }
                if bot_tools::sign_ins(&bot.home).contains_key(name) {
                    lines.push(Line::Warning(tr("Its sign-in is ended.").to_owned()));
                }
                (trf("Remove the tool {}?", &[name]), lines)
            }
            Taken::Skill(skill) => (
                trf("Delete the skill {}?", &[&skill.name]),
                vec![Line::Warning(trf(
                    "Its folder is deleted: {}",
                    &[&skill.path.display().to_string()],
                ))],
            ),
            Taken::Project(path) => (
                trf("Unlink {}?", &[&named(path)]),
                vec![Line::Text(trf(
                    "{} no longer uses its skills. The project keeps them.",
                    &[&bot.name],
                ))],
            ),
        };
        let remove = Choice::new("remove-extra", "Remove", true, move |this, _, cx| {
            let said = match &taken {
                Taken::Tool(name) => {
                    let signed = bot_tools::sign_ins(&bot.home).contains_key(name);
                    let removed = bot_tools::remove(&bot.home, name).map(|_| ());
                    if removed.is_ok() && signed {
                        this.forget_sign_ins(&bot, vec![name.clone()], cx);
                    }
                    removed
                }
                Taken::Skill(skill) => {
                    orcxide_core::remove_skill(skill).map_err(|error| error.to_string())
                }
                Taken::Project(path) => orcxide_core::set_linked(&bot.home, path, false)
                    .map_err(|error| error.to_string()),
            };
            this.after_extras(&bot, said, cx);
        });
        let ticket = self.next_id();
        let confirmation = Confirmation::new(title, lines, vec![remove], ticket, cx);
        self.ask_confirmation(confirmation, window, cx);
    }

    fn link_project(&mut self, path: &Path, cx: &mut Context<Self>) {
        let Some(bot) = self.bot_here().cloned() else {
            return;
        };
        let said = orcxide_core::set_linked(&bot.home, path, true);
        if let Some(page) = self.page_mut() {
            page.extras.picking = false;
        }
        self.after_extras(&bot, said.map_err(|error| error.to_string()), cx);
    }

    pub(super) fn bot_tools_group(bot: &Bot, page: &BotPage, cx: &Context<Self>) -> Div {
        let tools = match &page.extras.tools {
            Ok(tools) => tools.as_slice(),
            Err(_) => &[],
        };
        let rows = tools.iter().enumerate().map(|(at, tool)| {
            if let Some(editing) = &page.extras.editing
                && editing.old == tool.name
            {
                return Self::tool_editor(editing, cx);
            }
            let taken = Taken::Tool(tool.name.clone());
            let checked = page.extras.checked.get(&tool.name);
            let detail = bot_tools::detail(tool);
            let detail = checked.map_or_else(
                || detail.clone(),
                |found| format!("{} · {detail}", status(tool, *found)),
            );
            let row = row(
                ("remove-tool", at),
                tool.name.clone(),
                detail,
                taken,
                Some(tool.name.clone()),
                cx,
            );
            div()
                .flex()
                .flex_col()
                .child(row)
                .children(Self::sign_in_row(tool, at, page, cx))
        });
        let given = crate::bot_tool_agents::AGENTS.contains(&bot.settings.agent.as_str());
        let not_given = (!given && !tools.is_empty()).then(|| {
            let id = &bot.settings.agent;
            let known = orcxide_core::AGENTS.iter().find(|agent| agent.id == id);
            let name = known.map_or(id.as_str(), |agent| agent.name);
            let said = trf("{} is not given these tools.", &[name]);
            small(said, cx).debug_selector(|| "tools-not-given".to_owned())
        });
        let problem = page.extras.tools.as_ref().err().cloned();
        let add = Button::new("add-tool")
            .label(tr("Add"))
            .xsmall()
            .debug_selector(|| "add-tool".to_owned())
            .on_click(cx.listener(|this, _, window, cx| this.add_bot_tool(window, cx)));
        let check = (!tools.is_empty()).then(|| {
            let label = if page.extras.checked.is_empty() {
                tr("Check")
            } else {
                tr("Check again")
            };
            div().flex().child(
                Button::new("check-tools")
                    .label(label)
                    .xsmall()
                    .ghost()
                    .debug_selector(|| "check-tools".to_owned())
                    .on_click(cx.listener(|this, _, window, cx| this.check_bot_tools(window, cx))),
            )
        });
        let inherited = &page.extras.inherited;
        let agent = orcxide_core::AGENTS
            .iter()
            .find(|agent| agent.id == bot.settings.agent)
            .map_or("", |agent| agent.name);
        let inherited = (!inherited.is_empty()).then(|| {
            let names = inherited.join(", ");
            let said = if tools.is_empty() {
                trf("From {}: {}", &[agent, &names])
            } else {
                trf("Also from {}: {}", &[agent, &names])
            };
            small(said, cx).debug_selector(|| "inherited-tools".to_owned())
        });
        div()
            .flex()
            .flex_col()
            .gap_1()
            .child(heading("Tools", cx))
            .child(small(
                trf(
                    "Only {} gets it, in addition to your own tools.",
                    &[&bot.name],
                ),
                cx,
            ))
            .children(problem.map(|said| small(said, cx).text_color(cx.theme().danger)))
            .children(not_given)
            .children(rows)
            .children(check)
            .children(inherited)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(div().flex_1().child(Input::new(&page.tool_input).small()))
                    .child(add),
            )
            .children(page.extras.said.clone().map(|said| small(said, cx)))
    }

    pub(super) fn bot_skills_group(&self, bot: &Bot, page: &BotPage, cx: &Context<Self>) -> Div {
        let own = page.extras.skills.iter().enumerate().map(|(at, skill)| {
            let taken = Taken::Skill(skill.clone());
            let title = skill.name.clone();
            row(
                ("remove-skill", at),
                title,
                skill.description.clone(),
                taken,
                None,
                cx,
            )
        });
        let none = page
            .extras
            .skills
            .is_empty()
            .then(|| small(tr("No skills of its own yet."), cx));
        let linked = page.extras.projects.iter().enumerate();
        let linked = linked.map(|(at, (path, skills))| {
            let detail = if skills.is_empty() {
                tr("No skills").to_owned()
            } else {
                let names: Vec<&str> = skills.iter().map(|s| s.name.as_str()).collect();
                names.join(", ")
            };
            let taken = Taken::Project(path.clone());
            row(("unlink-project", at), named(path), detail, taken, None, cx)
        });
        let link = Button::new("link-project")
            .label(tr("Link a project"))
            .xsmall()
            .debug_selector(|| "link-project".to_owned())
            .on_click(cx.listener(|this, _, _, cx| {
                if let Some(page) = this.page_mut() {
                    page.extras.picking = !page.extras.picking;
                    cx.notify();
                }
            }));
        div()
            .flex()
            .flex_col()
            .gap_1()
            .child(heading("Skills", cx))
            .child(small(trf("{}’s own skills", &[&bot.name]), cx))
            .children(none)
            .children(own)
            .children(linked)
            .child(div().flex().child(link))
            .children(page.extras.picking.then(|| self.project_choices(page, cx)))
    }

    /// The projects that are not linked yet.
    fn project_choices(&self, page: &BotPage, cx: &Context<Self>) -> Div {
        let paths = self.picker_projects(None);
        let paths = paths.map(|project| project.repository.path.clone());
        let free: Vec<PathBuf> = paths
            .filter(|path| {
                !page
                    .extras
                    .projects
                    .iter()
                    .any(|(linked, _)| linked == path)
            })
            .collect();
        let none = free
            .is_empty()
            .then(|| small(tr("No projects to link."), cx));
        let rows = free.into_iter().enumerate().map(|(at, path)| {
            div()
                .id(("project-choice", at))
                .debug_selector(move || format!("project-choice-{at}"))
                .px_2()
                .py_1()
                .rounded_md()
                .cursor_pointer()
                .hover(|row| row.bg(cx.theme().sidebar_accent))
                .child(named(&path))
                .on_click(cx.listener(move |this, _, _, cx| this.link_project(&path, cx)))
        });
        div().flex().flex_col().children(none).children(rows)
    }
}

/// The field of a new tool.
pub(super) fn tool_field(window: &mut Window, cx: &mut Context<Workbench>) -> Entity<InputState> {
    let input = Workbench::enter_input(Workbench::add_bot_tool, window, cx);
    input.update(cx, |input, cx| {
        input.set_placeholder(tr("https://… or npx …"), window, cx);
    });
    input
}

#[cfg(test)]
impl Workbench {
    pub(super) fn tool_checks(&mut self) -> Vec<(String, Option<Connection>)> {
        let checked = self.page_mut().map(|page| page.extras.checked.clone());
        checked.unwrap_or_default().into_iter().collect()
    }

    pub(super) fn tool_said(&mut self) -> Option<String> {
        self.page_mut().and_then(|page| page.extras.said.clone())
    }
}
