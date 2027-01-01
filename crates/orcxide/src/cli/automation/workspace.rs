// A worktree for each run, its name, that only a setup that was accepted runs, beside the agent, and the default tabs
// follow Orca
// (https://github.com/stablyai/orca), commit 544803b9c3fb:
//   src/main/automations/launch/automation-workspace-create.ts
// The setup and the default tabs of a worktree that is made for a worker, and whether the agent waits for the setup,
// follow Orca at commit f1b33602821c:
//   src/main/runtime/rpc/methods/orchestration/worker/start/placement/worker-worktree-creation.ts
//   src/main/runtime/workspaces/creation/runtime-local-worktree-setup.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! Where the agent of a run of no bot starts, and with what: in the directory of the automation, or in a worktree made
//! for this run, with the setup and the default tabs of its project in terminals of their own.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use jiff::Timestamp;
use orcxide_core::{Hooks, NewWorktree, Project, RepositorySettings, SetupRun, secret_environment};
use orcxide_terminal::SpawnOptions;

use super::super::agent::{self, Context};
use super::super::terminal;
use crate::automations::{Automation, Checked, RunOptions, workspace_name};
use crate::backend::{Change, Client, Repositories};
use crate::i18n::tr;
use crate::launch::Launch;

/// Runs a command of the repository, says how it ended (also in the file `marker`, when one is named), and then
/// becomes a shell.
const THEN_A_SHELL: &str = concat!(
    r#"flags=$1 script=$2 marker=$3; shift 3; bash $flags -c "$script"; status=$?; "#,
    r#"[ -z "$marker" ] || { printf %s "$status" > "$marker.tmp" && mv "$marker.tmp" "$marker"; }; "#,
    r#"echo "[exited with $status]"; exec "$@""#
);

/// What was made for a run besides the terminal of its agent.
#[derive(Debug, Default)]
pub(super) struct Made {
    /// The worktree.
    pub(super) workspace: Option<PathBuf>,
    /// The terminals of the setup and the default tabs, with their titles.
    pub(super) tabs: Vec<(String, u64)>,
    /// Why it was skipped, and what the check before it gave.
    pub(super) why: Option<String>,
    pub(super) checked: Option<Checked>,
    /// What kept it from starting passes, and the run that was the first attempt when this is a later one.
    pub(super) retryable: bool,
    pub(super) retry_of: Option<String>,
}

/// What of these a bot's automation cannot have.
pub(super) fn not_of_a_bot(options: &RunOptions) -> Result<(), String> {
    let own = RunOptions {
        timezone: options.timezone.clone(),
        precheck_timeout: options.precheck_timeout,
        agent: options.agent.clone(),
        model: options.model.clone(),
        effort: options.effort.clone(),
        ..RunOptions::default()
    };
    if own == *options {
        Ok(())
    } else {
        Err(
            "a bot runs in its home: give no --workspace-mode, --base-branch, --setup or --extra-agent-args"
                .to_owned(),
        )
    }
}

/// The listed project that has the worktree `directory` is in.
fn project_of(projects: Vec<Project>, directory: &Path) -> Option<Project> {
    let holds = |project: &Project| {
        project
            .worktrees
            .iter()
            .filter(|w| directory.starts_with(&w.path))
            .map(|w| w.path.as_os_str().len())
            .max()
    };
    projects
        .into_iter()
        .filter_map(|project| Some((holds(&project)?, project)))
        .max_by_key(|(length, _)| *length)
        .map(|(_, project)| project)
}

