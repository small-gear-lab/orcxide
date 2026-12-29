//! Drawing the pictures of the output, over the cells they cover.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use gpui_kit::*;
use orcxide_terminal::{Picture, Session, Slice, Snapshot};

use super::TerminalView;

/// A part of a picture that one frame shows.
pub(super) struct Shown {
    slice: Slice,
    /// How many columns and rows the whole picture is drawn over.
    columns: f32,
    rows: f32,
    /// The picture is fitted into those, not stretched over them.
    fitted: bool,
    /// The pixels of the picture.
    pixels: (u32, u32),
    image: Arc<RenderImage>,
}

/// The pictures that were drawn last, as the window keeps them.
#[derive(Default)]
pub(super) struct Images(HashMap<u32, Arc<RenderImage>>);

impl Images {
    /// What `snapshot` shows of pictures. Those it no longer shows are let go.
    pub(super) fn shown(
        &mut self,
        snapshot: &Snapshot,
        session: &Session,
        window: &mut Window,
        cx: &mut App,
    ) -> Vec<Shown> {
        let mut parts = Vec::new();
        let mut seen = HashSet::new();
        for &slice in &snapshot.pictures {
            let Some(placed) = session.picture(slice.id) else {
                continue;
            };
            seen.insert(slice.id);
            let image = self
                .0
                .entry(slice.id)
                .or_insert_with(|| rendered(&placed.picture));
            parts.push(Shown {
                slice,
                columns: placed.columns,
                rows: placed.rows,
                fitted: placed.boxed.is_some(),
                pixels: (placed.picture.width, placed.picture.height),
                image: image.clone(),
            });
        }
        // The lower first, and of two as high the newer on top.
        parts.sort_by_key(|part| (part.slice.z, part.slice.id));
        self.0.retain(|id, image| {
            let keep = seen.contains(id);
            if !keep {
                cx.drop_image(image.clone(), Some(window));
            }
            keep
        });
        parts
    }

    /// Let go of all of them.
    fn clear(&mut self, cx: &mut App) {
        for (_, image) in self.0.drain() {
            cx.drop_image(image, None);
        }
    }
}

/// Let the pictures go with the terminal.
pub(super) fn drop_with(cx: &Context<TerminalView>) {
    cx.on_release(|this, cx| this.images.clear(cx)).detach();
}

/// The picture as GPUI draws it: blue before red.
fn rendered(picture: &Picture) -> Arc<RenderImage> {
    let mut pixels = picture.rgba.clone();
    for pixel in pixels.as_chunks_mut::<4>().0 {
        pixel.swap(0, 2);
    }
    let buffer = image::RgbaImage::from_raw(picture.width, picture.height, pixels)
        // The size and the pixels of a picture agree.
        .unwrap_or_default();
    Arc::new(RenderImage::new(vec![image::Frame::new(buffer)]))
}

/// Paint what lies below the text, or what lies over it.
pub(super) fn paint(
    parts: &[Shown],
    below: bool,
    origin: Point<Pixels>,
    cell: gpui_kit::Size<Pixels>,
    window: &mut Window,
) {
    for part in parts.iter().filter(|part| (part.slice.z < 0) == below) {
        let slice = part.slice;
        let across = |columns: u16| cell.width * f32::from(columns);
        let down = |rows: u16| cell.height * f32::from(rows);
        let row = origin.y + down(slice.row);
        let run = Bounds::new(
            point(origin.x + across(slice.column), row),
            size(across(slice.width), cell.height),
        );
        #[allow(clippy::cast_precision_loss)]
        let left = origin.x + cell.width * slice.start as f32;
        let mut whole = Bounds::new(
            point(left, row - down(slice.line)),
            size(cell.width * part.columns, cell.height * part.rows),
        );
        if part.fitted {
            #[allow(clippy::cast_precision_loss)]
            let (wide, high) = (part.pixels.0.max(1) as f32, part.pixels.1.max(1) as f32);
            let scale =
                (f32::from(whole.size.width) / wide).min(f32::from(whole.size.height) / high);
            let fit = size(px(wide * scale), px(high * scale));
            whole.origin.x += (whole.size.width - fit.width) / 2.0;
            whole.origin.y += (whole.size.height - fit.height) / 2.0;
            whole.size = fit;
        }
        let visible = run.intersect(&whole);
        if visible.size.width <= px(0.0) || visible.size.height <= px(0.0) {
            continue;
        }
        // Fails only for a picture that the window cannot hold.
        let _ = window.paint_image(
            visible,
            whole,
            Corners::default(),
            part.image.clone(),
            0,
            false,
        );
    }
}
