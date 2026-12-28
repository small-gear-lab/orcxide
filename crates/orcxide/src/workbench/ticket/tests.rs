//! The page of an issue of Linear or Jira: what is changed there, and what is asked first.

use gpui_kit::{AppContext as _, Entity, TestAppContext, VisualTestContext};

use super::{click_selector, press, type_into, workbench};
use crate::github::trackers::Tracker;
use crate::github::trackers::tests::answering;
use crate::workbench::Workbench;
use crate::workbench::write::Field;

const ISSUE: &str = r#"{"data":{"viewer":{"assignedIssues":{"nodes":[]}},"issue":{"id":"u-1",
    "identifier":"EN-1","title":"Add it","url":"https://linear.app/x/issue/EN-1","priority":2,
    "description":"first words","estimate":3,"branchName":"demo/en-1-add-it",
    "state":{"name":"Todo","type":"unstarted"},"team":{"id":"t1","key":"EN","name":"Eng"},
    "children":{"nodes":[{"identifier":"EN-2","title":"Part","url":"https://l/EN-2","state":{"name":"Todo"}}]}}}}"#;

fn shown<'a>(
    bodies: &'static [&'static str],
    cx: &'a mut TestAppContext,
) -> (
    Entity<Workbench>,
    &'a mut VisualTestContext,
    std::thread::JoinHandle<Vec<String>>,
) {
    let (view, cx) = workbench(cx);
    cx.dispatch_action(crate::workbench::ShowTasks);
    cx.run_until_parked();
    let (url, served) = answering(bodies);
    view.update_in(cx, |this, window, cx| {
        this.review.variables = vec![
            ("ORCXIDE_LINEAR_API_KEY".to_owned(), "k".to_owned()),
            ("ORCXIDE_LINEAR_API_URL".to_owned(), url),
        ];
        this.open_ticket(Tracker::Linear, "EN-1".to_owned(), window, cx);
    });
    cx.run_until_parked();
    (view, cx, served)
}

fn copied(cx: &VisualTestContext) -> String {
    let item = cx.read_from_clipboard().expect("copied");
    item.text().expect("text")
}

fn asks(view: &Entity<Workbench>, cx: &VisualTestContext) -> Option<String> {
    view.read_with(cx, |this, _| {
        this.confirmation.as_ref().map(|asked| asked.title.clone())
    })
}

#[gpui_kit::test]
fn the_prompt_and_the_branch_of_an_issue_of_linear_are_copied(cx: &mut TestAppContext) {
    let (_view, cx, served) = shown(&[ISSUE], cx);
    served.join().expect("served");
    press("ticket-copy-branch", cx);
    assert_eq!(copied(cx), "demo/en-1-add-it");
    press("ticket-copy-prompt", cx);
    let prompt = copied(cx);
    assert!(
        prompt.starts_with("Linked linear context follows"),
        "{prompt}"
    );
    assert!(
        prompt.contains("Estimate: 3") && prompt.contains("- EN-2 Part"),
        "{prompt}"
    );
}

#[gpui_kit::test]
fn a_description_that_changed_in_linear_is_asked_about_before_it_is_written_over(
    cx: &mut TestAppContext,
) {
    const THEIRS: &str = r#"{"data":{"issue":{"description":"their words"}}}"#;
    let (view, cx, served) = shown(&[ISSUE, THEIRS], cx);
    press("description-edit", cx);
    let field = Field::TicketDescription("EN-1".to_owned());
    type_into(&view, field.clone(), "my words", cx);
    press("description-save", cx);
    cx.run_until_parked();
    assert_eq!(
        asks(&view, cx).as_deref(),
        Some("Write over the description of EN-1?")
    );
    // Cancel is chosen at the start: nothing is written, and the typing stays.
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    assert_eq!(asks(&view, cx), None);
    let typed = cx.read_entity(&view, |this, cx| this.written(&field, cx));
    assert_eq!(typed, "my words");
    assert_eq!(served.join().expect("served").len(), 2);
}

#[gpui_kit::test]
fn a_description_is_not_emptied_without_a_question(cx: &mut TestAppContext) {
    let (view, cx, served) = shown(&[ISSUE], cx);
    press("description-edit", cx);
    type_into(&view, Field::TicketDescription("EN-1".to_owned()), "", cx);
    press("description-save", cx);
    cx.run_until_parked();
    assert_eq!(
        asks(&view, cx).as_deref(),
        Some("Remove the description of EN-1?")
    );
    click_selector("cancel", cx);
    cx.run_until_parked();
    // Nothing but the reading was asked of Linear.
    assert_eq!(served.join().expect("served").len(), 1);
}

#[gpui_kit::test]
fn a_person_of_jira_is_searched_for_and_assigned(cx: &mut TestAppContext) {
    const FOUND: &str =
        r#"{"fields":{"summary":"Fix","labels":["a"]},"accountId":"me","displayName":"Me"}"#;
    const PEOPLE: &str = r#"[{"accountId":"a2","displayName":"Bo"}]"#;
    let (view, cx) = workbench(cx);
    let (url, served) = answering(&[
        FOUND, FOUND, FOUND, FOUND, FOUND, FOUND, PEOPLE, "", FOUND, FOUND, FOUND, FOUND, FOUND,
        FOUND,
    ]);
    view.update_in(cx, |this, window, cx| {
        this.review.variables = vec![
            ("ORCXIDE_JIRA_URL".to_owned(), url),
            ("ORCXIDE_JIRA_EMAIL".to_owned(), "a@b.example".to_owned()),
            ("ORCXIDE_JIRA_API_TOKEN".to_owned(), "t".to_owned()),
        ];
        this.open_ticket(Tracker::Jira, "AB-1".to_owned(), window, cx);
        this.overlay = Some(crate::workbench::Overlay::Tasks);
    });
    cx.run_until_parked();
    press("ticket-assignee", cx);
    cx.executor()
        .advance_clock(std::time::Duration::from_millis(300));
    cx.run_until_parked();
    press("found-0", cx);
    cx.run_until_parked();
    let asked = served.join().expect("served");
    assert!(
        asked[6].contains("/user/assignable/search?issueKey=AB-1&query= "),
        "{}",
        asked[6]
    );
    assert!(asked[7].ends_with(r#"{"accountId":"a2"}"#), "{}", asked[7]);
}

#[gpui_kit::test]
fn a_sub_issue_is_typed_as_soon_as_it_is_asked_for(cx: &mut TestAppContext) {
    const MADE: &str = r#"{"data":{"issueCreate":{"success":true,"issue":{"identifier":"EN-3"}}}}"#;
    let (_view, cx, served) = shown(&[ISSUE, MADE], cx);
    press("sub-issue-add", cx);
    cx.simulate_input("Cover it");
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    let asked = served.join().expect("served");
    assert!(asked[1].contains(r#""title":"Cover it""#), "{}", asked[1]);
}
