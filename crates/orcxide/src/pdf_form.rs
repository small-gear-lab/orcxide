//! The form fields of a PDF: where each is on its page, what it holds, and writing what was filled in back into the
//! file. Orca does this with pdf.js; here the file is read and written with `lopdf`, as an incremental update, so that
//! what was there stays byte for byte.

use std::collections::BTreeMap;

use lopdf::{
    Dictionary, Document, IncrementalDocument, Object, ObjectId, decode_text_string, text_string,
};

/// The flags of a field that are looked at.
const READ_ONLY: i64 = 1;
const MULTILINE: i64 = 1 << 12;
const PASSWORD: i64 = 1 << 13;
const RADIO: i64 = 1 << 15;
const PUSH_BUTTON: i64 = 1 << 16;
const MULTI_SELECT: i64 = 1 << 21;
/// The flags of an annotation that keep it from being seen.
const HIDDEN: i64 = 2 | 32;
/// What a button that is not pressed holds.
pub const OFF: &str = "Off";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Kind {
    Text {
        multiline: bool,
        password: bool,
        most: Option<usize>,
    },
    /// Holds `on` when it is ticked and `Off` when not.
    Check { on: String },
    /// One button of a group: the field holds the `on` of the pressed one.
    Radio { on: String },
    /// What can be chosen: what the field holds, and what is shown for it.
    Choice { options: Vec<(String, String)> },
}

/// One place on a page where a field is filled in.
#[derive(Debug, Clone, PartialEq)]
pub struct Widget {
    pub field: ObjectId,
    annotation: ObjectId,
    /// Counted from 0.
    pub page: usize,
    /// Left, top, width and height in points of the page as it is shown.
    pub area: [f32; 4],
    pub kind: Kind,
}

#[derive(Debug, Default, PartialEq)]
pub struct Form {
    pub widgets: Vec<Widget>,
    /// What each field holds.
    pub values: BTreeMap<ObjectId, String>,
}

fn resolved<'a>(document: &'a Document, object: &'a Object) -> &'a Object {
    document
        .dereference(object)
        .map_or(object, |(_, object)| object)
}

fn dictionary(document: &Document, id: ObjectId) -> Option<&Dictionary> {
    document.get_object(id).and_then(Object::as_dict).ok()
}

/// The value of `key` of a node of a tree, its own or that of the nearest node above it.
fn inherited<'a>(document: &'a Document, id: ObjectId, key: &[u8]) -> Option<&'a Object> {
    let mut node = dictionary(document, id)?;
    // A file whose nodes are their own parents is not followed for ever.
    for _ in 0..32 {
        if let Ok(found) = node.get(key) {
            return Some(resolved(document, found));
        }
        let parent = node.get(b"Parent").and_then(Object::as_reference).ok()?;
        node = dictionary(document, parent)?;
    }
    None
}

fn number(document: &Document, object: &Object) -> Option<f32> {
    resolved(document, object).as_float().ok()
}

fn rectangle(document: &Document, object: &Object) -> Option<[f32; 4]> {
    let array = resolved(document, object).as_array().ok()?;
    let [a, b, c, d] = <[f32; 4]>::try_from(
        array
            .iter()
            .filter_map(|n| number(document, n))
            .collect::<Vec<_>>(),
    )
    .ok()?;
    Some([a.min(c), b.min(d), a.max(c), b.max(d)])
}

/// Where the rectangle of an annotation is on the page as it is shown: the page is cut to `seen` and turned by
/// `rotation`.
fn shown(rect: [f32; 4], seen: [f32; 4], rotation: i64) -> [f32; 4] {
    let [x0, y0, x1, y1] = rect;
    let (width, height) = (x1 - x0, y1 - y0);
    match rotation.rem_euclid(360) {
        90 => [y0 - seen[1], x0 - seen[0], height, width],
        180 => [seen[2] - x1, y0 - seen[1], width, height],
        270 => [seen[3] - y1, seen[2] - x1, height, width],
        _ => [x0 - seen[0], seen[3] - y1, width, height],
    }
}

