// The cells, their toolbar, the choice of a Python and the panel that offers ipykernel follow Orca
// (https://github.com/stablyai/orca), commit f1b336028:
//   src/renderer/src/components/editor/notebook/document/IpynbViewer.tsx
//   src/renderer/src/components/editor/notebook/cells/IpynbCellToolbar.tsx
//   src/renderer/src/components/editor/notebook/kernel/IpynbKernelToolbar.tsx
//   src/renderer/src/components/editor/notebook/kernel/IpynbKernelSetupDialog.tsx
//   src/renderer/src/components/editor/notebook/outputs/IpynbCellRun.tsx
//   src/renderer/src/components/editor/notebook/outputs/IpynbCellOutputs.tsx
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! How the cells of a notebook look.

use crate::look::code_colored;
use std::sync::Arc;

use base64::Engine as _;
use gpui_kit::assets::IconName;
use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::text::TextView;
use gpui_kit::component::{ActiveTheme as _, Icon};
use gpui_kit::component::{Disableable as _, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use orcxide_core::notebook::{
    Cell, CellKind, Environment, Notebook, collapse_carriage_returns, joined, without_ansi,
};
use serde_json::Value;

use super::kernel::{Picker, Session, Status};
use super::{CONTEXT, CellEditor, NotebookView, RunCell, RunCellAndNext};
use crate::i18n::{tr, trf};
use crate::layout::Id;
use crate::workbench::Workbench;
use crate::workbench::file_view::{FileView, preview};

/// How much of the text of one output is drawn.
const DRAWN: usize = 100_000;

fn tool(
    id: impl Into<ElementId>,
    icon: IconName,
    label: &'static str,
    on: bool,
    cx: &Context<Workbench>,
    act: impl Fn(&mut Workbench, &mut Window, &mut Context<Workbench>) + 'static,
) -> Button {
    Button::new(id)
        .ghost()
        .xsmall()
        .icon(Icon::new(icon))
        .tooltip(tr(label))
        .disabled(!on)
        .on_click(cx.listener(move |this, _, window, cx| act(this, window, cx)))
}

fn word(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    cx: &Context<Workbench>,
    act: impl Fn(&mut Workbench, &mut Window, &mut Context<Workbench>) + 'static,
) -> Button {
    Button::new(id)
        .outline()
        .xsmall()
        .label(label)
        .on_click(cx.listener(move |this, _, window, cx| act(this, window, cx)))
}

fn kind_name(kind: CellKind) -> &'static str {
    match kind {
        CellKind::Code => tr("Code"),
        CellKind::Markdown => tr("Markdown"),
        CellKind::Raw => tr("Raw"),
    }
}

fn labeled(python: &Environment) -> String {
    python.version.as_ref().map_or_else(
        || python.name.clone(),
        |version| format!("{} (Python {version})", python.name),
    )
}

/// The first of the media types of a display that is shown, in the order of Orca.
fn shown_item(data: &Value) -> Option<(&str, &Value)> {
    const ORDER: [&str; 11] = [
        "text/html",
        "image/png",
        "image/gif",
        "image/webp",
        "image/bmp",
        "image/jpeg",
        "image/jpg",
        "image/svg+xml",
        "application/json",
        "text/markdown",
        "text/plain",
    ];
    let data = data.as_object()?;
    ORDER
        .iter()
        .find_map(|mime| data.get_key_value(*mime))
        .or_else(|| data.iter().find(|(mime, _)| mime.starts_with("text/")))
        .map(|(mime, value)| (mime.as_str(), value))
}

/// A picture that an output or an attachment holds.
fn picture(mime: &str, value: &Value) -> Option<Image> {
    let mime = if mime == "image/jpg" {
        "image/jpeg"
    } else {
        mime
    };
    let format = ImageFormat::from_mime_type(mime)?;
    let text = joined(Some(value));
    let bytes = if format == ImageFormat::Svg {
        text.into_bytes()
    } else {
        let text: String = text.split_whitespace().collect();
        base64::engine::general_purpose::STANDARD
            .decode(text)
            .ok()?
    };
    Some(Image::from_bytes(format, bytes))
}