/// A terminal in the worktree for the setup script, when it is to run, and one for each default tab. A tab's command
/// runs only with the setup; where that was not accepted, a tab that has one is not opened.
fn open_tabs(
    client: &Client,
    path: &Path,
    hooks: &Hooks,
    environment: &[(String, String)],
    wanted: bool,
    marker: Option<&Path>,
    shell: &[String],
) -> Vec<(String, u64)> {
    let run = wanted && hooks.trusted;
    let refused = wanted && !hooks.trusted;
    let setup = hooks.setup.as_ref().filter(|_| run);
    let setup = setup.map(|script| (tr("Setup").to_owned(), "-e", Some(script)));
    let tabs = hooks.tabs.iter();
    let tabs = tabs
        .filter(|tab| !(refused && tab.command.is_some()))
        .map(|tab| {
            let title = tab.title.clone().unwrap_or_default();
            (title, "", tab.command.as_ref().filter(|_| run))
        });
    let mut opened = Vec::new();
    let marker = marker.map_or_else(String::new, |file| file.to_string_lossy().into_owned());
    for (title, flags, script) in setup.into_iter().chain(tabs) {
        // Only the setup script says how it ended: it is the one that has `-e`.
        let marker = if flags == "-e" { marker.as_str() } else { "" };
        let words = script.map_or_else(
            || shell.to_vec(),
            |script| {
                let before = ["bash", "-c", THEN_A_SHELL, "orcxide", flags, script, marker];
                before
                    .map(str::to_owned)
                    .into_iter()
                    .chain(shell.iter().cloned())
                    .collect()
            },
        );
        let Some((program, arguments)) = words.split_first() else {
            continue;
        };
        let mut options = SpawnOptions {
            environment: environment.to_vec(),
            command: Some((program.clone(), arguments.to_vec())),
            working_directory: Some(path.to_owned()),
        };
        orcxide_terminal::limit(&mut options, crate::config::terminal_limit());
        match client.spawn(options, None, terminal::SIZE) {
            Ok((_, id)) => opened.push((title, id)),
            // The run goes on without it.
            Err(error) => super::complain(&format!("{title}: {error}")),
        }
    }
    opened
}

/// What the commands of a project get in the worktree `path`.
fn of_the_commands(
    repository: &Path,
    path: &Path,
    settings: &RepositorySettings,
) -> Vec<(String, String)> {
    let secrets = secret_environment(
        &orcxide_core::SecretTools::default(),
        &std::sync::Arc::default(),
        repository,
        &settings.secrets,
    );
    let mut environment: Vec<(String, String)> = orcxide_core::environment(repository, path)
        .map(|(name, value)| (name.to_owned(), value.to_string_lossy().into_owned()))
        .into();
    environment.extend(settings.env.clone());
    environment.extend(secrets);
    environment
}

/// The shell that stays when a command has ended.
fn user_shell() -> [String; 2] {
    // In tests the shell is not that of whoever runs them.
    let shell = std::env::var("SHELL").ok().filter(|_| !cfg!(test));
    [shell.unwrap_or_else(|| "sh".to_owned()), "-l".to_owned()]
}

/// The terminals of a new worktree that a worker was made for.
#[derive(Debug, Default, PartialEq, Eq)]
pub(in crate::cli) struct Prepared {
    /// The setup, when it runs.
    pub(in crate::cli) setup: Option<u64>,
    /// Where the terminal of the setup says how the script ended.
    pub(in crate::cli) marker: Option<PathBuf>,
    /// The default tabs, with their titles.
    pub(in crate::cli) tabs: Vec<(String, u64)>,
    /// Why the setup was not run.
    pub(in crate::cli) warning: Option<String>,
    /// The project wants the agent to start when the setup has ended.
    pub(in crate::cli) waits: bool,
}

/// Run the setup of the new worktree `path` in a terminal, and open its default tabs.
///
/// Without `wanted`, the project decides about the setup. A script that nobody accepted does not run. `marker` is
/// where the setup is to say how it ended.
pub(in crate::cli) fn prepare(
    repositories: &Repositories,
    client: &Client,
    path: &Path,
    wanted: Option<bool>,
    marker: &Path,
) -> Result<Prepared, String> {
    let listed = repositories
        .list()
        .into_iter()
        .find(|p| p.worktrees.iter().any(|w| w.path == path));
    let Some(listed) = listed.map(|p| p.repository) else {
        return Ok(Prepared::default());
    };
    let (repository, settings) = (listed.path, listed.settings);
    let wanted = wanted.unwrap_or(settings.setup_run == SetupRun::RunByDefault);
    let hooks = repositories.hooks(repository.clone(), path.to_owned())?;
    let runs = wanted && hooks.trusted && hooks.setup.is_some();
    let warning = (wanted && !hooks.trusted && hooks.setup.is_some()).then(|| {
        "setup skipped: its commands are not accepted; accept them in the window".to_owned()
    });
    let environment = if wanted && hooks.trusted {
        of_the_commands(&repository, path, &settings)
    } else {
        Vec::new()
    };
    let mut tabs = open_tabs(
        client,
        path,
        &hooks,
        &environment,
        wanted,
        Some(marker),
        &user_shell(),
    );
    let setup = (runs && tabs.first().is_some_and(|(title, _)| title == tr("Setup")))
        .then(|| tabs.remove(0).1);
    Ok(Prepared {
        setup,
        marker: setup.map(|_| marker.to_owned()),
        tabs,
        warning: warning.or_else(|| {
            (runs && setup.is_none()).then(|| "setup failed: its terminal did not open".to_owned())
        }),
        waits: hooks.agent_waits_for_setup,
    })
}

