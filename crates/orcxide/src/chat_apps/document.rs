// When an answer goes as a file, and what is said with it, follow Orca (https://github.com/stablyai/orca), commit
// 219953a35e:
//   src/main/telegram/telegram-format.ts
//   src/main/lark/lark-cards.ts
//   src/main/lark/lark-answer-delivery.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! An answer too long for the messages of an app goes as the file `reply.md`, with its start beside it.

use super::{App, pieces};

/// The name of that file.
pub const NAME: &str = "reply.md";
/// Telegram takes an answer of more bytes, or of more messages, as a file.
const TELEGRAM_BYTES: usize = 12 * 1024;
const TELEGRAM_MESSAGES: usize = 3;
/// The same for Feishu/Lark, where Orca's card would not hold it.
const LARK_BYTES: usize = 24 * 1024;
/// The most characters of the start that is said beside the file.
const SUMMARY: usize = 600;

/// What is said beside the file, when `text` goes to `app` as one; `most` is the characters of one message.
pub fn summary(app: App, text: &str, most: usize) -> Option<String> {
    let long = match app {
        App::Telegram => {
            text.len() > TELEGRAM_BYTES || pieces(text, most).len() > TELEGRAM_MESSAGES
        }
        App::Lark => text.len() > LARK_BYTES,
    };
    if !long {
        return None;
    }
    let start = start(text, SUMMARY);
    Some(match app {
        App::Telegram => start,
        // A file of Feishu/Lark has no words under it.
        App::Lark => format!("{start}\n\n(Full response attached as {NAME}.)"),
    })
}

/// The first `most` characters of `text`, without its blocks of code and the signs of Markdown.
fn start(text: &str, most: usize) -> String {
    let mut plain = String::new();
    let mut code = false;
    for line in text.lines() {
        if line.trim_start().starts_with("```") {
            code = !code;
            if code {
                plain.push_str("[code block]\n");
            }
            continue;
        }
        if code {
            continue;
        }
        let line = line
            .trim_start_matches('#')
            .replace("**", "")
            .replace('`', "");
        plain.push_str(line.trim_start_matches(' '));
        plain.push('\n');
        if plain.len() > most * 4 {
            break;
        }
    }
    let plain = plain.trim();
    match plain.char_indices().nth(most.saturating_sub(1)) {
        Some((at, _)) if plain.chars().count() > most => {
            format!("{}\u{2026}", plain[..at].trim_end())
        }
        _ => plain.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_long_answer_is_a_file_and_its_start_is_said_without_code() {
        assert_eq!(summary(App::Telegram, "short", 4096), None);
        let long = format!(
            "## Done\n```sh\nls\n```\n**All** `good`.\n{}",
            "word ".repeat(3000)
        );
        let said = summary(App::Telegram, &long, 4096).expect("a file");
        assert!(said.starts_with("Done\n[code block]\nAll good."), "{said}");
        assert!(said.ends_with('\u{2026}') && said.chars().count() <= SUMMARY);
        // Feishu/Lark holds more in a message.
        assert_eq!(summary(App::Lark, &long, 4000), None);
        let longer = long.repeat(2);
        let said = summary(App::Lark, &longer, 4000).expect("a file");
        assert!(said.ends_with("(Full response attached as reply.md.)"));
        // Three messages are the most for Telegram.
        assert!(summary(App::Telegram, &"a ".repeat(40), 10).is_some());
    }
}
