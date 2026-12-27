//! The spelling of what is written in the box of a chat, with the Hunspell dictionaries of the system.
//!
//! Orca has this from Chromium. Without a dictionary for the language of the user, nothing is underlined.

use std::collections::HashSet;
use std::io::Write as _;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::{LazyLock, Mutex, PoisonError};

use gpui_kit::component::input::SpellChecker;
use gpui_kit::{App, SharedString};
use spellbook::Dictionary;

/// Where the distributions put Hunspell dictionaries.
const DICTIONARIES: [&str; 3] = [
    "/usr/share/hunspell",
    "/usr/share/myspell",
    "/usr/share/myspell/dicts",
];
/// How many guesses the menu offers.
const GUESSES: usize = 5;

/// The names of the dictionaries to try for a locale such as `de_DE.UTF-8`; English after it.
fn names(locale: &str) -> Vec<String> {
    let name = locale.split(['.', '@']).next().unwrap_or_default();
    let language = name.split('_').next().unwrap_or_default();
    let mut names = Vec::new();
    if language.len() >= 2 {
        names.push(name.to_owned());
        names.push(language.to_owned());
    }
    names.push("en_US".to_owned());
    names
}

fn load(directories: &[&str], locale: &str) -> Option<Dictionary> {
    names(locale).iter().find_map(|name| {
        directories.iter().find_map(|directory| {
            let file = |ending| Path::new(directory).join(format!("{name}.{ending}"));
            let aff = std::fs::read_to_string(file("aff")).ok()?;
            let dic = std::fs::read_to_string(file("dic")).ok()?;
            Dictionary::new(&aff, &dic).ok()
        })
    })
}

/// The words the user accepted, one on a line.
fn learned_file() -> Option<PathBuf> {
    if cfg!(test) {
        return None;
    }
    Some(crate::config::Config::user_file()?.with_file_name("dictionary.txt"))
}

static DICTIONARY: LazyLock<Option<Dictionary>> = LazyLock::new(|| {
    let locale = ["LC_ALL", "LC_MESSAGES", "LANG"]
        .iter()
        .find_map(|name| std::env::var(name).ok().filter(|value| !value.is_empty()))
        .unwrap_or_default();
    load(&DICTIONARIES, &locale)
});

static LEARNED: LazyLock<Mutex<HashSet<String>>> = LazyLock::new(|| {
    let kept = learned_file().and_then(|file| std::fs::read_to_string(file).ok());
    Mutex::new(
        kept.unwrap_or_default()
            .lines()
            .map(str::to_owned)
            .collect(),
    )
});

/// The words of a text that are prose: not a path, an address, a command, a name of code or a language that is written
/// without spaces.
fn words(text: &str) -> Vec<(usize, &str)> {
    let mut words = Vec::new();
    let mut code = false;
    let mut at = 0;
    for token in text.split_inclusive(char::is_whitespace) {
        let start = at;
        at += token.len();
        let ticks = token.matches('`').count();
        let in_code = code || ticks > 0;
        code ^= ticks % 2 == 1;
        let token = token.trim_end();
        let marked = token.starts_with(['/', '@', '#', '$', '-', '~'])
            || token.contains(['/', '\\', '_', '=', '<', '>'])
            || token
                .trim_end_matches(['.', ',', ';', ':', '!', '?', ')'])
                .contains(['.', ':', '@']);
        if in_code || marked {
            continue;
        }
        let parts = token.char_indices().collect::<Vec<_>>();
        let letter = |c: char| c.is_alphabetic() && u32::from(c) < 0x2e80;
        let mut from = None;
        for (i, &(offset, c)) in parts.iter().enumerate() {
            // An apostrophe between letters is a part of the word.
            let joins = matches!(c, '\'' | '’')
                && from.is_some()
                && parts.get(i + 1).is_some_and(|&(_, next)| letter(next));
            if letter(c) || c.is_numeric() || joins {
                from.get_or_insert(offset);
            } else if let Some(begin) = from.take() {
                words.push((start + begin, &token[begin..offset]));
            }
        }
        if let Some(begin) = from {
            words.push((start + begin, &token[begin..]));
        }
    }
    words.retain(|(_, word)| {
        let mut rest = word.chars().skip(1);
        word.chars().count() > 1
            && !word.chars().any(char::is_numeric)
            // `HTTP`, `camelCase`.
            && !rest.any(char::is_uppercase)
    });
    words
}

fn misspelled(dictionary: &Dictionary, learned: &HashSet<String>, text: &str) -> Vec<Range<usize>> {
    words(text)
        .into_iter()
        .filter(|(_, word)| {
            let plain = word.replace('’', "'");
            !learned.contains(&plain) && !dictionary.check(&plain)
        })
        .map(|(at, word)| at..at + word.len())
        .collect()
}

/// What checks the box of a chat.
#[derive(Debug, Clone, Copy)]
pub struct System;

impl SpellChecker for System {
    fn misspelled_words(&self, text: &str, _: &App) -> Vec<Range<usize>> {
        let Some(dictionary) = DICTIONARY.as_ref() else {
            return Vec::new();
        };
        let learned = LEARNED.lock().unwrap_or_else(PoisonError::into_inner);
        misspelled(dictionary, &learned, text)
    }

    fn guesses(&self, word: &str, _: &App) -> Vec<SharedString> {
        let mut found = Vec::new();
        if let Some(dictionary) = DICTIONARY.as_ref() {
            dictionary.suggest(word, &mut found);
        }
        found.into_iter().take(GUESSES).map(Into::into).collect()
    }

    fn learn(&self, word: &str, _: &mut App) {
        let word = word.replace('’', "'");
        let added = LEARNED
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(word.clone());
        if !added {
            return;
        }
        let Some(file) = learned_file() else { return };
        let added = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(file)
            .and_then(|mut file| writeln!(file, "{word}"));
        if let Err(error) = added {
            eprintln!("orcxide: the word is not kept: {error}");
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use spellbook::Dictionary;

    use super::{misspelled, names, words};

    #[test]
    fn only_prose_is_checked() {
        let text = "Don't run `cargo tset` in src/mian.rs, @bob: see https://a.io and HTTP2, camelCase_x. It’s teh end日本";
        let found: Vec<&str> = words(text).into_iter().map(|(_, word)| word).collect();
        assert_eq!(
            found,
            ["Don't", "run", "in", "see", "and", "It’s", "teh", "end"]
        );
    }

    #[test]
    fn a_word_that_is_in_no_list_is_marked() {
        let dictionary = Dictionary::new("SET UTF-8\n", "2\nthe\nend\n").expect("a dictionary");
        let learned = HashSet::from(["orcxide".to_owned()]);
        let found = misspelled(&dictionary, &learned, "teh end orcxide");
        assert_eq!(found.len(), 1);
        assert_eq!(found[0], 0..3);
        assert_eq!(names("de_DE.UTF-8"), ["de_DE", "de", "en_US"]);
        assert_eq!(names("C"), ["en_US"]);
    }
}
