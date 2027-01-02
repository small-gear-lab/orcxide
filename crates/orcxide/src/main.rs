//! orcxide: for now a window of terminals in tabs and splits. `orcxide PROGRAM ARGS...` runs that program in the first
//! one instead of the shell.

mod account_kinds;
mod account_sharing;
mod acp;
mod acp_registry;
mod agent_hooks;
mod agent_trust;
mod agent_updates;
mod artifacts;
mod askpass;
mod assets;
mod automations;
mod avatar_generation;
mod backend;
mod blocked_screen;
mod bot_apps;
mod bot_hook;
mod bot_item_notes;
mod bot_package;
mod bot_template;
mod bot_tool_agents;
mod bot_tool_oauth;
mod bot_tool_paste;
mod bot_tools;
mod browser;
mod chat_apps;
mod claude_theme;
mod cleanup_rules;
mod cli;
mod cli_register;
mod codex_server;
mod composio;
mod config;
mod connections;
mod crash_report;
mod custom_agents;
mod daemon;
mod dashboard;
mod dates;
mod design;
mod education;
mod emoji;
mod folder_trust;
mod forge_sign_in;
mod github;
mod google;
mod groups;
mod hidden_characters;
mod hook_events;
mod host_hooks;
mod http;
mod i18n;
mod icon_theme;
mod instance;
mod integrations;
mod json_schemas;
mod korean;
mod launch;
mod launcher_badge;
mod layout;
mod link_facts;
mod link_preview;
mod look;
mod lsp;
mod marketplace;
mod mcp;
mod mcp_agents;
mod mcp_bridge;
mod mcp_inspection;
mod mcp_move;
mod mcp_plugins;
mod mcp_shared;
mod mcp_skills;
mod monitoring;
mod opencode;
mod outcome;
mod pages;
mod pdf_form;
mod pictures;
mod plugins;
mod reader;
mod relay;
mod remotes;
mod requests;
mod result_places;
mod said;
mod saved;
mod screen_awake;
mod service;
mod shell_history;
mod shell_ready;
mod sounds;
mod speech;
mod spelling;
mod ssh_editor;
mod ssh_target;
#[cfg(test)]
mod stand_in;
mod status;
mod structured;
mod subagents;
mod tab_title;
mod terminal_import;
mod terminal_themes;
mod terminal_view;
mod title_status;
mod tray;
mod turns;
mod uninstall;
mod updates;
mod vim;
mod webhook;
mod window_state;
mod work_intro;
mod workbench;

use orcxide_core::{Places, ReviewNotes};
use orcxide_protocol::runtime_directory;
use std::io::Write as _;
use std::io::{IsTerminal as _, Read as _};
use std::os::unix::net::UnixListener;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::process::{Command, Stdio};

use gpui_kit::*;
use orcxide_terminal::SpawnOptions;

use crate::backend::Backend;
use crate::config::Config;
use crate::workbench::{
    SettingsFiles, StatsFile, UsageSource, Workbench, follow_desktop, set_theme, usage_keys_file,
};

