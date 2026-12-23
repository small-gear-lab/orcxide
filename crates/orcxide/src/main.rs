//! orcxide: for now a window of terminals in tabs and splits. `orcxide PROGRAM ARGS...` runs that program in the first
//! one instead of the shell.

mod config;
mod layout;
mod terminal_view;
mod workbench;

use gpui_kit::*;
use orcxide_terminal::SpawnOptions;

use crate::config::Config;
use crate::workbench::Workbench;

fn main() {
    let mut arguments = std::env::args().skip(1);
    let options = SpawnOptions {
        command: arguments
            .next()
            .map(|program| (program, arguments.collect())),
        working_directory: std::env::current_dir().ok(),
    };

    let config = Config::load().unwrap_or_else(|error| {
        eprintln!("orcxide: {error}; using the default settings");
        Config::default()
    });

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
                cx.new(|cx| Workbench::new(options, config.font, window, cx))
            })
            .detach_and_log_err(cx);
        });
}
