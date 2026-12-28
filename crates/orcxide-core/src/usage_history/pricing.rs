//! What the tokens would have cost through the API, in US dollars for a million of them.
//!
//! Ported from Orca (<https://github.com/stablyai/orca>, commit f1b336028):
//! `src/main/claude-usage/claude-model-pricing.ts` and
//! `src/main/codex-usage/{codex-model-pricing,codex-usage-cost-estimate}.ts`.
//! Copyright (c) 2026 Lovecast Inc., MIT License: see `licenses/orca-MIT.txt`.

use super::{Source, Tokens};

/// Input, output, cache read, cache write, cache write for an hour.
type Claude = [f64; 5];
/// Input, cached input, output.
type Codex = [f64; 3];

/// Above this prompt the long context rates of Codex are asked for the whole request.
const CODEX_LONG: u64 = 272_000;

/// A version that is not known has no price until it is added here.
#[rustfmt::skip]
fn claude_rates(model: &str) -> Option<(Claude, Option<(u64, Claude)>)> {
    const SONNET_LONG: (u64, Claude) = (200_000, [6.0, 22.5, 0.6, 7.5, 12.0]);
    let rates = match model {
        "fable-5-2" | "mythos-5-2" => [8.0, 40.0, 0.2, 10.0, 16.0],
        "fable-5-1" | "mythos-5-1" => [10.0, 50.0, 0.25, 12.5, 20.0],
        "fable-5" | "mythos-5" => [10.0, 50.0, 1.0, 12.5, 20.0],
        "opus-5-6" | "opus-5-5" => [4.0, 20.0, 0.2, 5.0, 8.0],
        "opus-5" | "opus-4-8" | "opus-4-7" | "opus-4-6" | "opus-4-5" => [5.0, 25.0, 0.5, 6.25, 10.0],
        "sonnet-5-6" | "sonnet-5-5" => [2.0, 10.0, 0.1, 2.5, 4.0],
        "sonnet-5" => [2.0, 10.0, 0.2, 2.5, 4.0],
        "opus-4-1" | "opus-4" => [15.0, 75.0, 1.5, 18.75, 30.0],
        "sonnet-4-6" | "sonnet-3-7" | "sonnet-3-5" => [3.0, 15.0, 0.3, 3.75, 6.0],
        "sonnet-4-5" | "sonnet-4" => return Some(([3.0, 15.0, 0.3, 3.75, 6.0], Some(SONNET_LONG))),
        "haiku-5-5" => return Some(([0.1, 0.5, 0.01, 0.125, 0.2], Some((100_000, [0.5, 2.5, 0.05, 0.625, 1.0])))),
        "haiku-4-5" => [1.0, 5.0, 0.1, 1.25, 2.0],
        "haiku-3-5" => [0.8, 4.0, 0.08, 1.0, 1.6],
        "haiku-3" => [0.25, 1.25, 0.03, 0.3, 0.5],
        _ => return None,
    };
    Some((rates, None))
}

/// The family and version a model name of Claude holds, as `sonnet-4-5`.
fn claude_key(model: &str) -> Option<String> {
    let lower = model.to_lowercase();
    match lower.trim() {
        "model_placeholder_m26" => return Some("opus-4-6".to_owned()),
        "model_placeholder_m35" => return Some("sonnet-4-6".to_owned()),
        _ => {}
    }
    let parts: Vec<&str> = lower.split(|c: char| !c.is_ascii_alphanumeric()).collect();
    let version = |at: Option<usize>| {
        let part: &str = parts.get(at?)?;
        let digits = (1..=2).contains(&part.len()) && part.bytes().all(|b| b.is_ascii_digit());
        digits.then_some(part)
    };
    let family = |part: &&str| ["fable", "mythos", "opus", "sonnet", "haiku"].contains(part);
    let at = parts.iter().position(family)?;
    let before = |back: usize| version(at.checked_sub(back));
    let (major, minor) = match version(Some(at + 1)) {
        Some(major) => (major, version(Some(at + 2))),
        // Old names put the version first, as `claude-3-5-sonnet`.
        None => match (before(2), before(1)) {
            (Some(major), Some(minor)) => (major, Some(minor)),
            (_, major) => (major?, None),
        },
    };
    let family = parts[at];
    let name = format!("{family}-{major}");
    let minor = minor.filter(|m| *m != "0");
    Some(minor.map_or_else(|| name.clone(), |minor| format!("{name}-{minor}")))
}