/// What a text or a name says.
fn said(object: &Object) -> Option<String> {
    match object {
        Object::Name(name) => Some(String::from_utf8_lossy(name).into_owned()),
        Object::String(..) => decode_text_string(object).ok(),
        _ => None,
    }
}

/// The name of the pressed state of a button: that of its appearances which is not `Off`.
fn on_state(document: &Document, widget: &Dictionary) -> Option<String> {
    let appearances = resolved(document, widget.get(b"AP").ok()?).as_dict().ok()?;
    let normal = resolved(document, appearances.get(b"N").ok()?)
        .as_dict()
        .ok()?;
    normal
        .iter()
        .map(|(name, _)| String::from_utf8_lossy(name).into_owned())
        .find(|name| name != OFF)
}

fn options(document: &Document, field: ObjectId) -> Vec<(String, String)> {
    let listed = inherited(document, field, b"Opt").and_then(|o| o.as_array().ok());
    listed
        .into_iter()
        .flatten()
        .filter_map(|option| match resolved(document, option) {
            Object::Array(pair) => match pair.as_slice() {
                [held, shown] => Some((
                    said(resolved(document, held))?,
                    said(resolved(document, shown))?,
                )),
                _ => None,
            },
            one => said(one).map(|one| (one.clone(), one)),
        })
        .collect()
}

/// The kind of the field of a widget; none for what is not filled in here.
fn kind(document: &Document, field: ObjectId, widget: &Dictionary) -> Option<Kind> {
    let flags = inherited(document, field, b"Ff")
        .and_then(|f| f.as_i64().ok())
        .unwrap_or(0);
    if flags & READ_ONLY != 0 {
        return None;
    }
    let set = |flag| flags & flag != 0;
    match inherited(document, field, b"FT")?.as_name().ok()? {
        b"Tx" => Some(Kind::Text {
            multiline: set(MULTILINE),
            password: set(PASSWORD),
            most: inherited(document, field, b"MaxLen")
                .and_then(|m| m.as_i64().ok())
                .and_then(|m| usize::try_from(m).ok()),
        }),
        b"Btn" if set(PUSH_BUTTON) => None,
        b"Btn" if set(RADIO) => Some(Kind::Radio {
            on: on_state(document, widget)?,
        }),
        b"Btn" => Some(Kind::Check {
            on: on_state(document, widget)?,
        }),
        b"Ch" if !set(MULTI_SELECT) => Some(Kind::Choice {
            options: options(document, field),
        }),
        _ => None,
    }
}

fn document(bytes: &[u8]) -> Result<Document, String> {
    Document::load_mem(bytes).map_err(|error| error.to_string())
}

/// The fields of the PDF that `bytes` are. An encrypted one has none that can be filled in.
pub fn read(bytes: &[u8]) -> Result<Form, String> {
    let document = document(bytes)?;
    let mut form = Form::default();
    if document.is_encrypted() || document.was_encrypted() {
        return Ok(form);
    }
    for (page, (_, id)) in document.get_pages().into_iter().enumerate() {
        let box_of = |key| inherited(&document, id, key).and_then(|r| rectangle(&document, r));
        let media = box_of(b"MediaBox").unwrap_or([0.0, 0.0, 612.0, 792.0]);
        let seen = box_of(b"CropBox").unwrap_or(media);
        let rotation = inherited(&document, id, b"Rotate")
            .and_then(|r| r.as_i64().ok())
            .unwrap_or(0);
        let annotations = dictionary(&document, id)
            .and_then(|page| page.get(b"Annots").ok())
            .and_then(|annots| resolved(&document, annots).as_array().ok());
        for widget in annotations.into_iter().flatten() {
            let Ok(widget) = widget.as_reference() else {
                continue;
            };
            let Some(annotation) = dictionary(&document, widget) else {
                continue;
            };
            let flags = annotation.get(b"F").and_then(Object::as_i64).unwrap_or(0);
            let is_widget = annotation
                .get(b"Subtype")
                .and_then(Object::as_name)
                .is_ok_and(|kind| kind == b"Widget");
            if !is_widget || flags & HIDDEN != 0 {
                continue;
            }
            // A widget without a name of its own is one of the places of the field above it.
            let field = if annotation.has(b"T") {
                widget
            } else {
                annotation
                    .get(b"Parent")
                    .and_then(Object::as_reference)
                    .unwrap_or(widget)
            };
            let Some(kind) = kind(&document, field, annotation) else {
                continue;
            };
            let Some(rect) = annotation
                .get(b"Rect")
                .ok()
                .and_then(|r| rectangle(&document, r))
            else {
                continue;
            };
            let held = inherited(&document, field, b"V").and_then(said);
            let value = held.unwrap_or_else(|| match &kind {
                Kind::Check { .. } | Kind::Radio { .. } => OFF.to_owned(),
                Kind::Text { .. } | Kind::Choice { .. } => String::new(),
            });
            form.values.insert(field, value);
            form.widgets.push(Widget {
                field,
                annotation: widget,
                page,
                area: shown(rect, seen, rotation),
                kind,
            });
        }
    }
    Ok(form)
}

