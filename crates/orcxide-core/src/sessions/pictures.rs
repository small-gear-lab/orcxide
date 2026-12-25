// The markers Claude Code and Codex write around a picture follow Orca (https://github.com/stablyai/orca), commit
// 482c3f763:
//   src/shared/native-chat/transcript/images/native-chat-image-transcript-markers.ts
//   src/shared/native-chat/transcript/images/native-chat-sent-image-prompt-markers.ts
//   src/main/native-chat/transcript-decoding/transcript-line-decoders-codex.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! The pictures a user attached to a message.

use std::path::PathBuf;
use std::sync::Arc;

use serde_json::Value;

/// One picture of a message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Picture {
    /// Held in the history itself.
    Data { mime: String, base64: Arc<str> },
    /// A file the history names.
    File(PathBuf),
}

/// The picture of one part of the content of a message.
fn of(part: &Value) -> Option<Picture> {
    let text = |of: &Value, key| of.get(key).and_then(Value::as_str).map(str::to_owned);
    match part.get("type").and_then(Value::as_str)? {
        // Claude Code.
        "image" => {
            let source = part.get("source")?;
            Some(Picture::Data {
                mime: text(source, "media_type")?,
                base64: text(source, "data")?.into(),
            })
        }
        // Codex.
        "input_image" => {
            let url = text(part, "image_url")?;
            let (mime, data) = url.strip_prefix("data:")?.split_once(";base64,")?;
            Some(Picture::Data {
                mime: mime.to_owned(),
                base64: data.into(),
            })
        }
        "local_image" => Some(Picture::File(text(part, "path")?.into())),
        _ => None,
    }
}

pub(super) fn in_content(content: &Value) -> Vec<Picture> {
    content
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(of)
        .collect()
}

/// The files that a message of nothing but `[Image: source: <path>]` parts names.
pub(super) fn sources(content: &Value) -> Option<Vec<PathBuf>> {
    let source = |text: &str| {
        let path = text
            .trim()
            .strip_prefix("[Image:")?
            .strip_suffix(']')?
            .trim_start()
            .strip_prefix("source:")?
            .trim();
        (!path.is_empty()).then(|| PathBuf::from(path))
    };
    if let Some(text) = content.as_str() {
        return source(text).map(|path| vec![path]);
    }
    let paths = content
        .as_array()?
        .iter()
        .map(|part| part.get("text")?.as_str().and_then(source))
        .collect::<Option<Vec<_>>>()?;
    (!paths.is_empty()).then_some(paths)
}

/// The words without the `[Image #N]` that stood where a picture was sent.
pub(super) fn without_markers(text: &str) -> String {
    const OPEN: &str = "[Image #";
    let mut kept = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find(OPEN) {
        let (before, from) = rest.split_at(at);
        kept.push_str(before);
        let number = &from[OPEN.len()..];
        let after = number.trim_start_matches(|c: char| c.is_ascii_digit());
        if let Some(after) = after.strip_prefix(']').filter(|_| !number.starts_with(']')) {
            rest = after;
        } else {
            kept.push('[');
            rest = &from[1..];
        }
    }
    kept.push_str(rest);
    kept.trim().to_owned()
}

/// The text of a message of Codex, without the tags it puts around a picture.
pub(super) fn without_tags(content: &Value) -> String {
    let words = content.as_array().map(|parts| {
        parts
            .iter()
            .filter_map(|part| part.get("text")?.as_str())
            .filter(|text| {
                let text = text.trim();
                text != "</image>" && text != "<image>" && !text.starts_with("<image ")
            })
            .collect::<Vec<_>>()
            .join(" ")
    });
    words.unwrap_or_else(|| content.as_str().unwrap_or_default().to_owned())
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    #[test]
    fn markers_and_tags_of_pictures_are_not_words() {
        assert_eq!(
            super::without_markers("[Image #1] look [Image #x] [Image #23]"),
            "look [Image #x]"
        );
        let content = json!([{"type": "input_text", "text": "<image name=[Image #1]>"},
            {"type": "input_image", "image_url": "data:image/png;base64,AA=="},
            {"type": "input_text", "text": "</image>"}, {"type": "input_text", "text": "see"}]);
        assert_eq!(super::without_tags(&content), "see");
        assert_eq!(super::in_content(&content).len(), 1);
        assert_eq!(super::sources(&content), None);
    }
}
