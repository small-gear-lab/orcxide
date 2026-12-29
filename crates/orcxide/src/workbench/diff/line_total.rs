//! How many lines the branch adds and takes away, and how many of them are of tests and of generated files.
//!
//! Ported from Orca (<https://github.com/stablyai/orca>) at commit ac959917bc5a:
//! `src/renderer/src/components/right-sidebar/source-control/panel/branch-line-total-chip.tsx`,
//! `src/shared/git/status/git-branch-line-total.ts`, `test-code-path.ts` and `generated-code-path.ts`.
//! Copyright (c) 2026 Lovecast Inc., MIT License: see `licenses/orca-MIT.txt`.

use std::path::Path;
use std::sync::LazyLock;

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::hover_card::HoverCard;
use gpui_kit::*;
use orcxide_core::{ChangedFile, Scope, changed_files};
use regex::Regex;

use crate::i18n::tr;

/// Lines added and taken away.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(super) struct Lines {
    added: usize,
    removed: usize,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(super) struct Total {
    all: Lines,
    test: Lines,
    generated: Lines,
}

fn any(patterns: &[&str]) -> Regex {
    Regex::new(&format!("(?i)(?:{})", patterns.join("|"))).expect("a pattern that is valid")
}

fn test_path(path: &str) -> bool {
    static OF_ANY_CASE: LazyLock<Regex> = LazyLock::new(|| {
        any(&[
            r"(?:^|[/\\])(?:__mocks__|__snapshots__|__tests__|cypress|e2e|spec|tests?|testdata)[/\\]",
            r"(?:\.(?:test|spec)\.[^./\\]+|[-_](?:test|spec)s?\.[^./\\]+|(?:^|[/\\])test_[^./\\]*\.py|(?:^|[/\\])conftest\.py|(?:^|[/\\])tests\.py|\.snap)$",
        ])
    });
    static OF_ITS_CASE: LazyLock<Regex> = LazyLock::new(|| {
        Regex::new(r"(?:Test|Tests|Spec)\.(?:java|kt|kts|scala|groovy|cs|swift|php|rb)$")
            .expect("a pattern that is valid")
    });
    OF_ANY_CASE.is_match(path) || OF_ITS_CASE.is_match(path)
}

fn generated_path(path: &str) -> bool {
    static GENERATED: LazyLock<Regex> = LazyLock::new(|| {
        any(&[
            r"(?:^|[/\\])(?:__generated__|__pycache__|\.next|\.nuxt|coverage|dist|generated|node_modules|vendor)[/\\]",
            r"(?:^|[/\\])(?:bun\.lockb?|cargo\.lock|composer\.lock|flake\.lock|gemfile\.lock|go\.sum|gradle\.lockfile|mix\.lock|npm-shrinkwrap\.json|package-lock\.json|packages\.lock\.json|pipfile\.lock|pnpm-lock\.yaml|poetry\.lock|pubspec\.lock|uv\.lock|yarn\.lock)$",
            r"(?:\.(?:generated|designer)\.[^./\\]+|[._](?:pb|pb2|pb2_grpc)\.(?:[^./\\]+\.)*[^./\\]+|[._]gen\.[^./\\]+|_generated\.[^./\\]+|\.(?:g|freezed)\.dart|\.min\.(?:js|css|mjs)|\.(?:js|css|mjs)\.map|\.snap)$",
        ])
    });
    GENERATED.is_match(path)
}

impl Total {
    /// That of the branch of `directory`; nothing without a base to compare with.
    pub(super) fn of_branch(directory: &Path) -> Self {
        changed_files(directory, Scope::Branch).map_or_else(|_| Self::default(), |f| Self::of(&f))
    }

