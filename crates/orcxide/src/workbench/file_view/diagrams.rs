// Mermaid diagrams of a Markdown preview are ported from Orca (https://github.com/stablyai/orca), commit ac959917b:
//   src/renderer/src/components/editor/diagrams/MermaidBlock.tsx
//   src/renderer/src/components/editor/markdown-preview/render-tree/use-markdown-preview-components.tsx
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! A `mermaid` block of code, drawn by `mmdc` of mermaid-cli as a Mermaid file is, in the preview and in what is
//! exported from it.

use std::collections::HashMap;
use std::ffi::{OsStr, OsString};
use std::fmt::Write as _;
use std::fs;
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use base64::Engine as _;
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::text::{MarkdownNode, MarkdownParseContext, MarkdownPlugin};
use gpui_kit::component::{ActiveTheme as _, Sizable as _};
use gpui_kit::*;
use markdown::mdast::Node;

use super::export::{escaped, unescaped};
use super::viewer;
use crate::i18n::tr;
use crate::layout::Id;
use crate::pages::{self, What};
use crate::workbench::Workbench;
use crate::workbench::chat::rows::Ready;

const NAME: &str = "mermaid-diagram";
/// So many diagrams of one preview are drawn at once: each is a browser of its own.
const AT_ONCE: usize = 2;

/// The program that draws, where it is not `mmdc` of the search path.
pub(in crate::workbench) struct Mmdc(pub(in crate::workbench) OsString);

impl Global for Mmdc {}

pub(super) fn program(cx: &App) -> OsString {
    cx.try_global::<Mmdc>().map_or_else(
        || What::Diagram.program().into(),
        |program| program.0.clone(),
    )
}

/// A diagram as `mmdc` drew it: the bytes of a PNG.
#[derive(Clone)]
pub(in crate::workbench) struct Picture {
    pub(super) image: Arc<Image>,
    size: (f32, f32),
}

#[derive(Clone)]
enum State {
    Drawing,
    Drawn(Picture),
    Failed(SharedString),
}

/// The diagrams of one preview, by their source.
#[derive(Clone, Default)]
pub(in crate::workbench) struct Drawn(Arc<Mutex<HashMap<String, State>>>);

impl Drawn {
    /// Let those that could not be drawn be tried again.
    pub(in crate::workbench) fn forget_failed(&self) {
        self.states()
            .retain(|_, state| !matches!(state, State::Failed(_)));
    }

    fn states(&self) -> std::sync::MutexGuard<'_, HashMap<String, State>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn drawing(&self) -> usize {
        let states = self.states();
        states
            .values()
            .filter(|state| matches!(state, State::Drawing))
            .count()
    }
}

/// Whether a block of code in `language` is a diagram, as Orca tells it.
fn is_mermaid(language: &str) -> bool {
    language.to_ascii_lowercase().starts_with("mermaid")
}

/// Draw `source`, in a directory of its own under `base` that is removed again. `scale` is how many pixels a point
/// of the diagram takes.
fn draw(program: &OsStr, source: &str, base: &Path, scale: u8) -> Result<Vec<u8>, String> {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let number = NEXT.fetch_add(1, Ordering::Relaxed);
    let work = base.join(format!("diagram-{}-{number}", std::process::id()));
    let said = |error: std::io::Error| error.to_string();
    let drawn = fs::create_dir_all(&work).map_err(said).and_then(|()| {
        let written = work.join("diagram.mmd");
        fs::write(&written, source).map_err(said)?;
        let scale = (scale > 1).then(|| ["-s".into(), scale.to_string().into()]);
        let extra: Vec<OsString> = scale.into_iter().flatten().collect();
        let pictures =
            pages::render_with(What::Diagram, program, &written, &work.join("out"), &extra)?;
        let first = pictures
            .first()
            .ok_or_else(|| tr("Invalid mermaid syntax").to_owned())?;
        fs::read(first).map_err(said)
    });
    let _ = fs::remove_dir_all(&work);
    drawn.map_err(|why| without_stack(&why))
}

/// What `mmdc` says is wrong, without where in its own code it was noticed.
fn without_stack(said: &str) -> String {
    let frame = |line: &&str| {
        let line = line.trim();
        line.starts_with("at ") || (line.ends_with(')') && line.contains("://"))
    };
    let kept: Vec<&str> = said
        .trim()
        .lines()
        .take_while(|line| !frame(line))
        .collect();
    let kept = kept.join("\n");
    kept.strip_prefix("Error: ")
        .unwrap_or(&kept)
        .trim()
        .to_owned()
}