/// What Codex runs when a turn ends: the notify command of the user as JSON, then what Codex says.
fn codex_turn_ended(words: &[String]) -> ExitCode {
    let [theirs, payload] = words else {
        return ExitCode::FAILURE;
    };
    if let Some(file) = std::env::var_os(status::FILE_VARIABLE) {
        // Which session this is, for the chat view.
        let _ = status::report_thread(file.as_ref(), payload);
        let _ = status::heard_hook(file.as_ref());
        let _ = said::keep(file.as_ref(), "done", payload);
        let _ = status::report(file.as_ref(), &["done".to_owned()]);
    }
    let theirs: Vec<String> = serde_json::from_str(theirs).unwrap_or_default();
    let Some((program, arguments)) = theirs.split_first() else {
        return ExitCode::SUCCESS;
    };
    let ran = Command::new(program).args(arguments).arg(payload).status();
    if ran.is_ok_and(|code| code.success()) {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}

/// What Claude Code runs for its status line: keep the limits it tells of, and show the line of the user.
fn status_line(theirs: Option<&str>) -> ExitCode {
    let mut input = Vec::new();
    if std::io::stdin()
        .take(1 << 20)
        .read_to_end(&mut input)
        .is_err()
    {
        return ExitCode::FAILURE;
    }
    if let Some(file) = std::env::var_os(status::FILE_VARIABLE) {
        // A line that could not be kept is no reason to show none.
        let _ = status::report_limits(file.as_ref(), &String::from_utf8_lossy(&input));
    }
    let Some(theirs) = theirs else {
        return ExitCode::SUCCESS;
    };
    let shown = Command::new("sh")
        .args(["-c", theirs])
        .stdin(Stdio::piped())
        .spawn()
        .and_then(|mut child| {
            if let Some(mut stdin) = child.stdin.take() {
                // It may end without reading all of it.
                let _ = stdin.write_all(&input);
            }
            child.wait()
        });
    if shown.is_ok_and(|code| code.success()) {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}

/// Whether `agent` runs inside of the agent `own` that the terminal was opened for, as a tool of it. A terminal
/// that was opened for none has the variable empty, or not at all.
fn inside_another(own: Option<&str>, agent: &str) -> bool {
    own.is_some_and(|own| !own.is_empty() && own != agent)
}

/// What the hook that orcxide put into the configuration of an agent runs, with what the agent gave it.
fn agent_hook(agent: &str, event: &str) -> ExitCode {
    let Some(file) = std::env::var_os(status::FILE_VARIABLE) else {
        return ExitCode::SUCCESS;
    };
    if inside_another(std::env::var(status::AGENT_VARIABLE).ok().as_deref(), agent) {
        return ExitCode::SUCCESS;
    }
    // jcode gives its hooks no input, but a variable.
    let mut input = std::env::var("JCODE_HOOK_PAYLOAD").unwrap_or_default();
    if input.is_empty() && !std::io::stdin().is_terminal() {
        let _ = std::io::stdin().take(1 << 20).read_to_string(&mut input);
    }
    // Codex has these hooks in place of the ones of the run, so what those add is added here.
    if agent == "codex" {
        let added = [bot_context(file.as_ref(), &input), mention_context(&input)];
        for read in added.into_iter().flatten() {
            println!("{read}");
        }
    }
    match status::report_hook(file.as_ref(), agent, event, &input) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("orcxide: {error}");
            ExitCode::FAILURE
        }
    }
}

/// A command of the command line, instead of the window.
fn command(words: &[String]) -> ExitCode {
    let mut out = std::io::stdout().lock();
    // A project can be bound to a login of gh, which its calls from here use as those of the window do.
    github::accounts::read_with(|| cli::repositories().map_or_default(|r| r.list()));
    let done = std::env::current_dir()
        .map_err(|error| error.to_string())
        .and_then(|here| cli::run(words, &here, &mut out));
    match done {
        Ok(()) => ExitCode::from(cli::exit_code()),
        Err(error) => {
            // A command that told its failure as JSON has nothing left to say.
            if !error.is_empty() {
                eprintln!("orcxide: {error}");
            }
            // A command may have said with which code its failure ends.
            ExitCode::from(cli::exit_code().max(1))
        }
    }
}

/// What is not understood is said, with the help, and no window is opened for it.
fn unknown(words: &[String]) -> Option<ExitCode> {
    let here = std::env::current_dir().unwrap_or_default();
    let search = std::env::var_os("PATH").unwrap_or_default();
    cli::refusal(words, &here, &search).map(|said| {
        eprintln!("{said}\n\n{}", cli::HELP);
        ExitCode::FAILURE
    })
}

/// What orcxide runs itself with beside a browser without a window: to end it, and to hold one of its tabs.
fn for_the_browser(
    arguments: &mut std::iter::Peekable<impl Iterator<Item = String>>,
) -> Option<ExitCode> {
    if arguments
        .next_if(|first| first == browser::owner::COMMAND)
        .is_some()
    {
        return Some(browser::owner::guard(arguments));
    }
    arguments
        .next_if(|first| first == browser::hold::COMMAND)
        .is_some()
        .then(|| browser::hold::command(arguments))
}

