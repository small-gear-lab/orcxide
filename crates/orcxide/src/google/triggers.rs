// Which new mail and coming meetings start a bot's automation follows Orca (https://github.com/stablyai/orca), commit
// 544803b9c:
//   src/shared/automation-google-triggers.ts
//   src/main/google/google-trigger-match.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! New mail and coming meetings of an account, as events that start automations.

use jiff::Timestamp;
use serde_json::Value;

use super::api::Api;
use super::scopes::Service;
use crate::bot_tool_oauth::encoded;
use crate::github::Event;

/// The most mail that one look takes.
const MAIL: usize = 25;
/// The most minutes before a meeting that can be asked for.
pub const MOST_MINUTES: u32 = 24 * 60;

/// What a rule listens for.
#[derive(Debug, Default)]
pub struct Mail<'a> {
    /// Sender addresses or domains; only mail whose sender the domain check of Gmail passed.
    pub from: &'a [String],
    /// Addresses it went to.
    pub to: &'a [String],
    pub label: Option<&'a str>,
}

impl Api<'_> {
    /// The mail of the last day that `rule` takes, one event for each.
    pub fn new_mail(&self, rule: &Mail) -> Result<Vec<Event>, String> {
        let mut query = vec!["newer_than:1d".to_owned()];
        let any = |key: &str, list: &[String]| {
            let each: Vec<String> = list.iter().map(|one| format!("{key}:{one}")).collect();
            (!each.is_empty()).then(|| format!("{{{}}}", each.join(" ")))
        };
        query.extend(any("from", rule.from));
        query.extend(any("to", rule.to));
        query.extend(rule.label.map(|label| format!("label:\"{label}\"")));
        let url = format!(
            "{}/messages?maxResults={MAIL}&q={}",
            self.host.ends.gmail,
            encoded(&query.join(" "))
        );
        let listed = self.get(Service::Gmail, &url)?;
        let mut found = Vec::new();
        for one in listed["messages"].as_array().into_iter().flatten() {
            let Some(id) = one["id"].as_str() else {
                continue;
            };
            let url = format!(
                "{}/messages/{}?format=metadata&metadataHeaders=From&metadataHeaders=To&metadataHeaders=Cc\
                 &metadataHeaders=Subject&metadataHeaders=Authentication-Results",
                self.host.ends.gmail,
                encoded(id)
            );
            let message = self.get(Service::Gmail, &url)?;
            found.extend(mail_event(&message, rule));
        }
        Ok(found)
    }

    /// The meetings of `calendar` that start within `minutes`, one event for each start.
    pub fn coming(&self, calendar: &str, minutes: u32, now: i64) -> Result<Vec<Event>, String> {
        let at = |second: i64| {
            Timestamp::from_second(second)
                .map(|time| time.to_string())
                .map_err(|error| error.to_string())
        };
        let url = format!(
            "{}/calendars/{}/events?singleEvents=true&orderBy=startTime&maxResults=50&timeMin={}&timeMax={}",
            self.host.ends.calendar,
            encoded(calendar),
            encoded(&at(now)?),
            encoded(&at(now + i64::from(minutes) * 60)?),
        );
        let listed = self.get(Service::Calendar, &url)?;
        let items = listed["items"].as_array().into_iter().flatten();
        Ok(items
            .filter_map(|item| meeting(item, minutes, now))
            .collect())
    }
}

/// The address in `From: Dana <dana@example.com>`, in small letters.
fn address(said: &str) -> String {
    let inside = said
        .rsplit_once('<')
        .and_then(|(_, rest)| rest.split_once('>'));
    inside
        .map_or(said, |(address, _)| address)
        .trim()
        .to_ascii_lowercase()
}

/// An entry with `@` is one address; without, a domain and what is under it.
fn matches(address: &str, wanted: &str) -> bool {
    let wanted = wanted.to_ascii_lowercase();
    if wanted.contains('@') {
        return address == wanted;
    }
    let domain = address.rsplit_once('@').map_or("", |(_, domain)| domain);
    domain == wanted || domain.ends_with(&format!(".{wanted}"))
}

/// The values of the headers of a message that are called `wanted`, in the order they are in.
fn values<'a>(headers: &'a [Value], wanted: &'static str) -> impl Iterator<Item = &'a str> {
    let named = headers.iter().filter(move |header| {
        header["name"]
            .as_str()
            .is_some_and(|name| name.eq_ignore_ascii_case(wanted))
    });
    named.filter_map(|header| header["value"].as_str())
}

fn mail_event(message: &Value, rule: &Mail) -> Option<Event> {
    let id = message["id"].as_str()?;
    let thread = message["threadId"].as_str()?;
    let headers = message["payload"]["headers"].as_array()?;
    let first = |wanted| values(headers, wanted).next().unwrap_or_default();
    if !rule.from.is_empty() {
        let sender = address(first("From"));
        // A forged sender must never start a run: the first such header is the one that Gmail wrote.
        let checked = first("Authentication-Results");
        let verified = checked.starts_with("mx.google.com") && checked.contains("dmarc=pass");
        if !verified || !rule.from.iter().any(|wanted| matches(&sender, wanted)) {
            return None;
        }
    }
    if !rule.to.is_empty() {
        let went = format!("{},{}", first("To"), first("Cc"));
        let mut to = went.split(',').map(address);
        if !to.any(|one| rule.to.iter().any(|wanted| matches(&one, wanted))) {
            return None;
        }
    }
    Some(Event {
        key: format!("gmail:{id}"),
        url: format!("https://mail.google.com/mail/#all/{thread}"),
        // What `contains=` looks in is the subject.
        text: first("Subject").to_owned(),
        label: None,
        projects: Vec::new(),
    })
}

/// A meeting that starts within `minutes`. One of a whole day has no start to be before.
fn meeting(item: &Value, minutes: u32, now: i64) -> Option<Event> {
    let id = item["id"].as_str()?;
    let start: Timestamp = item["start"]["dateTime"].as_str()?.parse().ok()?;
    let start = start.as_second();
    if item["status"] == "cancelled" || start < now || start - i64::from(minutes) * 60 > now {
        return None;
    }
    Some(Event {
        key: format!("calendar:{id}:{start}:{minutes}"),
        url: item["htmlLink"].as_str().unwrap_or_default().to_owned(),
        text: item["summary"].as_str().unwrap_or_default().to_owned(),
        label: None,
        projects: Vec::new(),
    })
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn a_sender_that_the_domain_check_did_not_pass_starts_nothing() {
        let message = |from: &str, checked: &str| {
            json!({"id": "m", "threadId": "t", "payload": {"headers": [
                {"name": "From", "value": from},
                {"name": "Authentication-Results", "value": checked},
                {"name": "Authentication-Results", "value": "mx.google.com; dmarc=pass"}]}})
        };
        let from = ["example.com".to_owned()];
        let rule = Mail {
            from: &from,
            ..Mail::default()
        };
        let passed = "mx.google.com; dkim=pass; dmarc=pass";
        assert!(mail_event(&message("a@mail.example.com", passed), &rule).is_some());
        for (sender, checked) in [
            ("a@example.com", "mx.google.com; dmarc=fail"),
            ("a@example.com", "evil.example; dmarc=pass"),
            ("a@notexample.com", passed),
            ("a@example.com <b@evil.com>", passed),
        ] {
            assert!(
                mail_event(&message(sender, checked), &rule).is_none(),
                "{sender} {checked}"
            );
        }
    }
}
