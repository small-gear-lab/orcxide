// Ported from Orca (<https://github.com/stablyai/orca>) at commit ac959917bc5a:
//   src/shared/native-chat/transcript/folding/native-chat-user-message-fold.ts
//   src/renderer/src/components/native-chat/messages/rows/NativeChatUserMessageFold.tsx
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! A long message of the user is folded, until asked for in full.

use gpui_kit::component::Sizable as _;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::*;

use crate::i18n::tr;

const MAX_UNFOLDED_LINES: usize = 8;
const MAX_UNFOLDED_LENGTH: usize = 600;
/// The height that a folded message is clipped to.
const FOLDED: Pixels = px(176.);

/// Whether a message of these words may fold. Whether it does is for its height to say, once laid out.
pub(super) fn folds(words: &str) -> bool {
    words.chars().count() > MAX_UNFOLDED_LENGTH || words.split('\n').count() > MAX_UNFOLDED_LINES
}

/// The words of a long message, clipped until the button under them is pressed.
#[derive(IntoElement)]
pub(super) struct Folded {
    pub(super) index: usize,
    pub(super) words: AnyElement,
}

impl RenderOnce for Folded {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let index = self.index;
        let open = window.use_keyed_state(("unfolded", index), cx, |_, _| false);
        // A long text may still fit, as in a wide window: then there is nothing to show in full.
        let fits = window.use_keyed_state(("fits", index), cx, |_, _| false);
        let shown = *open.read(cx);
        let folded = !shown && !*fits.read(cx);
        let measured = div()
            .on_children_prepainted({
                let fits = fits.clone();
                move |bounds, window, cx| {
                    let height: Pixels = bounds.iter().map(|b| b.size.height).sum();
                    let now = height <= FOLDED;
                    if *fits.read(cx) != now {
                        let fits = fits.clone();
                        window.defer(cx, move |_, cx| {
                            fits.update(cx, |fits, cx| {
                                *fits = now;
                                cx.notify();
                            });
                        });
                    }
                }
            })
            .child(self.words);
        let clip = div().debug_selector(move || format!("fold-{index}"));
        let clip = if folded {
            clip.max_h(FOLDED).overflow_hidden()
        } else {
            clip
        };
        let button = (!*fits.read(cx)).then(|| {
            let label = if shown {
                tr("Show less")
            } else {
                tr("Show full message")
            };
            div()
                .flex()
                .justify_end()
                .debug_selector(move || format!("unfold-{index}"))
                .child(
                    Button::new(("unfold", index))
                        .ghost()
                        .xsmall()
                        .label(label)
                        .on_click(move |_, _, cx| {
                            open.update(cx, |open, cx| {
                                *open = !*open;
                                cx.notify();
                            });
                        }),
                )
        });
        div()
            .flex()
            .flex_col()
            .child(clip.child(measured))
            .children(button)
    }
}

#[cfg(test)]
mod tests {
    use super::folds;

    #[test]
    fn only_long_messages_fold() {
        assert!(!folds("one\ntwo"));
        assert!(!folds(&"line\n".repeat(7)));
        assert!(folds(&"line\n".repeat(8)));
        assert!(folds(&"a".repeat(601)));
        assert!(!folds(&"a".repeat(600)));
    }
}