/// Falling back to the usual profile would mix what was to be kept apart.
fn refused_profile() -> Option<ExitCode> {
    orcxide_protocol::profile().is_none().then(|| {
        eprintln!("orcxide: ORCXIDE_PROFILE is a name of letters, digits, - and _");
        ExitCode::FAILURE
    })
}

/// The environment of a process cannot be changed safely from inside it, so the program starts itself again with the
/// proxy set; its daemon, its terminals and the programs it asks inherit it. Returns only when that failed.
fn through_the_proxy(config: &Config) -> Option<ExitCode> {
    let missing = config.network.missing(|name| std::env::var_os(name));
    if missing.is_empty() {
        return None;
    }
    let error = std::env::current_exe().map_or_else(
        |error| error,
        |program| {
            std::os::unix::process::CommandExt::exec(
                Command::new(program)
                    .args(std::env::args_os().skip(1))
                    .envs(missing),
            )
        },
    );
    eprintln!("orcxide: the proxy could not be set: {error}");
    Some(ExitCode::FAILURE)
}

/// Where what is typed and not saved is kept. It is set before the window is brought back, which opens the drafts.
fn keep_drafts(workbench: &mut Workbench) {
    if let Some(places) = Places::of_user() {
        workbench.set_drafts_directory(places.registry.with_file_name("drafts"));
    }
}

/// Become the one window of this profile. A launch beside it tells it of itself and ends here. Without a runtime
/// directory there is no telling.
fn only_window(
    command: Option<&(String, Vec<String>)>,
) -> Result<Option<(instance::Instance, UnixListener)>, ExitCode> {
    let Some(directory) = runtime_directory() else {
        return Ok(None);
    };
    let request = requests::Asked::Launched {
        token: std::env::var("XDG_ACTIVATION_TOKEN")
            .ok()
            .filter(|token| !token.is_empty()),
        command: command.cloned(),
        directory: std::env::current_dir().ok(),
    };
    match instance::claim(directory.path(), &request) {
        Ok(instance::Launch::First(held, listener)) => Ok(Some((held, listener))),
        Ok(instance::Launch::Told) => {
            eprintln!("orcxide: a window is open already; it was brought to the front");
            Err(ExitCode::SUCCESS)
        }
        Err(error) => {
            eprintln!("orcxide: the window of this profile does not answer: {error}");
            Err(ExitCode::FAILURE)
        }
    }
}

/// What a window does when it opens: show the guide the first time, and listen to the command line.
fn greet(
    workbench: &mut Workbench,
    listener: Option<UnixListener>,
    window: &mut Window,
    cx: &mut Context<Workbench>,
) {
    if let Some(places) = Places::of_user() {
        let seen = places.registry.with_file_name("welcomed");
        workbench.welcome(seen, window, cx);
        let dismissed = places.registry.with_file_name("preflight-dismissed");
        workbench.set_preflight_file(dismissed, window, cx);
        workbench.set_worktrees_root(places.worktrees.clone());
        workbench.set_history_directory(places.registry.with_file_name("shell-history"));
        workbench.set_chat_visuals_directory(places.registry.with_file_name("chat-visuals"), cx);
        workbench.set_update_file(places.registry.with_file_name("closed-update"));
        if let (Some(home), Ok(running)) = (std::env::home_dir(), std::env::current_exe()) {
            let installed = cli::app::Places::new(&home, std::env::var_os("XDG_DATA_HOME"));
            let folder = places.registry.with_file_name("update");
            workbench.set_update_installer(installed, &running, folder);
        }
        let crash = places.registry.with_file_name("crash-report.json");
        crash_report::keep_crashes(crash.clone());
        workbench.set_crash_file(crash, window, cx);
        workbench.start_agent_updates(
            agent_updates::fetch_with_curl(),
            places.registry.with_file_name("agent-cli-updates.json"),
            cx,
        );
        workbench.set_project_file(places.registry.with_file_name("github-project"));
        workbench.set_task_view_file(places.registry.with_file_name("tasks-view.json"));
        workbench.set_speech_models(places.registry.with_file_name("speech-models"));
        workbench.set_artifact_records(places.registry.with_file_name("artifact-shares.json"));
        workbench.look_at_skill_freshness(places.registry.with_file_name("skill-card-closed"), cx);
        workbench.set_tray_notice_file(places.registry.with_file_name("tray-notice"));
        workbench.set_view_file(places.registry.with_file_name("view.json"), cx);
        workbench.open_side_as_kept(window, cx);
        workbench.watch_for_notices(places.registry.with_file_name("notices.json"), cx);
        workbench.splits_notice_for(places.registry.exists());
    }
    Workbench::show_in_tray(window, cx);
    if let Some(places) = agent_hooks::Places::of_user() {
        workbench.follow_claude_theme(places.claude_dir(), window, cx);
    }
    if let Some(listener) = listener {
        workbench.listen(listener);
    }
}

