// The boxes of the chart of disk use are ported from Orca (https://github.com/stablyai/orca), commit ac959917b:
//   src/renderer/src/components/status-bar/workspace-storage/overview/workspace-space-layout.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! Where each thing of a chart of sizes goes: the larger it is, the larger its box.

/// Under this share of the whole, things are put together in one box.
const SMALL: f64 = 0.01;

/// The least room, in pixels, for a name and for a size in a box, borders and padding counted.
const CHROME: f32 = 18.;
const LINE: f32 = 13.75;
const NAME_WIDTH: f32 = 32.;
const SIZE_WIDTH: f32 = 44.;

/// One thing of the chart, by where it is in the list it came from; `None` is the box of the small ones.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Item {
    pub of: Option<usize>,
    pub bytes: u64,
    /// How many are in it.
    pub holds: usize,
}

/// A box, in hundredths of the chart.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Rect {
    pub item: Item,
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Label {
    None,
    Name,
    NameAndSize,
}

#[allow(clippy::cast_precision_loss)]
const fn part(bytes: u64) -> f64 {
    bytes as f64
}

fn total(items: &[Item]) -> f64 {
    items.iter().map(|item| part(item.bytes)).sum()
}

/// The things of `sizes` that take room, the small ones together. `keep` stays by itself.
fn grouped(sizes: &[u64], keep: Option<usize>) -> Vec<Item> {
    let items: Vec<Item> = sizes
        .iter()
        .enumerate()
        .filter(|(_, bytes)| **bytes > 0)
        .map(|(at, &bytes)| Item {
            of: Some(at),
            bytes,
            holds: 1,
        })
        .collect();
    let least = total(&items) * SMALL;
    let small = |item: &&Item| part(item.bytes) < least && item.of != keep;
    let (few, bytes) = items
        .iter()
        .filter(small)
        .fold((0, 0), |(few, bytes), item| (few + 1, bytes + item.bytes));
    if few < 2 || items.iter().all(|item| part(item.bytes) < least) {
        return items;
    }
    let mut kept: Vec<Item> = items.iter().filter(|i| !small(i)).copied().collect();
    kept.push(Item {
        of: None,
        bytes,
        holds: few,
    });
    kept
}

/// Where to cut a list in two of about the same size.
fn halves(items: &[Item]) -> usize {
    let target = total(items) / 2.;
    let (mut running, mut cut) = (0., 0);
    for (at, item) in items.iter().enumerate() {
        let next = running + part(item.bytes);
        if at > 0 && (target - running).abs() < (target - next).abs() {
            break;
        }
        (running, cut) = (next, at + 1);
    }
    cut.clamp(1, items.len() - 1)
}

#[allow(clippy::cast_possible_truncation)]
fn place(items: &[Item], [x, y, width, height]: [f32; 4], aspect: f32, out: &mut Vec<Rect>) {
    if width <= 0. || height <= 0. {
        return;
    }
    if let [item] = items {
        let item = *item;
        out.push(Rect {
            item,
            x,
            y,
            width,
            height,
        });
        return;
    }
    if items.is_empty() {
        return;
    }
    let (first, second) = items.split_at(halves(items));
    let share = (total(first) / total(items)) as f32;
    // The chart is wider than high: a hundredth of its width is more pixels.
    if width * aspect >= height {
        let cut = width * share;
        place(first, [x, y, cut, height], aspect, out);
        place(second, [x + cut, y, width - cut, height], aspect, out);
    } else {
        let cut = height * share;
        place(first, [x, y, width, cut], aspect, out);
        place(second, [x, y + cut, width, height - cut], aspect, out);
    }
}

/// The boxes of `sizes` in a chart `aspect` times as wide as it is high, the largest first and the small ones last.
pub fn layout(sizes: &[u64], keep: Option<usize>, aspect: f32) -> Vec<Rect> {
    let mut items = grouped(sizes, keep);
    items.sort_by_key(|item| (item.of.is_none(), std::cmp::Reverse(item.bytes)));
    let mut out = Vec::new();
    place(&items, [0., 0., 100., 100.], aspect, &mut out);
    out
}

/// What a box of this size in pixels has room to say.
pub fn label(width: f32, height: f32) -> Label {
    let (width, height) = (width - CHROME, height - CHROME);
    if width < NAME_WIDTH || height < LINE {
        Label::None
    } else if width >= SIZE_WIDTH && height >= 2.0f32.mul_add(LINE, 2.) {
        Label::NameAndSize
    } else {
        Label::Name
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn larger_things_get_larger_boxes_and_small_ones_share_one() {
        let rects = layout(&[20, 600, 0, 400, 1, 2], None, 2.);
        let of: Vec<_> = rects.iter().map(|r| r.item.of).collect();
        assert_eq!(of, [Some(1), Some(3), Some(0), None]);
        assert_eq!((rects[3].item.holds, rects[3].item.bytes), (2, 3));
        let area: f32 = rects.iter().map(|r| r.width * r.height).sum();
        assert!((area - 10_000.).abs() < 1.);
        // The one that is inspected keeps its box.
        assert_eq!(layout(&[1000, 1, 2], Some(1), 1.).len(), 3);
        assert_eq!(layout(&[0, 0], None, 1.), []);
    }

    #[test]
    fn a_box_says_what_fits() {
        assert_eq!(label(40., 100.), Label::None);
        assert_eq!(label(55., 32.), Label::Name);
        assert_eq!(label(100., 50.), Label::NameAndSize);
    }
}
