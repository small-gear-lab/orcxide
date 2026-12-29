//! Drawing on a picture of a page: what is drawn, what undoes it, what the eraser takes, and the picture that comes
//! of it.
//!
//! Ported from Orca (<https://github.com/stablyai/orca>) at commit ac959917b, from
//! `src/renderer/src/components/browser-pane/annotate/`: `drawing/markup-drawing-model.ts`,
//! `drawing/markup-shape-render.ts`, `drawing/markup-shape-hit-test.ts`, `drawing/markup-gesture.ts` and
//! `capture/markup-screenshot-compose.ts`. Copyright (c) 2026 Lovecast Inc., MIT License: see `licenses/orca-MIT.txt`.

use std::collections::BTreeSet;
use std::f32::consts::PI;
use std::fmt::Write as _;
use std::sync::{Arc, LazyLock};

use resvg::{tiny_skia, usvg};

/// The colors, the first being the one that is drawn with.
pub const COLORS: [&str; 7] = [
    "#ef4444", "#f97316", "#eab308", "#22c55e", "#3b82f6", "#111827", "#ffffff",
];
pub const WIDTHS: [f32; 3] = [2., 4., 8.];
pub const WIDTH: f32 = 4.;
pub const FONT_SIZES: [f32; 5] = [14., 18., 24., 32., 48.];
pub const FONT_SIZE: f32 = 18.;

const HIGHLIGHT_WIDTHS: f32 = 4.;
const HIGHLIGHT_ALPHA: f32 = 0.35;
const ARROW_HEAD_ANGLE: f32 = 0.45;
const ERASER_RADIUS: f32 = 8.;
/// How far an erasing press may travel and stay a click.
const CLICK_SLOP: f32 = 4.;

/// The most the clipboard is given, as Orca holds it.
const MOST_BYTES: usize = 18 * 1024 * 1024;
const MOST_PIXELS: u32 = 32 * 1024 * 1024;
const DOWNSCALES: [f32; 6] = [1., 0.85, 0.7, 0.55, 0.4, 0.3];

