//! The picture of the usage of Claude or Codex to share: a card, shown in a dialog, copied as an image.
//!
//! Ported from Orca (<https://github.com/stablyai/orca>, commit ac959917b):
//! `src/renderer/src/components/stats/{ShareUsageButton,ShareUsageCard,share-card-utils}.tsx`.
//! Copyright (c) 2026 Lovecast Inc., MIT License: see `licenses/orca-MIT.txt`.

use std::fmt::Write as _;
use std::sync::Arc;

use gpui_kit::*;
use jiff::civil::Date;
use orcxide_core::usage_history::{Range, Report, Source, Tokens};

use super::view::{money, tokens};
use crate::i18n::{tr, trf};
use crate::workbench::Workbench;
use crate::workbench::dialog::button;

const WIDTH: f32 = 480.;
const HEIGHT: f32 = 430.;
const PAGE: &str = "github.com/small-gear-lab/orcxide";

/// The card that the dialog shows.
pub(in crate::workbench) struct Share {
    svg: String,
    preview: Arc<Image>,
    copied: bool,
    failed: bool,
    /// What the post of "Share on X" says.
    post: String,
}

fn escaped(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

struct Card(String);

impl Card {
    fn text(&mut self, x: f32, y: f32, size: u8, color: &str, more: &str, text: &str) {
        let _ = write!(
            self.0,
            r#"<text x="{x}" y="{y}" font-size="{size}" fill="{color}" {more}>{}</text>"#,
            escaped(text)
        );
    }

    fn block(&mut self, x: f32, y: f32, width: f32, height: f32, radius: u8, fill: &str) {
        let _ = write!(
            self.0,
            r#"<rect x="{x}" y="{y}" width="{width}" height="{height}" rx="{radius}" fill="{fill}"/>"#
        );
    }
}

/// The parts of a day's tokens, from the top of its bar down, with their names and colors.
const fn parts(source: Source, t: &Tokens) -> [(&'static str, u64, &'static str); 4] {
    let (blue, green, amber, purple) = ("#38bdf8", "#34d399", "#fbbf24", "#d946ef");
    match source {
        Source::Claude => [
            ("Cache write", t.cache_write, purple),
            ("Cache read", t.cache_read, amber),
            ("Output", t.output, green),
            ("Input", t.input, blue),
        ],
        // Codex's input holds what was cached, and its output what was reasoned.
        _ => [
            ("Input", t.input.saturating_sub(t.cache_read), blue),
            ("Output", t.output.saturating_sub(t.reasoning), green),
            ("Cached input", t.cache_read, amber),
            ("Reasoning output", t.reasoning, purple),
        ],
    }
}

const fn range_label(range: Range) -> &'static str {
    match range {
        Range::Week => "Last 7 days",
        Range::Month => "Last 30 days",
        Range::Quarter => "Last 90 days",
        Range::All => "All time",
    }
}

/// The days the card is of, as one says them.
fn dates(range: Range, today: Date) -> String {
    let end = crate::dates::day_year(today.to_datetime(jiff::civil::Time::midnight()));
    let back = match range {
        Range::Week => 6,
        Range::Month => 29,
        Range::Quarter => 89,
        Range::All => return trf("Through {}", &[&end]),
    };
    let start = today.saturating_sub(jiff::Span::new().days(back));
    let start = crate::dates::day(start.to_datetime(jiff::civil::Time::midnight()));
    format!("{start} – {end}")
}

const fn total(source: Source, t: &Tokens) -> u64 {
    match source {
        Source::Claude => t.input + t.output + t.cache_read + t.cache_write,
        _ => t.total,
    }
}

