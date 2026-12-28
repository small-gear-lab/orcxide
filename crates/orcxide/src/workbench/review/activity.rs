// Ported from Orca (https://github.com/stablyai/orca), commit ac959917bc5a:
//   src/renderer/src/components/github-item-dialog/discuss-item/conversation-tab-timeline.tsx
//   src/renderer/src/components/github-item-dialog/discuss-item/conversation-tab-activity.tsx
//   src/renderer/src/components/github-item-dialog/discuss-item/issue-conversation-entries.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! The activity of an issue: what happened to it, in words, among what was said on it.

use std::ops::Range;

use gpui_kit::assets::IconName;
use gpui_kit::component::{ActiveTheme as _, Icon, Sizable as _};
use gpui_kit::*;
use jiff::Timestamp;

use crate::github::timeline::{Event, Happened, Linked};
use crate::i18n::{tr, trf};
use crate::workbench::Workbench;
use crate::workbench::past::time_ago;

/// A piece of a sentence: its text, whether it stands out, and the address it opens.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Piece {
    text: String,
    strong: bool,
    url: Option<String>,
}

fn plain(text: &str) -> Piece {
    Piece {
        text: text.to_owned(),
        strong: false,
        url: None,
    }
}

const fn strong(text: String) -> Piece {
    Piece {
        text,
        strong: true,
        url: None,
    }
}

fn target(linked: Option<&Linked>) -> Option<Piece> {
    let linked = linked?;
    let number = linked.number.to_string();
    let mut text = if linked.pull {
        trf("PR #{}", &[&number])
    } else {
        trf("issue #{}", &[&number])
    };
    if !linked.title.is_empty() {
        text = format!("{text} {}", linked.title);
    }
    Some(Piece {
        text,
        strong: true,
        url: Some(linked.url.clone()),
    })
}

/// The sentence of an event, with `<actor/>` and the like where its names go.
fn template(what: &Happened) -> &'static str {
    match what {
        Happened::Assigned(_) => tr("<actor/> assigned <assignee/>"),
        Happened::Unassigned(_) => tr("<actor/> unassigned <assignee/>"),
        Happened::CrossReferenced(Some(_)) => tr("<actor/> mentioned this in <target/>"),
        Happened::CrossReferenced(None) => tr("<actor/> mentioned this"),
        Happened::Closed { reason, by } => match (reason.as_deref(), by.is_some()) {
            (Some("completed"), true) => tr("<actor/> closed this as completed in <target/>"),
            (Some("completed"), false) => tr("<actor/> closed this as completed"),
            (Some("not_planned"), true) => tr("<actor/> closed this as not planned in <target/>"),
            (Some("not_planned"), false) => tr("<actor/> closed this as not planned"),
            (_, true) => tr("<actor/> closed this in <target/>"),
            (_, false) => tr("<actor/> closed this"),
        },
        Happened::Reopened => tr("<actor/> reopened this"),
        Happened::Moved { from, to, project } => {
            match (from.is_some(), to.is_some(), project.is_some()) {
                (true, true, true) => tr("<actor/> moved this from <from/> to <to/> in <project/>"),
                (true, true, false) => tr("<actor/> moved this from <from/> to <to/>"),
                (false, true, true) => tr("<actor/> moved this to <to/> in <project/>"),
                (false, true, false) => tr("<actor/> moved this to <to/>"),
                (true, false, true) => tr("<actor/> moved this from <from/> in <project/>"),
                (true, false, false) => tr("<actor/> moved this from <from/>"),
                (false, false, true) => tr("<actor/> moved this in <project/>"),
                (false, false, false) => tr("<actor/> moved this"),
            }
        }
    }
}

/// What goes where the sentence says `<name/>`.
fn named(event: &Event, name: &str) -> Option<Piece> {
    let some = |value: &Option<String>| value.clone().map(strong);
    match (name, &event.what) {
        ("actor", _) => Some(strong(event.actor.clone())),
        ("assignee", Happened::Assigned(who) | Happened::Unassigned(who)) => Some(strong(
            who.clone().unwrap_or_else(|| tr("someone").to_owned()),
        )),
        ("target", Happened::CrossReferenced(linked)) => target(linked.as_ref()),
        ("target", Happened::Closed { by, .. }) => target(by.as_ref()),
        ("from", Happened::Moved { from, .. }) => some(from),
        ("to", Happened::Moved { to, .. }) => some(to),
        ("project", Happened::Moved { project, .. }) => some(project),
        _ => None,
    }
}

