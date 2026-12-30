//! A split or a closed pane can move, as in Orca: the room a pane gains is uncovered in 180 ms. The terminals take
//! their final size at once, so a program is told its size once.

use std::time::Duration;

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::{
    Animation, AnimationExt as _, AnyElement, Context, InteractiveElement as _, IntoElement as _,
    ParentElement as _, Styled as _, div, relative,
};

use super::Workbench;
use crate::layout::{Direction, Id, Node};

/// How long a pane takes, and how, as in Orca: `cubic-bezier(0.22, 0.7, 0.25, 1)`.
const TAKES: Duration = Duration::from_millis(180);

/// The pane that is being uncovered.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Motion {
    pub(super) pane: Id,
    pub(super) direction: Direction,
    /// The cover leaves towards the left or top edge; otherwise towards the right or bottom one.
    pub(super) to_start: bool,
    /// The part of the pane that is covered at first.
    pub(super) share: f32,
    /// Tells one motion from the next one of the same pane.
    run: u64,
}

/// The direction of the split that holds `pane` as a child, and whether it is the first one there.
pub(super) fn place_of(node: &Node, pane: Id) -> Option<(Direction, bool)> {
    let Node::Split {
        direction,
        children,
        ..
    } = node
    else {
        return None;
    };
    children
        .iter()
        .position(|child| *child == Node::Pane(pane))
        .map_or_else(
            || children.iter().find_map(|child| place_of(child, pane)),
            |at| Some((*direction, at == 0)),
        )
}

/// Fast at first and slow at the end.
fn eased(at: f32) -> f32 {
    1.0 - (1.0 - at).powi(3)
}

impl Workbench {
    /// Uncover `share` of the pane, when the setting asks for it and motion is not to be reduced.
    pub(super) fn move_split(
        &mut self,
        pane: Id,
        direction: Direction,
        to_start: bool,
        share: f32,
        cx: &Context<Self>,
    ) {
        if !self.terminal.animate_splits || cx.reduce_motion() {
            return;
        }
        let run = self.windows.split_motion.map_or(0, |motion| motion.run) + 1;
        self.windows.split_motion = Some(Motion {
            pane,
            direction,
            to_start,
            share,
            run,
        });
        let over = cx.background_executor().timer(TAKES);
        cx.spawn(async move |this, cx| {
            over.await;
            // A window that is gone has nothing left to clear.
            let _ = this.update(cx, |this, cx| {
                if this
                    .windows
                    .split_motion
                    .is_some_and(|motion| motion.run == run)
                {
                    this.windows.split_motion = None;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// What lies over a pane while it is uncovered.
    pub(super) fn split_cover(&self, pane: Id, cx: &Context<Self>) -> Option<AnyElement> {
        let motion = self
            .windows
            .split_motion
            .filter(|motion| motion.pane == pane)?;
        let cover = div().absolute().bg(cx.theme().background);
        let cover = match (motion.direction, motion.to_start) {
            (Direction::Right, true) => cover.left_0().top_0().bottom_0(),
            (Direction::Right, false) => cover.right_0().top_0().bottom_0(),
            (Direction::Down, true) => cover.top_0().left_0().right_0(),
            (Direction::Down, false) => cover.bottom_0().left_0().right_0(),
        };
        let animation = Animation::new(TAKES).with_easing(eased);
        let cover =
            cover.with_animation(("split-motion", motion.run), animation, move |cover, at| {
                let left = relative(motion.share * (1.0 - at));
                match motion.direction {
                    Direction::Right => cover.w(left),
                    Direction::Down => cover.h(left),
                }
            });
        Some(
            div()
                .absolute()
                .inset_0()
                .debug_selector(|| "split-cover".to_owned())
                .child(cover)
                .into_any_element(),
        )
    }
}
