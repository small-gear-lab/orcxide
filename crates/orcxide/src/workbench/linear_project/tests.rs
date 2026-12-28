//! The form of a new project of Linear.

use gpui_kit::{Entity, TestAppContext, VisualTestContext};

use super::workbench;
use crate::github::trackers::tests::answering;
use crate::workbench::Workbench;
use crate::workbench::write::Field;

fn write(view: &Entity<Workbench>, name: &'static str, text: &str, cx: &mut VisualTestContext) {
    let text = text.to_owned();
    cx.update(|window, cx| {
        let field = view.update(cx, |this, cx| {
            this.line_field(Field::NewProject(name), window, cx)
        });
        field.update(cx, |input, cx| input.set_value(text, window, cx));
    });
}

#[gpui_kit::test]
fn a_project_of_linear_is_created_for_the_team_and_opened(cx: &mut TestAppContext) {
    const TEAMS: &str = r#"{"data":{"teams":{"nodes":[{"id":"t1","key":"EN","name":"Eng"}]}}}"#;
    const TEAM: &str = r#"{"data":{"team":{}}}"#;
    const MADE: &str = r#"{"data":{"projectCreate":{"success":true,
        "project":{"id":"p9","name":"Parser","url":"https://linear.app/p/p9"}}}}"#;
    let (view, cx) = workbench(cx);
    cx.dispatch_action(crate::workbench::ShowTasks);
    cx.run_until_parked();
    let (url, served) = answering(&[TEAMS, TEAM, MADE]);
    view.update_in(cx, |this, window, cx| {
        this.review.variables = vec![
            ("ORCXIDE_LINEAR_API_KEY".to_owned(), "k".to_owned()),
            ("ORCXIDE_LINEAR_API_URL".to_owned(), url),
        ];
        this.new_linear_project(window, cx);
    });
    cx.run_until_parked();
    write(&view, "name", " Parser ", cx);
    write(&view, "start", "soon", cx);
    view.update_in(cx, |this, window, cx| {
        this.create_linear_project(window, cx);
    });
    cx.run_until_parked();
    // A day that is none is not sent.
    view.read_with(cx, |this, _| assert!(this.review.linear_form.is_some()));
    write(&view, "start", "2027-01-05", cx);
    view.update_in(cx, |this, window, cx| {
        this.create_linear_project(window, cx);
    });
    cx.run_until_parked();
    let asked = served.join().expect("served");
    assert!(
        asked[2].ends_with(
            r#""variables":{"input":{"name":"Parser","teamIds":["t1"],"priority":0,"startDate":"2027-01-05"}}}"#
        ),
        "{}",
        asked[2]
    );
    view.read_with(cx, |this, _| {
        assert!(this.review.linear_form.is_none());
        assert_eq!(this.review.linear.open.len(), 1);
    });
}