/// The sentence in pieces. The order of the names is that of the language.
pub(super) fn pieces(event: &Event, template: &str) -> Vec<Piece> {
    let mut pieces = Vec::new();
    let mut rest = template;
    while let Some((before, after)) = rest.split_once('<') {
        let Some((name, after)) = after.split_once("/>") else {
            break;
        };
        pieces.extend((!before.is_empty()).then(|| plain(before)));
        pieces.extend(named(event, name));
        rest = after;
    }
    pieces.extend((!rest.is_empty()).then(|| plain(rest)));
    pieces
}

/// How long ago `when` was.
pub(in crate::workbench) fn since(when: &str) -> String {
    let seconds = |at: Timestamp| u64::try_from(at.as_second()).unwrap_or_default();
    when.parse::<Timestamp>().map_or_else(
        |_| String::new(),
        |then| time_ago(seconds(then), seconds(Timestamp::now())),
    )
}

pub(super) fn row(index: usize, event: &Event, cx: &Context<Workbench>) -> Div {
    let icon = match event.what {
        Happened::Assigned(_) => IconName::UserPlus,
        Happened::Unassigned(_) => IconName::UserMinus,
        Happened::Closed { .. } => IconName::CircleCheck,
        Happened::Reopened => IconName::CircleDot,
        Happened::Moved { .. } => IconName::MoveRight,
        Happened::CrossReferenced(_) => IconName::Link2,
    };
    let strong = HighlightStyle {
        color: Some(cx.theme().foreground),
        font_weight: Some(FontWeight::MEDIUM),
        ..HighlightStyle::default()
    };
    let mut text = String::new();
    let mut highlights: Vec<(Range<usize>, HighlightStyle)> = Vec::new();
    let mut links: Vec<(Range<usize>, String)> = Vec::new();
    for piece in pieces(event, template(&event.what)) {
        let range = text.len()..text.len() + piece.text.len();
        text.push_str(&piece.text);
        if let Some(url) = piece.url {
            let underline = Some(UnderlineStyle {
                thickness: px(1.),
                ..UnderlineStyle::default()
            });
            highlights.push((
                range.clone(),
                HighlightStyle {
                    underline,
                    ..strong
                },
            ));
            links.push((range, url));
        } else if piece.strong {
            highlights.push((range, strong));
        }
    }
    text.push_str("  ");
    text.push_str(&since(&event.when));
    let (ranges, urls): (Vec<_>, Vec<_>) = links.into_iter().unzip();
    let sentence = InteractiveText::new(
        ("item-activity", index),
        StyledText::new(text).with_highlights(highlights),
    )
    .on_click(ranges, move |clicked, _, cx| {
        if let Some(url) = urls.get(clicked).filter(|url| url.starts_with("https://")) {
            cx.open_url(url);
        }
    });
    div()
        .debug_selector(move || format!("item-activity-{index}"))
        .flex()
        .flex_none()
        .items_start()
        .gap_2()
        .text_color(cx.theme().muted_foreground)
        .child(Icon::new(icon).small())
        .child(div().flex_1().min_w_0().child(sentence))
}

#[cfg(test)]
mod tests {
    use super::{Event, Happened, pieces, plain, strong};

    #[test]
    fn the_names_go_where_the_sentence_of_the_language_puts_them() {
        let event = Event {
            id: "A_1".to_owned(),
            actor: "ann".to_owned(),
            when: String::new(),
            what: Happened::Assigned(Some("bea".to_owned())),
        };
        assert_eq!(
            pieces(&event, "<assignee/> by <actor/>."),
            [
                strong("bea".to_owned()),
                plain(" by "),
                strong("ann".to_owned()),
                plain(".")
            ]
        );
    }
}