/// The typeface and the colors, with those of the theme of a plugin when one is chosen.
fn look_as(config: &Config, cx: &mut gpui_kit::App) {
    let themed = look::install(cx, &plugins::themes_of(config));
    let code = plugins::editor_themes_of(config);
    if let Err(error) = themed.and_then(|()| look::set_code_colors(cx, &code)) {
        eprintln!("orcxide: the look of the window: {error}");
    }
}

/// The hook of Claude Code before it asks for permission: the chat shows what is asked, and the coordinator of a worker
/// may answer.
fn approval() -> ExitCode {
    let mut input = String::new();
    if std::io::stdin()
        .take(1 << 20)
        .read_to_string(&mut input)
        .is_ok()
    {
        // A hook that fails must not stand in the way of the dialog of the agent.
        if let Some(file) = std::env::var_os(status::FILE_VARIABLE)
            && let Err(error) =
                status::report_hook(file.as_ref(), "claude", "PermissionRequest", &input)
        {
            eprintln!("orcxide: {error}");
        }
        if let Some(answer) = cli::hold_approval(&input) {
            println!("{answer}");
        }
    }
    ExitCode::SUCCESS
}

/// What the agent of a bot's Home Chat is to read with this hook.
fn mention_context(input: &str) -> Option<String> {
    let own = std::env::var(launch::BOT_VARIABLE).ok();
    bot_hook::mentioned(&launch::bots_of_user()?, own.as_deref(), input)
}

fn bot_context(file: &Path, input: &str) -> Option<String> {
    let folder = std::env::var(launch::BOT_VARIABLE).ok()?;
    let bots = launch::bots_of_user()?;
    let note = turns::prompted(input).then(|| {
        turns::open_turn(file);
        let told = std::env::var(bot_hook::WORK_VARIABLE).ok()?;
        bot_hook::work_note(&bots, &folder, file, &told)
    });
    let added = [
        note.flatten(),
        bot_hook::context(&bots, &folder, file, input),
    ];
    let added: Vec<String> = added.into_iter().flatten().collect();
    (!added.is_empty()).then(|| added.join("\n\n"))
}

/// What the hooks of agents run, with the words after `hook`.
fn hook(words: Vec<String>) -> ExitCode {
    if words.first().is_some_and(|word| word == "statusline") {
        return status_line(words.get(1).map(String::as_str));
    }
    if words.first().is_some_and(|word| word == "codex") {
        return codex_turn_ended(&words[1..]);
    }
    if words.len() == 1 && words[0] == "approval" {
        return approval();
    }
    if let [from, agent, event] = words.as_slice()
        && from == "from"
    {
        return agent_hook(agent, event);
    }
    let written = std::env::var_os(status::FILE_VARIABLE).map_or(Ok(()), |file| {
        let mut words = words;
        status::heard_hook(file.as_ref())?;
        // An agent tells its hooks more on their input; at the end of an agent there is none.
        if !std::io::stdin().is_terminal() {
            let mut input = String::new();
            if std::io::stdin()
                .take(1 << 20)
                .read_to_string(&mut input)
                .is_ok()
            {
                let agent = std::env::var(status::AGENT_VARIABLE).unwrap_or_default();
                status::report_session(file.as_ref(), &agent, &input)?;
                if let Some(read) = bot_context(file.as_ref(), &input) {
                    println!("{read}");
                }
                if let Some(read) = mention_context(&input) {
                    println!("{read}");
                }
                // A cleared conversation says nothing of the status.
                if words == ["cleared"] {
                    return Ok(());
                }
                words = status::report_question(file.as_ref(), &input, words)?;
                if let Some(state) = words.first() {
                    said::keep(file.as_ref(), state, &input)?;
                }
            }
        }
        status::report(file.as_ref(), &words)
    });
    match written {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("orcxide: {error}");
            ExitCode::FAILURE
        }
    }
}

