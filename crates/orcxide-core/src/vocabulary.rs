// The vocabulary of dictation and how words are matched to it are ported from Orca
// (https://github.com/stablyai/orca), commit 219953a35ee6:
//   src/shared/speech/dictation/dictation-dictionary.ts
//   src/shared/speech/dictation/dictation-term-spelling.ts
//   src/shared/speech/dictation/dictation-near-miss.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! Names and words that dictation spells as the user does.

use std::collections::{HashMap, HashSet};

use regex::Regex;
use serde::{Deserialize, Serialize};
use unicode_normalization::UnicodeNormalization as _;

pub const MOST_TERMS: usize = 500;
pub const LONGEST_TERM: usize = 100;
const MOST_WORDS: usize = 8;
/// Shorter terms sit too close to ordinary words ("Vite" and "vote").
const SHORTEST_NEAR_MISS: usize = 5;

/// A word or phrase that dictation spells `term`'s way, optionally also replacing what the model hears instead.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Term {
    pub term: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub heard_as: Option<String>,
    /// The name of the repository: it joins its words, but never recases a single word.
    #[serde(skip)]
    pub hint: bool,
}

impl Term {
    #[must_use]
    pub fn new(term: &str, heard_as: &str) -> Self {
        let cut = |text: &str| text.trim().chars().take(LONGEST_TERM).collect::<String>();
        Self {
            term: cut(term),
            heard_as: Some(cut(heard_as)).filter(|heard| !heard.is_empty()),
            hint: false,
        }
    }
}

/// The dictionary for a dictation into a repository: its terms first, so that its spelling wins, then the personal
/// ones, then its name as a hint unless that is off.
#[must_use]
pub fn terms_for(personal: &[Term], repository: &[Term], name: Option<&str>) -> Vec<Term> {
    let typed = repository
        .iter()
        .chain(personal)
        .filter(|term| !term.term.trim().is_empty())
        .cloned();
    let hint = name.map(|name| Term {
        hint: true,
        ..Term::new(name, "")
    });
    typed
        .chain(hint.filter(|hint| !hint.term.is_empty()))
        .collect()
}

#[derive(Clone)]
struct Spelling {
    term: String,
    lead: String,
    trail: String,
}

fn spelling(term: &str) -> Spelling {
    let joiner = |c: char| "-_./".contains(c);
    let lead = term.len() - term.trim_start_matches(joiner).len();
    let trail = term[lead..].trim_end_matches(joiner).len() + lead;
    Spelling {
        term: term.to_owned(),
        lead: term[..lead].to_owned(),
        trail: term[trail..].to_owned(),
    }
}

/// Symbols that belong to a name ("C#", "@orca") count as part of a word, so that a term never doubles them.
fn words() -> Option<Regex> {
    Regex::new(r"[\p{L}\p{M}\p{N}#+@$&]+").ok()
}

/// "Use Audio Capture", "use-audio-capture" and "useAudioCapture" all key as "useaudiocapture".
fn key(words: &Regex, text: &str) -> String {
    let normal: String = text.nfkc().collect::<String>().to_lowercase();
    words.find_iter(&normal).map(|m| m.as_str()).collect()
}

/// Korean particles and copula endings, written onto the noun before them.
const PARTICLES: &str = "은 는 이 가 을 를 의 에 엔 에서 에선 에게 에게서 한테 께 께서 로 으로 로서 으로서 와 과 랑 이랑 \
     하고 도 만 까지 부터 보다 처럼 만큼 마다 밖에 조차 마저 나 이나 라도 이라도 란 이란 요 야 이야 이다 입니다 이에요 예요 \
     이고 인데 라고 이라고 라는 이라는";
/// Those that only follow a syllable with a final consonant, and those that only follow one without.
const AFTER_CONSONANT: &str = "은 이 을 과 이랑 이나 이라도 이란 이야 이라고 이라는";
const AFTER_VOWEL: &str = "는 가 를 와 랑 나 라도 란 야 라고 라는";
/// Words that read as a shorter noun and a fitting particle.
const LIKE_PARTICLES: &str = "코로나 바나나 하바나 사우나 아레나 마리나 베로나 아테나 카타나 그라파나 솔라나 오키나와 나고야 \
     히말라야 오메가 아보카도 콜로라도 엘도라도 테헤란 아폴로";
const LONGEST_PARTICLE: usize = 3;