    pub(super) fn of(files: &[ChangedFile]) -> Self {
        let mut total = Self::default();
        for file in files {
            let (added, removed) = file.lines.unwrap_or_default();
            let add = |to: &mut Lines| {
                to.added += added;
                to.removed += removed;
            };
            add(&mut total.all);
            // A generated file counts as that, wherever it lies.
            if generated_path(&file.path) {
                add(&mut total.generated);
            } else if test_path(&file.path) {
                add(&mut total.test);
            }
        }
        total
    }

    /// The lines that are neither of tests nor generated.
    const fn source(self) -> Lines {
        Lines {
            added: self.all.added - self.test.added - self.generated.added,
            removed: self.all.removed - self.test.removed - self.generated.removed,
        }
    }
}

fn pair(lines: Lines, cx: &App) -> Div {
    div()
        .flex()
        .gap_1p5()
        .child(
            div()
                .text_color(cx.theme().success)
                .child(format!("+{}", lines.added)),
        )
        .child(
            div()
                .text_color(cx.theme().danger)
                .child(format!("-{}", lines.removed)),
        )
}

/// The total, with where the lines are on hovering it; nothing when the branch changes no line.
pub(super) fn chip(total: Total, cx: &App) -> Option<AnyElement> {
    let Lines { added, removed } = total.all;
    if added == 0 && removed == 0 {
        return None;
    }
    let shown = div()
        .debug_selector(|| "branch-line-total".to_owned())
        .flex()
        .gap_1()
        .children((added > 0).then(|| {
            div()
                .text_color(cx.theme().success)
                .child(format!("+{added}"))
        }))
        .children((removed > 0).then(|| {
            div()
                .text_color(cx.theme().danger)
                .child(format!("-{removed}"))
        }));
    let card = HoverCard::new("branch-line-total-card")
        .trigger(shown)
        .content(move |_, _, cx| {
            let row = |label: &'static str, lines: Lines, cx: &App| {
                div()
                    .flex()
                    .justify_between()
                    .gap_4()
                    .child(
                        div()
                            .text_color(cx.theme().muted_foreground)
                            .child(tr(label)),
                    )
                    .child(pair(lines, cx))
            };
            let generated = total.generated != Lines::default();
            div()
                .flex()
                .flex_col()
                .gap_1p5()
                .w_56()
                .text_xs()
                .child(
                    div()
                        .text_sm()
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(tr("Code breakdown")),
                )
                .child(
                    div()
                        .text_color(cx.theme().muted_foreground)
                        .child(tr("Lines of code")),
                )
                .child(row("Source", total.source(), cx))
                .child(row("Tests", total.test, cx))
                .children(generated.then(|| row("Generated", total.generated, cx)))
        });
    Some(card.into_any_element())
}

#[cfg(test)]
mod tests {
    use super::{Total, generated_path, test_path};
    use orcxide_core::ChangedFile;

    #[test]
    fn tests_and_generated_files_are_told_by_their_paths() {
        for path in [
            "tests/a.rs",
            "x/Chip.test.tsx",
            "handler_test.go",
            "a/FooTest.java",
        ] {
            assert!(test_path(path), "{path}");
        }
        for path in ["src/latest.kt", "Contest.java", "specs/x.md", "src/a.rs"] {
            assert!(!test_path(path), "{path}");
        }
        for path in ["Cargo.lock", "dist/a.js", "a.pb.gw.go", "app.min.js"] {
            assert!(generated_path(path), "{path}");
        }
        assert!(!generated_path("build/a.rs"));
    }

    #[test]
    fn a_generated_test_counts_as_generated() {
        let file = |path: &str, lines| ChangedFile {
            path: path.to_owned(),
            status: 'M',
            lines: Some(lines),
        };
        let total = Total::of(&[
            file("a.rs", (3, 1)),
            file("tests/b.rs", (5, 0)),
            file("__snapshots__/c.snap", (7, 2)),
        ]);
        assert_eq!((total.source().added, total.source().removed), (3, 1));
        assert_eq!((total.test.added, total.generated.added), (5, 7));
    }
}
