//! Which of many names a few typed letters mean.

/// How well one word of a query fits: its letters in order, better together and at the start of a part.
fn score(word: &[char], text: &[char]) -> Option<i32> {
    // The name after the last `/` says more than the directories.
    let name = text.iter().rposition(|c| *c == '/').map_or(0, |at| at + 1);
    let from = |start: usize| {
        let mut total = 0;
        let mut at = start;
        let mut previous = None;
        for wanted in word {
            let found = at + text[at..].iter().position(|c| c == wanted)?;
            total += 1;
            if previous.is_some_and(|p| p + 1 == found) {
                total += 5;
            }
            if found == 0 || matches!(text[found - 1], '/' | '-' | '_' | '.' | ' ') {
                total += 4;
            }
            if found >= name {
                total += 2;
            }
            previous = Some(found);
            at = found + 1;
        }
        Some(total)
    };
    from(name).into_iter().chain(from(0)).max()
}

/// The places of the candidates that have every word of the query, best first; among equals the earlier one, then the
/// shorter one. An empty query keeps all of them in their order.
#[must_use]
pub fn rank(query: &str, candidates: &[String]) -> Vec<usize> {
    let words: Vec<Vec<char>> = query
        .to_lowercase()
        .split_whitespace()
        .map(|word| word.chars().collect())
        .collect();
    if words.is_empty() {
        return (0..candidates.len()).collect();
    }
    let mut found: Vec<(i32, usize, usize)> = candidates
        .iter()
        .enumerate()
        .filter_map(|(place, candidate)| {
            let text: Vec<char> = candidate.to_lowercase().chars().collect();
            let total = words
                .iter()
                .map(|word| score(word, &text))
                .sum::<Option<i32>>()?;
            Some((-total, text.len(), place))
        })
        .collect();
    found.sort_unstable();
    found.into_iter().map(|(_, _, place)| place).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn best(query: &str, candidates: &[&str]) -> Vec<String> {
        let candidates: Vec<String> = candidates.iter().map(|c| (*c).to_owned()).collect();
        rank(query, &candidates)
            .into_iter()
            .map(|at| candidates[at].clone())
            .collect()
    }

    #[test]
    fn names_count_more_than_directories_and_every_word_must_fit() {
        let files = ["main/notes.txt", "src/remain.rs", "src/main.rs"];
        assert_eq!(best("main", &files)[0], "src/main.rs");
        assert_eq!(best("src ma", &files), ["src/main.rs", "src/remain.rs"]);
        assert_eq!(best("smr", &files)[0], "src/main.rs");
        assert_eq!(best("MAIN.RS", &files)[0], "src/main.rs");
        assert_eq!(best("zz", &files).len(), 0);
        assert_eq!(best(" ", &files), files);
    }
}
