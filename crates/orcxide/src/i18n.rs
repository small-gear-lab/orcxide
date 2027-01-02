//! The text of the window in the language of the configuration. The English text is the key; what has no translation
//! is shown as it is.

use crate::korean::particled;
use std::collections::HashMap;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU8, Ordering};

use serde::{Deserialize, Serialize};

macro_rules! languages {
    ($($variant:ident $code:literal $file:literal,)*) => {
        #[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
        pub enum Language {
            /// The language of the system, when there is a translation for it.
            #[default]
            #[serde(rename = "system")]
            System,
            #[serde(rename = "en")]
            English,
            $(#[serde(rename = $code)] $variant,)*
        }

        impl Language {
            /// Every choice, as the configuration writes it.
            pub const CODES: &[&str] = &["system", "en", $($code,)*];
            pub(crate) const ALL: &[Self] = &[Self::System, Self::English, $(Self::$variant,)*];

            pub fn code(self) -> &'static str {
                Self::ALL.iter().position(|&l| l == self).map_or("system", |at| Self::CODES[at])
            }

            /// The translations, by the English text. English has only the singulars of its counted texts.
            fn table(self) -> Option<&'static HashMap<String, String>> {
                match self {
                    Self::System => None,
                    Self::English => {
                        static TABLE: OnceLock<HashMap<String, String>> = OnceLock::new();
                        Some(TABLE.get_or_init(|| {
                            let kept = include_str!("../locales/en.json");
                            serde_json::from_str(kept).unwrap_or_default()
                        }))
                    }
                    $(Self::$variant => {
                        static TABLE: OnceLock<HashMap<String, String>> = OnceLock::new();
                        Some(TABLE.get_or_init(|| {
                            // A file that is not right is caught by the tests.
                            serde_json::from_str(include_str!($file)).unwrap_or_default()
                        }))
                    })*
                }
            }
        }
    };
}

languages! {
    German "de" "../locales/de.json",
    Spanish "es" "../locales/es.json",
    French "fr" "../locales/fr.json",
    Japanese "ja" "../locales/ja.json",
    Korean "ko" "../locales/ko.json",
    Portuguese "pt" "../locales/pt.json",
    Russian "ru" "../locales/ru.json",
    Turkish "tr" "../locales/tr.json",
    Chinese "zh" "../locales/zh.json",
    TraditionalChinese "zh-Hant" "../locales/zh-Hant.json",
}

// Texts are also made away from the thread that draws the window, so the language is one for the process. In a test
// each thread has its own, so that a test that chooses a language leaves the others alone.
#[cfg(not(test))]
static CHOSEN: AtomicU8 = AtomicU8::new(1);
#[cfg(test)]
thread_local! {
    static CHOSEN: AtomicU8 = const { AtomicU8::new(1) };
}

fn chosen() -> Language {
    #[cfg(not(test))]
    let at = CHOSEN.load(Ordering::Relaxed);
    #[cfg(test)]
    let at = CHOSEN.with(|chosen| chosen.load(Ordering::Relaxed));
    Language::ALL[usize::from(at)]
}

/// `value` with `digits` decimals, as `language` writes numbers.
fn written(language: Language, value: f64, digits: usize) -> String {
    // Between the thousands, and before the decimals.
    let (group, point) = match language {
        Language::German | Language::Spanish | Language::Portuguese | Language::Turkish => {
            (".", ",")
        }
        Language::French => ("\u{202f}", ","),
        Language::Russian => ("\u{a0}", ","),
        _ => (",", "."),
    };
    let plain = format!("{value:.digits$}");
    let (whole, part) = plain.split_once('.').unwrap_or((&plain, ""));
    let (sign, whole) = whole.split_at(usize::from(whole.starts_with('-')));
    let mut said = sign.to_owned();
    for (at, digit) in whole.chars().enumerate() {
        if at > 0 && (whole.len() - at).is_multiple_of(3) {
            said.push_str(group);
        }
        said.push(digit);
    }
    if !part.is_empty() {
        said.push_str(point);
        said.push_str(part);
    }
    said
}

/// `value` with `digits` decimals, as the language of the window writes numbers.
pub fn number(value: f64, digits: usize) -> String {
    written(chosen(), value, digits)
}

/// An amount of US dollars, placed as `Intl.NumberFormat` of the language places them.
fn dollars_in(language: Language, value: f64, digits: usize) -> String {
    let said = written(language, value, digits);
    match language {
        Language::German | Language::Spanish | Language::Russian => format!("{said}\u{a0}$"),
        Language::French => format!("{said}\u{a0}$US"),
        Language::Portuguese => format!("US$\u{a0}{said}"),
        Language::Chinese | Language::TraditionalChinese => format!("US${said}"),
        _ => format!("${said}"),
    }
}