/// Before anything of this run is written: whether orcxide was used before decides a changed default.
fn settle_defaults() {
    let Some(user) = Config::user_file() else {
        return;
    };
    let ran_before = Places::of_user().is_some_and(|places| {
        places.registry.exists() || places.registry.with_file_name("welcomed").exists()
    });
    if let Err(error) = Config::settle_defaults(&user, ran_before) {
        eprintln!("orcxide: {}: {error}", user.display());
    }
}

/// What terminals are given so that agents which take plugins from the environment load those of orcxide.
fn plugins_of_terminals(config: &Config) {
    if config.agents.status_hooks
        && let Some(places) = agent_hooks::Places::of_user()
    {
        let search = std::env::var_os("PATH").unwrap_or_default();
        let mut environment = agent_hooks::terminal_environment(&places, &search);
        let without = config.agents.without_hooks();
        environment.retain(|(name, _)| {
            let agent = match name.as_str() {
                "OPENCODE_CONFIG_DIR" => "opencode",
                _ => "mimo-code",
            };
            !without.iter().any(|id| id == agent)
        });
        agent_hooks::set_environment(environment);
    }
}

fn main() -> ExitCode {
    account_kinds::leave_account();
    // `ssh` runs this program to ask its question.
    if let Some(socket) = std::env::var_os(askpass::SOCKET) {
        let prompt = std::env::args().nth(1).unwrap_or_default();
        return askpass::answer_ssh(&socket, prompt);
    }
    if let Some(refused) = refused_profile() {
        return refused;
    }
    let mut arguments = std::env::args().skip(1).peekable();
    if let Some(refused) = unknown(&std::env::args().skip(1).collect::<Vec<_>>()) {
        return refused;
    }
    if let Some(done) = for_the_browser(&mut arguments) {
        return done;
    }
    if arguments.peek().is_some_and(|first| first == "daemon") {
        arguments.next();
        return daemon::command(arguments.next().as_deref());
    }
    settle_defaults();
    if arguments.peek().is_some_and(|first| {
        cli::COMMANDS.contains(&first.as_str()) || first == "--help" || first == "-h"
    }) {
        let words: Vec<String> = arguments.collect();
        return cli::passed_through(&words).unwrap_or_else(|| command(&words));
    }
    if arguments
        .next_if(|first| first == screen_awake::COMMAND)
        .is_some()
    {
        return screen_awake::hold();
    }
    // A chat over the Agent Client Protocol, in a terminal that the window opened for it.
    if arguments
        .next_if(|first| first == structured::COMMAND)
        .is_some()
    {
        return structured::run(&arguments.collect::<Vec<_>>());
    }
    if arguments.next_if(|first| first == acp::COMMAND).is_some() {
        return acp::run(&arguments.collect::<Vec<_>>());
    }
    // What the hooks of agents run; outside of an agent of orcxide it does nothing.
    if arguments.next_if(|first| first == "hook").is_some() {
        return hook(arguments.collect());
    }
    arguments.next_if(|first| first == "--");
    let options = SpawnOptions {
        command: arguments
            .next()
            .map(|program| (program, arguments.collect())),
        ..SpawnOptions::default()
    };

    let config = Config::load().unwrap_or_else(|error| {
        eprintln!("orcxide: {error}; using the default settings");
        Config::unreadable()
    });

    if let Some(failed) = through_the_proxy(&config) {
        return failed;
    }

    // The lock is held until this process ends.
    let (_instance, listener) = match only_window(options.command.as_ref()) {
        Ok(first) => first.unzip(),
        Err(done) => return done,
    };

    plugins_of_terminals(&config);

    let backend = Backend::daemon_or_local();

    gpui_kit::application()
        .with_assets(assets::Assets)
        .run(move |cx| {
            prepare(&config, cx);
            let kept = Places::of_user().map(|p| p.registry.with_file_name("window.json"));
            let mut of_window = window_options(window_state::opened_from(kept.as_deref(), cx));
            of_window.window_background = look::window_background(cx);
            gpui_kit::open_window(of_window, cx, move |window, cx| {
                let log =
                    Places::of_user().map(|places| places.registry.with_file_name("cleanup.log"));
                set_theme(config.theme, Some(window), cx);
                window.observe_window_appearance(follow_desktop).detach();
                cx.new(|cx| {
                    let font = config.font.clone();
                    let mut workbench =
                        Workbench::with(options, backend, font, window, cx, |new, window, cx| {
                            new.set_window_setup(window_setup(log.clone()));
                            apply(new, config, log, window, cx);
                            connect_hosts(new, window, cx);
                            keep_drafts(new);
                        });
                    greet(&mut workbench, listener, window, cx);
                    if let Some(kept) = kept {
                        let popout = kept.with_file_name("dashboard-window.json");
                        workbench.set_dashboard_window_file(popout);
                        window_state::follow(kept, window, cx);
                    }
                    workbench
                })
            })
            .detach_and_log_err(cx);
        });
    ExitCode::SUCCESS
}