#[rustfmt::skip]
fn codex_rates(model: &str) -> Option<(Codex, Option<Codex>)> {
    let long = |rates: Codex, long: Codex| Some((rates, Some(long)));
    let flat = |rates: Codex| Some((rates, None));
    match model {
        "gpt-5" | "gpt-5.1" | "gpt-5.1-codex" | "gpt-5.1-codex-max" => flat([1.25, 0.125, 10.0]),
        "gpt-5.1-codex-mini" => flat([0.25, 0.025, 2.0]),
        "gpt-5.2" | "gpt-5.2-codex" | "gpt-5.3" | "gpt-5.3-codex" | "gpt-5.3-codex-spark" => flat([1.75, 0.175, 14.0]),
        "gpt-5.2-pro" => flat([21.0, 21.0, 168.0]),
        "gpt-5.4-mini" => flat([0.75, 0.075, 4.5]),
        "gpt-5.4-nano" => flat([0.2, 0.02, 1.25]),
        "gpt-5.4-pro" | "gpt-5.5-pro" => long([30.0, 30.0, 180.0], [60.0, 60.0, 270.0]),
        "gpt-5.4" => long([2.5, 0.25, 15.0], [5.0, 0.5, 22.5]),
        "gpt-5.5" | "gpt-5.6-sol" => long([5.0, 0.5, 30.0], [10.0, 1.0, 45.0]),
        "gpt-5.6-terra" => long([2.0, 0.2, 12.0], [4.0, 0.4, 18.0]),
        "gpt-5.6-luna" => long([0.2, 0.02, 1.2], [0.4, 0.04, 1.8]),
        "gpt-6-astra" => long([10.0, 1.0, 50.0], [20.0, 2.0, 75.0]),
        "gpt-6-sol" => long([2.0, 0.2, 10.0], [4.0, 0.4, 15.0]),
        "gpt-6.1-sol" | "gpt-6.2-sol" => long([2.0, 0.1, 10.0], [4.0, 0.2, 15.0]),
        "gpt-6.1-terra" => long([1.0, 0.05, 5.0], [2.0, 0.1, 7.5]),
        "gpt-6.2-astra" | "gpt-6.3-astra" => long([8.0, 0.4, 40.0], [16.0, 0.8, 60.0]),
        "gpt-6-luna" => long([0.1, 0.01, 0.5], [0.2, 0.02, 0.75]),
        _ => None,
    }
}

/// What a write to the cache and a turn of the fast tier cost, in times the standard rate. From GPT-5.6 on writes
/// cost 1.25 times the input and the fast tier twice every rate; older models have no fast price for long prompts.
fn codex_factors(key: &str, fast: bool, long: bool) -> (f64, f64) {
    let older = key.strip_prefix("gpt-5").is_some_and(|rest| {
        let rest = rest
            .strip_prefix('.')
            .and_then(|r| r.strip_prefix(['1', '2', '3', '4', '5']))
            .unwrap_or(rest);
        rest.is_empty() || rest.starts_with('-')
    });
    let (write, times) = match (older, key) {
        (false, _) => (1.25, 2.0),
        (true, _) if long => (1.0, 1.0),
        (true, "gpt-5.4") => (1.0, 2.0),
        (true, "gpt-5.5") => (1.0, 2.5),
        (true, _) => (1.0, 1.0),
    };
    (write, if fast { times } else { 1.0 })
}