/// Text in the letters of a terminal, cut where more of it would only be slow.
fn printed(text: &str) -> Div {
    let text = collapse_carriage_returns(&without_ansi(text));
    let cut = text.floor_char_boundary(DRAWN);
    let more = (cut < text.len()).then(|| {
        div().child(tr(
            "The rest of this output is not shown. It is kept in the file.",
        ))
    });
    div()
        .font_family("monospace")
        .whitespace_nowrap()
        .children(text[..cut].trim_end_matches('\n').split('\n').map(|line| {
            // An empty line keeps its height.
            div().child(if line.is_empty() {
                " ".to_owned()
            } else {
                line.to_owned()
            })
        }))
        .children(more)
}

fn output(id: ElementId, output: &Value, cx: &App) -> AnyElement {
    let kind = output["output_type"].as_str().unwrap_or_default();
    let shown = match kind {
        "stream" => printed(&joined(output.get("text")))
            .when(output["name"] == "stderr", |text| {
                text.text_color(cx.theme().warning)
            })
            .into_any_element(),
        "error" => {
            let traceback: Vec<&str> = output["traceback"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(Value::as_str)
                .collect();
            let text = if traceback.is_empty() {
                format!(
                    "{}: {}",
                    output["ename"].as_str().unwrap_or_default(),
                    output["evalue"].as_str().unwrap_or_default()
                )
            } else {
                traceback.join("\n")
            };
            printed(&text)
                .text_color(cx.theme().danger)
                .into_any_element()
        }
        _ => match shown_item(&output["data"]) {
            Some((mime, value)) if mime.starts_with("image/") => picture(mime, value).map_or_else(
                || div().into_any_element(),
                |image| {
                    img(ImageSource::from(Arc::new(image)))
                        .max_w_full()
                        .into_any_element()
                },
            ),
            Some(("text/html", value)) => {
                TextView::html(id.clone(), joined(Some(value))).into_any_element()
            }
            Some(("text/markdown", value)) => {
                TextView::markdown(id.clone(), joined(Some(value))).into_any_element()
            }
            Some(("application/json", value)) => {
                printed(&serde_json::to_string_pretty(value).unwrap_or_default()).into_any_element()
            }
            Some((_, value)) => printed(&joined(Some(value))).into_any_element(),
            None => div().into_any_element(),
        },
    };
    div()
        .id(id)
        .max_h_96()
        .overflow_scroll()
        .child(shown)
        .into_any_element()
}

/// The pictures that a Markdown cell names as `attachment:NAME`, or those of files beside the notebook.
fn markdown(id: ElementId, file: &FileView, cell: &Cell) -> TextView {
    let directory = file.path.parent().map(std::path::Path::to_path_buf);
    let directory = directory.unwrap_or_default();
    let attachments = cell.attachments.clone();
    TextView::markdown(id, cell.source.clone()).image_source(move |uri| {
        uri.strip_prefix("attachment:")
            .and_then(|name| attachments.as_ref()?.get(name)?.as_object()?.iter().next())
            .and_then(|(mime, value)| picture(mime, value))
            .map_or_else(
                || preview::picture(&directory, uri),
                |image| ImageSource::from(Arc::new(image)),
            )
    })
}

/// What a menu entry makes of the notebook, given its cell.
type Edit = Arc<dyn Fn(&Notebook, usize) -> String>;

/// What the button of the kernel says.
fn kernel_label(session: &Session) -> String {
    match (&session.setup, session.status) {
        (Some(setup), _) if setup.working && setup.venv => tr("Creating .venv…").to_owned(),
        (Some(setup), _) if setup.working => tr("Installing ipykernel…").to_owned(),
        (_, Status::Starting) => tr("Starting…").to_owned(),
        (_, Status::Dead) => tr("Kernel died").to_owned(),
        (_, status) => session.environment.as_ref().map_or_else(
            || tr("Select Kernel").to_owned(),
            |python| {
                let mark = if status == Status::Ready { "● " } else { "" };
                format!("{mark}{}", labeled(python))
            },
        ),
    }
}

impl Workbench {
    /// The cells of the notebook of `file`.
    pub(in crate::workbench) fn notebook_view(
        &self,
        file: &FileView,
        cx: &Context<Self>,
    ) -> AnyElement {
        let Some(view) = file.notebook.as_deref() else {
            return div().into_any_element();
        };
        let book = match &view.parsed {
            Some(Ok(book)) => book,
            Some(Err(why)) => {
                return div()
                    .debug_selector(|| "notebook-invalid".to_owned())
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(tr("Unable to render notebook"))
                    .child(
                        div()
                            .text_color(cx.theme().muted_foreground)
                            .child(why.clone()),
                    )
                    .into_any_element();
            }
            None => return div().into_any_element(),
        };
        let cells = (0..book.cells.len().min(view.cells.len()))
            .map(|at| Self::notebook_cell(file, view, book, at, cx));
        div()
            .size_full()
            .flex()
            .flex_col()
            .gap_2()
            .child(Self::notebook_bar(file.id, view, book, cx))
            .children(Self::setup_panel(self, file.id, view, cx))
            .children(
                view.session
                    .picker
                    .as_ref()
                    .map(|found| Self::picker(file.id, view, found, cx)),
            )
            .child(
                div()
                    .id(("notebook-cells", file.id))
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .flex()
                    .flex_col()
                    .gap_3()
                    .when(book.cells.is_empty(), |list| {
                        list.child(tr("Empty notebook")).child(word(
                            "notebook-first",
                            tr("Insert code cell below"),
                            cx,
                            {
                                let id = file.id;
                                move |this, window, cx| {
                                    this.change_notebook(
                                        id,
                                        |book| book.insert(0, CellKind::Code),
                                        window,
                                        cx,
                                    );
                                }
                            },
                        ))
                    })
                    .children(cells),
            )
            .into_any_element()
    }

    pub(super) fn run_all(&mut self, id: Id, window: &mut Window, cx: &mut Context<Self>) {
        self.sync_notebook(id, window, cx);
        let view = self.files.iter().find(|file| file.id == id);
        let keys: Vec<String> = view
            .and_then(|file| file.notebook.as_ref()?.book())
            .map_or_default(|book| (0..book.cells.len()).map(|at| book.key(at)).collect());
        self.run_cells(id, &keys, window, cx);
    }

    fn notebook_bar(id: Id, view: &NotebookView, book: &Notebook, cx: &Context<Self>) -> Div {
        let session = &view.session;
        let count = book.cells.len();
        let count = if count == 1 {
            tr("1 cell").to_owned()
        } else {
            trf("{} cells", &[&count.to_string()])
        };
        let working = session.setup.as_ref().is_some_and(|setup| setup.working);
        let kernel = kernel_label(session);
        let settling = working || session.status == Status::Starting;
        div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_2()
            .text_color(cx.theme().muted_foreground)
            .child(count)
            .child(book.language.clone())
            .child(div().flex_1())
            .children(session.busy().then(|| {
                tool(
                    "interrupt",
                    IconName::Square,
                    "Interrupt",
                    true,
                    cx,
                    move |this, _, cx| {
                        this.interrupt_kernel(id, cx);
                    },
                )
                .debug_selector(|| "notebook-interrupt".to_owned())
            }))
            .child(
                tool(
                    "restart",
                    IconName::RotateCcw,
                    if session.trusted {
                        "Restart kernel"
                    } else {
                        "Run a cell to trust this notebook first"
                    },
                    session.trusted && session.environment.is_some() && !settling,
                    cx,
                    move |this, window, cx| this.restart_kernel(id, window, cx),
                )
                .debug_selector(|| "notebook-restart".to_owned()),
            )
            .child(
                tool(
                    "run-all",
                    IconName::FastForward,
                    "Run all",
                    true,
                    cx,
                    move |this, window, cx| {
                        this.run_all(id, window, cx);
                    },
                )
                .debug_selector(|| "notebook-run-all".to_owned()),
            )
            .child(
                tool(
                    "clear-all",
                    IconName::Eraser,
                    "Clear all outputs",
                    true,
                    cx,
                    move |this, window, cx| {
                        this.change_notebook(id, Notebook::clear_outputs, window, cx);
                    },
                )
                .debug_selector(|| "notebook-clear".to_owned()),
            )
            .children(session.stalled().then(|| {
                word(
                    "stalled",
                    tr("Not responding. Restart kernel"),
                    cx,
                    move |this, window, cx| {
                        this.restart_kernel(id, window, cx);
                    },
                )
            }))
            .child(
                word("kernel", kernel, cx, move |this, window, cx| {
                    this.toggle_picker(id, window, cx);
                })
                .disabled(settling)
                .debug_selector(|| "notebook-kernel".to_owned()),
            )
            .child(tool(
                "save-notebook",
                IconName::Save,
                "Save notebook",
                true,
                cx,
                |this, window, cx| {
                    this.save_file(window, cx);
                },
            ))
    }

    fn picker(id: Id, view: &NotebookView, found: &Picker, cx: &Context<Self>) -> Div {
        let panel = div()
            .flex()
            .flex_col()
            .items_start()
            .gap_1()
            .p_2()
            .border_1()
            .rounded_md()
            .border_color(cx.theme().border);
        let Picker::Found(found) = found else {
            return panel.child(tr("Finding Python environments…"));
        };
        let heading = |text: &'static str| div().font_weight(FontWeight::BOLD).child(tr(text));
        let choice = |group: &'static str, at: usize, python: &Environment| {
            let chosen = view
                .session
                .environment
                .as_ref()
                .is_some_and(|now| now.path == python.path);
            let mark = if chosen { "● " } else { "" };
            let label = format!("{mark}{} — {}", labeled(python), python.path);
            let python = python.clone();
            word((group, at), label, cx, move |this, window, cx| {
                this.choose_python(id, python.clone(), window, cx);
            })
        };
        let base = found.path.first().cloned();
        let trusted = view.session.trusted;
        panel
            .when(!found.workspace.is_empty(), |panel| {
                panel.child(heading("Recommended")).children(
                    found
                        .workspace
                        .iter()
                        .enumerate()
                        .map(|(at, python)| choice("python-workspace", at, python)),
                )
            })
            .when(!found.path.is_empty(), |panel| {
                panel.child(heading("Python on PATH")).children(
                    found
                        .path
                        .iter()
                        .enumerate()
                        .map(|(at, python)| choice("python-path", at, python)),
                )
            })
            .child(word(
                "browse-python",
                tr("Browse for Python…"),
                cx,
                move |_, window, cx| {
                    Self::browse_python(id, window, cx);
                },
            ))
            .child(
                // It would run a Python that the repository may have brought, were there a `.venv`.
                word(
                    "create-venv",
                    tr("Create virtual environment…"),
                    cx,
                    move |this, _, cx| {
                        if let Some(base) = base.clone() {
                            this.offer_venv(id, base, cx);
                        }
                    },
                )
                .disabled(!trusted || found.path.is_empty()),
            )
            .children((!trusted).then(|| {
                div()
                    .text_color(cx.theme().muted_foreground)
                    .child(tr("Run a cell to trust this notebook first"))
            }))
    }

    fn setup_panel(&self, id: Id, view: &NotebookView, cx: &Context<Self>) -> Option<Div> {
        let setup = view.session.setup.as_ref()?;
        let (title, text) = self.setup_text(id)?;
        let command = self.setup_command(id)?;
        let working = setup.working;
        let action = match (&setup.error, setup.venv) {
            (Some(_), _) => tr("Try again"),
            (None, true) => tr("Create .venv"),
            (None, false) => tr("Install"),
        };
        let copied = command.clone();
        Some(
            div()
                .debug_selector(|| "notebook-setup".to_owned())
                .flex()
                .flex_col()
                .gap_2()
                .p_2()
                .border_1()
                .rounded_md()
                .border_color(cx.theme().border)
                .child(div().font_weight(FontWeight::BOLD).child(title))
                .child(text)
                .children(setup.error.as_ref().map(|error| {
                    div()
                        .child(tr("That did not work. Output from Python:"))
                        .child(printed(error).text_color(cx.theme().danger))
                }))
                .child(div().font_family("monospace").child(command))
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .gap_2()
                        .child(word(
                            "copy-command",
                            tr("Copy command"),
                            cx,
                            move |_, _, cx| {
                                cx.write_to_clipboard(ClipboardItem::new_string(copied.clone()));
                            },
                        ))
                        .child(
                            word(
                                "another-python",
                                tr("Use another Python…"),
                                cx,
                                move |this, window, cx| {
                                    this.toggle_picker(id, window, cx);
                                },
                            )
                            .disabled(working),
                        )
                        .child(
                            word("cancel-setup", tr("Cancel"), cx, move |this, _, cx| {
                                this.cancel_setup(id, cx);
                            })
                            .disabled(working),
                        )
                        .child(
                            word("set-up", action, cx, move |this, window, cx| {
                                this.set_up_kernel(id, window, cx);
                            })
                            .disabled(working)
                            .debug_selector(|| "notebook-set-up".to_owned()),
                        ),
                ),
        )
    }

    fn notebook_cell(
        file: &FileView,
        view: &NotebookView,
        book: &Notebook,
        at: usize,
        cx: &Context<Self>,
    ) -> Stateful<Div> {
        let id = file.id;
        let cell = &book.cells[at];
        let editor = &view.cells[at];
        let key = editor.key.clone();
        let running = view.session.running.as_ref().filter(|run| run.key == key);
        let outputs = running.map_or(&cell.outputs, |run| &run.live.outputs);
        let next = view.cells.get(at + 1).map(|next| next.key.clone());
        let run = {
            let key = key.clone();
            move |this: &mut Self, window: &mut Window, cx: &mut Context<Self>| {
                this.run_cells(id, std::slice::from_ref(&key), window, cx);
            }
        };
        let (here, there) = (run.clone(), run.clone());
        div()
            .id(("cell", at))
            .debug_selector(move || format!("cell-{at}"))
            .key_context(CONTEXT)
            .on_action(cx.listener(move |this, _: &RunCell, window, cx| here(this, window, cx)))
            .on_action(cx.listener(move |this, _: &RunCellAndNext, window, cx| {
                there(this, window, cx);
                if this.confirmation.is_none() {
                    this.show_cell_source(id, next.clone(), window, cx);
                }
            }))
            .flex_none()
            .flex()
            .gap_2()
            .child(Self::run_prompt(at, view, cell, &key, run, cx))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(Self::cell_body(file, view, cell, editor, cx))
                    .children(outputs.iter().enumerate().map(|(n, printed)| {
                        output(
                            ElementId::Name(format!("output-{at}-{n}").into()),
                            printed,
                            cx,
                        )
                    }))
                    .child(Self::cell_tools(id, at, book, &key, cx)),
            )
    }

    /// The count of the last run, and the button that runs the cell.
    fn run_prompt(
        at: usize,
        view: &NotebookView,
        cell: &Cell,
        key: &str,
        run: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static,
        cx: &Context<Self>,
    ) -> Div {
        let column = div()
            .w(px(56.))
            .flex_none()
            .flex()
            .flex_col()
            .items_center();
        if cell.kind != CellKind::Code {
            return column;
        }
        let running = view.session.running.as_ref().is_some_and(|r| r.key == key);
        let queued = view.session.queued(key);
        let count = if running || queued {
            "*".to_owned()
        } else {
            cell.execution_count
                .map_or_else(|| " ".to_owned(), |count| count.to_string())
        };
        let icon = if running {
            IconName::LoaderCircle
        } else if queued {
            IconName::Clock
        } else {
            IconName::Play
        };
        column
            .child(
                div()
                    .font_family("monospace")
                    .text_color(cx.theme().muted_foreground)
                    .child(format!("[{count}]")),
            )
            .child(
                tool(
                    ("run-cell", at),
                    icon,
                    "Run cell",
                    !running && !queued,
                    cx,
                    run,
                )
                .debug_selector(move || format!("run-cell-{at}")),
            )
            .children(view.session.took.get(key).map(|took| {
                div()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(format!("{:.1}s", took.as_secs_f32()))
            }))
    }

    /// The source of a cell; a Markdown cell shows what it makes until it is pressed twice.
    fn cell_body(
        file: &FileView,
        view: &NotebookView,
        cell: &Cell,
        editor: &CellEditor,
        cx: &Context<Self>,
    ) -> AnyElement {
        let id = file.id;
        let key = editor.key.clone();
        let editing = view.editing.as_ref() == Some(&key);
        if cell.kind != CellKind::Markdown {
            return code_colored(Self::cell_source(editor, cx), cx);
        }
        if editing {
            return div()
                .child(code_colored(Self::cell_source(editor, cx), cx))
                .on_mouse_down_out(cx.listener(move |this, _, window, cx| {
                    this.show_cell_source(id, None, window, cx);
                }))
                .into_any_element();
        }
        let shown = markdown(
            ElementId::Name(format!("markdown-{key}").into()),
            file,
            cell,
        );
        div()
            .id(ElementId::Name(format!("cell-text-{key}").into()))
            .min_h_6()
            .child(shown)
            .on_click(cx.listener(move |this, event: &ClickEvent, window, cx| {
                if event.click_count() == 2 {
                    this.show_cell_source(id, Some(key.clone()), window, cx);
                }
            }))
            .into_any_element()
    }

    /// Move, delete and the menu of a cell.
    fn cell_tools(id: Id, at: usize, book: &Notebook, key: &str, cx: &Context<Self>) -> Div {
        let cell = &book.cells[at];
        let change = |key: &str, change: fn(&Notebook, usize) -> String| {
            let key = key.to_owned();
            move |this: &mut Self, window: &mut Window, cx: &mut Context<Self>| {
                this.change_notebook(
                    id,
                    |book| {
                        book.position(&key)
                            .map_or_else(|| book.text().to_owned(), |at| change(book, at))
                    },
                    window,
                    cx,
                );
            }
        };
        let more = Self::cell_menu(id, at, key, (cell.kind, cell.editable), cx);
        div()
            .flex()
            .items_center()
            .gap_1()
            .child(
                div()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(kind_name(cell.kind)),
            )
            .child(div().flex_1())
            .child(
                tool(
                    ("cell-up", at),
                    IconName::ArrowUp,
                    "Move cell up",
                    at > 0,
                    cx,
                    change(key, |book, at| book.move_cell(at, false)),
                )
                .debug_selector(move || format!("cell-up-{at}")),
            )
            .child(tool(
                ("cell-down", at),
                IconName::ArrowDown,
                "Move cell down",
                at + 1 < book.cells.len(),
                cx,
                change(key, |book, at| book.move_cell(at, true)),
            ))
            .child(
                tool(
                    ("cell-delete", at),
                    IconName::Trash,
                    "Delete cell",
                    cell.deletable,
                    cx,
                    change(key, Notebook::delete),
                )
                .debug_selector(move || format!("cell-delete-{at}")),
            )
            .child(more)
    }

    /// Insert beside a cell, and make it another kind.
    fn cell_menu(
        id: Id,
        at: usize,
        key: &str,
        (kind, editable): (CellKind, bool),
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        let workbench = cx.weak_entity();
        let key_of_menu = key.to_owned();
        Button::new(("more-cell", at))
            .ghost()
            .xsmall()
            .icon(Icon::new(IconName::Ellipsis))
            .tooltip(tr("More cell actions"))
            .dropdown_menu(move |mut menu, _, _| {
                let entry = |label: &'static str, checked: bool, on: bool, edit: Edit| {
                    let workbench = workbench.clone();
                    let key = key_of_menu.clone();
                    PopupMenuItem::new(tr(label))
                        .checked(checked)
                        .disabled(!on)
                        .on_click(move |_, window, cx| {
                            let _ = workbench.update(cx, |this, cx| {
                                this.change_notebook(
                                    id,
                                    |book| {
                                        book.position(&key).map_or_else(
                                            || book.text().to_owned(),
                                            |at| edit(book, at),
                                        )
                                    },
                                    window,
                                    cx,
                                );
                            });
                        })
                };
                for (label, below, new) in [
                    ("Insert code cell above", false, CellKind::Code),
                    ("Insert code cell below", true, CellKind::Code),
                    ("Insert markdown cell above", false, CellKind::Markdown),
                    ("Insert markdown cell below", true, CellKind::Markdown),
                ] {
                    menu = menu.item(entry(
                        label,
                        false,
                        true,
                        Arc::new(move |book, at| book.insert(at + usize::from(below), new)),
                    ));
                }
                menu = menu.separator().label(tr("Cell type"));
                for other in CellKind::ALL {
                    let label = match other {
                        CellKind::Code => "Code",
                        CellKind::Markdown => "Markdown",
                        CellKind::Raw => "Raw",
                    };
                    menu = menu.item(entry(
                        label,
                        kind == other,
                        editable,
                        Arc::new(move |book, at| book.set_kind(at, other)),
                    ));
                }
                menu
            })
    }
}