pub type Point = (f32, f32);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tool {
    Pen,
    Highlight,
    Arrow,
    Rect,
    Ellipse,
    Text,
    Eraser,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Kind {
    Pen(Vec<Point>),
    Highlight(Vec<Point>),
    Arrow(Point, Point),
    Rect(Point, Point),
    Ellipse(Point, Point),
    Text(Point, String),
}

#[derive(Debug, Clone, PartialEq)]
pub struct Shape {
    pub kind: Kind,
    pub color: &'static str,
    /// The thickness of the line, or the size of the letters of a text.
    pub size: f32,
}

#[derive(Debug, Clone)]
enum Gesture {
    Draw(Shape),
    Erase {
        origin: Point,
        last: Point,
        dragging: bool,
        erased: BTreeSet<usize>,
    },
}

/// What is drawn, with what undo and redo go back and forth between.
#[derive(Debug, Clone, Default)]
pub struct Drawing {
    shapes: Vec<Shape>,
    past: Vec<Vec<Shape>>,
    future: Vec<Vec<Shape>>,
    gesture: Option<Gesture>,
}

impl Drawing {
    fn set(&mut self, shapes: Vec<Shape>) {
        self.past.push(std::mem::replace(&mut self.shapes, shapes));
        self.future.clear();
    }

    pub fn add(&mut self, shape: Shape) {
        let mut shapes = self.shapes.clone();
        shapes.push(shape);
        self.set(shapes);
    }

    /// What is to be seen: without what the held eraser has passed over, with what is being drawn.
    pub fn seen(&self) -> Vec<&Shape> {
        let gone = match &self.gesture {
            Some(Gesture::Erase { erased, .. }) => Some(erased),
            _ => None,
        };
        let kept = self.shapes.iter().enumerate();
        let kept = kept.filter(|(at, _)| gone.is_none_or(|gone| !gone.contains(at)));
        let drawn = match &self.gesture {
            Some(Gesture::Draw(shape)) => Some(shape),
            _ => None,
        };
        kept.map(|(_, shape)| shape).chain(drawn).collect()
    }

    pub const fn is_empty(&self) -> bool {
        self.shapes.is_empty()
    }

    /// Whether clearing would take anything that could be had back.
    pub const fn has_history(&self) -> bool {
        !self.shapes.is_empty() || !self.past.is_empty() || !self.future.is_empty()
    }

    pub const fn can_undo(&self) -> bool {
        !self.past.is_empty() || self.gesture.is_some()
    }

    pub const fn can_redo(&self) -> bool {
        !self.future.is_empty()
    }

    /// Undo what is held before what is kept.
    pub fn undo(&mut self) {
        let held = self.gesture.take().is_some_and(|gesture| match gesture {
            Gesture::Draw(shape) => !has_no_size(&shape),
            Gesture::Erase { erased, .. } => !erased.is_empty(),
        });
        if !held && let Some(before) = self.past.pop() {
            self.future
                .push(std::mem::replace(&mut self.shapes, before));
        }
    }

    pub fn redo(&mut self) {
        if let Some(after) = self.future.pop() {
            self.gesture = None;
            self.past.push(std::mem::replace(&mut self.shapes, after));
        }
    }

    pub fn clear(&mut self) {
        self.gesture = None;
        if !self.shapes.is_empty() {
            self.set(Vec::new());
        }
    }

    /// The pointer goes down at `at` with `tool`, which is not that of text.
    pub fn press(&mut self, tool: Tool, color: &'static str, width: f32, at: Point) {
        // A release that never arrived is taken as given.
        self.release();
        let kind = match tool {
            Tool::Pen => Kind::Pen(vec![at]),
            Tool::Highlight => Kind::Highlight(vec![at]),
            Tool::Arrow => Kind::Arrow(at, at),
            Tool::Rect => Kind::Rect(at, at),
            Tool::Ellipse => Kind::Ellipse(at, at),
            Tool::Text => return,
            Tool::Eraser => {
                // A click takes only what is on top.
                let top = self.shapes.iter().rposition(|shape| touches(shape, at, at));
                self.gesture = Some(Gesture::Erase {
                    origin: at,
                    last: at,
                    dragging: false,
                    erased: top.into_iter().collect(),
                });
                return;
            }
        };
        self.gesture = Some(Gesture::Draw(Shape {
            kind,
            color,
            size: width,
        }));
    }

    pub fn drag(&mut self, to: Point) {
        match &mut self.gesture {
            Some(Gesture::Draw(shape)) => match &mut shape.kind {
                Kind::Pen(points) | Kind::Highlight(points) => points.push(to),
                Kind::Arrow(_, end) | Kind::Rect(_, end) | Kind::Ellipse(_, end) => *end = to,
                Kind::Text(..) => {}
            },
            Some(Gesture::Erase {
                origin,
                last,
                dragging,
                erased,
            }) => {
                if !*dragging && distance(*origin, to) < CLICK_SLOP {
                    return;
                }
                *dragging = true;
                let swept = self.shapes.iter().enumerate();
                erased.extend(
                    swept
                        .filter(|(_, shape)| touches(shape, *last, to))
                        .map(|(at, _)| at),
                );
                *last = to;
            }
            None => {}
        }
    }

    /// The pointer is let go: what was done is one step to undo.
    pub fn release(&mut self) {
        match self.gesture.take() {
            Some(Gesture::Draw(shape)) if !has_no_size(&shape) => self.add(shape),
            Some(Gesture::Erase { erased, .. }) if !erased.is_empty() => {
                let kept = self.shapes.iter().enumerate();
                let kept = kept.filter(|(at, _)| !erased.contains(at));
                self.set(kept.map(|(_, shape)| shape.clone()).collect());
            }
            _ => {}
        }
    }
}

/// A line, box or ellipse that was not moved paints nothing.
fn has_no_size(shape: &Shape) -> bool {
    match &shape.kind {
        Kind::Arrow(from, to) | Kind::Rect(from, to) | Kind::Ellipse(from, to) => from == to,
        _ => false,
    }
}

fn distance(a: Point, b: Point) -> f32 {
    (a.0 - b.0).hypot(a.1 - b.1)
}

/// The two sides of the head of an arrow; none for one without a direction.
fn head(from: Point, to: Point, width: f32) -> Option<[Point; 2]> {
    if from == to {
        return None;
    }
    let angle = (to.1 - from.1).atan2(to.0 - from.0);
    let size = (width * 3.5).max(10.);
    Some([-ARROW_HEAD_ANGLE, ARROW_HEAD_ANGLE].map(|side| {
        let toward = angle + PI + side;
        (
            size.mul_add(toward.cos(), to.0),
            size.mul_add(toward.sin(), to.1),
        )
    }))
}

fn outline_of_rect(from: Point, to: Point) -> Vec<Point> {
    let (left, right) = (from.0.min(to.0), from.0.max(to.0));
    let (top, bottom) = (from.1.min(to.1), from.1.max(to.1));
    vec![
        (left, top),
        (right, top),
        (right, bottom),
        (left, bottom),
        (left, top),
    ]
}

fn outline_of_ellipse(from: Point, to: Point) -> Vec<Point> {
    let (rx, ry) = ((to.0 - from.0).abs() / 2., (to.1 - from.1).abs() / 2.);
    let (cx, cy) = (f32::midpoint(from.0, to.0), f32::midpoint(from.1, to.1));
    // Chords of at most twelve pixels, and at least sixteen of them.
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "bounded"
    )]
    let segments = ((2. * PI * rx.max(ry) / 12.).ceil() as u16).max(16);
    (0..=segments)
        .map(|at| {
            let angle = f32::from(at) / f32::from(segments) * 2. * PI;
            (rx.mul_add(angle.cos(), cx), ry.mul_add(angle.sin(), cy))
        })
        .collect()
}