/// The object `id` of the update, copied from the file as it was to be changed.
fn changing(update: &mut IncrementalDocument, id: ObjectId) -> Result<&mut Dictionary, String> {
    update
        .opt_clone_object_to_new_document(id)
        .and_then(|()| update.new_document.get_dictionary_mut(id))
        .map_err(|error| error.to_string())
}

/// Have the readers of the file draw the fields from what they hold.
fn need_appearances(update: &mut IncrementalDocument) -> Result<(), String> {
    let failed = |error: lopdf::Error| error.to_string();
    let previous = update.get_prev_documents();
    let root = previous
        .trailer
        .get(b"Root")
        .and_then(Object::as_reference)
        .map_err(failed)?;
    // Widgets without a form of the document are drawn as their readers see fit.
    let Some(form) = dictionary(previous, root).and_then(|c| c.get(b"AcroForm").ok().cloned())
    else {
        return Ok(());
    };
    let form = match form {
        Object::Reference(id) => changing(update, id)?,
        _ => changing(update, root)?
            .get_mut(b"AcroForm")
            .and_then(Object::as_dict_mut)
            .map_err(failed)?,
    };
    form.set("NeedAppearances", true);
    Ok(())
}

/// The file with what `values` say in the fields of `form` that differ from it.
pub fn fill(
    bytes: &[u8],
    form: &Form,
    values: &BTreeMap<ObjectId, String>,
) -> Result<Vec<u8>, String> {
    let mut update = IncrementalDocument::create_from(bytes.to_vec(), document(bytes)?);
    for (&field, value) in values {
        if form.values.get(&field) == Some(value) {
            continue;
        }
        let widgets: Vec<&Widget> = form.widgets.iter().filter(|w| w.field == field).collect();
        let Some(first) = widgets.first() else {
            continue;
        };
        let button = matches!(first.kind, Kind::Check { .. } | Kind::Radio { .. });
        let held = changing(&mut update, field)?;
        if button {
            held.set("V", Object::Name(value.clone().into_bytes()));
        } else {
            held.set("V", text_string(value));
            // The place of the choice that was made before.
            held.remove(b"I");
        }
        for widget in widgets {
            let place = changing(&mut update, widget.annotation)?;
            match &widget.kind {
                Kind::Check { on } | Kind::Radio { on } => {
                    let state = if on == value { on.as_str() } else { OFF };
                    place.set("AS", Object::Name(state.as_bytes().to_vec()));
                }
                // The picture of what was there before goes.
                Kind::Text { .. } | Kind::Choice { .. } => {
                    place.remove(b"AP");
                }
            }
        }
    }
    need_appearances(&mut update)?;
    let mut written = Vec::new();
    update
        .save_to(&mut written)
        .map_err(|error| error.to_string())?;
    Ok(written)
}

#[cfg(test)]
pub mod tests;