/// The name in the table of a model name of Codex: without the effort, the date and the variant.
fn codex_key(model: &str) -> Option<String> {
    let lower = model.to_lowercase();
    let mut name = lower.trim();
    if let Some((before, tier)) = name.strip_suffix(')').and_then(|n| n.rsplit_once('(')) {
        let tiers = [
            "minimal", "low", "medium", "high", "xhigh", "auto", "none", "max", "ultra",
        ];
        if !tiers.contains(&tier.trim()) {
            return None;
        }
        name = before.trim();
    }
    for _ in 0..4 {
        let tiers = [
            "-minimal", "-low", "-medium", "-high", "-xhigh", "-auto", "-none",
        ];
        let Some(shorter) = tiers.iter().find_map(|t| name.strip_suffix(t)) else {
            break;
        };
        name = shorter;
    }
    if let Some((before, date)) = name
        .len()
        .checked_sub(11)
        .and_then(|at| name.split_at_checked(at))
        && date.bytes().enumerate().all(|(i, b)| match i {
            0 | 5 | 8 => b == b'-',
            _ => b.is_ascii_digit(),
        })
    {
        name = before;
    }
    match name {
        "gpt-5-codex" => return Some("gpt-5".to_owned()),
        "gpt-5.6" => return Some("gpt-5.6-sol".to_owned()),
        "gpt-5" | "gpt-6.1-terra" | "gpt-6.2-astra" | "gpt-6.2-sol" | "gpt-6.3-astra" => {
            return Some(name.to_owned());
        }
        _ => {}
    }
    // The longer of two names that start alike comes first.
    [
        "gpt-5.1-codex-max",
        "gpt-5.1-codex-mini",
        "gpt-5.1-codex",
        "gpt-5.1",
        "gpt-5.2-pro",
        "gpt-5.2-codex",
        "gpt-5.2",
        "gpt-5.3-codex-spark",
        "gpt-5.3-codex",
        "gpt-5.3",
        "gpt-5.4-mini",
        "gpt-5.4-nano",
        "gpt-5.4-pro",
        "gpt-5.4",
        "gpt-5.5-pro",
        "gpt-5.5",
        "gpt-5.6-sol",
        "gpt-5.6-terra",
        "gpt-5.6-luna",
        "gpt-6-astra",
        "gpt-6-sol",
        "gpt-6.1-sol",
        "gpt-6-luna",
    ]
    .into_iter()
    .find(|known| {
        name.strip_prefix(known)
            .is_some_and(|rest| rest.is_empty() || rest.starts_with('-'))
    })
    .map(str::to_owned)
}

#[expect(
    clippy::cast_precision_loss,
    reason = "a count of tokens is far below 2^52"
)]
fn priced<const N: usize>(counts: [u64; N], rates: [f64; N]) -> f64 {
    let sum: f64 = counts
        .iter()
        .zip(rates)
        .map(|(&n, rate)| n as f64 * rate)
        .sum();
    sum / 1_000_000.0
}

/// The cost of one request, if its model is known.
pub(super) fn cost(
    source: Source,
    model: Option<&str>,
    tokens: &Tokens,
    fast: bool,
) -> Option<f64> {
    let t = tokens;
    match source {
        Source::Claude => {
            let (mut rates, long) = claude_rates(&claude_key(model?)?)?;
            if let Some((threshold, long)) = long
                && t.input + t.cache_read + t.cache_write > threshold
            {
                rates = long;
            }
            let hour = t.cache_write_1h.min(t.cache_write);
            let counts = [t.input, t.output, t.cache_read, t.cache_write - hour, hour];
            Some(priced(counts, rates))
        }
        Source::Codex => {
            let key = codex_key(model?)?;
            let (rates, long) = codex_rates(&key)?;
            let long = long.filter(|_| t.input > CODEX_LONG);
            let is_long = long.is_some();
            let rates = long.unwrap_or(rates);
            let cached = t.cache_read.min(t.input);
            let (write, times) = codex_factors(&key, fast, is_long);
            // What was written to the cache is in the input already, so only the surcharge is added.
            let surcharge = priced([t.cache_write], [rates[0] * (write - 1.0)]);
            Some(times * (priced([t.input - cached, cached, t.output], rates) + surcharge))
        }
        // OpenCode records its own cost; Muse records none.
        Source::OpenCode | Source::Muse => None,
    }
}
