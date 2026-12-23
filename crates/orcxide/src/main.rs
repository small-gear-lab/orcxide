//! orcxide: for now a window of terminals in tabs and splits. `orcxide PROGRAM ARGS...` runs that program in the first
//! one instead of the shell.

mod backend;
mod config;
mod daemon;
mod layout;
mod saved;
mod status;
mod terminal_view;
mod workbench;

use orcxide_core::Places;
use std::io::{IsTerminal as _, Read as _};
use std::process::ExitCode;

use gpui_kit::*;
use orcxide_terminal::SpawnOptions;

use crate::backend::Backend;
use crate::config::Config;
use crate::workbench::Workbench;

fn main() -> ExitCode {
    let mut arguments = std::env::args().skip(1).peekable();
    if arguments.peek().is_some_and(|first| first == "daemon") {
        arguments.next();
        return daemon::command(arguments.next().as_deref());
    }
    // What the hooks of agents run; outside of an agent of orcxide it does nothing.
    if arguments.next_if(|first| first == "hook").is_some() {
        let words: Vec<String> = arguments.collect();
        let written = std::env::var_os(status::FILE_VARIABLE).map_or(Ok(()), |file| {
            // An agent tells its hooks more on their input; at the end of an agent there is none.
            if !std::io::stdin().is_terminal() {
                let mut input = String::new();
                if std::io::stdin()
                    .take(1 << 20)
                    .read_to_string(&mut input)
                    .is_ok()
                {
                    status::report_session(file.as_ref(), &input)?;
                }
            }
            status::report(file.as_ref(), &words)
        });
        return match written {
            Ok(()) => ExitCode::SUCCESS,
            Err(error) => {
                eprintln!("orcxide: {error}");
                ExitCode::FAILURE
            }
        };
    }
    arguments.next_if(|first| first == "--");
    let options = SpawnOptions {
        command: arguments
            .next()
            .map(|program| (program, arguments.collect())),
        working_directory: None,
    };

    let config = Config::load().unwrap_or_else(|error| {
        eprintln!("orcxide: {error}; using the default settings");
        Config::default()
    });

    let backend = Backend::daemon_or_local();

    gpui_kit::application()
        .with_assets(gpui_kit::assets::Assets)
        .run(move |cx| {
            gpui_kit::init(cx);
            terminal_view::bind_keys(cx);
            workbench::bind_keys(cx);
            cx.on_window_closed(|cx, _| {
                if cx.windows().is_empty() {
                    cx.quit();
                }
            })
            .detach();
            let window_options = WindowOptions {
                app_id: Some("orcxide".to_owned()),
                titlebar: Some(TitlebarOptions {
                    title: Some("orcxide".into()),
                    ..TitlebarOptions::default()
                }),
                ..WindowOptions::default()
            };
            gpui_kit::open_window(window_options, cx, move |window, cx| {
                let log =
                    Places::of_user().map(|places| places.registry.with_file_name("cleanup.log"));
                cx.new(|cx| {
                    let mut workbench = Workbench::new(options, backend, config.font, window, cx);
                    workbench.set_cleanup(config.cleanup, log, window, cx);
                    workbench.set_agents(config.agents);
                    workbench.set_notifications(config.notifications);
                    workbench
                })
            })
            .detach_and_log_err(cx);
        });
    ExitCode::SUCCESS
}
