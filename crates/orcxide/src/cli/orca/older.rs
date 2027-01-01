//! What the forms that orcxide had before ask before they delete or write over something: the same as the newer
//! forms of those commands.

use std::collections::BTreeMap;
use std::path::Path;

use orcxide_core::Details;

use super::{Call, browser, terminal, worktree};
use crate::backend::Client;
use crate::browser::Session;

fn call(here: &Path, force: bool) -> Call<'_> {
    let flags = force.then(|| ("force".to_owned(), None));
    Call {
        here,
        flags: flags.into_iter().collect::<BTreeMap<_, _>>(),
    }
}

/// For `worktree remove DIRECTORY`. Gives the files that go with the worktree.
pub fn remove_worktree(here: &Path, force: bool, path: &Path) -> Result<Vec<String>, String> {
    let folder = crate::cli::repositories().ok().and_then(|repositories| {
        let projects = repositories.list().into_iter();
        projects
            .into_iter()
            .find_map(|mut p| p.task_folders.remove(path))
    });
    worktree::keep_worktree(&call(here, force), path, folder.as_ref()).map_err(super::Failure::told)
}

/// For `worktree set` without `--worktree`. Gives what is written over.
pub fn set_details(
    here: &Path,
    force: bool,
    before: &Details,
    after: &Details,
) -> Result<Vec<String>, String> {
    let replaced = worktree::replaced(before, after);
    if !replaced.is_empty() {
        super::confirmed(&call(here, force), &replaced.join(", ")).map_err(super::Failure::told)?;
    }
    Ok(replaced)
}

/// For `terminal close ID`. Gives what the terminal showed last.
pub fn close_terminal(
    client: &Client,
    here: &Path,
    force: bool,
    id: u64,
) -> Result<String, String> {
    terminal::close_session(client, &call(here, force), id)
        .map(|reply| reply.text)
        .map_err(super::Failure::told)
}

/// The lines that a terminal retains.
pub fn terminal_lines(client: &Client, id: u64) -> Result<Vec<String>, String> {
    terminal::lines(client, id, false).map_err(super::Failure::told)
}

/// What the screen of a terminal shows.
pub fn terminal_screen(client: &Client, id: u64) -> Result<Vec<String>, String> {
    terminal::lines(client, id, true).map_err(super::Failure::told)
}

/// For `browser fill N TEXT`.
pub fn fill(
    here: &Path,
    force: bool,
    session: &mut Session,
    number: u32,
    new: &str,
) -> Result<(), String> {
    browser::keep_numbered(&call(here, force), session, number, new).map_err(super::Failure::told)
}

/// For `browser open URL`, which leaves the page that is shown.
pub fn leave_page(here: &Path, force: bool, session: &mut Session) -> Result<(), String> {
    browser::leaving(&call(here, force), session).map_err(super::Failure::told)
}

/// For `browser stop`.
pub fn stop_browser(here: &Path, force: bool, session: &mut Session) -> Result<(), String> {
    browser::keep_browser(&call(here, force), session).map_err(super::Failure::told)
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;
    use crate::browser::tests::stand_in;

    #[test]
    fn the_older_browser_forms_lose_nothing_without_force() {
        let here = Path::new("/");
        let held = |value| json!({ "result": { "value": value } });
        let tabs = json!({ "targetInfos": [
            { "type": "page", "targetId": "a", "title": "Form", "url": "file:///form" },
        ] });
        let (profile, browser) = stand_in(
            "older",
            vec![
                held(json!(["draft", false])),
                held(json!(["draft", false])),
                held(json!(["comment"])),
                held(json!([])),
                tabs.clone(),
                tabs,
            ],
        );
        let mut session = Session::connect(&profile).expect("connect");

        let refused = fill(here, false, &mut session, 3, "new").expect_err("kept");
        assert!(refused.contains("the text \"draft\" in @e3"), "{refused}");
        assert!(fill(here, true, &mut session, 3, "new").is_ok());
        let refused = leave_page(here, false, &mut session).expect_err("kept");
        assert!(refused.contains("comment"), "{refused}");
        assert!(
            leave_page(here, false, &mut session).is_ok(),
            "nothing typed"
        );
        let refused = stop_browser(here, false, &mut session).expect_err("kept");
        assert!(refused.contains("\"Form\" at file:///form"), "{refused}");
        assert!(stop_browser(here, true, &mut session).is_ok());

        assert_eq!(browser.join().expect("the stand-in").len(), 6);
        let _ = std::fs::remove_dir_all(&profile);
    }
}
