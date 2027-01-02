//! What a person reads of what this crate says. The window puts it in its language; elsewhere, as on the command
//! line, it stays English.

use std::sync::OnceLock;

/// The messages of this crate that a person reads, with `{}` where a part is put in.
pub const MESSAGES: &[&str] = &[
    "Antigravity account snapshots could not be saved.",
    "Antigravity account switching on Linux needs secret-tool. Install libsecret-tools (or your distribution’s equivalent) and try again.",
    "Antigravity account was not found.",
    "Antigravity credentials could not be decoded.",
    "Antigravity credentials exceed the keyring limit.",
    "Antigravity has a keyring fallback marker, so which store it will use cannot be told.",
    "Sign in with agy, then save the current account.",
    "Switch agy to another account before removing the one it is signed in to.",
    "The Antigravity Linux keyring could not be accessed.",
    "The native Antigravity credential changed during selection; refresh before retrying.",
    "This Antigravity account uses unified sign-in, which AGY_UNIFIED_LOGIN turns off for agy here.",
    "A folder has a name of at most 55 characters.",
    "A group has a name of at most 64 characters.",
    "A group has at most 32 bots.",
    "A group needs at least two bots.",
    "A local branch named {} already exists. Switch to that branch instead.",
    "A message has at most 20000 characters.",
    "Another git action is still running in this checkout. Try again when it finishes.",
    "Cannot delete the project root workspace. Remove the folder project instead.",
    "Checked out in {}. Open that workspace or switch its branch in a terminal, then try again.",
    "Commit or discard 1 changed file ({}) before switching branches.",
    "Commit or discard {} changed files before switching branches.",
    "Commit, stash or clean the changes inside submodule {} before switching branches.",
    "Expected a full reference URL (https://…).",
    "Finish or abort the {} in progress before switching branches.",
    "Grok auth file is invalid",
    "HEAD names no commit",
    "Invalid Codex session ID.",
    "Invalid OpenCode session ID.",
    "Invalid branch name",
    "Keep what it waits on to one line, up to {} characters.",
    "MEMORY.md changed during the last tidy-up, so nothing changed.",
    "Make a first commit on this branch before switching branches.",
    "No branch changes to summarize.",
    "No staged changes to summarize.",
    "Not signed in to Kimi Code",
    "Notebook is missing a cells array",
    "Notebook root must be a JSON object",
    "Reference URLs must use HTTP or HTTPS and must not contain credentials.",
    "Reference numbers must be positive safe integers.",
    "Refusing to add unrecognized folder to .gitignore: {}",
    "Say what it waits on.",
    "Switched to {}, but git reported: {}",
    "Switched to {}. A git hook in this repository failed afterwards and said: {}. The switch itself worked.",
    "Switched to {}. A git hook or git step in this repository failed afterwards. The switch itself worked.",
    "That suggestion is no longer listed.",
    "The last tidy-up added too many new lines at once, so nothing changed.",
    "The last tidy-up didn't reply with a new MEMORY.md.",
    "The last tidy-up filed a line MEMORY.md doesn't have; new facts go in MEMORY.md, so nothing changed.",
    "The last tidy-up left MEMORY.md too long.",
    "The last tidy-up named a topic file orcxide can't write, so nothing changed.",
    "The last tidy-up took out too many lines at once, so nothing changed.",
    "The last tidy-up's MEMORY.md was too long and no shorter, so nothing changed.",
    "The reference URL does not match its provider.",
    "This branch is no longer available. Refresh the branch list and choose another branch.",
    "This branch name is invalid. Choose a different name.",
    "This checkout is on a detached commit. Switch branches from a terminal so commits made here are not lost.",
    "This name is already in use.",
    "This remote is no longer configured. Fetch from a configured remote, then try again.",
    "This thread is no longer in the group.",
    "Timed out.",
    "Unable to read Grok auth file",
    "Unable to read Kimi credentials",
    "Unsupported reference URL. Use a PR, MR or issue URL with an identifiable provider route.",
    "a file has a name",
    "a folder does not go into itself",
    "a link leads out of the workspace",
    "an item has a title",
    "aws failed",
    "check out a branch first",
    "choose a remote base branch to rebase from",
    "commit or stash changes first",
    "git does not know who you are: set user.name and user.email with `git config --global`",
    "git made no worktree",
    "git printed something that is not UTF-8",
    "it has changed since you were asked: look again",
    "it is no longer paused",
    "item {} is closed",
    "item {} is not of this bot",
    "item {} is of another bot",
    "item {} is of that bot already",
    "memory/{}.md is not a file",
    "no branch is checked out",
    "no directory",
    "no name is free",
    "no value is saved in the keyring",
    "no value is set",
    "not a regular expression: {}",
    "nothing is paused",
    "only a file is duplicated",
    "op read failed",
    "orca.yaml is too large",
    "orcxide couldn't read this checkout's changes, so it didn't switch branches. {}",
    "orcxide couldn't read this repository's remotes. Check its remote settings in a terminal, then try again.",
    "orcxide couldn't switch branches. Check this repository in a terminal, then try again.",
    "publish the branch first",
    "say something",
    "snooze until a time to come, within a year",
    "stage something first",
    "symbolic links cannot be imported",
    "the archive script is not accepted",
    "the branch prefix {} contains characters git rejects",
    "the clone was stopped",
    "the creation was cancelled",
    "the name for the copy is taken",
    "the name has no letter or digit",
    "the name is not one of text",
    "the name leads out of the workspace",
    "the path is not UTF-8",
    "the primary checkout cannot be removed",
    "the reference of {} is not valid",
    "the repository has no checkout",
    "the secret has no key {}",
    "the secret is not JSON",
    "the submodule {} is not checked out",
    "the workspace was deleted, but its commits could not be kept on a branch; recover them with: {}",
    "the {} script failed: {}",
    "there is no SKILL.md in this directory",
    "there is no commit named {}",
    "there is no commit since {}",
    "there is no commit to amend",
    "there is no group {}",
    "there is no item {}",
    "there is no name",
    "there is no such offer",
    "there is no such worktree",
    "there is nothing new in {}",
    "this directory has no name",
    "this session has no directory of its own",
    "unsupported file type",
    "what is in .git belongs to git",
    "write a commit message",
    "{} already exists",
    "{} cannot be nested under itself or under one of its children",
    "{} did not run after it was created.",
    "{} exists already",
    "{} exists and is not an empty directory",
    "{} has changed since this list was read",
    "{} holds up to {} images and {} other files",
    "{} is at most {} characters",
    "{} is in the way: move it first",
    "{} is not a URL of a repository",
    "{} is not a branch",
    "{} is not a branch name",
    "{} is not a directory",
    "{} is not a directory of the repository",
    "{} is not a folder name",
    "{} is not a start",
    "{} is not an absolute path",
    "{} is not in a submodule",
    "{} is not listed",
    "{} is there already",
    "{} is too large",
    "{} is too large to read.",
    "{}: no answer in time",
    "{}: not a file of at most 50 MB",
];