/// What is set up of the program before it has a window.
fn prepare(config: &Config, cx: &mut gpui_kit::App) {
    gpui_kit::init(cx);
    let material = config.appearance.window_material;
    if material.shows_through(config.terminal.background_opacity) {
        look::make_see_through(cx);
    }
    i18n::set_language(config.language);
    // What the window shows of what the core says.
    orcxide_core::words::set(i18n::trf);
    look_as(config, cx);
    set_theme(config.theme, None, cx);
    terminal_view::bind_keys(cx);
    workbench::bind_fixed_keys(cx);
    workbench::bind_dashboard_keys(cx);
    if let Some(places) = Places::of_user() {
        cx.set_global(StatsFile(places.registry.with_file_name("stats.json")));
    }
    workbench::bind_keys_with(cx, &config.keybindings, config.shortcut_priority);
    cx.on_window_closed(|cx, _| {
        if cx.windows().is_empty() {
            cx.quit();
        }
    })
    .detach();
}

/// What a window beside the first one is given: the settings as they are by then.
fn window_setup(log: Option<PathBuf>) -> workbench::WindowSetup {
    std::rc::Rc::new(move |workbench, window, cx| {
        let config = Config::load().unwrap_or_else(|error| {
            eprintln!("orcxide: {error}; using the default settings");
            Config::unreadable()
        });
        apply(workbench, config, log.clone(), window, cx);
        keep_drafts(workbench);
    })
}

/// Let the window connect to SSH hosts, and ask there what `ssh` asks.
fn connect_hosts(workbench: &mut Workbench, window: &Window, cx: &mut Context<Workbench>) {
    let (Some(runtime), Some(places)) = (runtime_directory(), Places::of_user()) else {
        return;
    };
    let directory = runtime.path().join("ssh");
    let program = std::env::current_exe();
    match program.and_then(|program| askpass::Askpass::listen(&directory, program)) {
        Ok((askpass, questions)) => {
            let keeping = connections::Keeping {
                directory,
                remembered: places.registry.with_file_name("ssh-connected.json"),
                askpass,
            };
            workbench.set_ssh_connections(keeping, questions, window, cx);
        }
        Err(error) => eprintln!("orcxide: SSH connections: {error}"),
    }
}