fn to_segment(point: Point, a: Point, b: Point) -> f32 {
    let (dx, dy) = (b.0 - a.0, b.1 - a.1);
    let length = dx.mul_add(dx, dy * dy);
    let along = if length == 0. {
        0.
    } else {
        ((point.0 - a.0).mul_add(dx, (point.1 - a.1) * dy) / length).clamp(0., 1.)
    };
    distance(point, (along.mul_add(dx, a.0), along.mul_add(dy, a.1)))
}

/// How near the segments `a` and `b` come.
fn between(a: (Point, Point), b: (Point, Point)) -> f32 {
    let cross =
        |o: Point, p: Point, q: Point| (p.0 - o.0).mul_add(q.1 - o.1, -((p.1 - o.1) * (q.0 - o.0)));
    if cross(a.0, a.1, b.0) * cross(a.0, a.1, b.1) < 0.
        && cross(b.0, b.1, a.0) * cross(b.0, b.1, a.1) < 0.
    {
        return 0.;
    }
    to_segment(a.0, b.0, b.1)
        .min(to_segment(a.1, b.0, b.1))
        .min(to_segment(b.0, a.0, a.1))
        .min(to_segment(b.1, a.0, a.1))
}

fn near(sweep: (Point, Point), path: &[Point]) -> f32 {
    let alone = match path {
        [only] => to_segment(*only, sweep.0, sweep.1),
        _ => f32::INFINITY,
    };
    path.windows(2)
        .map(|pair| between(sweep, (pair[0], pair[1])))
        .fold(alone, f32::min)
}

/// Whether the eraser, moved from `from` to `to`, passes over `shape`.
fn touches(shape: &Shape, from: Point, to: Point) -> bool {
    let sweep = (from, to);
    let size = shape.size;
    let (paths, half): (Vec<Vec<Point>>, f32) = match &shape.kind {
        Kind::Pen(points) => (vec![points.clone()], (size / 2.).max(1.)),
        Kind::Highlight(points) => (vec![points.clone()], size * HIGHLIGHT_WIDTHS / 2.),
        Kind::Arrow(a, b) => {
            let head = head(*a, *b, size).map(|[left, right]| vec![left, *b, right]);
            (
                std::iter::once(vec![*a, *b]).chain(head).collect(),
                size / 2.,
            )
        }
        Kind::Rect(a, b) => (vec![outline_of_rect(*a, *b)], size / 2.),
        Kind::Ellipse(a, b) => (vec![outline_of_ellipse(*a, *b)], size / 2.),
        Kind::Text(..) => {
            let Some(ink) = tree(&svg(&[shape], (1., 1.))) else {
                return false;
            };
            let Some(area) = ink.root().abs_stroke_bounding_box() else {
                return false;
            };
            let inside = (area.left()..=area.right()).contains(&from.0)
                && (area.top()..=area.bottom()).contains(&from.1);
            let outline = outline_of_rect((area.left(), area.top()), (area.right(), area.bottom()));
            return inside || near(sweep, &outline) <= ERASER_RADIUS;
        }
    };
    paths
        .iter()
        .any(|path| near(sweep, path) <= half + ERASER_RADIUS)
}

fn escaped(text: &str) -> String {
    let mut out = String::new();
    for character in text.chars().filter(|c| !c.is_control()) {
        match character {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            character => out.push(character),
        }
    }
    out
}

