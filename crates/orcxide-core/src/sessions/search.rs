// What a search of the history takes and answers follows Orca (https://github.com/stablyai/orca), commit
// 9e2ada721b08:
//   src/cli/specs/search.ts
//   src/cli/session-search/search-command-arguments.ts
//   src/cli/session-search/agent-session-search-format.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! Searching all that was said in all conversations. Orca keeps an index for it; here each search reads the
//! histories anew, so that there is nothing to turn on or to fall behind.

use std::path::PathBuf;
use std::thread;

use super::{Candidate, Roots, candidates, read, reading_of};
use crate::bot_chats::Deleted;

/// The most hits of one page, and how many there are unless said otherwise.
pub const CONVERSATION_HITS_MOST: usize = 100;
pub const CONVERSATION_HITS_PAGE: usize = 20;

/// How many characters a snippet shows around what was found.
const AROUND: usize = 80;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum ConversationOrder {
    /// The most matches first, the latest first among equals.
    #[default]
    Relevance,
    Newest,
}

#[derive(Debug, Clone, Default)]
pub struct ConversationSought {
    /// All of its words are in one conversation, whatever their case.
    pub query: String,
    /// Only of these agents; all without.
    pub agents: Vec<String>,
    /// Only those that ran in one of these directories or below; all without.
    pub paths: Vec<PathBuf>,
    /// Only those changed at this time or later, in seconds since 1970.
    pub since: Option<u64>,
    pub order: ConversationOrder,
}

/// A conversation that was found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConversationHit {
    pub agent: &'static str,
    pub id: String,
    pub directory: Option<PathBuf>,
    pub title: String,
    pub modified: u64,
    /// Where it is kept.
    pub file: PathBuf,
    /// Around the first thing said that holds a word, on one line.
    pub snippet: String,
    /// Whether that was said by the user.
    pub from_user: bool,
    /// How many times the words are said.
    pub matches: usize,
}

fn lower(text: &str) -> String {
    text.to_lowercase()
}

fn around(text: &str, word: &str) -> String {
    let line = text.split_whitespace().collect::<Vec<_>>().join(" ");
    let low = lower(&line);
    // Lower case may be longer or shorter: the place is counted in characters.
    let at = low.find(word).map_or(0, |at| low[..at].chars().count());
    let from = at.saturating_sub(AROUND / 2);
    let mut snippet: String = line.chars().skip(from).take(AROUND).collect();
    if from > 0 {
        snippet.insert(0, '…');
    }
    if line.chars().count() > from + AROUND {
        snippet.push('…');
    }
    snippet
}

/// What of the conversation answers the words, when all of them are in what was said.
fn found(candidate: &Candidate, words: &[String]) -> Option<ConversationHit> {
    // No limit but one that cannot be doubled past what a number holds.
    let reading = reading_of(candidate.agent, &candidate.file, usize::MAX / 4, false)?;
    let mut missing: Vec<&str> = words.iter().map(String::as_str).collect();
    let mut matches = 0;
    let mut first = None;
    // What tools printed is not searched.
    for message in reading.messages.iter().filter(|message| message.said()) {
        let text = lower(&message.text);
        for word in words {
            let here = text.matches(word.as_str()).count();
            if here == 0 {
                continue;
            }
            matches += here;
            missing.retain(|m| m != word);
            if first.is_none() {
                first = Some((around(&message.text, word), message.from_user));
            }
        }
    }
    let (snippet, from_user) = first.filter(|_| missing.is_empty())?;
    // Only what was found is read again, for what it is called.
    let session = read(candidate.agent, &candidate.file, candidate.modified)?;
    Some(ConversationHit {
        agent: session.agent,
        id: session.id,
        directory: session.directory,
        title: session.title,
        modified: session.modified,
        file: candidate.file.clone(),
        snippet,
        from_user,
        matches,
    })
}

/// How many files and rows hold the conversations under `roots`.
#[must_use]
pub fn conversations(roots: &Roots) -> usize {
    candidates(roots).0.len()
}

/// All conversations under `places` that answer `sought`, in its order.
#[must_use]
pub fn search_conversations(places: &[Roots], sought: &ConversationSought) -> Vec<ConversationHit> {
    let words: Vec<String> = sought.query.split_whitespace().map(lower).collect();
    if words.is_empty() {
        return Vec::new();
    }
    let mut files: Vec<_> = places
        .iter()
        .flat_map(|roots| candidates(roots).0)
        .collect();
    // Two accounts may share a directory.
    files.sort_by(|a, b| a.file.cmp(&b.file));
    files.dedup_by(|a, b| a.file == b.file);
    files.retain(|file| {
        (sought.agents.is_empty() || sought.agents.iter().any(|a| a == file.agent))
            && sought.since.is_none_or(|since| file.modified >= since)
    });
    let workers = thread::available_parallelism().map_or(4, std::num::NonZero::get);
    let per_worker = files.len().div_ceil(workers).max(1);
    let words = &words;
    let mut hits: Vec<ConversationHit> = thread::scope(|scope| {
        let parts: Vec<_> = files
            .chunks(per_worker)
            .map(|part| {
                scope.spawn(move || {
                    part.iter()
                        .filter_map(|file| {
                            found(file, words).filter(|hit| {
                                sought.paths.is_empty()
                                    || hit.directory.as_ref().is_some_and(|directory| {
                                        sought.paths.iter().any(|p| directory.starts_with(p))
                                    })
                            })
                        })
                        .collect::<Vec<_>>()
                })
            })
            .collect();
        // All are started before the first is waited for.
        let mut hits = Vec::new();
        for part in parts {
            hits.extend(part.join().unwrap_or_default());
        }
        hits
    });
    let mut deleted = Deleted::default();
    hits.retain(|hit| !deleted.has(hit.directory.as_deref(), &hit.id));
    hits.sort_by(|a, b| {
        let newest = (b.modified, b.agent, &b.id).cmp(&(a.modified, a.agent, &a.id));
        match sought.order {
            ConversationOrder::Relevance => b.matches.cmp(&a.matches).then(newest),
            ConversationOrder::Newest => newest,
        }
    });
    hits
}