/// Give the window what the configuration says.
fn apply(
    workbench: &mut Workbench,
    config: Config,
    log: Option<PathBuf>,
    window: &Window,
    cx: &mut Context<Workbench>,
) {
    workbench.set_general(&config);
    workbench.set_daemon_service(service::Service::of_user(), cx);
    workbench.set_terminal(config.font, config.terminal, cx);
    workbench.set_cleanup(config.cleanup, log, window, cx);
    workbench.set_agent_updates(&config.agents.cli_updates, cx);
    workbench.set_agents(config.agents);
    workbench.set_notifications(config.notifications);
    workbench.set_minimize_to_tray(config.window.minimize_to_tray_on_close);
    workbench.set_app_icon(&config.appearance, cx);
    workbench.note_chat_code_size(cx);
    workbench.set_external_editor(config.external_editor);
    workbench.set_open_in(config.open_in_applications.0);
    workbench.set_floating(config.floating);
    workbench.set_dashboard(config.dashboard, cx);
    workbench.set_workspaces(config.workspaces);
    look::set_interface(cx, &config.appearance);
    look::set_dots_loader(cx, config.appearance.new_agent_loader);
    workbench.set_formatters(config.formatters);
    workbench.set_autosave(config.autosave);
    workbench.set_editing(config.editor, window, cx);
    workbench.set_tabs(config.tabs);
    workbench.set_confirmations(config.confirmations);
    workbench.set_vim(config.vim, window, cx);
    workbench.set_side_by_side(config.side_by_side_diff, cx);
    workbench.set_drafts(config.drafts);
    workbench.set_source_ai(config.source_control_ai);
    workbench.set_source_control(config.source_control);
    workbench.set_issue_sources(config.issue_sources);
    workbench.set_quick_commands(config.quick_commands);
    let places = Places::of_user();
    if let Some(places) = &places {
        pictures::keep_chat_pictures_beside(&places.registry, cx);
    }
    workbench.set_review_notes(
        places.map(|places| ReviewNotes::beside(&places.registry)),
        cx,
    );
    workbench.set_bots_enabled(config.bots.enabled);
    workbench.set_usage(config.usage);
    workbench.set_usage_accounts(&config.usage_accounts);
    workbench.set_usage_history(config.usage_history);
    workbench.set_updates(config.updates, cx);
    workbench.set_voice(config.voice);
    workbench.set_artifact_service(config.artifacts.url);
    workbench.set_task_sources(config.tasks);
    workbench.set_integrations_file(integrations::file_of_user(), window, cx);
    workbench.set_education_file(education::file_of_user(), window, cx);
    let path = std::env::var_os("PATH").unwrap_or_default();
    workbench.set_usage_source(UsageSource::system(&path));
    workbench.set_usage_keys_file(usage_keys_file(), window, cx);
    workbench.set_accounts_home(launch::accounts_of_user());
    workbench.set_system_homes(account_sharing::SystemHomes::of_user(), cx);
    workbench.set_hosts(config.ssh_hosts, config.remotes);
    workbench.set_relay(relay::Relay::of_this_program());
    workbench.set_settings_files(Config::user_file().map(|user| SettingsFiles {
        user,
        managed: config::MANAGED.into(),
    }));
    if let (Some(home), Ok(program)) = (std::env::home_dir(), std::env::current_exe()) {
        workbench.set_command_link(home.join(".local/bin/orcxide"), program);
    }
    workbench.start_plugin_updates(cx);
}

fn window_options(bounds: WindowBounds) -> WindowOptions {
    WindowOptions {
        window_bounds: Some(bounds),
        window_min_size: Some(window_state::SMALLEST),
        app_id: Some("orcxide".to_owned()),
        titlebar: Some(TitlebarOptions {
            title: Some("orcxide".into()),
            ..TitlebarOptions::default()
        }),
        ..WindowOptions::default()
    }
}

#[cfg(test)]
mod tests {
    use super::inside_another;

    #[test]
    fn only_the_agent_of_the_terminal_or_one_typed_into_a_shell_reports() {
        assert!(!inside_another(None, "gemini"));
        assert!(!inside_another(Some(""), "gemini"));
        assert!(!inside_another(Some("gemini"), "gemini"));
        assert!(inside_another(Some("claude"), "gemini"));
    }
}
