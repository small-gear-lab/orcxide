use std::cell::RefCell;

use super::*;

fn found(key: &str) -> Ticket {
    Ticket {
        linear: crate::github::trackers::LinearFields::default(),
        tracker: Tracker::Jira,
        key: key.to_owned(),
        title: "t".to_owned(),
        url: format!("https://j.example/browse/{key}"),
        state: "To Do".to_owned(),
        category: "new".to_owned(),
        status: "1".to_owned(),
        cells: crate::github::trackers::Cells::default(),
    }
}

#[test]
fn the_views_are_asked_with_their_statuses_and_the_sprint() {
    let statuses = vec!["In \"Review\"".to_owned()];
    assert_eq!(
        preset_jql(Preset::Assigned, &statuses, true, false),
        "assignee = currentUser() AND statusCategory != Done AND status in (\"In \\\"Review\\\"\") AND \
         sprint in openSprints() ORDER BY updated DESC"
    );
    assert_eq!(
        preset_jql(Preset::All, &[], false, true),
        "resolution = Unresolved ORDER BY updated DESC"
    );
}

#[test]
fn a_project_and_the_sprint_go_before_the_ordering() {
    let jql = "text ~ \"order by\" OR a = 1 ORDER BY rank";
    assert_eq!(
        with_current_sprint(jql),
        "(text ~ \"order by\" OR a = 1) AND sprint in openSprints() ORDER BY rank"
    );
    assert_eq!(
        restricted_to(jql, "10"),
        "project = \"10\" AND (text ~ \"order by\" OR a = 1) ORDER BY rank"
    );
    assert_eq!(
        restricted_to("order by rank", "10"),
        "project = \"10\" order by rank"
    );
}

#[test]
fn text_is_told_from_jql() {
    for jql in [
        "project = A",
        "status was Done",
        "key in (A-1)",
        "due is empty",
        "order by created",
    ] {
        assert!(may_be_jql(jql), "{jql}");
    }
    for text in ["login is slow", "sign-in fails", "put input (raw)", "utf-8"] {
        assert!(!may_be_jql(text), "{text}");
    }
    assert_eq!(text_jql("Sign-In (now)"), "text ~ \"sign in now*\"");
    assert_eq!(text_jql("c#"), "text ~ \"c#\"");
    assert_eq!(text_jql("()"), "");
}

#[test]
fn a_number_is_looked_up_as_a_key_of_each_project_and_as_text() {
    let asked = RefCell::new(Vec::new());
    let search = |jql: &str| {
        asked.borrow_mut().push(jql.to_owned());
        if jql.contains("B-7\")") {
            Err("curl: (22) The requested URL returned error: 400: An issue with key 'B-7' does not exist".to_owned())
        } else if jql.starts_with("key") {
            Ok(vec![found("A-7")])
        } else {
            Ok(vec![found("A-7"), found("C-1")])
        }
    };
    let projects = ["A".to_owned(), "B".to_owned()];
    let keys: Vec<String> = by_input("7", &projects, &search)
        .expect("found")
        .tickets
        .into_iter()
        .map(|ticket| ticket.key)
        .collect();
    assert_eq!(keys, ["A-7", "C-1"]);
    assert_eq!(
        *asked.borrow(),
        [
            "key in (\"A-7\", \"B-7\")",
            "key = \"A-7\"",
            "text ~ \"7*\""
        ]
    );
}

#[test]
fn jql_that_is_refused_shows_what_has_the_words_and_why() {
    let search = |jql: &str| {
        if jql.starts_with("text") {
            Ok(vec![found("A-1")])
        } else {
            Err(
                "curl: (22) The requested URL returned error: 400: Field 'x' does not exist"
                    .to_owned(),
            )
        }
    };
    let answer = by_input("x = 1", &[], &search).expect("found");
    assert_eq!(answer.tickets.len(), 1);
    assert_eq!(
        answer.rejection,
        Some(Rejection {
            reason: "Field 'x' does not exist".to_owned(),
            likely_typo: true
        })
    );
    // Any other failure is said as it is.
    let down = |_: &str| Err("curl: (7) no connection".to_owned());
    assert!(by_input("x = 1", &[], &down).is_err());
}

#[test]
fn a_saved_filter_has_a_name_of_its_own() {
    let filter = |id: &str, name: &str| Saved {
        id: id.to_owned(),
        name: name.to_owned(),
        jql: "a = 1".to_owned(),
    };
    let mut saved = Vec::new();
    save(&mut saved, filter("1", "Mine")).expect("saved");
    assert!(save(&mut saved, filter("2", " mine ")).is_err());
    assert!(save(&mut saved, filter("2", "  ")).is_err());
    save(&mut saved, filter("1", "Ours")).expect("renamed");
    assert_eq!(saved.len(), 1);
    assert_eq!(saved[0].name, "Ours");
}

#[test]
fn the_lanes_are_the_columns_of_the_board_and_the_statuses_that_none_holds() {
    let mut done = found("A-2");
    (done.status, done.state, done.category) =
        ("9".to_owned(), "Done".to_owned(), "done".to_owned());
    let tickets = [found("A-1"), done];
    let columns = [
        Column {
            name: "Backlog".to_owned(),
            statuses: vec!["1".to_owned()],
        },
        Column {
            name: "Doing".to_owned(),
            statuses: vec!["3".to_owned()],
        },
    ];
    let lanes = sections(&tickets, &columns);
    let names: Vec<(&str, usize)> = lanes
        .iter()
        .map(|lane| (lane.name.as_str(), lane.tickets.len()))
        .collect();
    assert_eq!(names, [("Backlog", 1), ("Doing", 0), ("Done", 1)]);
    let plain: Vec<String> = sections(&tickets, &[])
        .into_iter()
        .map(|lane| lane.name)
        .collect();
    assert_eq!(plain, ["To Do", "Done"]);

    let to = |id: &str, name: &str| Transition {
        id: id.to_owned(),
        name: name.to_owned(),
        to: (id.to_owned(), name.to_owned()),
        required: Vec::new(),
        unsupported: Vec::new(),
    };
    let offered = vec![to("3", "Start"), to("9", "Finish")];
    assert_eq!(into_section(offered.clone(), &lanes[1]), [to("3", "Start")]);
    assert_eq!(into_section(offered, &lanes[2]), [to("9", "Finish")]);
}
