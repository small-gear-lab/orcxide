// Which models a list folds away is ported from Orca (https://github.com/stablyai/orca), commit 2f0351315a94:
//   src/shared/agent-session/options/model-catalog/legacy-agent-models.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! The models that a newer one of the same family has taken the place of.

use std::collections::{BTreeMap, BTreeSet};

/// One model as the agent listed it.
#[derive(Debug, Clone, Copy)]
pub struct Listed<'a> {
    pub id: &'a str,
    /// The model an alias runs, where the agent says.
    pub resolved: &'a str,
    pub default: bool,
}

/// What a list does with a model.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Fold {
    #[default]
    No,
    /// Under "More models".
    Legacy,
    /// Listed only while it is the one in use, or searched for.
    Hidden,
}

const WINDOW: &str = "[1m]";

fn lower(word: &str) -> bool {
    !word.is_empty() && word.bytes().all(|byte| byte.is_ascii_lowercase())
}

fn number(word: &str) -> Option<u64> {
    let digits = !word.is_empty() && word.bytes().all(|byte| byte.is_ascii_digit());
    digits.then(|| word.parse().ok()).flatten()
}

/// `gpt-5.6-sol`: the maker's word, the version and the family.
fn versioned(id: &str) -> Option<(&str, Vec<u64>, &str)> {
    let (prefix, rest) = id.split_once('-')?;
    let (version, family) = rest.split_once('-').unwrap_or((rest, ""));
    let version: Option<Vec<u64>> = version.split('.').map(number).collect();
    let named = family.is_empty() && !rest.ends_with('-')
        || family.starts_with(|c: char| c.is_ascii_lowercase())
            && family
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-');
    (lower(prefix) && named).then_some((prefix, version?, family))
}

/// `claude-opus-5-5`, in either word order: the family and the version. A date and a window are passed over.
fn claude_version(id: &str) -> Option<(&str, Vec<u64>)> {
    let id = id.strip_suffix(WINDOW).unwrap_or(id);
    let mut words: Vec<&str> = id.strip_prefix("claude-")?.split('-').collect();
    if words
        .last()
        .is_some_and(|word| word.len() == 8 && number(word).is_some())
    {
        words.pop();
    }
    let at = words.iter().position(|word| lower(word))?;
    let family = words.remove(at);
    let version: Option<Vec<u64>> = words.iter().map(|word| number(word)).collect();
    let version = version?;
    (matches!(version.len(), 1 | 2) && (at == 0 || at == version.len()))
        .then_some((family, version))
}

/// The family of an id that names its version, with the window where it asks for one.
fn claude_family(id: &str) -> Option<String> {
    let window = if id.ends_with(WINDOW) { WINDOW } else { "" };
    claude_version(id).map(|(family, _)| format!("{family}{window}"))
}

/// Superseded within its family, or from an older major line than the newest listed, and no newer than the oldest
/// model that is kept.
fn codex(models: &[Listed]) -> Vec<Fold> {
    let parsed: Vec<_> = models.iter().map(|model| versioned(model.id)).collect();
    let mut newest_in_family: BTreeMap<(&str, &str), &Vec<u64>> = BTreeMap::new();
    let mut newest_major: BTreeMap<&str, u64> = BTreeMap::new();
    for (prefix, version, family) in parsed.iter().flatten() {
        let newest = newest_in_family.entry((prefix, family)).or_insert(version);
        *newest = (*newest).max(version);
        let major = newest_major.entry(prefix).or_default();
        *major = (*major).max(version[0]);
    }
    let superseded = |(prefix, version, family): &(&str, Vec<u64>, &str)| {
        newest_in_family
            .get(&(*prefix, *family))
            .is_some_and(|newest| *newest > version)
            || newest_major
                .get(prefix)
                .is_some_and(|major| *major > version[0])
    };
    let mut oldest_kept: BTreeMap<&str, &Vec<u64>> = BTreeMap::new();
    for own in parsed.iter().flatten().filter(|own| !superseded(own)) {
        let oldest = oldest_kept.entry(own.0).or_insert(&own.1);
        *oldest = (*oldest).min(&own.1);
    }
    parsed
        .iter()
        .map(|own| match own {
            Some(own)
                if superseded(own)
                    && oldest_kept
                        .get(own.0)
                        .is_some_and(|oldest| &own.1 <= *oldest) =>
            {
                Fold::Legacy
            }
            _ => Fold::No,
        })
        .collect()
}

