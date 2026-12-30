use crate::workbench::bots::IntroCard;
use gpui_kit::{AppContext as _, TestAppContext};

use super::{in_the_home_of_scout, press};

#[gpui_kit::test]
fn how_bots_work_is_set_for_all_and_for_one_and_an_old_user_is_told_once(cx: &mut TestAppContext) {
    let (view, cx, root) = in_the_home_of_scout("bot-work", cx);
    cx.simulate_resize(gpui_kit::size(gpui_kit::px(1200.), gpui_kit::px(3000.)));
    let files = crate::workbench::SettingsFiles {
        user: root.join("config.toml"),
        managed: root.join("managed.toml"),
    };
    cx.update(|_, cx| {
        view.update(cx, |workbench, _| workbench.set_settings_files(Some(files)));
    });

    // The row of one bot, and its way back to the answer for all.
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| {
            workbench.open_bot_settings("scout", window, cx);
        });
    });
    let own = |cx: &mut gpui_kit::VisualTestContext| {
        cx.update(|_, cx| view.read(cx).bots.list[0].settings.work)
    };
    press("bot-use-workers", cx);
    assert_eq!(own(cx).use_workers, Some(false));
    press("bot-track-tasks", cx);
    assert_eq!(own(cx).track_tasks, Some(false));
    press("bot-use-workers-reset", cx);
    assert_eq!(own(cx).use_workers, None);

    // The rows for all bots.
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| {
            workbench.open_settings_at(crate::workbench::settings::Section::Bots, window, cx);
        });
    });
    press("setting-bots.use_workers", cx);
    press("setting-bots.track_tasks", cx);
    let written = std::fs::read_to_string(root.join("config.toml")).expect("written");
    assert!(written.contains("use_workers = false"), "{written}");
    assert!(written.contains("track_tasks = false"), "{written}");
    cx.update(|_, cx| {
        view.update(cx, |workbench, cx| {
            workbench.overlay = None;
            cx.notify();
        });
    });

    // Someone whose bot used an item before the choices were theirs is told on a card.
    let bots = cx.update(|_, cx| view.read(cx).bots.store.clone().expect("store"));
    cx.update(|_, cx| {
        view.update(cx, |workbench, cx| {
            let mut bots = workbench.bots.store.clone().expect("store");
            bots.set_work_choices(orcxide_core::WorkChoices::default());
            workbench.bots.store = Some(bots);
            let settings = orcxide_core::BotSettings {
                work: orcxide_core::OwnWork::default(),
                ..workbench.bots.list[0].settings.clone()
            };
            let folder = workbench.bots.list[0].folder.clone();
            let store = workbench.bots.store.clone().expect("store");
            store.change(&folder, "", settings).expect("changed");
            cx.notify();
        });
    });
    let _ = std::fs::remove_file(bots.work_intro_file());
    let change = orcxide_core::ItemChange {
        title: Some("Ship".to_owned()),
        ..orcxide_core::ItemChange::default()
    };
    bots.items().add("scout", change, None, 1).expect("added");
    cx.update(|_, cx| {
        view.update(cx, |workbench, cx| {
            workbench.read_bots();
            cx.notify();
        });
    });
    press("work-intro-dismiss", cx);
    assert!(cx.debug_bounds("work-intro").is_none());
    cx.update(|_, cx| view.update(cx, |workbench, _| workbench.read_bots()));
    let card = cx.read_entity(&view, |workbench, _| workbench.bots.intro_card);
    assert_eq!(card, IntroCard::None);
    let _ = std::fs::remove_dir_all(&root);
}
