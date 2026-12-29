// Which of two pictures is on top follows Orca (https://github.com/stablyai/orca), commit ac959917b:
//   src/packages/xterm/addons/addon-image/src/ImageStorage.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.
// Copyright (c) 2026 The xterm.js authors. MIT License.

//! What the link of a cell says of the pictures it shows, the lowest first.

use std::fmt;

use crate::graphics::SCHEME;

/// One row of one picture.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Layer {
    pub id: u32,
    /// Which row of the picture, and the column of the screen where it starts.
    pub line: u16,
    pub start: u16,
    /// Only for a picture of kitty's protocol, which stays where text is written over it.
    pub z: Option<i32>,
}

impl fmt::Display for Layer {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}/{}/{}", self.id, self.line, self.start)?;
        self.z.map_or(Ok(()), |z| write!(f, "/{z}"))
    }
}

fn layer(said: &str) -> Option<Layer> {
    let mut parts = said.split('/');
    let layer = Layer {
        id: parts.next()?.parse().ok()?,
        line: parts.next()?.parse().ok()?,
        start: parts.next()?.parse().ok()?,
        z: parts.next().and_then(|z| z.parse().ok()),
    };
    Some(layer)
}

/// The layers of the link `uri`; none when it is not about pictures.
pub fn read(uri: &str) -> impl Iterator<Item = Layer> {
    uri.strip_prefix(SCHEME)
        .into_iter()
        .flat_map(|said| said.split(','))
        .filter_map(layer)
}

fn written(layers: &[Layer]) -> String {
    let said: Vec<String> = layers.iter().map(ToString::to_string).collect();
    format!("{SCHEME}{}", said.join(","))
}

/// The link of a cell that showed `uri` and now also `new`, which takes the place of what is as high.
pub fn added(uri: Option<&str>, new: Layer) -> String {
    let mut layers: Vec<Layer> = uri
        .into_iter()
        .flat_map(read)
        .filter(|old| old.z.is_some() && old.z != new.z)
        .collect();
    let at = layers.partition_point(|old| old.z <= new.z);
    layers.insert(at, new);
    written(&layers)
}

/// What text that is written over the cell leaves of `uri`.
pub fn kept(uri: &str) -> Option<String> {
    let layers: Vec<Layer> = read(uri).filter(|layer| layer.z.is_some()).collect();
    (!layers.is_empty()).then(|| written(&layers))
}
