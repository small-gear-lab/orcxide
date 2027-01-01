//! The text of a provider's usage as the user writes it, with placeholders.
//!
//! Ported from Orca (<https://github.com/stablyai/orca>), commit 219953a35,
//! `src/renderer/src/components/status-bar/usage/usage-format-template.ts`,
//! `src/shared/agent-usage/rate-limits/antigravity-usage-buckets.ts` and
//! `src/renderer/src/lib/provider-accounts/usage-roster-formatting.ts`.
//! Copyright (c) 2026 Lovecast Inc., MIT License: see `licenses/orca-MIT.txt`.

use std::collections::BTreeMap;

use orcxide_core::Limit;
use orcxide_core::rate_limits::Reading;

use super::Provider;
use crate::config::Percentage;

/// The lengths of a month, which is the month of a calendar, give or take a change of the clocks.
const MONTH: std::ops::RangeInclusive<u64> = (28 * 24 * 60 - 60)..=(31 * 24 * 60 + 60);

type Values = BTreeMap<&'static str, String>;

/// `text` with the known `{key}` of it replaced; the unknown stay as written.
fn substitute(text: &str, values: &Values) -> String {
    let mut out = String::new();
    let mut rest = text;
    while let Some((at, key, after)) = placeholder(rest) {
        out.push_str(&rest[..at]);
        match values.get(key) {
            Some(value) => out.push_str(value),
            None => out.push_str(&rest[at..after]),
        }
        rest = &rest[after..];
    }
    out.push_str(rest);
    out
}

/// The first `{key}` of `text`: where it begins, its key, and where it has ended.
fn placeholder(text: &str) -> Option<(usize, &str, usize)> {
    let mut from = 0;
    while let Some(found) = text[from..].find('{') {
        let at = from + found;
        let inside = &text[at + 1..];
        let length = inside
            .find(|c: char| !(c.is_ascii_alphanumeric() || c == '_' || c == '.'))
            .unwrap_or(inside.len());
        if length > 0 && inside[length..].starts_with('}') {
            return Some((at, &inside[..length], at + length + 2));
        }
        from = at + 1;
    }
    None
}

/// A `[…]` is left out when a placeholder in it has nothing; one without placeholders is written as it is.
pub(super) fn render(template: &str, values: &Values) -> String {
    let mut out = String::new();
    let mut rest = template;
    while let Some(close) = rest.find(']') {
        // The nearest opening before it: one level only.
        let Some(open) = rest[..close].rfind('[') else {
            out.push_str(&rest[..=close]);
            rest = &rest[close + 1..];
            continue;
        };
        out.push_str(&rest[..open]);
        let inner = &rest[open + 1..close];
        let mut left = inner;
        let (mut any, mut missing) = (false, false);
        while let Some((_, key, after)) = placeholder(left) {
            any = true;
            missing |= values.get(key).is_some_and(String::is_empty);
            left = &left[after..];
        }
        if !any {
            out.push_str(&rest[open..=close]);
        } else if !missing {
            out.push_str(&substitute(inner, values));
        }
        rest = &rest[close + 1..];
    }
    out.push_str(rest);
    substitute(&out, values)
}

/// "`ChatGPT` Plus"; nothing when the plan cannot be told.
fn plan_label(plan: &str, provider: Provider) -> String {
    let lower = plan.trim().to_lowercase();
    match (provider, lower.as_str()) {
        (_, "" | "unknown") => return String::new(),
        (Provider::Claude, "max_5x") => return "Max".to_owned(),
        (Provider::Claude, "max_20x") => return "Ultra".to_owned(),
        _ => {}
    }
    let words = lower.split(|c: char| c.is_whitespace() || c == '_' || c == '-');
    let words = words.filter(|word| !word.is_empty()).map(|word| {
        if word == "chatgpt" {
            return "ChatGPT".to_owned();
        }
        let mut letters = word.chars();
        letters.next().map_or_else(String::new, |first| {
            first.to_uppercase().chain(letters).collect()
        })
    });
    words.collect::<Vec<_>>().join(" ")
}

/// The window of Antigravity of this length that is used the most, of the pools of Gemini where it has some.
fn antigravity(reading: &Reading, minutes: u64) -> Option<Limit> {
    let primary = |name: &str| name.to_lowercase().starts_with("gemini");
    let any = reading.buckets.iter().any(|(name, _)| primary(name));
    reading
        .buckets
        .iter()
        .filter(|(name, limit)| (!any || primary(name)) && limit.minutes == minutes)
        .map(|(_, limit)| *limit)
        .reduce(|most, next| {
            if next.used_percent > most.used_percent {
                next
            } else {
                most
            }
        })
}