/// [`dollars_in`] the language of the window.
pub fn dollars(value: f64, digits: usize) -> String {
    dollars_in(chosen(), value, digits)
}

/// The language that is chosen.
pub fn language() -> Language {
    chosen()
}

impl Language {
    /// Which form besides the usual one a count takes, by the rules of CLDR for whole numbers.
    const fn plural_form(self, count: u64) -> Option<&'static str> {
        let (ten, hundred) = (count % 10, count % 100);
        match self {
            Self::English | Self::German | Self::Spanish | Self::Turkish if count == 1 => {
                Some("one")
            }
            Self::French | Self::Portuguese if count <= 1 => Some("one"),
            Self::Russian if ten == 1 && hundred != 11 => Some("one"),
            Self::Russian if matches!(ten, 2..=4) && !matches!(hundred, 12..=14) => Some("few"),
            Self::Russian => Some("many"),
            _ => None,
        }
    }

    /// What the component library calls this language. It has English for what it does not have.
    const fn of_components(self) -> &'static str {
        match self {
            Self::Spanish => "es",
            Self::French => "fr",
            Self::Japanese => "ja",
            Self::Korean => "ko",
            Self::Portuguese => "pt-BR",
            Self::Russian => "ru",
            Self::Chinese => "zh-CN",
            Self::TraditionalChinese => "zh-TW",
            // Ours: see `vendor/rust-i18n-support`.
            Self::German => "de",
            Self::Turkish => "tr",
            Self::System | Self::English => "en",
        }
    }
}

/// The language of the system, as `LC_ALL`, `LC_MESSAGES` and `LANG` say it, in that order.
fn of_system(variable: impl Fn(&str) -> Option<String>) -> Language {
    let locale = ["LC_ALL", "LC_MESSAGES", "LANG"]
        .iter()
        .find_map(|name| variable(name).filter(|value| !value.is_empty()))
        .unwrap_or_default();
    let name = locale.split(['.', '@']).next().unwrap_or_default();
    let code = match name {
        "zh_TW" | "zh_HK" | "zh_MO" => "zh-Hant",
        other => other.split('_').next().unwrap_or_default(),
    };
    let found = Language::CODES.iter().position(|&known| known == code);
    found.map_or(Language::English, |at| Language::ALL[at])
}

pub fn set_language(language: Language) {
    let language = match language {
        // What a test sees does not depend on who runs it.
        Language::System if cfg!(test) => Language::English,
        Language::System => of_system(|name| std::env::var(name).ok()),
        chosen => chosen,
    };
    // The texts of the components, such as those of search and replace in a file. In tests they stay English: the
    // choice is one for the process.
    #[cfg(not(test))]
    gpui_kit::component::set_locale(language.of_components());
    let at = Language::ALL.iter().position(|&l| l == language);
    let at = u8::try_from(at.unwrap_or(1)).unwrap_or(1);
    #[cfg(not(test))]
    CHOSEN.store(at, Ordering::Relaxed);
    #[cfg(test)]
    CHOSEN.with(|chosen| chosen.store(at, Ordering::Relaxed));
}

/// The code of the chosen language, as `ja`.
pub fn language_code() -> &'static str {
    chosen().code()
}

/// `text` in the chosen language.
pub fn tr(text: &'static str) -> &'static str {
    let found = chosen().table().and_then(|table| table.get(text));
    found.map_or(text, String::as_str)
}

/// [`tr`] of a text that is not written in the code, as the words of a bot template are.
pub fn translated(text: &str) -> &str {
    let found = chosen().table().and_then(|table| table.get(text));
    found.map_or(text, String::as_str)
}

/// [`tr`] of `template`, with each `{}` replaced by the next of `parts`. A translation that has them in another order
/// numbers them: `{2}` is the second part.
pub fn trf(template: &'static str, parts: &[&str]) -> String {
    filled(
        plural(template, parts).unwrap_or_else(|| tr(template)),
        parts,
    )
}

/// The form of a counted text for the number that is put into it, where the language has one of its own: kept as
/// `text#one`, `#few` or `#many`, as the plural families of Orca. The first part that is a number is the count.
fn plural(template: &str, parts: &[&str]) -> Option<&'static str> {
    let count = parts.iter().find_map(|part| part.parse::<u64>().ok())?;
    let language = chosen();
    let form = language.plural_form(count)?;
    let found = language.table()?.get(&format!("{template}#{form}"));
    found.map(String::as_str)
}