/// Make the worktree of one run of `automation`, and start what its project wants in it. The environment that the
/// agent gets too is put into `environment`.
fn make(
    repositories: &Repositories,
    client: &Client,
    automation: &Automation,
    environment: &mut Vec<(String, String)>,
    made: &mut Made,
) -> Result<PathBuf, String> {
    let project = project_of(repositories.list(), &automation.directory).ok_or_else(|| {
        format!(
            "{} is in no project of orcxide: add it to make a worktree for each run",
            automation.directory.display()
        )
    })?;
    let (repository, settings) = (project.repository.path, project.repository.settings);
    let at = Timestamp::now().as_second();
    let mut wanted = NewWorktree {
        name: workspace_name(&automation.name, at),
        start: automation.options.base_branch.clone(),
        ..NewWorktree::default()
    };
    // In tests the configuration is not that of whoever runs them.
    if !cfg!(test) {
        crate::config::Config::load()?.workspaces.place(&mut wanted);
    }
    let change = Change::Create {
        repository: repository.clone(),
        wanted,
    };
    let path = repositories.change(change)?;
    made.workspace = Some(path.clone());
    // For "Hide automation-created" and the mark on its card; a run goes on without them.
    let details = orcxide_core::Details {
        from_automation: true,
        ..orcxide_core::Details::default()
    };
    let change = Change::Details {
        path: path.clone(),
        details,
    };
    if let Err(error) = repositories.change(change) {
        super::complain(&error);
    }
    let setup = automation.options.setup;
    let hooks = match repositories.hooks(repository.clone(), path.clone()) {
        Ok(hooks) => hooks,
        // Without a setup to run, the run goes on without the tabs.
        Err(error) if !setup => {
            super::complain(&error);
            return Ok(path);
        }
        Err(error) => return Err(error),
    };
    // Only commands that were accepted run: a branch that changed them runs none.
    if setup && hooks.trusted {
        environment.extend(of_the_commands(&repository, &path, &settings));
    }
    let shell = user_shell();
    made.tabs = open_tabs(client, &path, &hooks, environment, setup, None, &shell);
    Ok(path)
}

