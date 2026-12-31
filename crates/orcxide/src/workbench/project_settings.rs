// The words and the settings of a project follow Orca (https://github.com/stablyai/orca), commit f1b33602821c:
//   src/renderer/src/components/settings/repository/RepositoryPane.tsx
//   src/renderer/src/components/settings/repository/RepositoryRemoveProjectSection.tsx
//   src/renderer/src/components/settings/repository/hooks/RepositoryHooksSection.tsx
//   src/renderer/src/components/settings/repository/worktrees/RepositoryWorktreeDefaultsSection.tsx
//   src/renderer/src/components/settings/repository/hooks/RepositoryHookPolicySettings.tsx
//   src/renderer/src/components/settings/repository/project/ProjectEnvVarsSection.tsx
//   src/renderer/src/components/settings/repository/project/ProjectSecretsSection.tsx
// and, at commit 482c3f763:
//   src/renderer/src/components/settings/repository/identity/RepositoryIconColorSection.tsx
//   src/renderer/src/components/settings/repository/RepositorySidebarVisibilitySection.tsx
//   src/shared/repository/appearance/repo-badge-color.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! The settings of each project: the name it is shown by, where its new worktrees start and are made, and the
//! scripts of this computer.

mod approval;
mod browser_profile;
mod fork;
mod integrations;
mod source_ai;
mod yaml_status;

use std::path::PathBuf;

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::{Input, InputEvent, InputState, Textarea, TextareaState};
use gpui_kit::*;
use orcxide_core::{
    AgentStart, CommandSource, FORMATTER_INCLUDE, Formatter, GithubAccount, JiraDefault, Project,
    ProjectIcon, RepositoryConfig, RepositorySettings, SetupRun, YamlProblem, is_fork,
};

use super::Workbench;
use super::dialog::button;
use super::project_env::EnvRows;
use super::project_icon::IconPicker;
use super::project_secrets::Secrets;
use super::settings::Section;
use super::shared_paths::SharedPaths;
use super::task_folders::members::{MemberCards, listed_members};
use crate::backend::Change;
use crate::i18n::tr;

/// The command source of the hooks, as it is chosen.
struct SourceFields {
    chosen: Option<CommandSource>,
    /// "Advanced" is open.
    advanced: bool,
    /// The `orca.yaml` of the primary checkout brings a setup or an archive script.
    shared_script: bool,
}

/// The command of the project for workspaces of an issue.
pub(super) struct IssueFields {
    command: Entity<TextareaState>,
    /// The `orca.yaml` of the primary checkout has one.
    shared: bool,
}

/// The fields of the project that is edited.
pub(super) struct Form {
    pub(super) repository: PathBuf,
    pub(super) name: Entity<InputState>,
    pub(super) base: Entity<InputState>,
    pub(super) location: Entity<InputState>,
    pub(super) instructions: Entity<InputState>,
    /// The formatter of Format on save: its command and the globs of its files, one a line.
    formatter: Entity<InputState>,
    globs: Entity<TextareaState>,
    pub(super) setup: Entity<TextareaState>,
    pub(super) archive: Entity<TextareaState>,
    pub(super) setup_run: SetupRun,
    agent_waits: bool,
    source: SourceFields,
    /// What is approved of the scripts of `orca.yaml`, once read.
    approval: Option<approval::Approval>,
    yaml_problem: Option<YamlProblem>,
    pub(super) color: Option<String>,
    pub(super) icon: Option<ProjectIcon>,
    pub(super) picker: IconPicker,
    pub(super) hidden: bool,
    pub(super) env: EnvRows,
    pub(super) secrets: Secrets,
    pub(super) members: MemberCards,
    pub(super) shared: SharedPaths,
    pub(super) agents_ask: bool,
    browser_profile: Option<String>,
    issue: IssueFields,
    jira: Option<JiraDefault>,
    github: Option<GithubAccount>,
    logins: integrations::Logins,
    /// Offered for a clone of a fork.
    fork: Option<fork::Card>,
    /// The days of the project's own cleanup rules: unchanged and inactive.
    pub(super) days: [Entity<InputState>; 2],
    _days: [Subscription; 2],
}