/// The `shapes` over nothing, on a screen of `size`.
fn svg(shapes: &[&Shape], size: (f32, f32)) -> String {
    let mut out = format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"{}\" height=\"{}\">",
        size.0, size.1
    );
    for shape in shapes {
        let Shape {
            color, size: width, ..
        } = shape;
        let line = |width: f32| {
            format!(
                "fill=\"none\" stroke=\"{color}\" stroke-width=\"{width}\" stroke-linecap=\"round\" \
                 stroke-linejoin=\"round\""
            )
        };
        let points = |points: &[Point]| {
            let said: Vec<String> = points.iter().map(|(x, y)| format!("{x},{y}")).collect();
            said.join(" ")
        };
        // Writing to a string does not fail.
        let _ = match &shape.kind {
            Kind::Pen(path) | Kind::Highlight(path) => {
                let highlight = matches!(shape.kind, Kind::Highlight(_));
                let width = if highlight {
                    width * HIGHLIGHT_WIDTHS
                } else {
                    *width
                };
                let alpha = if highlight { HIGHLIGHT_ALPHA } else { 1. };
                match path.as_slice() {
                    // A tap still leaves a dot.
                    [(x, y)] => write!(
                        out,
                        "<circle cx=\"{x}\" cy=\"{y}\" r=\"{}\" fill=\"{color}\" opacity=\"{alpha}\"/>",
                        (width / 2.).max(1.)
                    ),
                    path => write!(
                        out,
                        "<polyline points=\"{}\" {} opacity=\"{alpha}\"/>",
                        points(path),
                        line(width)
                    ),
                }
            }
            Kind::Arrow(from, to) => {
                let head = head(*from, *to, *width).map_or_else(String::new, |[left, right]| {
                    format!(
                        "<polyline points=\"{}\" {}/>",
                        points(&[left, *to, right]),
                        line(*width)
                    )
                });
                write!(
                    out,
                    "<polyline points=\"{}\" {}/>{head}",
                    points(&[*from, *to]),
                    line(*width)
                )
            }
            Kind::Rect(from, to) => write!(
                out,
                "<polyline points=\"{}\" {}/>",
                points(&outline_of_rect(*from, *to)),
                line(*width)
            ),
            Kind::Ellipse(from, to) => write!(
                out,
                "<ellipse cx=\"{}\" cy=\"{}\" rx=\"{}\" ry=\"{}\" {}/>",
                f32::midpoint(from.0, to.0),
                f32::midpoint(from.1, to.1),
                (to.0 - from.0).abs() / 2.,
                (to.1 - from.1).abs() / 2.,
                line(*width)
            ),
            Kind::Text((x, y), text) => {
                // A halo keeps the letters legible over a busy page.
                let halo = if *color == "#ffffff" {
                    "stroke=\"#000000\" stroke-opacity=\"0.65\""
                } else {
                    "stroke=\"#ffffff\" stroke-opacity=\"0.85\""
                };
                // The point is the top of the letters; the line they stand on is so much below.
                let base = width.mul_add(0.8, *y);
                write!(
                    out,
                    "<text x=\"{x}\" y=\"{base}\" font-family=\"sans-serif\" font-weight=\"600\" \
                     font-size=\"{width}\" fill=\"{color}\" {halo} stroke-width=\"{}\" \
                     stroke-linejoin=\"round\" paint-order=\"stroke\">{}</text>",
                    (width / 6.).max(2.),
                    escaped(text)
                )
            }
        };
    }
    out.push_str("</svg>");
    out
}

/// The fonts of the machine, with one of them for "sans-serif".
static FONTS: LazyLock<Arc<usvg::fontdb::Database>> = LazyLock::new(|| {
    let mut fonts = usvg::fontdb::Database::new();
    fonts.load_system_fonts();
    let sans = ["Noto Sans", "DejaVu Sans", "Liberation Sans", "Arial"];
    let has = |name: &&str| {
        let query = usvg::fontdb::Query {
            families: &[usvg::fontdb::Family::Name(name)],
            ..usvg::fontdb::Query::default()
        };
        fonts.query(&query).is_some()
    };
    if let Some(name) = sans.into_iter().find(has) {
        fonts.set_sans_serif_family(name);
    }
    Arc::new(fonts)
});

