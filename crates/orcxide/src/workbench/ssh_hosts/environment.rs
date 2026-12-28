//! What a repository on a host asks for its worktrees: the scripts of its `orca.yaml` once they are accepted, the
//! shared directories and the copies, the branch that new work starts from, and the presets of sparse checkouts.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use orcxide_core::{
    Branch, CONFIG_LIMIT, Hooks, Loss, RepositoryConfig, SparsePreset, Trust, base_ref_with,
    branches_with, carried, environment, list_with,
};

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::checkbox::Checkbox;
use gpui_kit::component::input::InputState;
use gpui_kit::prelude::*;
use gpui_kit::{Context, Div, Entity, FontWeight, Window, div};

use super::super::Workbench;
use super::super::hosts::on_host;
use super::super::new_workspace::offered;
use super::super::setup_choice::words;
use super::HostForm;
use crate::i18n::{tr, trf};
use crate::remotes::{Over, Reach, Remote, clean, quoted};
use crate::saved::OnHost;

/// Give a new worktree (`$2`) what the primary checkout (`$1`) asks for: pairs of `link` or `copy` and a path inside
/// them. What is there already stays, what git tracks is left to git, and nothing is written outside of the worktree.
/// Prints what failed.
const CARRY: &str = r#"p=$1; w=$2; shift 2
real=$(cd "$w" && pwd -P) || exit 1
while [ $# -ge 2 ]; do
  how=$1; r=$2; shift 2
  s=$p/$r; t=$w/$r
  [ -e "$s" ] || continue
  [ ! -e "$t" ] && [ ! -L "$t" ] || continue
  [ "$how" = copy ] || [ -d "$s" ] || continue
  git -C "$p" check-ignore --quiet -- "$r" || continue
  d=$(dirname "$t"); a=$d
  while [ ! -d "$a" ]; do a=$(dirname "$a"); done
  case $(cd "$a" && pwd -P)/ in "$real"/*) ;; *) continue ;; esac
  mkdir -p "$d" && if [ "$how" = link ]; then ln -s "$s" "$t"; else cp -pR "$s" "$t"; fi || printf '%s\n' "$t"
done"#;

type HostPresets = BTreeMap<String, Vec<SparsePreset>>;

/// A repository of a host: what is asked to make a workspace of it.
#[derive(Debug, Clone, Default)]
pub(in crate::workbench) struct HostRepository {
    pub(super) branches: Vec<Branch>,
    /// What an empty base stands for.
    pub(super) base: String,
    /// The setup script and the commands of the default tabs of the primary checkout.
    pub(super) setup: Option<String>,
    pub(super) tab_commands: Vec<String>,
}

/// What was chosen in the dialog of a new workspace of a host.
#[derive(Debug, Clone)]
pub(in crate::workbench) struct HostChoices {
    /// Tells the answer of this dialog from that of an earlier one.
    pub(super) ticket: u64,
    /// Nothing until the host has told it.
    pub(super) repository: Option<HostRepository>,
    /// Whether the setup script and the commands of the default tabs run.
    pub(super) setup: bool,
    pub(super) preset: Option<String>,
    /// The presets of this repository, and the name it is kept under.
    pub(in crate::workbench) presets: Vec<SparsePreset>,
    pub(in crate::workbench) key: PathBuf,
}

impl HostChoices {
    const fn new(ticket: u64, key: PathBuf, presets: Vec<SparsePreset>) -> Self {
        Self {
            ticket,
            repository: None,
            // Orca's usual policy; a repository on a host has no settings of its own.
            setup: true,
            preset: None,
            presets,
            key,
        }
    }
}

/// What the accepting of commands of a repository on a host leads to.
#[derive(Debug, Clone)]
pub(in crate::workbench) struct HostAsked {
    pub(in crate::workbench) remote: Remote,
    pub(in crate::workbench) primary: PathBuf,
    /// For a removal, what was named as lost.
    pub(in crate::workbench) loss: Option<Loss>,
}

/// The name under which the commands and the presets of a repository on a host are kept. No directory of this machine
/// is named like this, as it does not start with a slash.
pub(in crate::workbench) fn key_of(remote: &Remote) -> PathBuf {
    let repository = remote.repository.to_string_lossy();
    PathBuf::from(format!("ssh:{}:{repository}", remote.host))
}

/// The primary checkout of the repository that `repository` is, or is a worktree of.
pub(super) fn primary_of(git: &Over, repository: &Path) -> Result<PathBuf, orcxide_core::Error> {
    let first = list_with(git, repository)?.into_iter().next();
    Ok(first.map_or_else(|| repository.to_owned(), |first| first.path))
}

/// A file of a checkout on a host; nothing when there is none.
fn read_file(reach: &Reach, ssh: &Path, file: &Path) -> Result<Option<String>, String> {
    let file = quoted(&file.to_string_lossy());
    let command = format!(
        "sh -c {} sh {file}",
        quoted(&format!(
            r#"if [ -e "$1" ]; then echo +; head -c {} "$1"; fi"#,
            CONFIG_LIMIT + 1
        ))
    );
    let given = reach.run(ssh, &command)?;
    let Some(content) = given.strip_prefix(b"+\n") else {
        return Ok(None);
    };
    if content.len() as u64 > CONFIG_LIMIT {
        return Err(clean(&trf("{} is too large", &[&file])));
    }
    String::from_utf8(content.to_vec())
        .map(Some)
        .map_err(|error| error.to_string())
}

fn config_of(reach: &Reach, ssh: &Path, checkout: &Path) -> Result<RepositoryConfig, String> {
    read_file(reach, ssh, &checkout.join("orca.yaml"))?.map_or_else(
        || Ok(RepositoryConfig::default()),
        |text| RepositoryConfig::read_text(&text).map_err(|error| clean(&error.to_string())),
    )
}

/// What applies to the worktree `path` of the repository whose primary checkout is `primary`.
pub(super) fn hooks_of(git: &Over, primary: &Path, path: &Path) -> Result<Hooks, String> {
    let own = config_of(&git.reach, &git.ssh, path)?;
    let primary = config_of(&git.reach, &git.ssh, primary)?;
    Ok(Hooks::of(own, primary))
}

/// What the dialog of a new workspace shows of a repository.
pub(super) fn read_repository(git: &Over, repository: &Path) -> Result<HostRepository, String> {
    let said = |error: orcxide_core::Error| clean(&error.to_string());
    let primary = primary_of(git, repository).map_err(said)?;
    let config = config_of(&git.reach, &git.ssh, &primary)?;
    Ok(HostRepository {
        branches: branches_with(git, &primary).map_err(said)?,
        base: base_ref_with(git, &primary).map_err(said)?,
        setup: config.setup,
        tab_commands: config.tabs.into_iter().filter_map(|t| t.command).collect(),
    })
}

/// Link and copy into a new worktree what the primary checkout asks for. Gives what failed.
pub(super) fn carry_over(git: &Over, primary: &Path, worktree: &Path) -> Vec<String> {
    let carry = || -> Result<Vec<u8>, String> {
        let config = config_of(&git.reach, &git.ssh, primary)?;
        let include = read_file(&git.reach, &git.ssh, &primary.join(".worktreeinclude"))?;
        let entries = carried(&config, include.as_deref());
        if entries.is_empty() {
            return Ok(Vec::new());
        }
        let mut command = format!(
            "sh -c {} sh {} {}",
            quoted(CARRY),
            quoted(&primary.to_string_lossy()),
            quoted(&worktree.to_string_lossy())
        );
        for (link, entry) in entries {
            command.push_str(if link { " link " } else { " copy " });
            command.push_str(&quoted(&entry));
        }
        git.reach.run(&git.ssh, &command)
    };
    match carry() {
        Ok(failed) => String::from_utf8_lossy(&failed)
            .lines()
            .map(clean)
            .collect(),
        Err(error) => vec![error],
    }
}

/// The command of a host that runs the script of a repository in a worktree, and stays with a shell when it ends.
fn script_command(primary: &Path, worktree: &Path, flags: &str, script: Option<&str>) -> String {
    let variables: Vec<String> = environment(primary, worktree)
        .iter()
        .map(|(name, value)| format!("{name}={}", quoted(&value.to_string_lossy())))
        .collect();
    let run = script.map_or_else(String::new, |script| {
        format!(
            "bash {flags} -c {}; echo \"[exited with $?]\"; ",
            quoted(script)
        )
    });
    // In the login shell for its search path, then `sh`, whatever that shell is.
    let inner = format!("{run}exec \"${{SHELL:-/bin/sh}}\" -l");
    let login = format!("exec sh -c {}", quoted(&inner));
    format!(
        "cd {} && export {} && exec \"${{SHELL:-/bin/sh}}\" -lc {}",
        quoted(&worktree.to_string_lossy()),
        variables.join(" "),
        quoted(&login)
    )
}

/// Run the archive script of a repository in a worktree of a host, before that goes.
pub(super) fn archive(
    git: &Over,
    primary: &Path,
    worktree: &Path,
    script: &str,
) -> Result<(), String> {
    let variables: Vec<String> = environment(primary, worktree)
        .iter()
        .map(|(name, value)| format!("{name}={}", quoted(&value.to_string_lossy())))
        .collect();
    let run = format!("exec bash -e -c {}", quoted(script));
    let command = format!(
        "cd {} && export {} && exec \"${{SHELL:-/bin/sh}}\" -lc {}",
        quoted(&worktree.to_string_lossy()),
        variables.join(" "),
        quoted(&run)
    );
    git.reach
        .run(&git.ssh, &command)
        .map(drop)
        .map_err(|error| trf("the archive script failed: {}", &[&error]))
}

impl Workbench {
    /// Where the accepted commands of repositories on hosts are kept: beside the settings of the user.
    fn host_trust(&self) -> Option<Trust> {
        let files = self.settings.files.as_ref()?;
        Some(Trust::new(files.user.with_file_name("host-trust.json")))
    }

    /// Whether the user accepted exactly these commands of the repository.
    pub(super) fn host_trusts(&self, remote: &Remote, hooks: &Hooks) -> bool {
        let commands = hooks.commands();
        commands.is_empty()
            || self
                .host_trust()
                .is_some_and(|trust| trust.accepts(&key_of(remote), &commands))
    }

    pub(in crate::workbench) fn accept_host_commands(
        &mut self,
        remote: &Remote,
        hooks: &Hooks,
    ) -> bool {
        let Some(trust) = self.host_trust() else {
            return false;
        };
        match trust.accept(&key_of(remote), hooks.commands()) {
            Ok(()) => true,
            Err(error) => {
                self.sidebar.report(error.to_string());
                false
            }
        }
    }

    /// Show a new worktree of a host, and run what its repository asks for if the user accepted that.
    pub(super) fn start_host_worktree(
        &mut self,
        host: HostAsked,
        path: PathBuf,
        mut hooks: Hooks,
        setup: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !setup {
            // Skipped: the default tabs without a command still open.
            hooks.setup = None;
            hooks.tabs.retain(|tab| tab.command.is_none());
        }
        // What runs when it goes is asked then.
        hooks.archive = None;
        hooks.suspend = None;
        hooks.resume = None;
        if self.host_trusts(&host.remote, &hooks) {
            self.run_host_hooks(&host, &path, &hooks, window, cx);
        } else {
            self.ask_host_commands(key_of(&host.remote), path, hooks, None, host);
            cx.notify();
        }
    }

    /// A terminal of the host for the setup script and one for each default tab.
    pub(in crate::workbench) fn run_host_hooks(
        &mut self,
        host: &HostAsked,
        path: &Path,
        hooks: &Hooks,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(ssh) = self.ssh() else {
            return;
        };
        let HostAsked {
            remote, primary, ..
        } = host;
        let there = clean(&path.to_string_lossy());
        let mut tabs = Vec::new();
        if let Some(setup) = &hooks.setup {
            tabs.push((tr("Setup").to_owned(), "-e", Some(setup.as_str()), None));
        }
        for tab in &hooks.tabs {
            let name = tab
                .title
                .clone()
                .unwrap_or_else(|| format!("{}:{there}", remote.host));
            tabs.push((name, "", tab.command.as_deref(), tab.color.clone()));
        }
        for (name, flags, script, color) in tabs {
            let mut arguments = self.reach(&remote.host).options;
            arguments.extend(["-t".to_owned(), "--".to_owned()]);
            arguments.push(self.reach(&remote.host).destination);
            arguments.push(script_command(primary, path, flags, script));
            let place = OnHost {
                host: remote.host.clone(),
                directory: Some(path.to_owned()),
                session: None,
                agent: None,
            };
            let launch = on_host(place, name, &ssh, arguments);
            self.start_agent(launch, window, cx);
            if let Some(tab) = self.tab_mut() {
                tab.color = color;
            }
        }
    }

    fn host_presets_file(&self) -> Option<PathBuf> {
        let files = self.settings.files.as_ref()?;
        Some(files.user.with_file_name("host-sparse-presets.json"))
    }

    /// The presets of all repositories on hosts.
    fn read_host_presets(&self) -> Result<HostPresets, String> {
        let Some(file) = self.host_presets_file() else {
            return Ok(HostPresets::new());
        };
        match std::fs::read(file) {
            Ok(written) => serde_json::from_slice(&written).map_err(|error| error.to_string()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(HostPresets::new()),
            Err(error) => Err(error.to_string()),
        }
    }

    pub(super) fn host_choices(
        &self,
        remote: &Remote,
        ticket: u64,
    ) -> (HostChoices, Option<String>) {
        let key = key_of(remote);
        let (presets, problem) = match self.read_host_presets() {
            Ok(mut all) => (
                all.remove(&key.display().to_string()).unwrap_or_default(),
                None,
            ),
            Err(why) => (Vec::new(), Some(why)),
        };
        (HostChoices::new(ticket, key, presets), problem)
    }

    /// The choices of the open dialog of a new workspace of a host.
    pub(in crate::workbench) const fn host_dialog_choices(&self) -> Option<&HostChoices> {
        match &self.hosts.form {
            Some(HostForm::Worktree { choices, .. }) => Some(choices),
            _ => None,
        }
    }

    pub(in crate::workbench) fn choose_host_preset(&mut self, name: Option<String>) {
        if let Some(HostForm::Worktree { choices, .. }) = &mut self.hosts.form {
            choices.preset = name;
        }
    }

    /// Save what `change` makes of the presets of the repository of the open dialog.
    pub(in crate::workbench) fn store_host_presets(
        &mut self,
        change: impl FnOnce(&mut Vec<SparsePreset>),
    ) {
        let read = self.read_host_presets();
        let file = self.host_presets_file();
        let Some(HostForm::Worktree { choices, error, .. }) = &mut self.hosts.form else {
            return;
        };
        let stored = read.and_then(|mut all| {
            let Some(file) = file else {
                return Err(tr("There is no settings file to write to").to_owned());
            };
            let presets = all.entry(choices.key.display().to_string()).or_default();
            change(presets);
            choices.presets.clone_from(presets);
            let written = serde_json::to_vec_pretty(&all).map_err(|error| error.to_string())?;
            // Whole or not at all: it is put beside first.
            let partly = file.with_extension("json.new");
            std::fs::write(&partly, written)
                .and_then(|()| std::fs::rename(&partly, &file))
                .map_err(|error| error.to_string())
        });
        if let Err(why) = stored {
            *error = Some(why);
        }
    }

    /// Read what the dialog of a new workspace offers of the repository.
    pub(super) fn read_host_repository(
        &self,
        remote: &Remote,
        ticket: u64,
        window: &Window,
        cx: &Context<Self>,
    ) {
        let Some(git) = self.git_of(&remote.host) else {
            return;
        };
        let repository = remote.repository.clone();
        let reading = cx.background_spawn(async move { read_repository(&git, &repository) });
        cx.spawn_in(window, async move |this, cx| {
            let found = reading.await;
            let _ = this.update_in(cx, |this, window, cx| {
                // The dialog may have been put away meanwhile, and another one opened.
                let Some(HostForm::Worktree {
                    start,
                    choices,
                    error,
                    ..
                }) = &mut this.hosts.form
                else {
                    return;
                };
                if choices.ticket != ticket {
                    return;
                }
                match found {
                    Ok(found) => {
                        let hint = trf("Base branch (default: {})", &[&clean(&found.base)]);
                        start.update(cx, |input, cx| input.set_placeholder(hint, window, cx));
                        choices.repository = Some(found);
                    }
                    Err(why) => *error = Some(why),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// The branches that what is typed of the base can go on to.
    pub(super) fn host_base_choices(
        start: &Entity<InputState>,
        choices: &HostChoices,
        cx: &Context<Self>,
    ) -> Option<Div> {
        let repository = choices.repository.as_ref()?;
        let typed = start.read(cx).value().trim().to_owned();
        let mut names = offered(&repository.branches, false, &typed);
        // Nothing is left to choose once one is written out, and nothing is offered before something is typed.
        if typed.is_empty() || names.contains(&typed) {
            names.clear();
        }
        let rows = names.into_iter().enumerate().map(|(at, name)| {
            let (start, chosen) = (start.clone(), name.clone());
            div()
                .id(("host-base", at))
                .debug_selector(move || format!("host-base-{at}"))
                .px_2()
                .rounded_md()
                .cursor_pointer()
                .hover(|row| row.bg(cx.theme().accent))
                .child(clean(&name))
                .on_click(cx.listener(move |_, _, window, cx| {
                    let chosen = chosen.clone();
                    start.update(cx, |input, cx| input.set_value(chosen, window, cx));
                    cx.notify();
                }))
        });
        Some(div().flex().flex_col().children(rows))
    }

    /// What would run in the new workspace, and whether it does.
    pub(super) fn host_setup_section(choices: &HostChoices, cx: &Context<Self>) -> Option<Div> {
        let repository = choices.repository.as_ref()?;
        let commands: Vec<&String> = repository
            .setup
            .iter()
            .chain(&repository.tab_commands)
            .collect();
        if commands.is_empty() {
            return None;
        }
        let [title, preset, _] = words(
            repository.setup.is_some(),
            !repository.tab_commands.is_empty(),
        );
        let muted = cx.theme().muted_foreground;
        Some(
            div()
                .flex()
                .flex_col()
                .gap_1()
                .child(div().font_weight(FontWeight::MEDIUM).child(tr(title)))
                .children(
                    commands
                        .into_iter()
                        .flat_map(|command| command.lines())
                        .map(|line| div().text_color(muted).child(clean(line))),
                )
                .child(
                    div().debug_selector(|| "host-setup-run".to_owned()).child(
                        Checkbox::new("host-setup-run")
                            .label(tr(preset))
                            .checked(choices.setup)
                            .on_click(cx.listener(|this, checked: &bool, _, cx| {
                                this.choose_host_setup(*checked);
                                cx.notify();
                            })),
                    ),
                ),
        )
    }

    pub(in crate::workbench) const fn choose_host_setup(&mut self, run: bool) {
        if let Some(HostForm::Worktree { choices, .. }) = &mut self.hosts.form {
            choices.setup = run;
        }
    }

    /// The presets of sparse checkouts of the repository.
    pub(super) fn host_sparse_section(&self, choices: &HostChoices, cx: &Context<Self>) -> Div {
        let chosen = choices
            .presets
            .iter()
            .find(|preset| Some(&preset.name) == choices.preset.as_ref());
        self.preset_row(&choices.key, chosen, cx)
    }
}