fn formatter_title(muted: Hsla, title: &'static str, said: &'static str) -> Div {
    div()
        .child(div().font_weight(FontWeight::MEDIUM).child(tr(title)))
        .child(div().text_color(muted).child(tr(said)))
}

/// The command of the formatter of a project, and the files it is run on.
fn formatter_fields(form: &Form, muted: Hsla) -> Div {
    div()
        .flex()
        .flex_col()
        .gap_2()
                .child(formatter_title(muted, "Formatter command", "Use this project’s formatter for Format on Save."))
                .child(Input::new(&form.formatter))
                .child(div().text_color(muted).child(tr(
                    "Run in the workspace root on the file’s host without a shell. Read stdin and print only formatted text to stdout. Use ${file} or ${relativeFile} for paths. Never use --write. Leave blank to disable.",
                )))
                .child(formatter_title(muted,
                    "Include globs (one per line)",
                    "Only matching paths are formatted. Globs start at the workspace root. List hidden paths explicitly (e.g. .github/**/*.yml). Enable Format on save in Editor.",
                ))
                .child(Textarea::new(&form.globs))
}

/// The formatter as the fields have it; none without a command.
fn typed_formatter(form: &Form, cx: &App) -> Option<Formatter> {
    let command = form.formatter.read(cx).value().trim().to_owned();
    let typed = form.globs.read(cx).value();
    let include = typed.lines().map(str::trim).filter(|line| !line.is_empty());
    (!command.is_empty()).then(|| Formatter {
        command,
        include: include.map(str::to_owned).collect(),
    })
}

/// The choices of when the setup script runs, as Orca words them.
// The choice of the command source and the notice of local scripts that do not run follow Orca
// (https://github.com/stablyai/orca), commit ac959917bc5a:
//   src/renderer/src/components/settings/repository/hooks/RepositoryHookPolicySettings.tsx
//   src/renderer/src/components/settings/repository/hooks/repository-hook-settings-draft.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.
const COMMAND_SOURCES: [(CommandSource, &str, &str, &str); 3] = [
    (
        CommandSource::SharedOnly,
        "source-shared",
        "orca.yaml only",
        "Run only committed repo commands; ignore local commands.",
    ),
    (
        CommandSource::LocalOnly,
        "source-local",
        "Local only",
        "Ignore orca.yaml; run only your local commands.",
    ),
    (
        CommandSource::RunBoth,
        "source-both",
        "Run both",
        "orca.yaml first, then your local commands.",
    ),
];

fn source_label(source: CommandSource) -> &'static str {
    let found = COMMAND_SOURCES.iter().find(|s| s.0 == source);
    found.map_or("", |s| s.2)
}

const SETUP_RUNS: [(SetupRun, &str, &str); 3] = [
    (
        SetupRun::Ask,
        "Ask every time",
        "Prompt before running setup.",
    ),
    (
        SetupRun::RunByDefault,
        "Run by default",
        "Run setup automatically.",
    ),
    (
        SetupRun::SkipByDefault,
        "Skip by default",
        "Only run setup when chosen.",
    ),
];

/// The colors a project can have in the sidebar, those of Orca; the first is none.
const COLORS: [(u32, &str); 8] = [
    (0x0073_7373, "#737373"),
    (0x00ef_4444, "#ef4444"),
    (0x00f9_7316, "#f97316"),
    (0x00ea_b308, "#eab308"),
    (0x0022_c55e, "#22c55e"),
    (0x0014_b8a6, "#14b8a6"),
    (0x008b_5cf6, "#8b5cf6"),
    (0x00ec_4899, "#ec4899"),
];

