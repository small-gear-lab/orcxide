//! The form of a new issue of Jira: the title that is generated from the description.

use std::time::Duration;

use gpui_kit::{AppContext as _, Entity, TestAppContext, VisualTestContext};

use super::{press, type_into, workbench};
use crate::github::trackers::Tracker;
use crate::github::trackers::tests::answering;
use crate::workbench::Workbench;
use crate::workbench::write::Field;

const PROJECTS: &str = r#"{"values":[{"key":"AB","name":"Web"}]}"#;
const KINDS: &str = r#"{"issueTypes":[{"id":"1","name":"Bug"}]}"#;
const FIELDS: &str = r#"{"fields":[]}"#;
const ME: &str = r#"{"accountId":"a1","displayName":"Me"}"#;

/// A form of Jira whose agent is `script`.
fn form<'a>(
    script: &str,
    cx: &'a mut TestAppContext,
) -> (Entity<Workbench>, &'a mut VisualTestContext) {
    let (view, cx) = workbench(cx);
    cx.dispatch_action(crate::workbench::ShowTasks);
    cx.run_until_parked();
    let (url, served) = answering(&[PROJECTS, KINDS, FIELDS, ME]);
    let command = ["sh", "-c", script].map(str::to_owned).to_vec();
    view.update_in(cx, |this, window, cx| {
        this.ai.drafts.command = command;
        this.review.variables = vec![
            ("ORCXIDE_JIRA_URL".to_owned(), url),
            ("ORCXIDE_JIRA_EMAIL".to_owned(), "a@b.example".to_owned()),
            ("ORCXIDE_JIRA_API_TOKEN".to_owned(), "t".to_owned()),
        ];
        this.new_ticket(Tracker::Jira, window, cx);
    });
    cx.run_until_parked();
    served.join().expect("served");
    type_into(&view, Field::NewTicketBody("jira"), "The button is off", cx);
    cx.run_until_parked();
    (view, cx)
}

fn title(view: &Entity<Workbench>, cx: &VisualTestContext) -> String {
    cx.read_entity(view, |this, cx| {
        this.written(&Field::NewTicketTitle("jira"), cx)
    })
}

#[gpui_kit::test]
fn a_title_is_generated_from_the_description(cx: &mut TestAppContext) {
    let (view, cx) = form(r#"grep -q 'The button is off' && echo '"Center it"'"#, cx);
    view.update_in(cx, |this, window, cx| this.generate_title(window, cx));
    cx.run_until_parked();
    assert_eq!(title(&view, cx), "Center it");
}

#[gpui_kit::test]
fn a_stopped_title_kills_the_agent_and_changes_nothing(cx: &mut TestAppContext) {
    let (view, cx) = form("exec sleep 60", cx);
    let began = std::time::Instant::now();
    view.update_in(cx, |this, window, cx| {
        this.generate_title(window, cx);
        this.stop_title(cx);
    });
    cx.run_until_parked();
    assert!(began.elapsed() < Duration::from_secs(30));
    assert_eq!(title(&view, cx), "");
}

#[gpui_kit::test]
fn a_person_of_a_required_field_is_searched_for_in_the_project(cx: &mut TestAppContext) {
    const FIELDS: &str = r#"{"fields":[{"key":"assignee"},{"key":"c1","name":"Reviewer",
        "required":true,"schema":{"type":"user"}}]}"#;
    const PEOPLE: &str = r#"[{"accountId":"a2","displayName":"Bo"}]"#;
    let (view, cx) = workbench(cx);
    cx.dispatch_action(crate::workbench::ShowTasks);
    cx.run_until_parked();
    let (url, served) = answering(&[PROJECTS, KINDS, FIELDS, ME, PEOPLE]);
    view.update_in(cx, |this, window, cx| {
        this.review.variables = vec![
            ("ORCXIDE_JIRA_URL".to_owned(), url),
            ("ORCXIDE_JIRA_EMAIL".to_owned(), "a@b.example".to_owned()),
            ("ORCXIDE_JIRA_API_TOKEN".to_owned(), "t".to_owned()),
        ];
        this.new_ticket(Tracker::Jira, window, cx);
    });
    cx.run_until_parked();
    press("new-ticket-person-c1", cx);
    cx.executor().advance_clock(Duration::from_millis(300));
    cx.run_until_parked();
    let asked = served.join().expect("served");
    assert!(
        asked[4].contains("/user/assignable/search?project=AB&query= "),
        "{}",
        asked[4]
    );
    press("found-0", cx);
    cx.run_until_parked();
    cx.read_entity(&view, |this, _| {
        assert!(this.review.finder.is_none());
    });
}