fn claude(models: &[Listed]) -> Vec<Fold> {
    let own_resolved: BTreeSet<&str> = models
        .iter()
        .filter(|model| model.resolved == model.id)
        .map(|model| model.id)
        .collect();
    let mut newest: BTreeMap<String, Vec<u64>> = BTreeMap::new();
    let mut versions: BTreeMap<&str, (String, Vec<u64>)> = BTreeMap::new();
    for model in models {
        let resolved = if model.resolved.is_empty() {
            model.id
        } else {
            model.resolved
        };
        if model.id != resolved && model.id.strip_suffix(WINDOW) != Some(resolved) {
            continue;
        }
        if let Some((_, version)) = claude_version(model.id)
            && let Some(family) = claude_family(model.id)
        {
            let known = newest.entry(family.clone()).or_default();
            if version > *known {
                known.clone_from(&version);
            }
            versions.insert(model.id, (family, version));
        }
    }
    models
        .iter()
        .map(|model| {
            // A model routed through a provider is an explicit choice, not an old alias.
            if model.id.contains('/') {
                return Fold::No;
            }
            let bare = model.id.strip_suffix(WINDOW).unwrap_or(model.id);
            let alias = lower(bare).then_some(model.id);
            if let Some((family, version)) = versions.get(model.id) {
                let newer = newest.get(family).is_some_and(|newest| newest > version);
                return if newer { Fold::Legacy } else { Fold::No };
            }
            if !model.resolved.is_empty() && model.resolved != model.id {
                if !own_resolved.contains(model.resolved) {
                    return Fold::No;
                }
                let short = alias.is_some() && alias == claude_family(model.resolved).as_deref();
                return if short { Fold::Hidden } else { Fold::Legacy };
            }
            match alias {
                Some(family) if newest.contains_key(family) => Fold::Legacy,
                _ => Fold::No,
            }
        })
        .collect()
}

/// What a list of `agent` does with each of `models`, in their order. The default is never folded, nor an id that is
/// not known.
#[must_use]
pub fn folds(agent: &str, models: &[Listed]) -> Vec<Fold> {
    let folds = match agent {
        "claude" => claude(models),
        "codex" => codex(models),
        _ => vec![Fold::No; models.len()],
    };
    let each = folds.into_iter().zip(models);
    each.map(|(fold, model)| if model.default { Fold::No } else { fold })
        .collect()
}

/// The family by which the folded models of Claude are kept together.
#[must_use]
pub fn family(id: &str) -> Option<String> {
    claude_family(id)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn of(agent: &str, rows: &[(&str, &str)]) -> Vec<Fold> {
        let rows: Vec<Listed> = rows
            .iter()
            .map(|&(id, resolved)| Listed {
                id,
                resolved,
                default: false,
            })
            .collect();
        folds(agent, &rows)
    }

    #[test]
    fn a_newer_model_of_a_family_folds_the_older_one() {
        use Fold::{Hidden, Legacy, No};
        let codex = [
            "gpt-6.1-sol",
            "gpt-6-sol",
            "gpt-6-luna",
            "gpt-5.5",
            "o-mine",
        ];
        let codex: Vec<(&str, &str)> = codex.iter().map(|&id| (id, "")).collect();
        assert_eq!(of("codex", &codex), [No, Legacy, No, Legacy, No]);
        let claude = [
            ("opus", "claude-opus-5-5"),
            ("claude-opus-5-5", "claude-opus-5-5"),
            ("claude-opus-4-8", ""),
            ("claude-3-5-haiku-20241022", ""),
            ("claude-haiku-5-5", ""),
            ("provider/claude-opus-4-1", ""),
        ];
        assert_eq!(of("claude", &claude), [Hidden, No, Legacy, Legacy, No, No]);
        // Aliases alone say nothing of which is old.
        let aliases = [("default", "claude-opus-5-5"), ("opus", "claude-opus-5-5")];
        assert_eq!(of("claude", &aliases), [No, No]);
        assert_eq!(of("grok", &codex), [No; 5]);
    }
}