fn tree(svg: &str) -> Option<usvg::Tree> {
    static RESOLVER: LazyLock<usvg::FontdbResolver> =
        LazyLock::new(|| usvg::FontdbResolver::new(|| FONTS.clone()));
    let resolvers = usvg::Resolvers {
        font: &*RESOLVER,
        ..usvg::Resolvers::default()
    };
    usvg::Tree::from_str(svg, &usvg::Options::default(), &resolvers).ok()
}

/// A count of pixels of a picture, at least one.
#[expect(
    clippy::cast_possible_truncation,
    clippy::cast_sign_loss,
    reason = "bounded"
)]
const fn pixels(length: f32) -> u32 {
    length.round().clamp(1., 32_767.) as u32
}

/// The `shapes` of a screen of `size`, drawn `scale` as large, over nothing.
fn layer(shapes: &[&Shape], size: (f32, f32), scale: f32) -> Option<tiny_skia::Pixmap> {
    let mut drawn = tiny_skia::Pixmap::new(pixels(size.0 * scale), pixels(size.1 * scale))?;
    let tree = tree(&svg(shapes, size))?;
    let scaled = tiny_skia::Transform::from_scale(scale, scale);
    resvg::render(&tree, scaled, &mut drawn.as_mut());
    Some(drawn)
}

/// What is drawn, as the window draws a picture: blue, green, red and alpha, not multiplied by it.
pub fn overlay(shapes: &[&Shape], size: (f32, f32), scale: f32) -> Option<image::RgbaImage> {
    let drawn = layer(shapes, size, scale)?;
    let bgra = drawn.pixels().iter().flat_map(|pixel| {
        let pixel = pixel.demultiply();
        [pixel.blue(), pixel.green(), pixel.red(), pixel.alpha()]
    });
    image::RgbaImage::from_raw(drawn.width(), drawn.height(), bgra.collect())
}

fn png(picture: &image::RgbaImage) -> Result<Vec<u8>, image::ImageError> {
    let mut out = std::io::Cursor::new(Vec::new());
    picture.write_to(&mut out, image::ImageFormat::Png)?;
    Ok(out.into_inner())
}

/// The picture of the page, `base` as PNG, with what was drawn on it where it was shown `size` large. As PNG no
/// larger than the clipboard takes.
pub fn compose(base: &[u8], shapes: &[&Shape], size: (f32, f32)) -> Option<Vec<u8>> {
    let base = image::load_from_memory(base).ok()?.to_rgba8();
    // As many pixels as the picture has, at least those of the screen and at most four for one.
    let had = u16::try_from(base.width()).map(f32::from).ok()?;
    let area = size.0 * size.1;
    let most = u16::try_from(MOST_PIXELS >> 16).map(f32::from).ok()? * 65_536.;
    let scale = (had / size.0).clamp(1., 4.).min((most / area).sqrt());
    let (width, height) = (pixels(size.0 * scale), pixels(size.1 * scale));
    let filter = image::imageops::FilterType::Triangle;
    let mut composed = if (width, height) == base.dimensions() {
        base
    } else {
        image::imageops::resize(&base, width, height, filter)
    };
    let drawn = layer(shapes, size, scale)?;
    for (under, over) in composed.pixels_mut().zip(drawn.pixels()) {
        // The layer is multiplied by its alpha; the page under it is opaque.
        let left = 255 - u16::from(over.alpha());
        let mix = |under: u8, over: u8| {
            let under = (u16::from(under) * left + 127) / 255;
            u8::try_from(under + u16::from(over)).unwrap_or(u8::MAX)
        };
        under.0 = [
            mix(under.0[0], over.red()),
            mix(under.0[1], over.green()),
            mix(under.0[2], over.blue()),
            255,
        ];
    }
    let mut smallest = None;
    for step in DOWNSCALES {
        let written = if step < 1. {
            let (width, height) = (width, height);
            #[expect(clippy::cast_precision_loss, reason = "bounded")]
            let scaled = |side: u32| pixels(side as f32 * step);
            png(&image::imageops::resize(
                &composed,
                scaled(width),
                scaled(height),
                filter,
            ))
        } else {
            png(&composed)
        };
        let written = written.ok()?;
        let fits = written.len() <= MOST_BYTES;
        smallest = Some(written);
        if fits {
            break;
        }
    }
    smallest
}

#[cfg(test)]
mod tests {
    use super::{COLORS, Drawing, Kind, Shape, Tool, compose, overlay};

