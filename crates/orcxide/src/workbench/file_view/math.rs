//! Formulas of a Markdown document, typeset by `RaTeX` as pictures.

use std::collections::HashMap;
use std::hash::{DefaultHasher, Hash as _, Hasher as _};
use std::sync::{Arc, Mutex, PoisonError};

use gpui_kit::component::text::{
    InlineElement, InlineRenderContext, MarkdownExtensions, MarkdownNode, MarkdownParseContext,
    MarkdownPlugin,
};
use gpui_kit::*;
use markdown::mdast::Node;
use ratex_layout::{LayoutOptions, layout, to_display_list};
use ratex_svg::{SvgColorSyntax, SvgOptions, render_to_svg_with_color_syntax};
use ratex_types::color::Color;
use ratex_types::math_style::MathStyle;

/// The room around a formula, in pixels.
const PADDING: f32 = 1.0;
/// So many pictures are kept before they are all made again.
const KEPT: usize = 500;

/// A typeset formula: an SVG document and its size in pixels.
#[derive(Debug, Clone)]
pub(super) struct Formula {
    pub(super) svg: String,
    pub(super) width: f32,
    pub(super) height: f32,
    /// From its top to the line of the text.
    pub(super) baseline: f32,
}

/// Typeset `tex` for a text of `size` pixels in `color`; `None` when it is no formula that can be read.
#[allow(clippy::cast_possible_truncation)]
pub(super) fn typeset(tex: &str, display: bool, size: f32, color: Rgba) -> Option<Formula> {
    let options = LayoutOptions {
        style: if display {
            MathStyle::Display
        } else {
            MathStyle::Text
        },
        color: Color {
            r: color.r,
            g: color.g,
            b: color.b,
            a: color.a,
        },
        ..LayoutOptions::default()
    };
    let nodes = ratex_parser::parse(tex).ok()?;
    let list = to_display_list(&layout(&nodes, &options));
    let svg = render_to_svg_with_color_syntax(
        &list,
        &SvgOptions {
            font_size: f64::from(size),
            padding: f64::from(PADDING),
            embed_glyphs: true,
            ..SvgOptions::default()
        },
        SvgColorSyntax::Rgb,
    );
    let pixels = |em: f64| 2.0f32.mul_add(PADDING, em as f32 * size);
    Some(Formula {
        svg,
        width: pixels(list.width),
        height: pixels(list.height + list.depth),
        baseline: (list.height as f32).mul_add(size, PADDING),
    })
}

type Key = (String, bool, u32, u32);
type Picture = Option<(Arc<Image>, f32, f32, f32)>;

/// The picture of a formula, made once: it is asked for at every frame.
fn picture(tex: &str, display: bool, size: f32, color: Rgba) -> Picture {
    static MADE: Mutex<Option<HashMap<Key, Picture>>> = Mutex::new(None);
    let key = (tex.to_owned(), display, size.to_bits(), u32::from(color));
    let new = || {
        let formula = typeset(tex, display, size, color)?;
        let image = Image::from_bytes(ImageFormat::Svg, formula.svg.into_bytes());
        Some((
            Arc::new(image),
            formula.width,
            formula.height,
            formula.baseline,
        ))
    };
    let mut kept = MADE.lock().unwrap_or_else(PoisonError::into_inner);
    let made = kept.get_or_insert_default();
    if made.len() >= KEPT {
        made.clear();
    }
    let picture = made.entry(key).or_insert_with(new).clone();
    drop(kept);
    picture
}

struct Tex(String);

/// The size and the colour of the text a formula stands in.
fn look(window: &Window) -> (f32, Rgba) {
    let style = window.text_style();
    let size = style.font_size.to_pixels(window.rem_size());
    (f32::from(size), style.color.into())
}

struct Inline;

impl MarkdownPlugin for Inline {
    fn name(&self) -> &'static str {
        "inline-math"
    }

    fn parse(&self, node: &Node, _: &MarkdownParseContext<'_>) -> Option<MarkdownNode> {
        let Node::InlineMath(math) = node else {
            return None;
        };
        let written = format!("${}$", math.value);
        let node = MarkdownNode::new(self.name(), Tex(math.value.clone()));
        Some(node.text(written.clone()).markdown(written))
    }

    fn render_inline(
        &self,
        node: &MarkdownNode,
        _: &InlineRenderContext,
        window: &mut Window,
        _: &mut App,
    ) -> Option<InlineElement> {
        let tex = &node.data::<Tex>()?.0;
        let (size, color) = look(window);
        // What cannot be typeset is shown as it is written.
        let (image, width, height, baseline) = picture(tex, false, size, color)?;
        let shown = img(ImageSource::Image(image)).w(px(width)).h(px(height));
        Some(InlineElement::new(shown).with_baseline(px(baseline)))
    }
}

struct Block;

impl MarkdownPlugin for Block {
    fn is_block(&self) -> bool {
        true
    }

    fn name(&self) -> &'static str {
        "math"
    }

    fn parse(&self, node: &Node, _: &MarkdownParseContext<'_>) -> Option<MarkdownNode> {
        let Node::Math(math) = node else {
            return None;
        };
        let written = format!("$$\n{}\n$$", math.value);
        let node = MarkdownNode::new(self.name(), Tex(math.value.clone()));
        Some(node.text(written.clone()).markdown(written))
    }

    fn render(&self, node: &MarkdownNode, window: &mut Window, _: &mut App) -> impl IntoElement {
        let (size, color) = look(window);
        let tex = node.data::<Tex>().map_or("", |tex| tex.0.as_str());
        // A formula that is wider than its place is scrolled along.
        let mut hasher = DefaultHasher::new();
        tex.hash(&mut hasher);
        let shown = div()
            .id(("formula", hasher.finish()))
            .debug_selector(|| "formula".to_owned())
            .w_full()
            .flex()
            .py_2()
            .overflow_x_scroll();
        match picture(tex, true, size * 1.2, color) {
            Some((image, width, height, _)) => shown.child(
                div()
                    .mx_auto()
                    .flex_none()
                    .child(img(ImageSource::Image(image)).w(px(width)).h(px(height))),
            ),
            None => shown.child(node.as_text().to_owned()),
        }
    }
}

/// The formulas of a document, typeset.
pub(in crate::workbench) fn extensions() -> MarkdownExtensions {
    MarkdownExtensions::default().plugin(Inline).plugin(Block)
}

#[cfg(test)]
mod tests {
    use gpui_kit::rgb;

    use super::typeset;

    #[test]
    fn a_formula_is_drawn_and_nonsense_is_not() {
        let formula =
            typeset(r"\frac{a}{b} + \sqrt{2}", true, 16.0, rgb(0x0020_2020)).expect("formula");
        assert!(formula.svg.starts_with("<svg") && formula.svg.contains("<path"));
        assert!(formula.width > 30.0 && formula.height > 20.0);
        assert!(typeset(r"\nosuchcommand{", false, 16.0, rgb(0)).is_none());
    }
}