#[expect(clippy::cast_precision_loss, reason = "pixels")]
fn card(source: Source, report: &Report, range: Range, today: Date) -> String {
    let provider = if source == Source::Claude {
        "Claude"
    } else {
        "Codex"
    };
    let summary = &report.summary;
    let mut card = Card(format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="{WIDTH}" height="{HEIGHT}" viewBox="0 0 {WIDTH} {HEIGHT}" font-family="Helvetica Neue, Arial, Liberation Sans, DejaVu Sans, Noto Sans, sans-serif"><defs><linearGradient id="g" x1="0" y1="0" x2="1" y2="1"><stop offset="0" stop-color="#111111"/><stop offset="0.5" stop-color="#0a0a0a"/><stop offset="1" stop-color="#0d0d1a"/></linearGradient></defs><rect width="{WIDTH}" height="{HEIGHT}" rx="16" fill="url(#g)"/>"##
    ));
    card.text(28., 42., 14, "#fafafa", r#"font-weight="600""#, "orcxide");
    card.text(28., 56., 10, "#777777", "", &trf("{} Usage", &[provider]));
    let end = r#"text-anchor="end""#;
    card.text(452., 46., 11, "#a1a1a1", end, tr(range_label(range)));
    card.text(28., 76., 11, "#777777", "", &dates(range, today));
    let model = summary.top_model.clone().filter(|m| !m.is_empty());
    let boxes = [
        (money(summary.cost), "Est. cost", "#93b4ff"),
        (
            tokens(total(source, &summary.tokens)),
            "Total tokens",
            "#fafafa",
        ),
        (
            model.unwrap_or_else(|| tr("n/a").to_owned()),
            "Top model",
            "#fafafa",
        ),
    ];
    for (at, (value, label, color)) in [0., 1., 2.].into_iter().zip(boxes) {
        let x = 144.0_f32.mul_add(at, 28.);
        card.block(x, 90., 136., 52., 10, "#171a24");
        let size = if label == "Top model" { 12 } else { 16 };
        // What is longer than its box is cut.
        let value: String = value.chars().take(20).collect();
        card.text(x + 12., 113., size, color, r#"font-weight="600""#, &value);
        card.text(x + 12., 131., 10, "#888888", "", tr(label));
    }
    card.text(
        28.,
        166.,
        11,
        "#777777",
        r#"font-weight="500""#,
        &tr("Daily tokens").to_uppercase(),
    );
    let turns = if source == Source::Claude {
        "{} sessions · {} turns"
    } else {
        "{} sessions · {} events"
    };
    let counted = [summary.sessions.to_string(), summary.turns.to_string()];
    let counted = trf(turns, &[&counted[0], &counted[1]]);
    card.text(452., 166., 10, "#666666", end, &counted);
    let days = &report.days[report.days.len().saturating_sub(10)..];
    let most = days
        .iter()
        .map(|(_, t)| parts(source, t).iter().map(|p| p.1).sum::<u64>())
        .max();
    let most = most.unwrap_or_default().max(1) as f32;
    let step = 424. / days.len().max(1) as f32;
    let middle = r#"text-anchor="middle""#;
    let mut x = 28.;
    for (day, t) in days {
        let center = x + step / 2.;
        card.text(
            center,
            184.,
            8,
            "#666666",
            middle,
            &tokens(total(source, t)),
        );
        let mut bottom = 312.;
        for (_, value, color) in parts(source, t).into_iter().rev() {
            if value > 0 {
                let height = (value as f32 / most * 120.).round().max(1.);
                bottom -= height;
                card.block(step.mul_add(0.2, x), bottom, step * 0.6, height, 0, color);
            }
        }
        let label = format!("{:02}-{:02}", day.month(), day.day());
        card.text(center, 326., 9, "#777777", middle, &label);
        x += step;
    }
    let mut x = 28.;
    for (name, _, color) in parts(source, &Tokens::default()) {
        card.block(x, 341., 6., 6., 3, color);
        card.text(x + 11., 347., 9, "#777777", "", tr(name));
        x += 104.;
    }
    card.block(28., 366., 424., 1., 0, "#1c1c1c");
    let input = trf("{} input", &[&tokens(summary.tokens.input)]);
    card.text(28., 392., 12, "#999999", "", &input);
    let output = trf("{} output", &[&tokens(summary.tokens.output)]);
    card.text(150., 392., 12, "#999999", "", &output);
    card.text(452., 392., 11, "#999999", end, PAGE);
    card.0.push_str("</svg>");
    card.0
}

/// The card at twice its size, as a PNG.
fn png(svg: &str) -> Option<Vec<u8>> {
    let fonts = resvg::usvg::FontdbResolver::system();
    let resolvers = resvg::usvg::Resolvers {
        font: &fonts,
        ..resvg::usvg::Resolvers::default()
    };
    let options = resvg::usvg::Options::default();
    let tree = resvg::usvg::Tree::from_str(svg, &options, &resolvers).ok()?;
    let size = tree.size().to_int_size().scale_by(2.)?;
    let mut pixels = resvg::tiny_skia::Pixmap::new(size.width(), size.height())?;
    let scale = resvg::tiny_skia::Transform::from_scale(2., 2.);
    resvg::render(&tree, scale, &mut pixels.as_mut());
    pixels.encode_png().ok()
}

impl Workbench {
    pub(super) fn open_share(&mut self, source: Source, cx: &mut Context<Self>) {
        let Some(report) = self.stats.reports.get(&source) else {
            return;
        };
        let range = self.stats.range;
        let svg = card(source, report, range, jiff::ZonedDateTime::now().date());
        let said = match range {
            Range::Week => "last 7 days",
            Range::Month => "last 30 days",
            Range::Quarter => "last 90 days",
            Range::All => "all-time",
        };
        let provider = if source == Source::Claude {
            "Claude"
        } else {
            "Codex"
        };
        // In English, as Orca posts it.
        let post = format!(
            "My {said} {provider} usage via orcxide\n\n{} tokens · {} est. cost\n\n{PAGE}",
            tokens(total(source, &report.summary.tokens)),
            money(report.summary.cost)
        );
        let preview = Image::from_bytes(ImageFormat::Svg, svg.clone().into_bytes());
        self.stats.share = Some(Share {
            svg,
            preview: Arc::new(preview),
            copied: false,
            failed: false,
            post,
        });
        cx.notify();
    }

    fn close_share(&mut self, cx: &mut Context<Self>) {
        self.stats.share = None;
        cx.notify();
    }

    fn copy_share(&self, cx: &Context<Self>) {
        let Some(svg) = self.stats.share.as_ref().map(|share| share.svg.clone()) else {
            return;
        };
        let drawn = cx.background_spawn(async move { png(&svg) });
        cx.spawn(async move |this, cx| {
            let drawn = drawn.await;
            let _ = this.update(cx, |this, cx| {
                let Some(bytes) = drawn else {
                    if let Some(share) = &mut this.stats.share {
                        share.failed = true;
                    }
                    cx.notify();
                    return;
                };
                let image = Image::from_bytes(ImageFormat::Png, bytes);
                cx.write_to_clipboard(ClipboardItem::new_image(&image));
                if let Some(share) = &mut this.stats.share {
                    share.copied = true;
                }
                cx.notify();
                // "Copied" is said for two seconds, as in Orca.
                cx.spawn(async move |this, cx| {
                    let two = std::time::Duration::from_secs(2);
                    cx.background_executor().timer(two).await;
                    let _ = this.update(cx, |this, cx| {
                        if let Some(share) = &mut this.stats.share {
                            share.copied = false;
                            cx.notify();
                        }
                    });
                })
                .detach();
            });
        })
        .detach();
    }

    pub(in crate::workbench) fn share_view(&self, cx: &Context<Self>) -> Option<AnyElement> {
        let share = self.stats.share.as_ref()?;
        let post = share.post.clone();
        let copy = if share.copied { "Copied" } else { "Copy image" };
        let buttons = div()
            .flex()
            .gap_2()
            .child(
                button("share-copy", tr(copy), true, cx)
                    .debug_selector(|| "share-copy".to_owned())
                    .on_click(cx.listener(|this, _, _, cx| this.copy_share(cx))),
            )
            .child(
                button("share-x", tr("Share on X"), false, cx).on_click(cx.listener(
                    move |_, _, _, cx| {
                        let query: String =
                            url::form_urlencoded::byte_serialize(post.as_bytes()).collect();
                        let query = query.replace('+', "%20");
                        cx.open_url(&format!("https://x.com/intent/post?text={query}"));
                    },
                )),
            )
            .child(
                button("share-close", tr("Close"), false, cx)
                    .debug_selector(|| "share-close".to_owned())
                    .on_click(cx.listener(|this, _, _, cx| this.close_share(cx))),
            );
        Some(
            div()
                .flex()
                .flex_col()
                .items_center()
                .gap_3()
                .child(
                    img(Arc::clone(&share.preview))
                        .w(px(WIDTH * 0.9))
                        .h(px(HEIGHT * 0.9)),
                )
                .child(buttons)
                .children(share.failed.then(|| div().child(tr("Failed to copy"))))
                .into_any_element(),
        )
    }
}

#[cfg(test)]
mod tests {
    use orcxide_core::usage_history::{Range, Report, Source, Tokens};

    use super::{card, png};

    #[test]
    fn the_card_says_the_figures_and_becomes_a_picture() {
        let mut report = Report::default();
        report.summary.tokens.input = 1_500;
        report.summary.tokens.total = 1_500;
        report.summary.top_model = Some("<a&b>".to_owned());
        let day = jiff::civil::date(2026, 6, 20);
        report.days.push((
            day,
            Tokens {
                input: 1_500,
                total: 1_500,
                ..Tokens::default()
            },
        ));
        let svg = card(Source::Codex, &report, Range::Week, day);
        assert!(svg.contains("Codex Usage"), "{svg}");
        assert!(svg.contains("1.5k input"), "{svg}");
        assert!(svg.contains("&lt;a&amp;b&gt;"), "{svg}");
        let bytes = png(&svg).expect("a picture");
        assert_eq!(&bytes[..4], b"\x89PNG");
    }
}