    fn drawn(drawing: &mut Drawing, tool: Tool, from: (f32, f32), to: (f32, f32)) {
        drawing.press(tool, COLORS[0], 4., from);
        drawing.drag(to);
        drawing.release();
    }

    #[test]
    fn each_stroke_is_one_step_to_undo_and_redo() {
        let mut drawing = Drawing::default();
        drawn(&mut drawing, Tool::Pen, (0., 0.), (10., 10.));
        drawn(&mut drawing, Tool::Rect, (20., 20.), (60., 60.));
        // A box that was not dragged out is nothing, and no step.
        drawing.press(Tool::Rect, COLORS[0], 4., (5., 5.));
        drawing.release();
        assert_eq!(drawing.seen().len(), 2);
        drawing.undo();
        assert_eq!(drawing.seen().len(), 1);
        drawing.redo();
        assert_eq!(drawing.seen().len(), 2);
        drawing.clear();
        assert_eq!((drawing.seen().len(), drawing.has_history()), (0, true));
        drawing.undo();
        assert_eq!(drawing.seen().len(), 2);
        // Undo while the pointer is held takes back only what it is drawing.
        drawing.press(Tool::Pen, COLORS[0], 4., (0., 0.));
        drawing.drag((3., 3.));
        drawing.undo();
        drawing.release();
        assert_eq!(drawing.seen().len(), 2);
    }

    #[test]
    fn the_eraser_takes_the_top_one_with_a_click_and_all_it_is_swept_over() {
        let mut drawing = Drawing::default();
        drawn(&mut drawing, Tool::Pen, (0., 50.), (100., 50.));
        drawn(&mut drawing, Tool::Highlight, (0., 50.), (100., 50.));
        drawn(&mut drawing, Tool::Ellipse, (200., 0.), (300., 100.));
        // The middle of an ellipse has no ink.
        drawing.press(Tool::Eraser, COLORS[0], 4., (250., 50.));
        drawing.release();
        assert_eq!(drawing.seen().len(), 3);
        drawing.press(Tool::Eraser, COLORS[0], 4., (50., 50.));
        drawing.release();
        assert_eq!(drawing.seen().len(), 2);
        assert!(matches!(drawing.seen()[0].kind, Kind::Pen(_)));
        drawing.press(Tool::Eraser, COLORS[0], 4., (50., 0.));
        drawing.drag((50., 100.));
        drawing.drag((200., 50.));
        drawing.release();
        assert_eq!(drawing.seen().len(), 0);
        drawing.undo();
        assert_eq!(drawing.seen().len(), 2);
    }

    #[test]
    fn what_is_drawn_is_in_the_picture_where_it_was_drawn() {
        let page = image::RgbaImage::from_pixel(200, 100, image::Rgba([0, 0, 0, 255]));
        let mut base = std::io::Cursor::new(Vec::new());
        page.write_to(&mut base, image::ImageFormat::Png)
            .expect("written");
        let line = Shape {
            kind: Kind::Pen(vec![(10., 25.), (90., 25.)]),
            color: "#22c55e",
            size: 8.,
        };
        // Shown half as large as it is.
        let out = compose(&base.into_inner(), &[&line], (100., 50.)).expect("composed");
        let out = image::load_from_memory(&out).expect("read").to_rgba8();
        assert_eq!(out.dimensions(), (200, 100));
        assert_eq!(out.get_pixel(100, 50).0, [0x22, 0xc5, 0x5e, 255]);
        assert_eq!(out.get_pixel(100, 10).0, [0, 0, 0, 255]);
        // Blue, green, red for the window.
        let shown = overlay(&[&line], (100., 50.), 1.).expect("drawn");
        assert_eq!(shown.get_pixel(50, 25).0, [0x5e, 0xc5, 0x22, 255]);
        assert_eq!(shown.get_pixel(50, 5).0[3], 0);
    }

    #[test]
    fn a_text_is_drawn_and_can_be_erased() {
        let mut drawing = Drawing::default();
        drawing.add(Shape {
            kind: Kind::Text((10., 10.), "<a & b>".to_owned()),
            color: COLORS[0],
            size: 32.,
        });
        let shown = overlay(&drawing.seen(), (200., 60.), 1.).expect("drawn");
        // A machine without fonts draws no letters.
        if shown.pixels().any(|pixel| pixel.0[3] > 0) {
            drawing.press(Tool::Eraser, COLORS[0], 4., (20., 25.));
            drawing.release();
            assert_eq!(drawing.seen().len(), 0);
        }
    }
}
