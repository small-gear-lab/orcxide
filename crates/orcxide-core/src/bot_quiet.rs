// The quiet marker of a bot and what counts as a reply of nothing but that marker follow Orca
// (https://github.com/stablyai/orca), commit 482c3f7633df:
//   src/shared/bot-quiet-result.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! A bot that has nothing to say: its whole final reply is one marker, and nothing is posted or notified of it.

/// A bot's whole final reply can be this marker to stay silent.
pub const BOT_QUIET_MARKER: &str = "NO_REPLY";

/// The longest token that a model glued onto the marker, as in `NO_REPLYgm`.
const GLUED: usize = 16;

/// Whether the reply is nothing but the marker, with the Markdown that models dress it in. A stack of marker-only
/// lines is quiet too; words between or after them are not.
#[must_use]
pub fn is_quiet_bot_reply(reply: &str) -> bool {
    let mut lines = reply.lines().map(str::trim).filter(|line| !line.is_empty());
    let mut marked = false;
    let all = lines.all(|line| {
        marked = true;
        is_marker(line)
    });
    marked && all
}

fn is_marker(line: &str) -> bool {
    let dressing = ['`', '*', '_'];
    let bare = line.trim_start_matches(dressing);
    let Some(tail) = bare.strip_prefix(BOT_QUIET_MARKER) else {
        return false;
    };
    // One token: a following word makes it prose.
    if tail.contains(char::is_whitespace) {
        return false;
    }
    // A leading `_` makes it an identifier, as `NO_REPLY_TOKEN`.
    tail.chars()
        .all(|c| dressing.contains(&c) || ".!".contains(c))
        || (!tail.starts_with('_') && tail.chars().count() <= GLUED)
}

#[cfg(test)]
mod tests {
    use super::is_quiet_bot_reply;

    #[test]
    fn a_reply_of_only_the_marker_is_quiet() {
        for reply in [
            "NO_REPLY",
            "  NO_REPLY\n",
            "**NO_REPLY**",
            "`NO_REPLY`.",
            "NO_REPLYgm",
            "NO_REPLY志",
            "NO_REPLYgm\n\nNO_REPLY",
        ] {
            assert!(is_quiet_bot_reply(reply), "{reply:?}");
        }
    }

    #[test]
    fn words_beside_the_marker_are_said() {
        for reply in [
            "",
            "   ",
            "Done.",
            "NO_REPLY is the marker",
            "NO_REPLY_TOKEN",
            "Nothing to do: NO_REPLY",
            "NO_REPLY\nbut the build failed",
            "NO_REPLYaaaaaaaaaaaaaaaaa",
        ] {
            assert!(!is_quiet_bot_reply(reply), "{reply:?}");
        }
    }
}