/// When a window starts again, on a clock of 24 hours where the user is.
fn clock(at: u64) -> Option<String> {
    let at = jiff::Timestamp::from_second(i64::try_from(at).ok()?).ok()?;
    let at = jiff::tz::TimeZone::system().to_datetime(at);
    Some(format!("{:02}:{:02}", at.hour(), at.minute()))
}

/// Every placeholder that a template can name, empty where the provider has no such thing.
pub(super) fn values(
    provider: Provider,
    reading: &Reading,
    percentage: Percentage,
    now: u64,
) -> Values {
    let percent =
        |limit: &Limit| format!("{}%", super::view::shown(limit.used_percent, percentage));
    let pooled = provider == Provider::Antigravity && !reading.buckets.is_empty();
    let session = if pooled {
        antigravity(reading, 300)
    } else {
        reading.session
    };
    let weekly = if pooled {
        antigravity(reading, 10080)
    } else {
        reading.weekly
    };
    let windows = [
        (["5h", "5h.reset", "5h.resetAt"], session, Some(300..=300)),
        (
            ["7d", "7d.reset", "7d.resetAt"],
            weekly,
            Some(10080..=10080),
        ),
        (
            ["fable", "fable.reset", "fable.resetAt"],
            reading.fable,
            None,
        ),
        // Codex Free and Go report their only window, of 30 days, as the session.
        (
            ["30d", "30d.reset", "30d.resetAt"],
            reading.monthly.or(reading.session),
            Some(MONTH),
        ),
    ];
    let mut values = Values::new();
    values.insert("provider", provider.name().to_owned());
    let plan = reading.plan.as_deref().unwrap_or_default();
    values.insert("plan", plan_label(plan, provider));
    for ([key, reset, reset_at], window, lengths) in windows {
        let window = window.filter(|w| lengths.is_none_or(|l| l.contains(&w.minutes)));
        values.insert(key, window.as_ref().map_or_default(percent));
        let resets = window.and_then(|w| Some((w.resets?, w.minutes)));
        // Once the time has passed, the length of the window is said instead of "now".
        let left = resets.map(|(at, minutes)| {
            if at > now {
                super::view::duration(at - now)
            } else {
                super::view::length(minutes)
            }
        });
        values.insert(reset, left.unwrap_or_default());
        values.insert(
            reset_at,
            resets.and_then(|(at, _)| clock(at)).unwrap_or_default(),
        );
    }
    let buckets = reading.buckets.iter();
    let buckets: Vec<String> = buckets
        .map(|(name, limit)| format!("{name} {}", percent(limit)))
        .collect();
    values.insert("buckets", buckets.join(" · "));
    let balances = reading.balances.iter();
    let balances: Vec<String> = balances
        .map(|b| super::view::money(b.total, &b.currency))
        .collect();
    values.insert("balance", balances.join(" · "));
    values
}

#[cfg(test)]
mod tests {
    use orcxide_core::Limit;
    use orcxide_core::rate_limits::Reading;

    use super::{Provider, Values, render, values};
    use crate::config::Percentage;

    fn of(pairs: &[(&'static str, &str)]) -> Values {
        pairs.iter().map(|&(k, v)| (k, v.to_owned())).collect()
    }

    #[test]
    fn a_template_drops_what_has_nothing_and_keeps_the_rest() {
        let have = of(&[("5h", "40%"), ("7d", ""), ("provider", "Claude")]);
        assert_eq!(
            render("{provider}[ | 5h: {5h}][ | 7d: {7d}] [x] {nope}", &have),
            "Claude | 5h: 40% [x] {nope}"
        );
        assert_eq!(render("a] [b {5h} { {7d}", &have), "a] [b 40% { ");
        assert_eq!(render("[[{7d}]]  é", &have), "[]  é");
    }

    #[test]
    fn the_values_of_a_reading() {
        let window = |minutes, used_percent, resets| Limit {
            minutes,
            used_percent,
            resets,
        };
        let reading = Reading {
            plan: Some("chatgpt_plus".to_owned()),
            session: Some(window(43200, 10.0, Some(1))),
            weekly: Some(window(10080, 25.0, Some(100 + 3 * 3600))),
            ..Reading::default()
        };
        let have = values(Provider::Codex, &reading, Percentage::Remaining, 100);
        assert_eq!(have["plan"], "ChatGPT Plus");
        assert_eq!(
            have["5h"], "",
            "a window of a month is not one of five hours"
        );
        assert_eq!(
            (have["30d"].as_str(), have["30d.reset"].as_str()),
            ("90%", "30d")
        );
        assert_eq!(
            (have["7d"].as_str(), have["7d.reset"].as_str()),
            ("75%", "3h")
        );
        assert_eq!(have["7d.resetAt"].len(), 5);
        assert_eq!((have["fable"].as_str(), have["balance"].as_str()), ("", ""));
    }
}