fn filled(template: &str, parts: &[&str]) -> String {
    let korean = chosen() == Language::Korean;
    // A part, and what follows it with the particle that fits it.
    let put = |said: &mut String, part: &str, rest: &str| {
        said.push_str(part);
        if korean {
            said.push_str(&particled(part, rest));
        } else {
            said.push_str(rest);
        }
    };
    let mut pieces = template.split('{');
    let mut said = pieces.next().unwrap_or_default().to_owned();
    let mut next = 0;
    for piece in pieces {
        if let Some(rest) = piece.strip_prefix('}') {
            put(
                &mut said,
                parts.get(next).copied().unwrap_or_default(),
                rest,
            );
            next += 1;
            continue;
        }
        let numbered = piece.split_once('}').and_then(|(number, rest)| {
            let at = number.parse::<usize>().ok()?.checked_sub(1)?;
            Some((parts.get(at)?, rest))
        });
        if let Some((part, rest)) = numbered {
            put(&mut said, part, rest);
        } else {
            said.push('{');
            said.push_str(piece);
        }
    }
    said
}

#[cfg(test)]
mod tests {
    use super::*;

    fn japanese() -> &'static HashMap<String, String> {
        Language::Japanese.table().expect("a table")
    }

    #[test]
    fn a_korean_text_takes_the_particle_of_what_is_put_in() {
        set_language(Language::Korean);
        assert_eq!(filled("{}을(를) {}(으)로", &["집", "길"]), "집을 길로");
        set_language(Language::Japanese);
        assert_eq!(filled("{}을(를)", &["집"]), "집을(를)");
        set_language(Language::English);
    }

    #[test]
    fn a_counted_text_takes_the_form_of_its_number() {
        let said = |count: &str| trf("{} automations", &[count]);
        set_language(Language::English);
        assert_eq!(said("1"), "1 automation");
        assert_eq!(said("2"), "2 automations");
        set_language(Language::Russian);
        let forms: Vec<String> = ["1", "2", "5", "11", "21"].map(said).to_vec();
        assert_ne!(
            forms[0].trim_start_matches('1'),
            forms[2].trim_start_matches('5')
        );
        assert_eq!(forms[0][1..], forms[4][2..]);
        assert_eq!(forms[2][1..], forms[3][2..]);
        assert_eq!(Language::Russian.plural_form(12), Some("many"));
        assert_eq!(Language::French.plural_form(0), Some("one"));
        assert_eq!(Language::Japanese.plural_form(1), None);
        set_language(Language::English);
    }

    #[test]
    fn numbers_and_dollars_are_written_as_the_language_writes_them() {
        let said = |language| dollars_in(language, 1_234_567.5, 2);
        assert_eq!(said(Language::English), "$1,234,567.50");
        assert_eq!(said(Language::German), "1.234.567,50\u{a0}$");
        assert_eq!(
            said(Language::French),
            "1\u{202f}234\u{202f}567,50\u{a0}$US"
        );
        assert_eq!(written(Language::Japanese, 999.0, 0), "999");
        assert_eq!(written(Language::English, -123.0, 0), "-123");
        assert_eq!(written(Language::Turkish, 1000.0, 1), "1.000,0");
    }

    #[test]
    fn every_language_has_every_text() {
        // Which parts a text has: the `{}` in their order, and those that are numbered.
        let parts = |text: &str| {
            let mut found: Vec<usize> = (1..=text.matches("{}").count()).collect();
            found.extend((1..10).filter(|at| text.contains(&format!("{{{at}}}"))));
            found.sort_unstable();
            found
        };
        let wanted = japanese();
        assert!(wanted.len() > 200);
        for &language in Language::ALL {
            let Some(table) = language.table() else {
                continue;
            };
            let code = language.code();
            // A form of a counted text belongs to one that is translated, and takes the same parts.
            for (key, said) in table.iter().filter(|(key, _)| key.contains('#')) {
                let Some((text, "one" | "few" | "many")) = key.rsplit_once('#') else {
                    continue;
                };
                assert!(wanted.contains_key(text), "{code}: {key:?}");
                assert_eq!(parts(said), parts(text), "{code}: {key:?}");
            }
            if language == Language::English {
                continue;
            }
            for english in wanted.keys().filter(|key| *key != "_notice") {
                let said = table.get(english);
                let said = said.unwrap_or_else(|| panic!("{code} lacks {english:?}"));
                assert_eq!(parts(said), parts(english), "{code}: {english:?}");
            }
        }
    }

    /// Of two entries with one key the later one wins without a word.
    #[test]
    fn no_text_is_translated_twice() {
        let directory = concat!(env!("CARGO_MANIFEST_DIR"), "/locales");
        for file in std::fs::read_dir(directory).expect("locales").flatten() {
            let text = std::fs::read_to_string(file.path()).expect("read");
            let mut keys = std::collections::HashSet::new();
            for line in text.lines() {
                if let Some((key, _)) = line.trim().split_once("\": ") {
                    assert!(keys.insert(key), "{:?} has {key}\" twice", file.path());
                }
            }
        }
    }

    #[test]
    fn what_is_passed_to_tr_has_a_translation() {
        let mut directories = vec![std::path::PathBuf::from(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/src"
        ))];
        let mut asked = 0;
        while let Some(directory) = directories.pop() {
            for entry in std::fs::read_dir(directory).expect("sources").flatten() {
                let path = entry.path();
                if path.is_dir() {
                    directories.push(path);
                    continue;
                }
                if path.ends_with("i18n.rs") {
                    continue;
                }
                let source = std::fs::read_to_string(&path).expect("source");
                // `tr("…")` and `trf("…"`, also when the text is on the next line.
                for call in ["tr(", "trf("] {
                    for (at, _) in source.match_indices(call) {
                        let before = source[..at].chars().next_back();
                        if before.is_some_and(|c| c.is_alphanumeric() || c == '_') {
                            continue;
                        }
                        let Some(text) = source[at + call.len()..].trim_start().strip_prefix('"')
                        else {
                            continue;
                        };
                        // A quote in the text is written `\"`, which does not end it.
                        let quoted = text.replace("\\\"", "\u{0}");
                        let quoted = quoted.split('"').next().unwrap_or_default();
                        let text = quoted.replace('\u{0}', "\"");
                        let text = text.as_str();
                        assert!(
                            japanese().contains_key(text),
                            "{}: {text:?}",
                            path.display()
                        );
                        asked += 1;
                    }
                }
            }
        }
        assert!(asked > 60, "{asked}");
    }

    #[test]
    fn the_components_have_their_texts_in_german_and_turkish() {
        for (language, close) in [
            (Language::German, "Schließen"),
            (Language::Turkish, "Kapat"),
        ] {
            let code = language.of_components();
            let said = gpui_kit::component::_rust_i18n_try_translate(code, "Dock.Close");
            assert_eq!(said.as_deref(), Some(close), "{code}");
        }
    }

    #[test]
    fn the_spelling_menu_says_what_orca_says() {
        for (language, add) in [
            (Language::English, "Add to Dictionary"),
            (Language::Japanese, "辞書に追加"),
        ] {
            let code = language.of_components();
            let said = gpui_kit::component::_rust_i18n_try_translate(code, "Input.Learn Spelling");
            assert_eq!(said.as_deref(), Some(add), "{code}");
        }
    }

    #[test]
    fn what_the_core_says_has_a_translation() {
        let table = Language::Japanese.table().expect("Japanese");
        for &message in orcxide_core::words::MESSAGES {
            assert!(table.contains_key(message), "{message:?}");
        }
    }

    /// The literals of a source file that read as words for a person: two words of letters with a space.
    fn prose(source: &str) -> Vec<String> {
        // Up to the tests of the file: an item that only they use may stand anywhere before them.
        let gate = "#[cfg(test)]\n";
        let tests = source.match_indices(gate).find(|(at, _)| {
            let item = source[at + gate.len()..].lines().next().unwrap_or_default();
            item.contains("mod ") && item.ends_with('{')
        });
        let code = tests.map_or(source, |(at, _)| &source[..at]);
        let mut found = Vec::new();
        for line in code
            .lines()
            .filter(|line| !line.trim_start().starts_with("//"))
        {
            // What is said by a failed expectation or on standard error is for whoever reads a log.
            if ["expect(", "eprintln!(", "assert"]
                .iter()
                .any(|call| line.contains(call))
            {
                continue;
            }
            let mut characters = line.chars();
            while let Some(c) = characters.next() {
                if c != '"' {
                    continue;
                }
                let mut text = String::new();
                while let Some(c) = characters.next() {
                    match c {
                        '"' => break,
                        '\\' => text.extend(
                            characters
                                .next()
                                .map(|escaped| ['\\', escaped])
                                .into_iter()
                                .flatten(),
                        ),
                        _ => text.push(c),
                    }
                }
                let word =
                    |word: &str| word.len() > 1 && word.chars().all(|c| c.is_ascii_alphabetic());
                let words: Vec<&str> = text.split(' ').collect();
                if words.windows(2).any(|pair| word(pair[0]) && word(pair[1])) {
                    found.push(text);
                }
            }
        }
        found
    }

    /// The window shows what these files say; the command line and the daemon stay English.
    #[test]
    fn what_the_window_says_has_a_translation() {
        // The hooks of the agents say what goes wrong on standard error only, and and their titles match what agents write.
        // What the bridge of a tool says, it says to the agent.
        // The commands of `acp/specs.rs` are typed as they are.
        // What "Copy prompt" puts on the clipboard is for an agent, in Orca's English.
        // What a bot is to say to its owner is for the agent, which says it in their language.
        // The notes on items are told to an agent.
        // What a run waits on is printed by the command and typed to the Home Chat, in Orca's English.
        // What is sent to a chat app is in Orca's English.
        // What a skill of a server is told to the agent with, and why it was not loaded, are in Orca's English.
        const ELSEWHERE: [&str; 22] = [
            // The words it finds on the screen of an agent are the agent's; what it says of them is translated.
            "blocked_screen.rs",
            "mcp_skills.rs",
            "chat_apps",
            "waiting.rs",
            "bot_item_notes.rs",
            "work_intro.rs",
            "ticket_text.rs",
            "specs.rs",
            "avatar_generation.rs",
            "google",
            "http.rs",
            "mcp_bridge.rs",
            "bot_tool_agents.rs",
            "cli",
            "i18n.rs",
            "mcp.rs",
            "daemon.rs",
            "main.rs",
            "agent_hooks",
            // What it says goes to the standard error and to the hosts.
            "host_hooks",
            "hook_events.rs",
            "title_status.rs",
        ];
        let mut directories = vec![std::path::PathBuf::from(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/src"
        ))];
        let mut missing = Vec::new();
        while let Some(directory) = directories.pop() {
            for entry in std::fs::read_dir(directory).expect("sources").flatten() {
                let path = entry.path();
                let name = path
                    .file_name()
                    .and_then(|name| name.to_str())
                    .unwrap_or_default();
                if ELSEWHERE
                    .iter()
                    .any(|other| name == *other || name == format!("{other}.rs"))
                    || name == "tests.rs"
                {
                    continue;
                }
                if path.is_dir() {
                    directories.push(path);
                    continue;
                }
                for text in prose(&std::fs::read_to_string(&path).expect("source")) {
                    let known = japanese()
                        .keys()
                        .any(|english| english.replace('\n', "\\n").replace('"', "\\\"") == text);
                    let not_shown = NOT_SHOWN.iter().any(|start| text.starts_with(start))
                        || NOT_SHOWN_WHOLE.contains(&text.as_str());
                    if !known && !not_shown {
                        missing.push(format!("{name}: {text}"));
                    }
                }
            }
        }
        assert!(missing.is_empty(), "{}", missing.join("\n"));
    }

    /// As [`NOT_SHOWN`], for texts that would hide others if only their beginnings were compared.
    const NOT_SHOWN_WHOLE: &[&str] = &[
        // Why a picked chat of a bot takes no mail, as the agent is told it.
        "it is this chat",
        "it was closed",
        "it isn't one of this bot's chats",
        // Other words a block of the slash menu of a Markdown file is found by, which are typed.
        "display math",
        "latex block",
        "equation block",
        // What an agent says when it refuses, which is read.
        "does not exist",
        "not supported",
        "not available",
        "unknown model",
        "invalid model",
        "usage limit",
        "hit your limit",
        "limit reached",
        "not signed in",
        "please log in",
        "please sign in",
        "invalid api key",
        "Settings -> Git -> Source Control AI. ",
        // What npm prints when it refuses a release, which is read.
        "npm error ",
        "notarget No matching version found for ",
        " with a date before ",
        // What Claude Code says of its goal, which is read.
        "No goal set",
        "not yet evaluated",
        "Stop hook feedback:\\n[",
        // Names of products, themes and JSON schemas.
        "Gemini CLI",
        "GitHub Copilot",
        "Home Assistant Integration Manifest",
        // Files and folders of a browser's profile.
        "Secure Preferences",
        "System Profile",
        "Guest Profile",
        "Local Extension Settings",
        "Sync Extension Settings",
        "Web App Manifest",
        "Catppuccin Mocha",
        "Tokyo Night",
        "Rose Pine",
        "Gruvbox Dark",
        "One Dark",
        "Everforest Dark",
        "Night Owl",
        "Solarized Dark",
        "Catppuccin Latte",
        "Rose Pine Dawn",
        "Tokyo Night Light",
        "Gruvbox Light",
        "One Light",
        "Everforest Light",
        "Solarized Light",
        // What the process that shares an MCP server says to the agent that started it.
        "orcxide mcp shared DIRECTORY HOME NAME VARIABLES -- PROGRAM [ARGS...]",
        "the shared MCP server stopped",
        "no output",
        "no input",
        "The shared MCP server stopped.",
        "The shared MCP server did not start in time.",
        "The shared MCP server did not start.",
        "Invalid params",
        // Looked for in what `gh` and `glab` print.
        "not logged",
        "not authenticated",
        "auth login",
        "already exists",
        "already a pull request",
        "active pull request",
        "timed out",
        // Commands of a shell.
        "; exec sh",
        "{program} auth login",
        // What helpers of tests say and write, which are not in the module of tests of their file.
        "no sound or video",
        "diff of {}",
        "large diff of {} lines",
        // What Feishu and Lark call the two credentials, in every language.
        "App ID",
        "App Secret",
        // What goes wrong at Composio is said in Orca's English, and the names of what is kept in the keyring.
        "Composio no longer accepts the saved key",
        "Composio no longer has this",
        "this app needs a sign-in set up in Composio",
        "Composio answered {status}",
        "Composio gave no sign-in address",
        "orcxide Composio key",
        "orcxide Composio session",
        "this bot has no Composio session",
        "no Composio key is saved",
        "mend the roof",
        "the roof fell in",
    ];

    /// Texts of those files that no person reads in the window: commands, queries and what is sent to a program.
    const NOT_SHOWN: &[&str] = &[
        // What a service says, to be told apart, and the names of the entries of the keyring.
        "incorrect api key provided:",
        "orcxide: ",
        // What is wrong with an agent of the configuration file, as the other errors of that file.
        "agents.custom {:?}: ",
        "agents.acp ",
        // The titles of the issues that "Report a crash" opens: the issues of the repository are in English.
        "[crash] ",
        // The command in the hint of a field.
        "vibe login",
        // What a preset fills into the field of the name.
        "Claude Code (Work)",
        "Gentle Shell",
        // The description in the plugin that Claude Code reads.
        "orcxide agent status hooks",
        // What Claude Code says of its background tasks, and how a worker waits, which are only compared.
        "live updates for artifact ",
        "presence on artifact ",
        "orchestration check",
        // Orca's name, in English, for a task that Claude Code does not name.
        "background task",
        // What `gh auth status` prints, which is read for its accounts.
        "Logged in to ",
        // Typed to an agent whose reply was cut off, in Orca's English.
        "Your previous reply was cut off partway through.",
        // Typed to the agent of a workspace made from an issue of Linear, in Orca's English.
        "Linked Linear issue: ",
        // Typed into a terminal, and shown as the command that it is.
        "git fetch --unshallow origin",
        // How a warning of Codex begins that is not shown.
        "Automatic approval review denied (",
        // What Claude says of a failed request, looked for in it.
        "bad gateway",
        "gateway timeout",
        "service unavailable",
        "not logged in",
        "please run /login",
        // Written on an item that a usage limit holds, as data of the item, in Orca's English.
        // The fields that Linear is asked for.
        "identifier title url state ",
        // How the turn that a structured member of a group chat is given begins.
        "You are responding in the shared group ",
        // What Hermes says it did with words that steer it, looked for in its answer.
        "⏩ Steer queued for the active turn: ",
        // What the agent of a forked session is given, in Orca's English.
        "This is a fork of an existing ",
        // What Jira is asked for, and the languages that its server markup colors.
        "assignee = currentUser()",
        "reporter = currentUser()",
        "actionscript ada ",
        "Use the captured transcript ",
        "Original agent: ",
        "Captured terminal transcript:",
        "Acknowledge that you have ",
        "\\n\\n[Earlier terminal output ",
        // What the protocol of a structured chat tells the agent, and an error that cannot happen.
        "orcxide does not take this request",
        "The user asked you to keep planning. Revise the plan and call ExitPlanMode again.",
        "User denied this action.",
        "no pipes",
        // What `send` answers, looked for in the transcript of a chat.
        "Sent to ",
        // What a field of Jira for the story points is called.
        "story point",
        // Names of services, the same in every language.
        "OpenCode Go",
        "Mistral Vibe",
        // A heading of what an agent is told, and the fonts that are looked for.
        "### ",
        // Pieces of the scripts that a host runs.
        "; do printf '",
        " -mindepth 2 -maxdepth 2 ",
        "Noto Sans",
        "DejaVu Sans",
        "Liberation Sans",
        // Why the stream of a page ends, which nothing shows.
        "the page ended",
        "the page was left",
        "id name url description health priorityLabel targetDate status { name } ",
        "content progress scope startDate",
        "identifier title url state { name }",
        // JQL, which is sent to Jira.
        "sprint in openSprints()",
        "resolution IS NOT EMPTY",
        "status in ({})",
        "{} ORDER BY updated DESC",
        "key in ({})",
        // Parts of the script that lists the skills of a host.
        "; printf ",
        "; each codex ",
        "; each shared ",
        " ]; then each claude",
        // What "Share on X" posts, in English as Orca posts it.
        "My {said} {provider} usage",
        // What `ssh` says, which is looked for.
        "mux_client_request_stdio_fwd",
        "open confirm",
        "administratively prohibited",
        "open failed",
        "forwarding failed",
        "refused by peer",
        // Commands that update the agents' tools, shown to be run as they are, and why a release was not found, which
        // goes to the standard error.
        "brew upgrade ",
        "npm install -g ",
        "grok named no release",
        "codex update",
        "hermes update",
        "devin update",
        "mise upgrade ",
        "volta install ",
        "{url}: no version",
        "{repository}: unexpected tag",
        "{id}: not in the registry",
        "no Antigravity build for ",
        // What is sent to an agent of the messages that waited.
        "Queued {}",
        // What `gh` says, which is looked for.
        "feature not supported",
        "rate limit",
        // Commands for the shell of an SSH host.
        " ]; then echo +; head -c",
        "[ -f \\\"$1\\\" ] && exec cat",
        "exec bash -e -c",
        // What an agent is told over the Agent Client Protocol.
        "Method not found",
        // The notes on a video, as an agent is sent them.
        "pin at {}",
        "box from {} to {}",
        "Notes on {}:",
        // Lines of a patch of git that are looked for.
        "old mode ",
        "new mode ",
        // The command that the precheck of an automation shows as an example, as Orca does.
        "gh pr list --json",
        // The shell that says why an agent is started otherwise, and starts it.
        "printf '%s",
        // A column of a CSV file, a word of the settings' search and what the keyring files the key under.
        "login url",
        "touch id",
        "Orcxide browser passwords",
        // The command and the prompts that the settings of orchestration copy, for a shell and for an agent.
        "orcxide skills install",
        "Use /orcxide-cli.",
        "Use /orchestration",
        // What a page is told of a phone.
        "Google Chrome",
        "Mozilla/5.0",
        // The script that starts Claude on a host, and what it says there: a terminal shows it, as Orca's, in English.
        "if [ \\\"$(id -u)\\\" = 0 ]",
        "[orcxide] Claude won't use Full access",
        // Why a `where=` of the command line is refused.
        "where= takes",
        "{path:?} isn't a path.",
        // A command of Codex, shown as it is typed, and what its stand-in in the tests writes down.
        "codex features enable daemon_auto_start",
        "features disable daemon_auto_start",
        // Why the screen is held on, as the reason of `systemd-inhibit` beside it.
        "Agents are working",
        // Words that find an action of the list to jump with, and why a manifest is not read.
        "open pull request pr checks",
        "browser right split",
        "new markdown file new mark",
        "split chat ",
        "reload file reload",
        "add quick command new",
        "restart orcxide restart",
        "onboarding welcome setup",
        "git graph commit history",
        "{} {} new file",
        // What else is wrong with a server of a plugin.toml, said as the errors of TOML are.
        "the name of a server is letters",
        "args and env are only for a command",
        "use an HTTP or HTTPS URL without embedded credentials",
        "enter one executable",
        "enter valid arguments and variables",
        "give either url or command",
        "two servers have this name",
        "mcp_servers",
        "{}: must look like",
        // What an agent is asked when its turn was cut off.
        "orcxide restarted, so your previous reply",
        // Names of fonts.
        "fira code",
        "fira mono",
        "jetbrains mono",
        "cascadia code",
        "cascadia mono",
        "victor mono",
        "operator mono",
        "dank mono",
        "commit mono",
        "geist mono",
        "maple mono",
        "departure mono",
        // What is wrong with an icon theme, said on standard error.
        "outside of the plugin",
        "not a file, or too large",
        "{path}: schemaVersion",
        "{path}: more than",
        "{picture}: not",
        "Continue where you left off.",
        // Sent to an agent or a program.
        "Continue where you left off. ",
        // What the foot of the screen of Claude Code says, which is looked for.
        "bypass permissions on",
        "accept edits on",
        "plan mode on",
        "auto mode on",
        // The names of the entries of the keyring.
        "orcxide Linear API key",
        "orcxide Jira API token",
        "orcxide Bitbucket token",
        "orcxide bot tool sign-in",
        "orcxide bot channel",
        // The lines of a patch, which is read again.
        "new file mode ",
        "deleted file mode ",
        "rename from ",
        "Explain the changes introduced by commit ",
        // Said by `gh` and in a log, and the line that stands in a cut log, as in Orca.
        "no pull requests found",
        // Why a folder was not trusted for Claude Code, said on standard error only.
        "`projects` is not an object",
        "{}: held by another",
        "exit code",
        "… earlier errors …",
        "Read {} and answer in the group chat",
        "answer in the group chat",
        "query {{",
        "query {",
        "query(",
        "mutation(",
        "required scopes",
        "missing required scope",
        "could not resolve to a",
        "gh auth refresh",
        "fragment FieldConfig",
        "field {{",
        "issueType {",
        "About this element",
        "Not attached to an active page",
        "(x, y) =>",
        "Attached browser context",
        "## Design Feedback",
        "current page",
        "Full DOM path:",
        "(() => {",
        "document.querySelector",
        "(() => {{ const e",
        "{method}:",
        "[Request interrupted",
        "Please address these notes",
        "Read {} and address",
        "What stands against",
        "this pull request",
        "\\n(Comments of people",
        "Write a git commit message",
        "Write a pull request title",
        "query($id",
        "query { teams",
        "mutation($input",
        "git -C {}",
        // The lines of a shell that put the relay on a host and run a terminal in it.
        "exec sh -c ",
        "entries=$(command ls",
        r#"d=; if [ -n "$1" ]"#,
        r#"[ ! -L "$1" ]"#,
        "{to} {}; ",
        "not planned",
        "; code=$?",
        " hook exited",
        "--why=",
        "404 Not Found",
        // Names of fonts.
        "Noto Sans CJK",
        "Symbols Nerd Font",
        "Noto Color Emoji",
        // The queries of the databases of the other browsers, and the names of their entries in the keyring.
        "SELECT ",
        "CREATE TABLE ",
        "PRAGMA ",
        "CASE WHEN ",
        "Chrome Safe Storage",
        "Chrome Keys",
        "Chromium Safe Storage",
        "Chromium Keys",
        "Brave Safe Storage",
        "Brave Keys",
        "Microsoft Edge",
        "Vivaldi Safe Storage",
        "Local State",
        "Login Data",
        // Names of speech models and of their licences.
        "Parakeet ",
        "Whisper ",
        "NVIDIA Open Model License",
        "FunASR Model License",
        // What orcxide types into the chat of a bot, and the commands it runs there, which are told apart by.
        "orcxide: you were just created",
        "[orcxide: your owner just handed you the workspace ",
        "[orcxide: This is your wait \\\"",
        "[orcxide: this retries run ",
        "Result of \\\"",
        ") is waiting on a ",
        ") has had no output for ",
        "Your previous Home Chat (",
        "Side chat ",
        "Runs were handed over",
        "handed its custody",
        "bot item add",
        "bot item set",
        "bot post",
        "bot reply",
        "bot github reply",
        "slack post",
        "slack attach",
        "linear comment",
        "linear create",
        "gmail send",
        "orchestration send",
        "automations create",
        "automations edit",
        "pr comment",
        "pr review",
        "pr create",
        "issue comment",
        "issue create",
        // What the commands of a new bot print or are called, which its first screen counts by.
        "No repos found.",
        "No Linear issues found.",
        "No worktrees found.",
        "no mcp servers",
        "gh search prs",
        "gh pr list",
    ];

    #[test]
    fn the_components_are_told_the_language_by_their_names() {
        assert_eq!(Language::Japanese.of_components(), "ja");
        assert_eq!(Language::TraditionalChinese.of_components(), "zh-TW");
        assert_eq!(Language::German.of_components(), "de");
    }

    #[test]
    fn the_language_of_the_system_is_taken_from_the_locale() {
        let of = |pairs: &'static [(&str, &str)]| {
            of_system(|name| {
                let found = pairs.iter().find(|(key, _)| *key == name);
                found.map(|(_, value)| (*value).to_owned())
            })
        };
        assert_eq!(of(&[("LANG", "ja_JP.UTF-8")]), Language::Japanese);
        assert_eq!(
            of(&[("LANG", "ja_JP.UTF-8"), ("LC_MESSAGES", "C.UTF-8")]),
            Language::English
        );
        assert_eq!(
            of(&[
                ("LANG", "en_US.UTF-8"),
                ("LC_ALL", ""),
                ("LC_MESSAGES", "ja")
            ]),
            Language::Japanese
        );
        assert_eq!(of(&[]), Language::English);
        assert_eq!(of(&[("LANG", "zh_TW.UTF-8")]), Language::TraditionalChinese);
        assert_eq!(of(&[("LANG", "zh_CN.UTF-8")]), Language::Chinese);
        assert_eq!(of(&[("LANG", "pt_BR")]), Language::Portuguese);
        assert_eq!(of(&[("LANG", "it_IT")]), Language::English);
    }

    #[test]
    fn a_template_keeps_the_order_of_its_parts() {
        set_language(Language::Japanese);
        assert_eq!(trf("Install {}: {}", &["X", "y"]), "X をインストール: y");
        assert_eq!(tr("no translation"), "no translation");
        set_language(Language::English);
        assert_eq!(trf("Status: {}", &["done"]), "Status: done");
        assert_eq!(filled("{2} of {1}; {x} {", &["a", "b"]), "b of a; {x} {");
    }
}
