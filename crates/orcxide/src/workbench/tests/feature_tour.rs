use gpui_kit::{AppContext as _, TestAppContext};

use super::{press, workbench};
use crate::workbench::Overlay;
use crate::workbench::feature_tour::Page;

#[gpui_kit::test]
fn the_tour_goes_page_by_page_and_remembers_what_was_seen(cx: &mut TestAppContext) {
    let (view, cx) = workbench(cx);
    let root = std::env::temp_dir().join(format!("orcxide-tour-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).expect("directory");
    let kept = root.join("education.json");
    cx.simulate_resize(gpui_kit::size(gpui_kit::px(1200.), gpui_kit::px(800.)));
    cx.update(|window, cx| {
        view.update(cx, |workbench, cx| {
            workbench.set_education_file(Some(kept.clone()), window, cx);
            workbench.show_feature_tour(window, cx);
        });
    });
    let shown = |cx: &mut gpui_kit::VisualTestContext| {
        cx.read_entity(&view, |workbench, _| {
            (
                workbench.overlay == Some(Overlay::FeatureTour),
                workbench.guide.tour_page,
            )
        })
    };
    assert_eq!(shown(cx), (true, Page::Workspaces));
    assert!(cx.debug_bounds("feature-tour").is_some());

    // "Continue" goes on, a row of the rail jumps, and the keys move as in Orca.
    press("feature-tour-continue", cx);
    assert_eq!(shown(cx), (true, Page::Tasks));
    press("tour-flow-workbench", cx);
    assert_eq!(shown(cx), (true, Page::Terminal));
    press("tour-page-browser", cx);
    assert_eq!(shown(cx), (true, Page::Browser));
    cx.simulate_keystrokes("down");
    assert_eq!(shown(cx), (true, Page::Notes));
    cx.simulate_keystrokes("secondary-enter");
    assert_eq!(shown(cx), (true, Page::PrView));

    let seen = crate::education::load(&kept).feature_tour;
    for page in [
        "workspaces",
        "tasks",
        "terminal",
        "browser",
        "notes",
        "pr-view",
    ] {
        assert!(seen.contains(page), "{page}: {seen:?}");
    }
    assert!(!seen.contains("editor"), "{seen:?}");
    cx.read_entity(&view, |workbench, _| {
        assert!(workbench.page_done(Page::Notes));
        assert!(!workbench.page_done(Page::Editor));
        // Seen, but nothing is connected.
        assert!(!workbench.page_done(Page::Tasks));
    });

    // The last page ends the tour.
    press("tour-page-ship", cx);
    press("feature-tour-continue", cx);
    assert!(!shown(cx).0);
    let _ = std::fs::remove_dir_all(&root);
}