struct Block {
    source: String,
    start: usize,
}

pub(in crate::workbench) struct Diagrams {
    pub(in crate::workbench) view: WeakEntity<Workbench>,
    /// The file whose preview it is in; none in a chat.
    pub(in crate::workbench) id: Option<Id>,
    pub(in crate::workbench) drawn: Drawn,
}

impl Diagrams {
    /// What is known of `source`. Its drawing is begun when there is room for one more.
    fn state(&self, source: &str, cx: &App) -> State {
        if let Some(state) = self.drawn.states().get(source) {
            return state.clone();
        }
        // It is asked for again when one of those is done.
        if self.drawn.drawing() >= AT_ONCE {
            return State::Drawing;
        }
        let Some(runtime) = orcxide_protocol::runtime_directory() else {
            return State::Drawing;
        };
        self.drawn
            .states()
            .insert(source.to_owned(), State::Drawing);
        let program = program(cx);
        let (drawn, view) = (self.drawn.clone(), self.view.clone());
        let source = source.to_owned();
        let making = cx.background_spawn({
            let source = source.clone();
            async move { draw(&program, &source, runtime.path(), 1) }
        });
        cx.spawn(async move |cx| {
            let state = match making.await {
                Ok(bytes) => viewer::dimensions_of(&bytes).map_or_else(
                    || State::Failed(tr("Invalid mermaid syntax").into()),
                    |size| {
                        let image = Arc::new(Image::from_bytes(ImageFormat::Png, bytes));
                        State::Drawn(Picture { image, size })
                    },
                ),
                Err(why) => State::Failed(why.into()),
            };
            drawn.states().insert(source, state);
            let _ = view.update(cx, |_, cx| cx.notify());
        })
        .detach();
        State::Drawing
    }
}

/// The source of a diagram, as a block of code.
fn source_block(source: &str, cx: &App) -> Div {
    let theme = cx.theme();
    div()
        .w_full()
        .p_3()
        .rounded_md()
        .bg(theme.muted)
        .font_family(theme.mono_font_family.clone())
        .text_size(theme.mono_font_size)
        .children(source.lines().map(|line| div().child(line.to_owned())))
}

impl MarkdownPlugin for Diagrams {
    fn is_block(&self) -> bool {
        true
    }

    fn name(&self) -> &str {
        NAME
    }

    fn parse(&self, node: &Node, cx: &MarkdownParseContext<'_>) -> Option<MarkdownNode> {
        let Node::Code(code) = node else {
            return None;
        };
        if !is_mermaid(code.lang.as_deref()?) {
            return None;
        }
        let block = Block {
            source: code.value.trim_end().to_owned(),
            start: code.position.as_ref()?.start.offset,
        };
        let written = cx.node_source(node).unwrap_or(&code.value).to_owned();
        let node = MarkdownNode::new(NAME, block);
        Some(node.text(code.value.clone()).markdown(written))
    }

    fn render(&self, node: &MarkdownNode, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let Some(block) = node.data::<Block>() else {
            return div();
        };
        let shown = div().w_full().py_2();
        let picture = match self.state(&block.source, cx) {
            State::Drawing => return shown.child(source_block(&block.source, cx)),
            State::Failed(why) => {
                return shown
                    .debug_selector(|| "diagram-error".to_owned())
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(
                        div()
                            .text_color(cx.theme().danger)
                            .child(format!("{} {why}", tr("Diagram error:"))),
                    )
                    .child(source_block(&block.source, cx));
            }
            State::Drawn(picture) => picture,
        };
        let start = block.start;
        let (view, id) = (self.view.clone(), self.id);
        let expand = {
            let picture = picture.clone();
            move |window: &mut Window, cx: &mut App| {
                let _ = view.update(cx, |this, cx| {
                    if let Some(id) = id {
                        this.show_drawn_diagram(id, &picture, window, cx);
                    } else {
                        let ready = Ready::Held(picture.image.clone());
                        this.enlarge_alone(ready, window, cx);
                    }
                });
            }
        };
        let on_button = expand.clone();
        let group = SharedString::from(format!("diagram-{start}"));
        shown.child(
            div()
                .id(("markdown-diagram", start))
                .debug_selector(|| "markdown-diagram".to_owned())
                .group(group.clone())
                .relative()
                .w_full()
                .flex()
                .justify_center()
                .cursor_pointer()
                // A second press here is not one that edits the block.
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(move |_, window, cx| expand(window, cx))
                .child(
                    img(ImageSource::Image(picture.image))
                        .w(px(picture.size.0))
                        .max_w_full()
                        .object_fit(ObjectFit::ScaleDown),
                )
                .child(
                    div()
                        .absolute()
                        .top_0()
                        .right_0()
                        .opacity(0.)
                        .group_hover(group, |style| style.opacity(1.))
                        .child(
                            Button::new(("diagram-expand", start))
                                .debug_selector(|| "diagram-expand".to_owned())
                                .ghost()
                                .xsmall()
                                .icon(IconName::Maximize2)
                                .tooltip(tr("Expand diagram"))
                                .on_click(move |_, window, cx| {
                                    cx.stop_propagation();
                                    on_button(window, cx);
                                }),
                        ),
                ),
        )
    }
}

