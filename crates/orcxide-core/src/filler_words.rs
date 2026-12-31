// Which sounds are dropped from dictated text, and how the punctuation around them is mended, is ported from Orca
// (https://github.com/stablyai/orca), commit 219953a35ee6:
//   src/shared/speech/dictation/dictation-filler-words.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! The sounds that people make while they think, taken out of what was dictated.

use fancy_regex::Regex;

/// Sounds, per language. Never words with a meaning.
fn fillers_of(language: &str) -> Option<&'static str> {
    Some(match language {
        "en" => "u+m+|u+h+m*|er|e+r+m+|h+m+|m{3,}",
        "de" => "ä+h+m*|ö+h+m*|e+h+m+|h+m+|m{3,}",
        "es" => "e+h{2,}|e+h+m+|e+m+|h+m+|m{3,}",
        "fr" => "e+u+h+|h+e+u+|h+u+m+|h+m+|m{3,}",
        "it" => "e+h{2,}|e+h+m+|u+h+m+|h+m+|m{3,}",
        "pt" => "h+ã+|ã+h+|h+u+m+|h+m+|m{3,}",
        "nl" => "e+h+m*|u+h+m*|h+m+|m{3,}",
        "ru" => "э+м*|х+м+|м{3,}",
        "ja" => "え[ーえっ]*と|えー+|あのー+|うー+ん|んー+",
        "ko" => "으*음+|흠+",
        // 嗯 alone is also "yes", so only the one that a pause follows goes.
        "zh" | "yue" => r"嗯+(?=\s*[，,、])|呃+|[额額]+",
        _ => return None,
    })
}

/// For an unknown language: English fillers that are no word elsewhere.
const NEUTRAL: &str = "u+h+m*|u+m{2,}|e+r+m+|h+m+|m{3,}";
const WORD: &str = r"[\p{L}\p{N}\p{M}_/'’\-]";
const SENTENCE_ENDS: &str = ".!?。！？";

/// A filler stands alone: nothing joins it to a word, and "hm?" or "eh!" is a question or a call, so it stays.
fn pattern(languages: &[&str], text: &str) -> Option<Regex> {
    let mut lists: Vec<&str> = languages.iter().filter_map(|l| fillers_of(l)).collect();
    if lists.is_empty() {
        let other = Regex::new(r"(?=\p{L})\P{Latin}").ok()?;
        if other.is_match(text).unwrap_or(true) {
            return None;
        }
        lists.push(NEUTRAL);
    }
    let fillers = lists.join("|");
    Regex::new(&format!(
        r"(?i)(?<!{WORD})(?<!{WORD}\.)({fillers})(?!{WORD}|\.{WORD})(?!\s*[?？!！])(?:\s*([,，、…]|\.{{3}}))?\s*"
    ))
    .ok()
}

/// In mixed-case text an all-caps "UM" is more likely a name than a sound.
fn all_caps(word: &str) -> bool {
    word.chars().count() > 1 && word == word.to_uppercase() && word != word.to_lowercase()
}

fn capitalized(text: &str) -> String {
    let word: String = text.chars().take_while(|c| c.is_alphabetic()).collect();
    let mut letters = text.chars();
    match letters.next() {
        Some(first) if word == word.to_lowercase() && !word.is_empty() => {
            first.to_uppercase().chain(letters).collect()
        }
        _ => text.to_owned(),
    }
}

/// `text` without the comma and the spaces at its end.
fn without_soft_end(text: &str) -> &str {
    text.trim_end_matches(|c: char| c.is_whitespace() || ",，、".contains(c))
}

/// `text` without its standalone filler sounds and the pauses after them; `languages` is empty when unknown.
#[must_use]
pub fn remove_filler_words(text: &str, languages: &[&str]) -> String {
    let Some(pattern) = pattern(languages, text) else {
        return text.to_owned();
    };
    let mut out = String::new();
    let mut cursor = 0;
    let mut capitalize = false;
    // Some models write everything in capitals, where "UM" is still a sound.
    let caseless = text == text.to_uppercase();
    for found in pattern.captures_iter(text).flatten() {
        let (Some(all), Some(filler)) = (found.get(0), found.get(1)) else {
            continue;
        };
        let filler = filler.as_str();
        if all.start() < cursor || (!caseless && all_caps(filler)) {
            continue;
        }
        let kept = &text[cursor..all.start()];
        if !kept.is_empty() {
            if std::mem::take(&mut capitalize) {
                out.push_str(&capitalized(kept));
            } else {
                out.push_str(kept);
            }
        }
        cursor = all.end();
        let before = out.trim_end();
        let at_start = before
            .chars()
            .next_back()
            .is_none_or(|c| SENTENCE_ENDS.contains(c));
        let rest = &text[cursor..];
        let after_end = rest.trim_start_matches(|c| SENTENCE_ENDS.contains(c));
        if after_end.len() < rest.len() {
            // "we should, um." keeps its full stop; "Um." on its own goes entirely.
            if at_start {
                cursor += rest.len() - after_end.trim_start().len();
            } else {
                out.truncate(without_soft_end(&out).len());
            }
        } else if found.get(2).is_some() {
            // "we should, uh, ship": neither comma belongs to the sentence.
            let trimmed = out.trim_end();
            if let Some(comma) = trimmed.chars().next_back().filter(|c| ",，、".contains(*c)) {
                let at = trimmed.len() - comma.len_utf8();
                out.remove(at);
            }
        }
        // Only a capitalized "Um" began a sentence that the next word now begins.
        capitalize |= at_start
            && filler
                .chars()
                .next()
                .is_some_and(|c| c.to_lowercase().next() != Some(c));
    }
    if cursor == 0 {
        return text.to_owned();
    }
    if cursor == text.len() {
        // A filler at the very end leaves the comma before it dangling.
        out.truncate(without_soft_end(&out).len());
    } else {
        let kept = &text[cursor..];
        if capitalize {
            out.push_str(&capitalized(kept));
        } else {
            out.push_str(kept);
        }
    }
    out.trim().to_owned()
}

#[cfg(test)]
mod tests {
    use super::remove_filler_words;

    #[test]
    fn fillers_go_with_their_pauses_and_nothing_else() {
        let en = |text| remove_filler_words(text, &["en"]);
        assert_eq!(en("Um, we should, uh, ship it."), "We should ship it.");
        assert_eq!(en("we should, um."), "we should.");
        assert_eq!(en("Um."), "");
        assert_eq!(
            en("open um.txt and ask the UM team"),
            "open um.txt and ask the UM team"
        );
        assert_eq!(en("hm? fine"), "hm? fine");
        assert_eq!(en("so like this"), "so like this");
        assert_eq!(remove_filler_words("えーと、これ", &["ja"]), "これ");
        assert_eq!(remove_filler_words("er kommt, hmm", &[]), "er kommt");
    }
}