/// Start the agent of a run; what else was made for it is put into `made`.
pub(super) fn start_agent(
    context: &Context,
    automation: &Automation,
    made: &mut Made,
    out: &mut Vec<u8>,
) -> Result<(), String> {
    let options = &automation.options;
    let kind = automation.agent.split(':').next().unwrap_or_default();
    let added = options.launch_arguments(kind)?;
    let mut environment = Vec::new();
    let directory = if options.new_workspace {
        // The listing and the change are asked for over a connection of their own.
        let client = Client::connect(&context.directory).map_err(|error| error.to_string())?;
        let repositories = Repositories::Daemon(Arc::new(client));
        make(
            &repositories,
            &context.client,
            automation,
            &mut environment,
            made,
        )?
    } else {
        automation.directory.clone()
    };
    let mut words = vec![automation.agent.as_str(), "--"];
    words.extend(added.iter().map(String::as_str));
    // These take it as an argument; each of the others is given it its own way.
    let argument = matches!(kind, "claude" | "codex");
    if argument {
        words.push(automation.prompt.as_str());
    }
    let mut pasted = false;
    let adjust = |launch: &mut Launch| {
        launch.environment.extend(environment);
        if !argument {
            pasted = !launch.prompt_is_argument(&automation.prompt);
            launch.prompt = Some(automation.prompt.clone());
        }
        Ok(())
    };
    let before = out.len();
    agent::start_in(context, &directory, &words, adjust, out)?;
    if pasted {
        let written = String::from_utf8_lossy(&out[before..]).into_owned();
        let id = written.trim().parse().map_err(|_| "no terminal number")?;
        // The agent runs by now: a run that could not be told its prompt says so in its terminal only.
        if let Err(error) = agent::give_when_ready(context, id, &automation.prompt) {
            super::complain(&error);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::PermissionsExt as _;
    use std::process::Command;
    use std::thread;
    use std::time::{Duration, Instant};

    use orcxide_core::{CommandSource, Places};
    use orcxide_protocol::{ClientMessage, ConnectError, Frame, RuntimeDirectory, write_frame};

    use super::*;
    use crate::config::AgentsConfig;

    fn commit(repository: &Path, words: &[&str]) {
        let done = Command::new("git")
            .args(["-c", "user.name=t", "-c", "user.email=t@example.com"])
            .args([
                "-c",
                "commit.gpgsign=false",
                "-c",
                "core.hooksPath=/dev/null",
            ])
            .args(words)
            .current_dir(repository)
            .status()
            .expect("git");
        assert!(done.success());
    }

    /// A project with one commit, under `path`.
    fn repository_under(path: &Path) -> PathBuf {
        let repository = path.join("shop");
        std::fs::create_dir_all(&repository).expect("directory");
        commit(&repository, &["init", "-q", "-b", "main"]);
        commit(
            &repository,
            &["commit", "-q", "--allow-empty", "-m", "first"],
        );
        repository.canonicalize().expect("path")
    }

    /// A daemon of its own under `path`, and a connection to it.
    fn daemon_under(
        path: &Path,
    ) -> (
        RuntimeDirectory,
        Client,
        thread::JoinHandle<std::io::Result<bool>>,
    ) {
        let directory = RuntimeDirectory::new(path.join("run"));
        let places = Places {
            registry: path.join("registry.json"),
            worktrees: path.join("worktrees"),
        };
        let served = directory.clone();
        let daemon = thread::spawn(move || orcxide_daemon::serve(&served, places));
        let deadline = Instant::now() + Duration::from_secs(10);
        let client = loop {
            match Client::connect(&directory) {
                Ok(client) => break client,
                Err(ConnectError::Absent(_)) if Instant::now() < deadline => {
                    thread::sleep(Duration::from_millis(5));
                }
                Err(error) => panic!("{error}"),
            }
        };
        (directory, client, daemon)
    }

    /// What runs are started with, whose agent is `sh` running `script`.
    fn context_with(client: Client, directory: RuntimeDirectory, script: &str) -> Context {
        Context {
            client,
            directory,
            trusting: None,
            agents: AgentsConfig::default(),
            launches: vec![Launch {
                directory: None,
                id: None,
                key: None,
                name: "claude".to_owned(),
                program: PathBuf::from("sh"),
                arguments: vec!["-c".to_owned(), script.to_owned()],
                head: 0,
                environment: Vec::new(),
                mcp_servers: Vec::new(),
                prompt: None,
                host: None,
                custom: None,
            }],
            program: "true".to_owned(),
            roots: None,
        }
    }

    /// Stop the daemon, which goes only when its terminals are closed.
    fn stop(context: &Context, deadline: Instant) {
        for id in context.client.sessions().expect("sessions") {
            let (mut session, _events) =
                context.client.attach(id, terminal::SIZE).expect("attached");
            session.close();
        }
        while !context.client.sessions().expect("sessions").is_empty() {
            assert!(Instant::now() < deadline, "not closed");
            thread::sleep(Duration::from_millis(20));
        }
        let mut stream = orcxide_protocol::connect(&context.directory).expect("connect");
        write_frame(&mut stream, &Frame::message(&ClientMessage::Stop)).expect("stop");
    }

    #[test]
    fn each_run_makes_a_worktree_with_its_setup_and_default_tabs_beside_the_agent() {
        let path = std::env::temp_dir().join(format!("orcxide-perrun-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&path);
        let repository = repository_under(&path);
        std::fs::write(
            repository.join("orca.yaml"),
            "defaultTabs:\n  - title: Server\n    command: echo serving > served\n",
        )
        .expect("orca.yaml");
        commit(&repository, &["add", "orca.yaml"]);
        commit(&repository, &["commit", "-q", "-m", "tabs"]);
        let (directory, client, daemon) = daemon_under(&path);
        let deadline = Instant::now() + Duration::from_secs(20);
        let other = Client::connect(&directory).expect("connect");
        let repositories = Repositories::Daemon(Arc::new(other));
        repositories
            .change(Change::Add(repository.clone()))
            .expect("added");
        let settings = RepositorySettings {
            setup: Some("echo \"$ORCA_WORKSPACE_NAME\" > set-up".to_owned()),
            // With the local script alone, the tabs of `orca.yaml` would open without their commands.
            command_source: Some(CommandSource::RunBoth),
            ..RepositorySettings::default()
        };
        let change = Change::Configure {
            repository: repository.clone(),
            name: "shop".to_owned(),
            settings: Box::new(settings),
        };
        repositories.change(change).expect("configured");
        let hooks = repositories
            .hooks(repository.clone(), repository.clone())
            .expect("hooks");
        repositories
            .change(Change::Accept {
                repository: repository.clone(),
                commands: hooks.commands(),
            })
            .expect("accepted");
        // A stand-in for the agent, which writes down what it was given and where.
        let script = "printf '%s\\n' \"$0\" \"$@\" > given; sleep 30";
        let context = context_with(client, directory, script);
        let mut automation: Automation = serde_json::from_str(
            r#"{"name":"Nightly tidy","schedule":"* * * * *","agent":"claude","directory":"/","prompt":"tidy",
                "precheck":null,"grace_minutes":60,"reuse":false,"since":0}"#,
        )
        .expect("an automation");
        automation.directory.clone_from(&repository);
        automation.options.new_workspace = true;
        automation.options.setup = true;
        automation.options.model = Some("opus".to_owned());
        let mut made = Made::default();
        let mut out = Vec::new();
        start_agent(&context, &automation, &mut made, &mut out).expect("started");
        let titles: Vec<&str> = made.tabs.iter().map(|(title, _)| title.as_str()).collect();
        assert_eq!(titles, ["Setup", "Server"]);
        let made = made.workspace.expect("a worktree");
        assert!(made.starts_with(path.join("worktrees")));
        let name = made
            .file_name()
            .expect("name")
            .to_string_lossy()
            .into_owned();
        assert!(name.starts_with("auto-nightly-tidy-"), "{name}");
        let wanted = [
            ("given", "--model\nopus\ntidy\n".to_owned()),
            ("set-up", format!("{name}\n")),
            ("served", "serving\n".to_owned()),
        ];
        for (file, want) in wanted {
            while std::fs::read_to_string(made.join(file)).ok().as_ref() != Some(&want) {
                assert!(
                    Instant::now() < deadline,
                    "{file}: {:?}",
                    std::fs::read_to_string(made.join(file))
                );
                thread::sleep(Duration::from_millis(20));
            }
        }
        // Without the setup the default tabs open all the same, and run nothing.
        automation.options.setup = false;
        automation.name = "Plain".to_owned();
        let mut plain = Made::default();
        start_agent(&context, &automation, &mut plain, &mut out).expect("started");
        let titles: Vec<&str> = plain.tabs.iter().map(|(title, _)| title.as_str()).collect();
        assert_eq!(titles, ["Server"]);

        // The directory of the automation is left alone.
        assert!(!repository.join("given").exists());
        automation.directory = path.join("nowhere");
        let mut none = Made::default();
        assert!(start_agent(&context, &automation, &mut none, &mut out).is_err());
        assert_eq!(none.workspace, None);
        stop(&context, deadline);
        daemon.join().expect("daemon").expect("served");
        let _ = std::fs::remove_dir_all(&path);
    }

    #[test]
    fn a_new_worktree_of_a_worker_has_its_setup_in_a_terminal_of_its_own() {
        let path = std::env::temp_dir().join(format!("orcxide-prepare-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&path);
        let repository = repository_under(&path);
        std::fs::write(
            repository.join("orca.yaml"),
            "scripts:\n  setup: echo done > set-up; false\nsetupAgentStartupPolicy: wait-for-setup\n\
             defaultTabs:\n  - title: Shell\n",
        )
        .expect("orca.yaml");
        commit(&repository, &["add", "orca.yaml"]);
        commit(&repository, &["commit", "-q", "-m", "setup"]);
        let (directory, client, daemon) = daemon_under(&path);
        let deadline = Instant::now() + Duration::from_secs(20);
        let other = Client::connect(&directory).expect("connect");
        let repositories = Repositories::Daemon(Arc::new(other));
        repositories
            .change(Change::Add(repository.clone()))
            .expect("added");
        let marker = path.join("ended");
        let refused =
            prepare(&repositories, &client, &repository, Some(true), &marker).expect("prepared");
        assert_eq!(refused.setup, None);
        let warning = refused.warning.expect("why");
        assert!(warning.starts_with("setup skipped"), "{warning}");
        // One that is to be skipped says nothing.
        let skipped =
            prepare(&repositories, &client, &repository, Some(false), &marker).expect("prepared");
        assert_eq!((skipped.setup, skipped.warning), (None, None));
        assert!(!repository.join("set-up").exists());
        let hooks = repositories
            .hooks(repository.clone(), repository.clone())
            .expect("hooks");
        repositories
            .change(Change::Accept {
                repository: repository.clone(),
                commands: hooks.commands(),
            })
            .expect("accepted");
        let made =
            prepare(&repositories, &client, &repository, Some(true), &marker).expect("prepared");
        assert!(made.setup.is_some() && made.waits);
        let titles: Vec<&str> = made.tabs.iter().map(|(title, _)| title.as_str()).collect();
        assert_eq!(titles, ["Shell"]);
        while std::fs::read_to_string(&marker).ok().as_deref() != Some("1") {
            assert!(
                Instant::now() < deadline,
                "the setup has not said how it ended"
            );
            thread::sleep(Duration::from_millis(20));
        }
        assert!(repository.join("set-up").exists());
        let context = context_with(client, directory, "true");
        stop(&context, deadline);
        daemon.join().expect("daemon").expect("served");
        let _ = std::fs::remove_dir_all(&path);
    }

    #[test]
    fn an_agent_that_takes_no_prompt_as_an_argument_is_typed_it_when_it_waits() {
        let path = std::env::temp_dir().join(format!("orcxide-typed-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).expect("directory");
        // It is recognized by its name as the agent of the catalog.
        let program = path.join("aider");
        std::fs::write(
            &program,
            "#!/bin/sh\n# As an agent that waits for input does.\nprintf '\\033[?2004h'\necho ready\nread line\necho \"$# $line\" > heard\nsleep 30\n",
        )
        .expect("script");
        std::fs::set_permissions(&program, std::fs::Permissions::from_mode(0o755)).expect("mode");
        let (directory, client, daemon) = daemon_under(&path);
        let mut context = context_with(client, directory, "");
        context.launches[0] = Launch {
            id: Some("aider"),
            key: Some("aider".to_owned()),
            name: "Aider".to_owned(),
            program,
            arguments: Vec::new(),
            ..context.launches[0].clone()
        };
        let automation: Automation = serde_json::from_value(serde_json::json!({
            "name": "a", "schedule": "* * * * *", "agent": "aider", "prompt": "do it",
            "directory": path, "grace_minutes": 1, "since": 0, "reuse": false, "precheck": null,
        }))
        .expect("automation");
        start_agent(&context, &automation, &mut Made::default(), &mut Vec::new()).expect("run");
        let deadline = Instant::now() + Duration::from_secs(20);
        // Nothing was added to its command line, and what it read is the pasted prompt.
        let heard = || std::fs::read_to_string(path.join("heard")).unwrap_or_default();
        while !(heard().starts_with("0 ") && heard().contains("do it")) {
            assert!(Instant::now() < deadline, "not typed: {:?}", heard());
            thread::sleep(Duration::from_millis(20));
        }
        stop(&context, deadline);
        daemon.join().expect("daemon").expect("served");
        let _ = std::fs::remove_dir_all(&path);
    }
}
