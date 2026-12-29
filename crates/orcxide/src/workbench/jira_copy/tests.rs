//! The prompt that a row of Jira makes from a template.

use gpui_kit::TestAppContext;

use super::{press, type_into, workbench};
use crate::github::trackers::tests::answering;
use crate::github::trackers::{Ticket, Tracker};
use crate::workbench::write::Field;

#[gpui_kit::test]
fn a_prompt_is_made_from_a_template_and_copied(cx: &mut TestAppContext) {
    const ISSUE: &str = r#"{"fields":{"summary":"Fix it"},"accountId":"me"}"#;
    let (view, cx) = workbench(cx);
    cx.dispatch_action(crate::workbench::ShowTasks);
    cx.run_until_parked();
    let (url, served) = answering(&[ISSUE, ISSUE, ISSUE, ISSUE, ISSUE, ISSUE]);
    view.update_in(cx, |this, window, cx| {
        this.review.variables = vec![
            ("ORCXIDE_JIRA_URL".to_owned(), url.clone()),
            ("ORCXIDE_JIRA_EMAIL".to_owned(), "a@b.example".to_owned()),
            ("ORCXIDE_JIRA_API_TOKEN".to_owned(), "t".to_owned()),
        ];
        let ticket = Ticket {
            linear: crate::github::trackers::LinearFields::default(),
            tracker: Tracker::Jira,
            key: "AB-1".to_owned(),
            title: "Fix it".to_owned(),
            state: "To Do".to_owned(),
            url: format!("{url}/browse/AB-1"),
            category: String::new(),
            status: String::new(),
            cells: crate::github::trackers::Cells::default(),
        };
        this.prompt_from_template(&ticket, window, cx);
    });
    cx.run_until_parked();
    served.join().expect("served");
    type_into(&view, Field::JiraTemplateOther, "Keep it small", cx);
    press("prompt-copy", cx);
    let copied = cx
        .read_from_clipboard()
        .expect("copied")
        .text()
        .expect("text");
    assert!(
        copied.starts_with("Implement the following Jira issue.")
            && copied.contains("Complete Jira issue AB-1: Fix it")
            && copied.ends_with("Keep it small"),
        "{copied}"
    );
    view.read_with(cx, |this, _| assert!(this.review.prompt_form.is_none()));
}