/// The settings that were set, as the question before a removal names them.
pub(super) fn set(settings: &RepositorySettings) -> Vec<String> {
    let location = settings.location.as_ref().map(|p| p.display().to_string());
    // The names only: a value can be long, or not for showing.
    let names: Vec<&str> = settings.env.keys().map(String::as_str).collect();
    let env = (!names.is_empty()).then(|| names.join(", "));
    let presets = settings.sparse_presets.iter().map(|p| p.name.as_str());
    let presets: Vec<&str> = presets.collect();
    let presets = (!presets.is_empty()).then(|| presets.join(", "));
    let secrets = settings.secrets.iter().map(|s| s.name.as_str());
    let secrets: Vec<&str> = secrets.collect();
    let secrets = (!secrets.is_empty()).then(|| secrets.join(", "));
    let shared = &settings.shared_paths;
    let shared = (!shared.is_empty()).then(|| shared.join(", "));
    let members = settings.members.iter().map(|m| m.name.as_str());
    let members: Vec<&str> = members.collect();
    let members = (!members.is_empty()).then(|| members.join(", "));
    let jira = settings.jira_project.as_ref().map(|p| p.key.clone());
    let account = settings.github_account.as_ref();
    let account = account.map(|a| format!("{} @ {}", a.user, a.host));
    let run = SETUP_RUNS.iter().find(|r| r.0 == settings.setup_run);
    let run = run.filter(|_| settings.setup_run != SetupRun::default());
    [
        ("Default worktree base", settings.base.clone()),
        ("Worktree location", location),
        ("Bot instructions file", settings.instructions.clone()),
        ("Setup script", settings.setup.clone()),
        ("Archive script", settings.archive.clone()),
        (
            "Custom GitHub issue command",
            settings.issue_command.clone(),
        ),
        ("Default Jira project", jira),
        ("GitHub account", account),
        (
            "Command source",
            settings
                .command_source
                .map(|source| tr(source_label(source)).to_owned()),
        ),
        ("When to run", run.map(|r| tr(r.1).to_owned())),
        ("Environment variables", env),
        ("Sparse checkout presets", presets),
        ("Worktree shared paths", shared),
        ("Secrets", secrets),
        ("Repositories & folders", members),
        (
            "Agent folder trust",
            settings.agents_ask.then(|| tr("Let agents ask").to_owned()),
        ),
        ("Color", settings.color.clone()),
        (
            "Project icon",
            settings.icon.as_ref().map(|_| tr("Yes").to_owned()),
        ),
        (
            "Hide from sidebar",
            settings.hidden.then(|| tr("Yes").to_owned()),
        ),
    ]
    .into_iter()
    .filter_map(|(title, value)| Some(format!("{}: {}", tr(title), value?)))
    .collect()
}