fn one_of(list: &str, word: &str) -> bool {
    list.split_whitespace().any(|one| one == word)
}

fn fits(stem: &str, particle: &str) -> bool {
    let Some(last) = stem.chars().next_back() else {
        return true;
    };
    let syllable = (last as u32).wrapping_sub(0xac00);
    if syllable >= 11_172 {
        return true;
    }
    let never = if syllable.is_multiple_of(28) {
        AFTER_CONSONANT
    } else {
        AFTER_VOWEL
    };
    !one_of(never, particle)
}

/// One particle that fits the stem, or two written together.
fn are_particles(stem: &str, text: &str) -> bool {
    if one_of(PARTICLES, text) && fits(stem, text) {
        return true;
    }
    text.char_indices()
        .skip(1)
        .take(LONGEST_PARTICLE)
        .any(|(at, _)| {
            let (first, second) = text.split_at(at);
            one_of(PARTICLES, first)
                && one_of(PARTICLES, second)
                && fits(stem, first)
                && fits(first, second)
        })
}

struct Dictionary {
    by_key: HashMap<String, Spelling>,
    /// The longest key, in characters.
    longest: usize,
}

impl Dictionary {
    /// The term that `prefix` and `word` name once Korean particles at the end of `word` are set aside, with those
    /// particles. The stem keeps at least two letters of the word.
    fn before_particles(&self, prefix: &str, word: &str) -> Option<(Spelling, String)> {
        let count = word.chars().count();
        let longest_cut = (2 * LONGEST_PARTICLE).min(count.saturating_sub(2));
        let cuts: Vec<usize> = word.char_indices().map(|(at, _)| at).collect();
        (1..=longest_cut).find_map(|cut| {
            let (stem, particles) = word.split_at(cuts[count - cut]);
            if !are_particles(stem, particles) {
                return None;
            }
            let spelling = self.by_key.get(&format!("{prefix}{stem}"))?;
            let longer = LIKE_PARTICLES
                .split_whitespace()
                .any(|one| one.len() > stem.len() && word.starts_with(one));
            (!longer).then(|| (spelling.clone(), particles.to_owned()))
        })
    }
}

/// Roughly how a lowercase a-z word sounds.
fn sound(word: &str) -> String {
    let mut text = word.replace("ph", "f");
    for vowel in ['e', 'i', 'y'] {
        text = text.replace(&format!("c{vowel}"), &format!("s{vowel}"));
    }
    text = text
        .replace(['c', 'q'], "k")
        .replace('x', "ks")
        .replace('z', "s");
    let vowel = |c: char| "aeiouy".contains(c);
    let letters: Vec<char> = text.chars().collect();
    // The "r" that non-rhotic accents drop.
    let mut said = String::new();
    for (at, &letter) in letters.iter().enumerate() {
        let dropped = letter == 'r'
            && at > 0
            && vowel(letters[at - 1])
            && !letters.get(at + 1).is_some_and(|&c| vowel(c));
        if dropped {
            continue;
        }
        let letter = if vowel(letter) { 'a' } else { letter };
        if !said.ends_with(letter) {
            said.push(letter);
        }
    }
    said
}

fn distance(one: &str, other: &str) -> usize {
    let other: Vec<char> = other.chars().collect();
    let mut row: Vec<usize> = (0..=other.len()).collect();
    for (i, a) in one.chars().enumerate() {
        let mut before = row[0];
        row[0] = i + 1;
        for (j, &b) in other.iter().enumerate() {
            let replaced = before + usize::from(a != b);
            before = row[j + 1];
            row[j + 1] = replaced.min(row[j] + 1).min(row[j + 1] + 1);
        }
    }
    row[other.len()]
}

fn plain(word: &str) -> bool {
    !word.is_empty() && word.bytes().all(|b| b.is_ascii_lowercase())
}