/// The HTML `page` with each diagram drawn, as the preview shows it: the picture, or what is wrong above the source.
pub(super) fn drawn_into(page: &str, program: &OsStr, work: &Path) -> String {
    const OPEN: &str = "<pre><code class=\"language-";
    const CLOSE: &str = "</code></pre>";
    let mut done = String::with_capacity(page.len());
    let mut rest = page;
    while let Some(at) = rest.find(OPEN) {
        let (before, from) = rest.split_at(at);
        done.push_str(before);
        let Some(end) = from.find(CLOSE).map(|end| end + CLOSE.len()) else {
            rest = from;
            break;
        };
        let (block, after) = from.split_at(end);
        let parts = block[OPEN.len()..block.len() - CLOSE.len()].split_once("\">");
        match parts.filter(|(language, _)| is_mermaid(language)) {
            Some((_, source)) => match draw(program, unescaped(source).trim_end(), work, 2) {
                Ok(bytes) => {
                    // Twice the pixels, for paper.
                    let width = viewer::dimensions_of(&bytes).map_or(0.0, |size| size.0 / 2.0);
                    let data = base64::engine::general_purpose::STANDARD.encode(bytes);
                    let _ = write!(
                        done,
                        "<div class=\"mermaid-block\"><img alt=\"\" width=\"{width}\" \
                         src=\"data:image/png;base64,{data}\" /></div>"
                    );
                }
                Err(why) => {
                    let _ = write!(
                        done,
                        "<div class=\"mermaid-error\">{} {}</div>{block}",
                        escaped(tr("Diagram error:")),
                        escaped(&why)
                    );
                }
            },
            None => done.push_str(block),
        }
        rest = after;
    }
    done.push_str(rest);
    done
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::{drawn_into, is_mermaid, without_stack};

    #[test]
    fn a_block_is_a_diagram_by_its_language() {
        assert!(is_mermaid("mermaid"));
        assert!(is_mermaid("Mermaid"));
        assert!(!is_mermaid("rust"));
        let said = "\nError: Lexical error on line 3.\n  ^\nParser.parseError (https://x/y.mjs:1:2)\n    at f (x.js:1)\n";
        assert_eq!(without_stack(said), "Lexical error on line 3.\n  ^");
    }

    #[test]
    fn the_diagrams_of_a_page_are_drawn_and_a_wrong_one_says_why() {
        let root = std::env::temp_dir().join(format!("orcxide-diagrams-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).expect("directory");
        let program = root.join("mmdc");
        // Draws a picture of one point, or says what a wrong source says.
        let script = "#!/bin/sh\ngrep -q wrong \"$2\" && { echo 'Parse <error>' >&2; echo '    at x' >&2; exit 1; }\n\
                      base64 -d > \"$4\" <<X\niVBORw0KGgoAAAANSUhEUgAAAAIAAAACCAIAAAD91JpzAAAAEElEQVR4nGP4z8AARAwQCgAf7gP9i18U1AAAAABJRU5ErkJggg==\nX\n";
        crate::stand_in::write(&program, script);
        let page = "<p>a</p>\n<pre><code class=\"language-mermaid\">graph TD\n  A--&gt;B\n</code></pre>\n\
                    <pre><code class=\"language-mermaid\">wrong\n</code></pre>\n\
                    <pre><code class=\"language-rust\">fn x() {}\n</code></pre>\n";
        let done = drawn_into(page, program.as_os_str(), &root);
        assert!(done.contains("<img alt=\"\" width=\"1\" src=\"data:image/png;base64,"));
        assert!(done.contains("Diagram error: Parse &lt;error&gt;</div><pre>"));
        assert!(!done.contains("at x"));
        assert!(done.contains("<code class=\"language-rust\">fn x() {}"));
        // Nothing is left behind.
        assert_eq!(fs::read_dir(&root).expect("directory").count(), 1);
        let _ = fs::remove_dir_all(&root);
    }
}