impl Workbench {
    /// The fields of the days of the project's own cleanup rules.
    fn project_days(
        &self,
        repository: &std::path::Path,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> ([Entity<InputState>; 2], [Subscription; 2]) {
        let repository = repository.to_path_buf();
        let rules = self.cleanup_rules();
        let own = rules.repositories.get(&repository);
        let unchanged = own.and_then(|o| o.unchanged_days);
        let now = [
            unchanged.unwrap_or(rules.unchanged_days),
            rules.of(&repository).1,
        ];
        let days = now
            .map(|days| cx.new(|cx| InputState::new(window, cx).default_value(days.to_string())));
        let entered = [(0, "unchanged_days"), (1, "idle_days")].map(|(at, key)| {
            let repository = repository.clone();
            cx.subscribe_in(&days[at], window, move |this, input, event, window, cx| {
                if matches!(event, InputEvent::PressEnter { .. } | InputEvent::Blur) {
                    let typed = input.read(cx).value().to_string();
                    this.enter_project_days(&repository, key, &typed, window, cx);
                }
            })
        });
        (days, entered)
    }

    pub(super) fn edit_project(
        &mut self,
        repository: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(project) = self.listed(&repository) else {
            return;
        };
        let name = project.repository.name.clone();
        let settings = project.repository.settings.clone();
        let mut line = |value: String, placeholder: &'static str| {
            cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder(placeholder)
                    .default_value(value)
            })
        };
        let name = line(name, "");
        let base = line(settings.base.unwrap_or_default(), "origin/main");
        let location = settings.location.map(|p| p.display().to_string());
        let location = line(location.unwrap_or_default(), "");
        let instructions = line(settings.instructions.unwrap_or_default(), "docs/bot.md");
        let kept = settings.formatter.unwrap_or_else(|| Formatter {
            command: String::new(),
            include: vec![FORMATTER_INCLUDE.to_owned()],
        });
        let formatter = line(
            kept.command,
            "npx --no-install prettier --stdin-filepath \"${file}\"",
        );
        let globs = cx.new(|cx| {
            TextareaState::new(window, cx)
                .auto_grow(2, 6)
                .default_value(kept.include.join("\n"))
        });
        let mut script = |value: Option<String>| {
            cx.new(|cx| {
                TextareaState::new(window, cx)
                    .auto_grow(2, 6)
                    .default_value(value.unwrap_or_default())
            })
        };
        let setup = script(settings.setup);
        let archive = script(settings.archive);
        let issue_command = script(settings.issue_command);
        issue_command.update(cx, |input, cx| {
            input.set_placeholder("Complete {{artifact_url}}", window, cx);
        });
        let env = EnvRows::new(&settings.env, window, cx);
        let (days, entered) = self.project_days(&repository, window, cx);
        let picker = IconPicker::new(settings.icon.as_ref(), window, cx);
        let recipes = self.recipe_fields(Some(&repository), window, cx);
        self.keep_recipe_fields(recipes);
        let shared = SharedPaths::new(&repository, window, cx);
        let edited = repository.clone();
        let config = RepositoryConfig::load(&repository).unwrap_or_default();
        self.project_form = Some(Form {
            repository,
            name,
            base,
            location,
            instructions,
            formatter,
            globs,
            setup,
            archive,
            setup_run: settings.setup_run,
            approval: None,
            yaml_problem: RepositoryConfig::problem(&edited),
            source: SourceFields {
                chosen: settings.command_source,
                advanced: false,
                shared_script: config.setup.is_some() || config.archive.is_some(),
            },
            agent_waits: settings.agent_start == AgentStart::WaitForSetup,
            color: settings.color,
            icon: settings.icon,
            picker,
            hidden: settings.hidden,
            env,
            secrets: Secrets::declaring(config.secrets),
            members: MemberCards::default(),
            shared,
            agents_ask: settings.agents_ask,
            browser_profile: settings.browser_profile,
            issue: IssueFields {
                command: issue_command,
                shared: config.issue_command.is_some(),
            },
            jira: settings.jira_project,
            github: settings.github_account,
            logins: integrations::Logins::default(),
            fork: is_fork(&edited).then(|| fork::Card::new(settings.fork_sync)),
            days,
            _days: entered,
        });
        let members = self.listed(&edited).map_or_default(listed_members);
        self.member_cards(&members, window, cx);
        self.read_project_services(window, cx);
        self.settings.mcp.said = None;
        self.read_plugin_servers();
        self.check_repository_servers(window, cx);
        self.read_script_approval(edited, cx);
        cx.notify();
    }

    /// The settings of the project, from its menu in the sidebar.
    pub(super) fn open_project_settings(
        &mut self,
        repository: PathBuf,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.open_settings_at(Section::Projects, window, cx);
        self.edit_project(repository, window, cx);
    }

    fn listed(&self, repository: &PathBuf) -> Option<&Project> {
        let projects = self.sidebar.projects.iter();
        projects
            .into_iter()
            .find(|p| &p.repository.path == repository)
    }

    pub(super) fn save_project(&mut self, window: &Window, cx: &mut Context<Self>) {
        let Some(mut form) = self.project_form.take() else {
            return;
        };
        let env = match form.env.read(cx) {
            Ok(env) => env,
            Err(problem) => {
                form.env.problem = Some(problem.into());
                self.project_form = Some(form);
                cx.notify();
                return;
            }
        };
        let listed = self.listed(&form.repository);
        let form_presets = listed.map_or_default(|p| p.repository.settings.sparse_presets.clone());
        let secrets = listed.map_or_default(|p| p.repository.settings.secrets.clone());
        let shared_paths = listed.map_or_default(|p| p.repository.settings.shared_paths.clone());
        let setup_prompt_dismissed =
            listed.is_some_and(|p| p.repository.settings.setup_prompt_dismissed);
        let group = listed.and_then(|p| p.repository.settings.group.clone());
        let outside = listed.map_or_default(|p| p.repository.settings.outside.clone());
        let members = listed.map_or_default(|p| {
            let members = listed_members(p);
            Self::typed_members(&form.members, &p.repository.path, members, cx)
        });
        let text = |input: &Entity<InputState>| input.read(cx).value().trim().to_owned();
        let script = |input: &Entity<TextareaState>| {
            let value = input.read(cx).value().trim().to_owned();
            (!value.is_empty()).then_some(value)
        };
        // It was hidden when it was first said, not at each save since.
        let hidden_at = match listed.map(|p| &p.repository.settings) {
            Some(kept) if kept.hidden => kept.hidden_at,
            _ => super::now(),
        };
        let fork_sync = listed.map_or_default(|p| p.repository.settings.fork_sync);
        let settings = RepositorySettings {
            base: Some(text(&form.base)).filter(|base| !base.is_empty()),
            location: Some(text(&form.location))
                .filter(|location| !location.is_empty())
                .map(PathBuf::from),
            instructions: Some(text(&form.instructions)).filter(|file| !file.is_empty()),
            formatter: typed_formatter(&form, cx),
            setup: script(&form.setup),
            archive: script(&form.archive),
            issue_command: script(&form.issue.command),
            jira_project: form.jira,
            github_account: form.github,
            setup_run: form.setup_run,
            browser_profile: form.browser_profile,
            fork_sync: form.fork.as_ref().map_or(fork_sync, |card| card.mode),
            command_source: form.source.chosen,
            agent_start: if form.agent_waits {
                AgentStart::WaitForSetup
            } else {
                AgentStart::StartImmediately
            },
            env,
            // They are saved as they are made, not with this form.
            sparse_presets: form_presets,
            secrets,
            shared_paths,
            setup_prompt_dismissed,
            agents_ask: form.agents_ask,
            icon: form.icon,
            color: form.color,
            hidden: form.hidden,
            hidden_at: if form.hidden { hidden_at } else { 0 },
            group,
            outside,
            members,
            // Kept under the settings of Voice.
            dictation_terms: listed
                .map_or_default(|p| p.repository.settings.dictation_terms.clone()),
        };
        let change = Change::Configure {
            repository: form.repository,
            name: text(&form.name),
            settings: Box::new(settings),
        };
        self.change(change, window, cx, |_, _, _, _| {});
    }

    /// The section of the settings: a card for each project that has `sought`.
    pub(super) fn project_cards(&self, sought: &str, cx: &Context<Self>) -> Option<Div> {
        let heading_matches = tr("Projects").to_lowercase().contains(sought);
        let cards: Vec<Div> = self
            .sidebar
            .projects
            .iter()
            .enumerate()
            .filter(|(_, project)| {
                sought.is_empty() || project.repository.name.to_lowercase().contains(sought)
            })
            .map(|(at, project)| self.project_card(at, project, cx))
            .collect();
        if cards.is_empty() && !heading_matches {
            return None;
        }
        let empty = self
            .sidebar
            .projects
            .is_empty()
            .then(|| div().child(tr("No projects. Add one in the sidebar.")));
        Some(
            div()
                .flex()
                .flex_col()
                .gap_2()
                .child(
                    div()
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(tr("Projects")),
                )
                .children(self.sidebar.problem_said())
                .children(self.upgrade_banners(cx))
                .children(cards)
                .children(empty),
        )
    }

    fn project_card(&self, at: usize, project: &Project, cx: &Context<Self>) -> Div {
        let repository = project.repository.path.clone();
        let form = self
            .project_form
            .as_ref()
            .filter(|form| form.repository == repository);
        let muted = cx.theme().muted_foreground;
        let action = |id: &'static str, label: &'static str| {
            div()
                .id((id, at))
                .debug_selector(move || format!("{id}-{at}"))
                .px_1()
                .cursor_pointer()
                .child(tr(label))
        };
        let (edited, removed) = (repository.clone(), repository);
        div()
            .flex()
            .flex_col()
            .gap_2()
            .p_4()
            .rounded_xl()
            .border_1()
            .border_color(cx.theme().border)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(project.repository.name.clone())
                            .child(
                                div()
                                    .truncate()
                                    .text_color(muted)
                                    .child(project.repository.path.display().to_string()),
                            ),
                    )
                    .children(form.is_none().then(|| {
                        action("project-edit", "Edit").on_click(cx.listener(
                            move |this, _, window, cx| {
                                this.edit_project(edited.clone(), window, cx);
                            },
                        ))
                    }))
                    .child(action("project-remove", "Remove").on_click(cx.listener(
                        move |this, _, window, cx| {
                            this.ask_to_remove_project(removed.clone(), window, cx);
                        },
                    ))),
            )
            .children(form.map(|form| self.project_fields_of(form, project, cx)))
            .children(form.map(|_| {
                let repository = &project.repository;
                self.repository_servers(&repository.path, repository.folder, cx)
            }))
            .children(form.map(|_| {
                let repository = &project.repository;
                Self::repository_mcp(&repository.path, repository.folder, cx)
            }))
    }

    fn agent_waits_choice(chosen: bool, cx: &Context<Self>) -> Checkbox {
        Checkbox::new("agent-waits")
            .label(tr("Wait for setup to complete before starting agent"))
            .checked(chosen)
            .on_click(cx.listener(|this, checked: &bool, _, cx| {
                if let Some(form) = &mut this.project_form {
                    form.agent_waits = *checked;
                    cx.notify();
                }
            }))
    }

    fn setup_run_choice(chosen: SetupRun, cx: &Context<Self>) -> Div {
        let muted = cx.theme().muted_foreground;
        let said = SETUP_RUNS.iter().find(|r| r.0 == chosen);
        let choices = SETUP_RUNS.iter().enumerate().map(|(at, &(run, label, _))| {
            let id = ["setup-ask", "setup-run", "setup-skip"][at];
            button(id, tr(label), run == chosen, cx)
                .debug_selector(move || id.to_owned())
                .on_click(cx.listener(move |this, _, _, cx| {
                    if let Some(form) = &mut this.project_form {
                        form.setup_run = run;
                        cx.notify();
                    }
                }))
        });
        div()
            .child(
                div()
                    .font_weight(FontWeight::MEDIUM)
                    .child(tr("When to run")),
            )
            .child(div().flex().gap_2().py_1().children(choices))
            .children(said.map(|r| div().text_color(muted).child(tr(r.2))))
    }

    /// Which scripts run where `orca.yaml` and the settings both have one, under "Advanced" as in Orca, and the
    /// notice of local scripts that do not run.
    fn command_source_section(form: &Form, project: &Project, cx: &Context<Self>) -> Div {
        let muted = cx.theme().muted_foreground;
        let typed = |input: &Entity<TextareaState>| !input.read(cx).value().trim().is_empty();
        let local = typed(&form.setup) || (!project.repository.folder && typed(&form.archive));
        let source = CommandSource::resolve(form.source.chosen, local);
        let choose = |id: &'static str, label: &str, chosen: bool, wanted: CommandSource| {
            button(id, label.to_owned(), chosen, cx)
                .debug_selector(move || id.to_owned())
                .on_click(cx.listener(move |this, _, _, cx| {
                    if let Some(form) = &mut this.project_form {
                        form.source.chosen = Some(wanted);
                        cx.notify();
                    }
                }))
        };
        let notice = (local && source == CommandSource::SharedOnly).then(|| {
            let (wanted, label) = if form.source.shared_script {
                (CommandSource::RunBoth, "Run both")
            } else {
                (CommandSource::LocalOnly, "Use local commands")
            };
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap_3()
                .p_3()
                .rounded_lg()
                .border_1()
                .border_color(cx.theme().warning)
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(
                            div()
                                .font_weight(FontWeight::MEDIUM)
                                .child(tr("Local scripts will not run")),
                        )
                        .child(div().text_color(muted).child(tr(
                            "Local scripts are saved, but Script Source is set to orca.yaml only.",
                        ))),
                )
                .child(choose("source-notice", tr(label), false, wanted))
        });
        let toggle = div()
            .id("source-advanced")
            .debug_selector(|| "source-advanced".to_owned())
            .flex()
            .items_center()
            .justify_between()
            .cursor_pointer()
            .child(div().font_weight(FontWeight::MEDIUM).child(format!(
                "{} {}",
                tr("Advanced"),
                if form.source.advanced { "⌄" } else { "›" }
            )))
            .child(div().text_color(muted).child(tr(source_label(source))))
            .on_click(cx.listener(|this, _, _, cx| {
                if let Some(form) = &mut this.project_form {
                    form.source.advanced = !form.source.advanced;
                    cx.notify();
                }
            }));
        let choices = form.source.advanced.then(|| {
            let choices = COMMAND_SOURCES
                .iter()
                .map(|&(wanted, id, label, _)| choose(id, tr(label), source == wanted, wanted));
            let said = COMMAND_SOURCES.iter().find(|s| s.0 == source);
            div()
                .child(
                    div()
                        .font_weight(FontWeight::MEDIUM)
                        .child(tr("Command source")),
                )
                .child(div().text_color(muted).child(tr(
                    "When both orca.yaml and local commands exist, choose which run.",
                )))
                .child(div().flex().gap_2().py_1().children(choices))
                .children(said.map(|s| div().text_color(muted).child(tr(s.3))))
        });
        div()
            .flex()
            .flex_col()
            .gap_2()
            .children(notice)
            .child(toggle)
            .children(choices)
    }

    fn trust_choice(form: &Form, cx: &Context<Self>) -> Div {
        let choose = |id: &'static str, label: &str, ask: bool| {
            button(id, label.to_owned(), form.agents_ask == ask, cx)
                .debug_selector(move || id.to_owned())
                .on_click(cx.listener(move |this, _, _, cx| {
                    if let Some(form) = &mut this.project_form {
                        form.agents_ask = ask;
                        cx.notify();
                    }
                }))
        };
        div()
            .flex()
            .gap_2()
            .child(choose("trust-project", tr("Trust project"), false))
            .child(choose("let-agents-ask", tr("Let agents ask"), true))
    }

    /// The color of its mark, and whether the sidebar leaves it out.
    fn appearance_choices(&self, form: &Form, name: &str, cx: &Context<Self>) -> Div {
        let swatches = COLORS.iter().enumerate().map(|(at, &(value, hex))| {
            let color = (at > 0).then(|| hex.to_owned());
            let chosen = form.color == color;
            div()
                .id(("project-color", at))
                .debug_selector(move || format!("project-color-{at}"))
                .size_5()
                .rounded_full()
                .border_2()
                .border_color(if chosen {
                    cx.theme().foreground
                } else {
                    transparent_black()
                })
                .bg(rgb(value))
                .cursor_pointer()
                .on_click(cx.listener(move |this, _, _, cx| {
                    if let Some(form) = &mut this.project_form {
                        form.color.clone_from(&color);
                        cx.notify();
                    }
                }))
        });
        let hidden = form.hidden;
        let choice = |id: &'static str, said: &'static str, hide: bool| {
            button(id, tr(said), hidden == hide, cx)
                .debug_selector(move || id.to_owned())
                .on_click(cx.listener(move |this, _, _, cx| {
                    if let Some(form) = &mut this.project_form {
                        form.hidden = hide;
                        cx.notify();
                    }
                }))
        };
        let heading = |text: &'static str| div().font_weight(FontWeight::MEDIUM).child(tr(text));
        div()
            .flex()
            .flex_col()
            .gap_1()
            .child(self.icon_choices(
                name,
                &form.picker,
                form.icon.as_ref(),
                form.color.as_deref(),
                cx,
            ))
            .child(heading("Color"))
            .child(div().flex().gap_1().children(swatches))
            .child(heading("Hide from sidebar"))
            .child(div().text_color(cx.theme().muted_foreground).child(tr(
                "Hides the project from the sidebar. Its terminals, agents and automations keep running.",
            )))
            .child(
                div()
                    .flex()
                    .gap_2()
                    .child(choice("project-shown", "Show", false))
                    .child(choice("project-hidden", "Hide", true)),
            )
    }

    /// The scripts of the project, and how they go with those of its `orca.yaml`.
    fn script_fields(form: &Form, project: &Project, cx: &Context<Self>) -> Div {
        let muted = cx.theme().muted_foreground;
        let titled = |title: &'static str, said: &'static str| {
            div()
                .child(div().font_weight(FontWeight::MEDIUM).child(tr(title)))
                .child(div().text_color(muted).child(tr(said)))
        };
        div()
            .flex()
            .flex_col()
            .gap_2()
            .child(titled(
                "Worktree hooks",
                "Run when creating or archiving worktrees. Local scripts stay on this computer.",
            ))
            .children(
                form.yaml_problem
                    .map(|problem| Self::yaml_problem_card(problem, cx)),
            )
            .child(titled("Setup script", "Run when a worktree is created."))
            .child(Textarea::new(&form.setup))
            .child(Self::setup_run_choice(form.setup_run, cx))
            .child(Self::agent_waits_choice(form.agent_waits, cx))
            .child(titled(
                "Archive script",
                "Run before a worktree is removed.",
            ))
            .child(Textarea::new(&form.archive))
            .child(Self::command_source_section(form, project, cx))
            .children(
                (form.approval.as_ref())
                    .map(|approval| Self::approval_row(&form.repository, approval, cx)),
            )
            .child(Self::issue_command_section(form, cx))
    }

    fn project_fields_of(&self, form: &Form, project: &Project, cx: &Context<Self>) -> Div {
        let muted = cx.theme().muted_foreground;
        let titled = |title: &'static str, said: &'static str| {
            div()
                .child(div().font_weight(FontWeight::MEDIUM).child(tr(title)))
                .child(div().text_color(muted).child(tr(said)))
        };
        // A folder has no worktrees to make.
        let git = !project.repository.folder;
        let worktrees = git.then(|| {
            div()
                .flex()
                .flex_col()
                .gap_2()
                .child(titled(
                    "Default worktree base",
                    "Default base branch or ref when creating worktrees.",
                ))
                .child(Input::new(&form.base))
                .child(titled(
                    "Worktree location",
                    "Project-specific directory for new worktrees. Relative paths resolve from this project root.",
                ))
                .child(Input::new(&form.location))
                .child(titled(
                    "Bot instructions file",
                    "A file of this project that the bots bound to it are told. A path from the project root.",
                ))
                .child(Input::new(&form.instructions))
                .child(formatter_fields(form, muted))
                .child(Self::script_fields(form, project, cx))
        });
        div()
            .flex()
            .flex_col()
            .gap_2()
            .child(titled(
                "Display name",
                "Project-specific display details for the sidebar and tabs.",
            ))
            .child(Input::new(&form.name))
            .child(self.appearance_choices(form, &project.repository.name, cx))
            .child(self.members_section(&form.members, project, cx))
            .children(worktrees)
            .child(self.service_sections(form, git, cx))
            .children(
                (form.fork.as_ref()).map(|card| Self::fork_section(card, &form.repository, cx)),
            )
            .children(git.then(|| Self::shared_section(&form.shared, project, cx)))
            .children(git.then(|| self.preset_settings(project, cx)))
            .child(Self::env_section(&form.env, cx))
            .child(Self::secrets_section(&form.secrets, project, cx))
            .child(titled(
                "Agent folder trust",
                "Whether agents orcxide starts in this project's workspaces skip their \"Do you trust this folder?\" prompt and load the project's agent settings and hooks right away.",
            ))
            .child(Self::trust_choice(form, cx))
            .children((!self.agents.trust_folders).then(|| {
                div().text_color(muted).child(tr(
                    "Folder trust is turned off in Agents settings, so agents always ask.",
                ))
            }))
            .children(git.then(|| {
                let days = [
                    ("Unchanged for", &form.days[0]),
                    ("Inactive for", &form.days[1]),
                ];
                self.project_cleanup(&form.repository, &days, cx)
            }))
            .child(
                div()
                    .flex()
                    .justify_end()
                    .gap_2()
                    .child(
                        button("project-cancel", tr("Cancel"), false, cx).on_click(cx.listener(
                            |this, _, _, cx| {
                                this.project_form = None;
                                cx.notify();
                            },
                        )),
                    )
                    .child(
                        button("project-save", tr("Save"), true, cx)
                            .debug_selector(|| "project-save".to_owned())
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.save_project(window, cx);
                            })),
                    ),
            )
            // Below "Save": what is chosen here is kept at once.
            .children(git.then(|| self.source_control_ai_card(&project.repository.path, cx)))
    }
}