/// For each word, the term it is a near miss of: in English text only, and never for an ordinary word.
fn near_misses<S: std::hash::BuildHasher>(
    typed: &[(String, Spelling)],
    keys: &[String],
    common: &HashSet<String, S>,
    languages: &[&str],
) -> Vec<Option<Spelling>> {
    let none = || vec![None; keys.len()];
    if common.is_empty() || (!languages.is_empty() && !languages.contains(&"en")) {
        return none();
    }
    let candidates: Vec<(&String, String, &Spelling)> = typed
        .iter()
        .filter(|(key, _)| key.len() >= SHORTEST_NEAR_MISS && plain(key))
        // A term that is itself a word is heard right, so what sounds like it is another word.
        .filter(|(key, _)| !common.contains(key))
        .map(|(key, spelling)| (key, sound(key), spelling))
        .collect();
    let found: Vec<Option<Spelling>> = keys
        .iter()
        .map(|word| {
            if !plain(word) || common.contains(word) {
                return None;
            }
            let heard = sound(word);
            candidates
                .iter()
                .filter(|(_, sound, _)| *sound == heard)
                .filter_map(|(key, sound, spelling)| {
                    let consonants = sound.chars().filter(|&c| c != 'a').count();
                    let allowed = (word.len().max(key.len()) / 3).min(consonants.saturating_sub(1));
                    let apart = distance(word, key);
                    (apart <= allowed).then_some((apart, *spelling))
                })
                .min_by_key(|(apart, _)| *apart)
                .map(|(_, spelling)| spelling.clone())
        })
        .collect();
    let english_only = !languages.is_empty() && languages.iter().all(|&l| l == "en");
    if english_only || found.iter().all(Option::is_none) {
        return found;
    }
    // Short words and the misheard ones say little about the language; two thirds of the rest must be English.
    let rest: Vec<&String> = keys
        .iter()
        .zip(&found)
        .filter(|(key, found)| key.chars().count() > 2 && found.is_none())
        .map(|(key, _)| key)
        .collect();
    let english = rest.iter().filter(|key| common.contains(**key)).count();
    if !rest.is_empty() && english * 3 >= rest.len() * 2 {
        found
    } else {
        none()
    }
}

/// Scripts written without spaces, where a phrase can only be found inside a longer run of letters.
fn unspaced(text: &str) -> bool {
    Regex::new(r"[\p{Han}\p{Hiragana}\p{Katakana}\p{Thai}\p{Lao}\p{Khmer}\p{Myanmar}]")
        .is_ok_and(|script| script.is_match(text))
}

/// `text` with the terms spelled their way.
///
/// Words that are the same as a term, or as what it is heard as, come first; then, in English text, single words that
/// are near misses of a long, uncommon term. `common` holds the ordinary words of English, in lower case; without them
/// there are no near misses.
#[must_use]
pub fn spell_terms<S: std::hash::BuildHasher>(
    text: &str,
    terms: &[Term],
    languages: &[&str],
    common: &HashSet<String, S>,
) -> String {
    let Some(word) = words() else {
        return text.to_owned();
    };
    let mut by_key: HashMap<String, Spelling> = HashMap::new();
    let mut aliases: Vec<(&str, &str)> = Vec::new();
    let mut add = |key: String, term: &str| {
        if !key.is_empty() {
            by_key.entry(key).or_insert_with(|| spelling(term));
        }
    };
    // What a term is heard as is what the user asked for, so it beats another term spelled the same.
    for term in terms {
        let Some(heard) = &term.heard_as else {
            continue;
        };
        if unspaced(heard) {
            if !aliases.iter().any(|(alias, _)| alias == heard) {
                aliases.push((heard, &term.term));
            }
        } else {
            add(key(&word, heard), &term.term);
        }
    }
    let mut typed = Vec::new();
    for term in terms {
        // A repository named with one word would recase every use of it.
        if !term.hint || word.find_iter(&term.term).count() > 1 {
            add(key(&word, &term.term), &term.term);
        }
        if !term.hint {
            typed.push((key(&word, &term.term), spelling(&term.term)));
        }
    }
    // Longest first: a short alias can be the start of a longer one.
    aliases.sort_by_key(|(alias, _)| std::cmp::Reverse(alias.len()));
    let mut replaced = String::new();
    let mut rest = text;
    'text: while let Some(first) = rest.chars().next() {
        for (alias, term) in &aliases {
            if let Some(after) = rest.strip_prefix(alias) {
                replaced.push_str(term);
                rest = after;
                continue 'text;
            }
        }
        replaced.push(first);
        rest = &rest[first.len_utf8()..];
    }
    if by_key.is_empty() {
        return replaced;
    }
    let longest = by_key.keys().map(|k| k.chars().count()).max().unwrap_or(0);
    let dictionary = Dictionary { by_key, longest };
    replace_runs(&replaced, &word, &dictionary, &typed, languages, common)
}

