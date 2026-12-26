// A worktree for each run, its name, and that only a setup that was accepted runs, follow Orca
// (https://github.com/stablyai/orca), commit 544803b9c3fb:
//   src/main/automations/launch/automation-workspace-create.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! Where the agent of a run of no bot starts, and with what: in the directory of the automation, or in a worktree made
//! for this run, with the setup of its project before the agent in the same terminal.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use jiff::Timestamp;
use orcxide_core::{NewWorktree, Project, secret_environment};

use super::super::agent::{self, Context};
use crate::automations::{Automation, RunOptions, workspace_name};
use crate::backend::{Change, Client, Repositories};
use crate::launch::Launch;

/// Runs the setup script, says when it failed, and then becomes the agent.
const SETUP_THEN_THE_AGENT: &str =
    r#"setup=$1; shift; bash -e -c "$setup" || echo "[setup exited with $?]"; exec "$@""#;

/// What of these a bot's automation cannot have.
pub(super) fn not_of_a_bot(options: &RunOptions) -> Result<(), String> {
    let own = RunOptions {
        timezone: options.timezone.clone(),
        precheck_timeout: options.precheck_timeout,
        ..RunOptions::default()
    };
    if own == *options {
        Ok(())
    } else {
        Err(
            "a bot runs in its home with its own model: give no --workspace-mode, --base-branch, --setup, --model, \
             --effort or --extra-agent-args"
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

/// Make the worktree of one run of `automation`; the second is its setup script, when one is to run.
fn make(
    repositories: &Repositories,
    automation: &Automation,
    launch_of: &mut Vec<(String, String)>,
    made: &mut Option<PathBuf>,
) -> Result<(PathBuf, Option<String>), String> {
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
    *made = Some(path.clone());
    if !automation.options.setup {
        return Ok((path, None));
    }
    let hooks = repositories.hooks(repository.clone(), path.clone())?;
    // Only commands that were accepted run: a branch that changed them runs none.
    let setup = hooks.setup.clone().filter(|_| hooks.trusted);
    if setup.is_some() {
        let secrets = secret_environment(
            &orcxide_core::SecretTools::default(),
            &std::sync::Arc::default(),
            &repository,
            &settings.secrets,
        );
        launch_of.extend(
            orcxide_core::environment(&repository, &path)
                .map(|(name, value)| (name.to_owned(), value.to_string_lossy().into_owned())),
        );
        launch_of.extend(settings.env);
        launch_of.extend(secrets);
    }
    Ok((path, setup))
}

/// Put the setup script before the agent of `launch`.
fn after_setup(launch: &mut Launch, setup: String) {
    let program = std::mem::replace(&mut launch.program, PathBuf::from("bash"));
    let before = [
        "-c".to_owned(),
        SETUP_THEN_THE_AGENT.to_owned(),
        "orcxide-setup".to_owned(),
        setup,
        program.to_string_lossy().into_owned(),
    ];
    // What was the command now comes after these.
    launch.head += before.len();
    launch.arguments.splice(0..0, before);
}

/// Start the agent of a run; `made` is set to the worktree that was made for it.
pub(super) fn start_agent(
    context: &Context,
    automation: &Automation,
    made: &mut Option<PathBuf>,
    out: &mut Vec<u8>,
) -> Result<(), String> {
    let options = &automation.options;
    let kind = automation.agent.split(':').next().unwrap_or_default();
    let added = options.launch_arguments(kind)?;
    let mut environment = Vec::new();
    let (directory, setup) = if options.new_workspace {
        // The listing and the change are asked for over a connection of their own.
        let client = Client::connect(&context.directory).map_err(|error| error.to_string())?;
        let repositories = Repositories::Daemon(Arc::new(client));
        make(&repositories, automation, &mut environment, made)?
    } else {
        (automation.directory.clone(), None)
    };
    let mut words = vec![automation.agent.as_str(), "--"];
    words.extend(added.iter().map(String::as_str));
    words.push(automation.prompt.as_str());
    let adjust = |launch: &mut Launch| {
        launch.environment.extend(environment);
        if let Some(setup) = setup {
            after_setup(launch, setup);
        }
        Ok(())
    };
    agent::start_in(context, &directory, &words, adjust, out)
}

#[cfg(test)]
mod tests {
    use std::process::Command;
    use std::thread;
    use std::time::{Duration, Instant};

    use orcxide_core::{Places, RepositorySettings};
    use orcxide_protocol::{ClientMessage, ConnectError, Frame, RuntimeDirectory, write_frame};

    use super::super::super::terminal;
    use super::*;
    use crate::config::AgentsConfig;

    /// A project with one commit, under `path`.
    fn repository_under(path: &Path) -> PathBuf {
        let repository = path.join("shop");
        std::fs::create_dir_all(&repository).expect("directory");
        for words in [
            &["init", "-q", "-b", "main"][..],
            &["commit", "-q", "--allow-empty", "-m", "first"][..],
        ] {
            let done = Command::new("git")
                .args(["-c", "user.name=t", "-c", "user.email=t@example.com"])
                .args([
                    "-c",
                    "commit.gpgsign=false",
                    "-c",
                    "core.hooksPath=/dev/null",
                ])
                .args(words)
                .current_dir(&repository)
                .status()
                .expect("git");
            assert!(done.success());
        }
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

    #[test]
    fn each_run_makes_a_worktree_and_runs_its_setup_before_the_agent() {
        let path = std::env::temp_dir().join(format!("orcxide-perrun-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&path);
        let repository = repository_under(&path);
        let (directory, client, daemon) = daemon_under(&path);
        let deadline = Instant::now() + Duration::from_secs(20);
        let other = Client::connect(&directory).expect("connect");
        let repositories = Repositories::Daemon(Arc::new(other));
        repositories
            .change(Change::Add(repository.clone()))
            .expect("added");
        let settings = RepositorySettings {
            setup: Some("echo \"$ORCA_WORKSPACE_NAME\" > set-up".to_owned()),
            ..RepositorySettings::default()
        };
        let change = Change::Configure {
            repository: repository.clone(),
            name: "shop".to_owned(),
            settings,
        };
        repositories.change(change).expect("configured");
        // A stand-in for the agent, which writes down what it was given and where.
        let script = "printf '%s\\n' \"$0\" \"$@\" > given; cat set-up >> given; sleep 30";
        let context = Context {
            client,
            directory: directory.clone(),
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
            }],
            program: "true".to_owned(),
            roots: None,
        };
        let mut automation: Automation = serde_json::from_str(
            r#"{"name":"Nightly tidy","schedule":"* * * * *","agent":"claude","directory":"/","prompt":"tidy",
                "precheck":null,"grace_minutes":60,"reuse":false,"since":0}"#,
        )
        .expect("an automation");
        automation.directory.clone_from(&repository);
        automation.options.new_workspace = true;
        automation.options.setup = true;
        automation.options.model = Some("opus".to_owned());
        let mut made = None;
        let mut out = Vec::new();
        start_agent(&context, &automation, &mut made, &mut out).expect("started");
        let made = made.expect("a worktree");
        assert!(made.starts_with(path.join("worktrees")));
        let name = made
            .file_name()
            .expect("name")
            .to_string_lossy()
            .into_owned();
        assert!(name.starts_with("auto-nightly-tidy-"), "{name}");
        let want = format!("--model\nopus\ntidy\n{name}\n");
        while std::fs::read_to_string(made.join("given")).ok().as_ref() != Some(&want) {
            assert!(
                Instant::now() < deadline,
                "{:?}",
                std::fs::read_to_string(made.join("given"))
            );
            thread::sleep(Duration::from_millis(20));
        }
        // The directory of the automation is left alone.
        assert!(!repository.join("given").exists());
        automation.directory = path.join("nowhere");
        let mut none = None;
        assert!(start_agent(&context, &automation, &mut none, &mut out).is_err());
        assert_eq!(none, None);
        // The daemon goes only when its terminals are closed.
        for id in context.client.sessions().expect("sessions") {
            let (mut session, _events) =
                context.client.attach(id, terminal::SIZE).expect("attached");
            session.close();
        }
        while !context.client.sessions().expect("sessions").is_empty() {
            assert!(Instant::now() < deadline, "not closed");
            thread::sleep(Duration::from_millis(20));
        }
        let mut stream = orcxide_protocol::connect(&directory).expect("connect");
        write_frame(&mut stream, &Frame::message(&ClientMessage::Stop)).expect("stop");
        daemon.join().expect("daemon").expect("served");
        let _ = std::fs::remove_dir_all(&path);
    }
}