/// Fills a text of the window with the parts for its `{}`.
type Words = fn(&'static str, &[&str]) -> String;

static WORDS: OnceLock<Words> = OnceLock::new();

/// Say the messages of this crate with `words`, from now on.
pub fn set(words: Words) {
    let _ = WORDS.set(words);
}

/// `template`, with each `{}` replaced by the next of `parts`.
pub(crate) fn said(template: &'static str, parts: &[&str]) -> String {
    debug_assert!(MESSAGES.contains(&template), "not listed: {template}");
    if let Some(words) = WORDS.get() {
        return words(template, parts);
    }
    let mut pieces = template.split("{}");
    let mut said = pieces.next().unwrap_or_default().to_owned();
    let mut parts = parts.iter();
    for piece in pieces {
        said.push_str(parts.next().copied().unwrap_or_default());
        said.push_str(piece);
    }
    said
}

/// Say in the words of the window a message that another process made, such as the daemon, which says it in English.
#[must_use]
pub fn again(message: &str) -> String {
    let Some(words) = WORDS.get() else {
        return message.to_owned();
    };
    match read(message) {
        Some((template, parts)) => words(template, &parts),
        None => message.to_owned(),
    }
}

/// Which of the messages this is, and what was put into it. The one with the most words of its own.
fn read(message: &str) -> Option<(&'static str, Vec<&str>)> {
    let own = |template: &str| template.len() - 2 * template.matches("{}").count();
    MESSAGES
        .iter()
        .filter_map(|&template| Some((template, parts_of(template, message)?)))
        .max_by_key(|(template, _)| own(template))
}

fn parts_of<'a>(template: &str, message: &'a str) -> Option<Vec<&'a str>> {
    let mut pieces = template.split("{}");
    let mut rest = message.strip_prefix(pieces.next()?)?;
    let mut pieces = pieces.peekable();
    let mut parts = Vec::new();
    while let Some(piece) = pieces.next() {
        let end = if pieces.peek().is_none() {
            rest.strip_suffix(piece)?.len()
        } else {
            rest.find(piece)?
        };
        parts.push(&rest[..end]);
        rest = &rest[end + piece.len()..];
    }
    let whole = if parts.is_empty() {
        rest.is_empty()
    } else {
        parts
            .iter()
            .all(|part| !part.is_empty() && !part.contains('\n'))
    };
    whole.then_some(parts)
}

#[cfg(test)]
mod tests {
    use super::read;

    #[test]
    fn a_message_is_read_back_into_its_text_and_parts() {
        assert_eq!(
            read("/a/b exists already"),
            Some(("{} exists already", vec!["/a/b"]))
        );
        assert_eq!(
            read("the name has no letter or digit"),
            Some(("the name has no letter or digit", vec![]))
        );
        assert_eq!(
            read("the setup script failed: no make"),
            Some(("the {} script failed: {}", vec!["setup", "no make"]))
        );
        assert_eq!(read("git: fatal: something"), None);
    }
}