/// Spaces, or one joiner as in "on-change": what may sit between the words of one term.
fn joins(gap: &str) -> bool {
    !gap.is_empty() && (gap.chars().all(char::is_whitespace) || ["-", "_", ".", "/"].contains(&gap))
}

/// At each word, the longest run of joined words whose key is a term's becomes that term; failing that, the word
/// alone when it is a near miss of one.
fn replace_runs<S: std::hash::BuildHasher>(
    text: &str,
    word: &Regex,
    dictionary: &Dictionary,
    typed: &[(String, Spelling)],
    languages: &[&str],
    common: &HashSet<String, S>,
) -> String {
    let found: Vec<(usize, usize, String)> = word
        .find_iter(text)
        .map(|m| (m.start(), m.end(), key(word, m.as_str())))
        .collect();
    let keys: Vec<String> = found.iter().map(|(_, _, key)| key.clone()).collect();
    let misses = near_misses(typed, &keys, common, languages);
    let mut out = String::new();
    let mut cursor = 0;
    let mut start = 0;
    while start < found.len() {
        let mut joined = String::new();
        let mut matched: Option<(usize, Spelling, String)> = None;
        for end in start..found.len().min(start + MOST_WORDS) {
            if end > start && !joins(&text[found[end - 1].1..found[end].0]) {
                break;
            }
            let prefix = joined.clone();
            joined.push_str(&found[end].2);
            if let Some(spelling) = dictionary.by_key.get(&joined) {
                matched = Some((end, spelling.clone(), String::new()));
            } else if let Some((spelling, particles)) =
                dictionary.before_particles(&prefix, &found[end].2)
            {
                matched = Some((end, spelling, particles));
            }
            if joined.chars().count() > dictionary.longest {
                break;
            }
        }
        // Only a single word: words run together in speech sound like terms.
        let matched = matched.or_else(|| {
            let spelling = misses[start].clone()?;
            Some((start, spelling, String::new()))
        });
        let Some((end, spelling, particles)) = matched else {
            start += 1;
            continue;
        };
        let mut from = found[start].0;
        let mut to = found[end].1;
        if !spelling.lead.is_empty() && text[cursor..from].ends_with(&spelling.lead) {
            from -= spelling.lead.len();
        }
        if !spelling.trail.is_empty()
            && particles.is_empty()
            && text[to..].starts_with(&spelling.trail)
        {
            to += spelling.trail.len();
        }
        out.push_str(&text[cursor..from]);
        out.push_str(&spelling.term);
        out.push_str(&particles);
        cursor = to;
        start = end + 1;
    }
    out.push_str(&text[cursor..]);
    out
}

#[cfg(test)]
mod tests {
    use super::{Term, spell_terms, terms_for};
    use std::collections::HashSet;

    fn said(text: &str, terms: &[Term]) -> String {
        let common = ["we", "use", "the", "for", "and", "sonner"]
            .map(str::to_owned)
            .into_iter()
            .collect::<HashSet<_>>();
        spell_terms(text, terms, &["en"], &common)
    }

    #[test]
    fn words_are_spelled_as_the_terms_say() {
        let terms = [
            Term::new("useAudioCapture", ""),
            Term::new(".NET", "dot net"),
            Term::new("Supabase", ""),
        ];
        assert_eq!(said("use audio-capture", &terms), "useAudioCapture");
        assert_eq!(said("we use dot net.", &terms), "we use .NET.");
        assert_eq!(
            said("the .net for superbase", &terms),
            "the .NET for Supabase"
        );
        assert_eq!(
            said("ギットハブ", &[Term::new("GitHub", "ギットハブ")]),
            "GitHub"
        );
        assert_eq!(
            said("수파베이스를", &[Term::new("Supabase", "수파베이스")]),
            "Supabase를"
        );
    }

    #[test]
    fn the_name_of_the_repository_joins_its_words_only() {
        let joined = terms_for(&[], &[], Some("small gear"));
        assert_eq!(said("the Small Gear", &joined), "the small gear");
        let single = terms_for(&[], &[], Some("orca"));
        assert_eq!(said("an Orca", &single), "an Orca");
        // The spelling of the repository wins over the personal one.
        let both = terms_for(&[Term::new("GRPC", "")], &[Term::new("gRPC", "")], None);
        assert_eq!(said("grpc", &both), "gRPC");
    }
}
