// Which image protocols a terminal answers to, and that the answer to "what are you" names Sixel, follow Orca
// (https://github.com/stablyai/orca), commit f1b33602821c:
//   src/shared/terminal/images/terminal-image-protocol.ts
//   src/shared/terminal/images/terminal-inline-images-settings.ts
// The stacking order and the virtual placements of kitty's protocol follow its image addon at commit ac959917b:
//   src/packages/xterm/addons/addon-image/src/kitty/KittyImageStorage.ts
//   src/packages/xterm/addons/addon-image/src/kitty/KittyGraphicsHandler.ts
//   src/packages/xterm/addons/addon-image/src/ImageStorage.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.
// Copyright (c) 2026 The xterm.js authors. MIT License.

//! Pictures in the output: the graphics protocol of kitty, the inline images of iTerm2 and Sixel.
//!
//! The emulator knows none of them, so the output is looked through before it gets it. A picture takes the cells it
//! covers: they are written as spaces with a link that says which picture, and which row of it, they show. So a
//! picture scrolls, is erased and written over as text is.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::io::{Cursor as Bytes, Read};
use std::sync::Arc;

use base64::Engine as _;
use base64::engine::DecodePaddingMode;
use base64::engine::general_purpose::{GeneralPurpose, GeneralPurposeConfig};

use crate::kitty_files;

/// The scheme of the link of a cell that shows a picture.
pub const SCHEME: &str = "orcxide-image:";

/// The answer to the first question about the device while pictures are shown: a VT220 with Sixel and colors.
pub const DEVICE: &str = "\x1b[?62;4;22c";

/// The longest sequence that is taken, the widest and highest picture, and how much the pictures of one terminal
/// may hold together.
const LONGEST: usize = 32 * 1024 * 1024;
const LARGEST_SIDE: u32 = 4096;
const BUDGET: usize = 128 * 1024 * 1024;
/// The emulator fails when more keyboard modes than it keeps are pushed, so no more than this are kept.
const PUSHES: u32 = 1000;

const BASE64: GeneralPurpose = GeneralPurpose::new(
    &base64::alphabet::STANDARD,
    GeneralPurposeConfig::new().with_decode_padding_mode(DecodePaddingMode::Indifferent),
);

/// A decoded picture, its pixels as red, green, blue and alpha.
#[derive(PartialEq, Eq)]
pub struct Picture {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

impl std::fmt::Debug for Picture {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Picture({}x{})", self.width, self.height)
    }
}

/// A picture that is on the screen or in the history.
#[derive(Debug, Clone)]
pub struct Placed {
    pub picture: Arc<Picture>,
    /// How many columns and rows it is drawn over; the last of each may be covered in part.
    pub columns: f32,
    pub rows: f32,
    /// What kitty's protocol says of it.
    pub(crate) kitty: Option<Kitty>,
    /// Drawn by the cells that stand for it: the columns and rows of the box it is fitted into.
    pub boxed: Option<(u16, u16)>,
}

/// A placement of kitty's protocol.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Kitty {
    /// The number of the picture, when the program gave one.
    pub named: Option<u32>,
    /// The number of the placement, 0 when the program gave none.
    pub placement: u32,
    /// Below the text when negative; of two pictures the one with the greater is on top.
    pub z: i32,
}

/// What the look through the output found.
pub enum Seen<'a> {
    /// For the emulator, as it came.
    Text(&'a [u8]),
    /// The body of a sequence of kitty's protocol, after `ESC _ G`.
    Kitty(&'a [u8]),
    /// The body of a Sixel sequence, after its `q`.
    Sixel(&'a [u8]),
    /// The body of an `OSC 1337 ; File=` sequence.
    Iterm(&'a [u8]),
    /// The question what the device is.
    Device,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Kitty,
    Sixel,
    Iterm,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
enum State {
    #[default]
    Ground,
    Escape,
    Apc,
    Dcs,
    Osc,
    Csi,
    /// In the body of a sequence that is taken.
    Body(Kind),
    /// After an escape in a body: it ends it, or starts something else.
    Ending(Kind),
}

const ITERM: &[u8] = b"\x1b]1337;File=";

/// Finds the sequences of pictures in output that comes in pieces.
#[derive(Default)]
pub struct Scanner {
    state: State,
    /// What may be the start of such a sequence, or its body.
    held: Vec<u8>,
    /// Where the body starts in `held`.
    body: usize,
    /// The body was too long and is passed over.
    over: bool,
    /// How many keyboard modes are pushed.
    pushed: u32,
}

impl Scanner {
    /// Look through `bytes`; `pictures` says whether their sequences are taken.
    pub fn feed(&mut self, bytes: &[u8], pictures: bool, mut seen: impl FnMut(Seen<'_>)) {
        // Most output has no sequence at all.
        if self.state == State::Ground && !bytes.contains(&0x1b) {
            seen(Seen::Text(bytes));
            return;
        }
        let mut text = Vec::with_capacity(bytes.len());
        for &byte in bytes {
            self.take(byte, pictures, &mut text, &mut seen);
        }
        if !text.is_empty() {
            seen(Seen::Text(&text));
        }
    }

    /// What was held is for the emulator after all.
    fn give_back(&mut self, text: &mut Vec<u8>) {
        text.append(&mut self.held);
        self.state = State::Ground;
    }

    fn take(
        &mut self,
        byte: u8,
        pictures: bool,
        text: &mut Vec<u8>,
        seen: &mut impl FnMut(Seen<'_>),
    ) {
        match self.state {
            State::Ground if byte == 0x1b => self.start(),
            State::Ground => text.push(byte),
            State::Escape => {
                self.held.push(byte);
                self.state = match byte {
                    b'_' if pictures => State::Apc,
                    b'P' if pictures => State::Dcs,
                    b']' if pictures => State::Osc,
                    b'[' => State::Csi,
                    0x1b => {
                        // The one before is alone.
                        self.held.pop();
                        text.append(&mut self.held);
                        self.held.push(0x1b);
                        State::Escape
                    }
                    _ => return self.give_back(text),
                };
            }
            State::Apc if byte == b'G' => self.enter(Kind::Kitty, byte),
            State::Dcs if byte == b'q' => self.enter(Kind::Sixel, byte),
            State::Dcs if byte.is_ascii_digit() || byte == b';' => self.held.push(byte),
            State::Osc if ITERM.get(self.held.len()) == Some(&byte) => {
                self.held.push(byte);
                if self.held.len() == ITERM.len() {
                    self.body = ITERM.len();
                    self.state = State::Body(Kind::Iterm);
                }
            }
            State::Apc | State::Dcs | State::Osc => {
                self.give_back(text);
                self.take(byte, pictures, text, seen);
            }
            State::Csi => self.csi(byte, pictures, text, seen),
            State::Body(kind) => match byte {
                0x1b => self.state = State::Ending(kind),
                0x07 if kind == Kind::Iterm => self.finish(kind, text, seen),
                // Cancelled.
                0x18 | 0x1a => {
                    self.held.clear();
                    self.state = State::Ground;
                }
                _ if self.held.len() >= LONGEST => self.over = true,
                _ => self.held.push(byte),
            },
            State::Ending(kind) if byte == b'\\' => self.finish(kind, text, seen),
            State::Ending(_) => {
                self.held.clear();
                self.start();
                self.take(byte, pictures, text, seen);
            }
        }
    }

    fn start(&mut self) {
        self.held.clear();
        self.held.push(0x1b);
        self.over = false;
        self.state = State::Escape;
    }

    fn enter(&mut self, kind: Kind, byte: u8) {
        self.held.push(byte);
        self.body = self.held.len();
        self.state = State::Body(kind);
    }

    fn finish(&mut self, kind: Kind, text: &mut Vec<u8>, seen: &mut impl FnMut(Seen<'_>)) {
        self.state = State::Ground;
        if !self.over {
            // What came before it is seen first.
            if !text.is_empty() {
                seen(Seen::Text(text));
                text.clear();
            }
            let body = &self.held[self.body..];
            seen(match kind {
                Kind::Kitty => Seen::Kitty(body),
                Kind::Sixel => Seen::Sixel(body),
                Kind::Iterm => Seen::Iterm(body),
            });
        }
        self.held = Vec::new();
    }

    fn csi(
        &mut self,
        byte: u8,
        pictures: bool,
        text: &mut Vec<u8>,
        seen: &mut impl FnMut(Seen<'_>),
    ) {
        if !(0x20..=0x7e).contains(&byte) || self.held.len() > 32 {
            self.give_back(text);
            self.take(byte, pictures, text, seen);
            return;
        }
        self.held.push(byte);
        if byte < 0x40 {
            return;
        }
        let parameters = &self.held[2..self.held.len() - 1];
        if byte == b'c' && pictures && (parameters.is_empty() || parameters == b"0") {
            if !text.is_empty() {
                seen(Seen::Text(text));
                text.clear();
            }
            seen(Seen::Device);
            self.held.clear();
            self.state = State::Ground;
            return;
        }
        if byte == b'u' && parameters.first() == Some(&b'>') {
            if self.pushed >= PUSHES {
                text.extend_from_slice(b"\x1b[<1u");
            } else {
                self.pushed += 1;
            }
        }
        if byte == b'u' && parameters.first() == Some(&b'<') {
            let popped = std::str::from_utf8(&parameters[1..]).ok();
            let popped = popped.and_then(|n| n.parse().ok()).unwrap_or(1);
            self.pushed = self.pushed.saturating_sub(popped);
        }
        self.give_back(text);
    }
}

/// How large a picture is to be drawn, as far as its sequence says.
#[derive(Debug, Clone, Copy, Default)]
pub struct Wanted {
    pub columns: Option<f32>,
    pub rows: Option<f32>,
    pub stretch: bool,
}

/// The pictures of one terminal.
#[derive(Default)]
pub struct Gallery {
    placed: BTreeMap<u32, Placed>,
    last: u32,
    /// What the cells of U+10EEEE stand for: by the numbers of the picture and of the placement.
    boxes: BTreeMap<(u32, u32), u32>,
    /// Pictures that kitty's protocol sent, by their numbers.
    sent: HashMap<u32, Arc<Picture>>,
    /// The first piece of a picture that kitty's protocol sends in pieces, and what has come.
    pieces: Option<(Keys, Vec<u8>)>,
    /// The folders whose files a program may name; without them none is read.
    pub files: Option<Vec<std::path::PathBuf>>,
}

impl Gallery {
    pub fn get(&self, id: u32) -> Option<&Placed> {
        self.placed.get(&id)
    }

    /// Keep a picture to be drawn over `columns` and `rows`, and give its number here.
    pub fn place(
        &mut self,
        picture: Arc<Picture>,
        columns: f32,
        rows: f32,
        kitty: Option<Kitty>,
    ) -> u32 {
        // A numbered placement is moved, not added to.
        if let Some(Kitty {
            named: Some(named),
            placement,
            ..
        }) = kitty
            && placement > 0
        {
            self.remove(|placed| {
                placed.boxed.is_none() && placed.is(named) && placed.placement() == placement
            });
        }
        self.keep_placed(Placed {
            picture,
            columns,
            rows,
            kitty,
            boxed: None,
        })
    }

    /// Keep a picture that the cells of U+10EEEE will show in a box of `columns` and `rows`.
    pub fn place_virtual(&mut self, picture: Arc<Picture>, columns: u16, rows: u16, kitty: Kitty) {
        let Some(named) = kitty.named else { return };
        let key = (named, kitty.placement);
        if let Some(old) = self.boxes.remove(&key) {
            self.placed.remove(&old);
        }
        let id = self.keep_placed(Placed {
            picture,
            columns: f32::from(columns),
            rows: f32::from(rows),
            kitty: Some(kitty),
            boxed: Some((columns, rows)),
        });
        self.boxes.insert(key, id);
    }

    /// The picture that a cell of U+10EEEE stands for, and its box. Without a number of a placement, the first.
    pub(crate) fn boxed(&self, named: u32, placement: u32) -> Option<(u32, u16, u16)> {
        let id = if placement == 0 {
            *self.boxes.range((named, 0)..=(named, u32::MAX)).next()?.1
        } else {
            *self.boxes.get(&(named, placement))?
        };
        let (columns, rows) = self.placed.get(&id)?.boxed?;
        Some((id, columns, rows))
    }

    /// Whether any picture stays where text is written over it.
    pub(crate) fn has_kitty(&self) -> bool {
        self.placed
            .values()
            .any(|p| p.kitty.is_some() && p.boxed.is_none())
    }

    fn remove(&mut self, gone: impl Fn(&Placed) -> bool) {
        self.placed.retain(|_, placed| !gone(placed));
        let placed = &self.placed;
        self.boxes.retain(|_, id| placed.contains_key(id));
    }

    fn keep_placed(&mut self, placed: Placed) -> u32 {
        self.last += 1;
        self.placed.insert(self.last, placed);
        // The oldest go first.
        let mut held: usize = self.placed.values().map(|p| p.picture.rgba.len()).sum();
        while held > BUDGET && self.placed.len() > 1 {
            if let Some((_, oldest)) = self.placed.pop_first() {
                held -= oldest.picture.rgba.len();
            }
        }
        self.last
    }

    /// Take a sequence of kitty's protocol. Gives what is to be answered, and what is to be put on the screen.
    /// `on_screen` says which pictures the screen shows.
    pub fn kitty(
        &mut self,
        body: &[u8],
        on_screen: impl FnOnce() -> HashSet<u32>,
    ) -> (Option<String>, Option<Put>) {
        let split = body.iter().position(|&b| b == b';');
        let (keys, payload) =
            split.map_or_else(|| (body, &[][..]), |at| (&body[..at], &body[at + 1..]));
        let keys = Keys::read(keys);
        // A name of a file comes in one piece.
        if keys.medium == b'f' && keys.more {
            self.pieces = None;
            return (keys.answer("EINVAL"), None);
        }
        let (keys, data) = match self.pieces.take() {
            Some((first, mut data)) => {
                if data.len() + payload.len() > LONGEST {
                    return (first.answer("EFBIG"), None);
                }
                data.extend_from_slice(payload);
                (
                    Keys {
                        more: keys.more,
                        ..first
                    },
                    data,
                )
            }
            None => (keys, payload.to_vec()),
        };
        if keys.more {
            self.pieces = Some((keys, data));
            return (None, None);
        }
        match keys.action {
            b'd' => {
                self.delete(&keys, on_screen);
                (None, None)
            }
            b'p' => keys
                .id
                .and_then(|id| self.sent.get(&id).cloned())
                .map_or_else(
                    || (keys.answer("ENOENT"), None),
                    |picture| (keys.answer("OK"), Some(keys.put(picture))),
                ),
            b't' | b'T' | b'q' => match keys.decode(&data, self.files.as_deref()) {
                Ok(picture) => {
                    let picture = Arc::new(picture);
                    if keys.action != b'q' {
                        // What showed the picture of that number before goes.
                        if let Some(id) = keys.id {
                            self.remove(|placed| placed.is(id));
                        }
                        self.keep(keys.id, &picture);
                    }
                    let put = (keys.action == b'T').then(|| keys.put(picture));
                    (keys.answer("OK"), put)
                }
                Err(why) => (keys.answer(why), None),
            },
            _ => (keys.answer("EINVAL"), None),
        }
    }

    fn keep(&mut self, id: Option<u32>, picture: &Arc<Picture>) {
        let Some(id) = id else { return };
        let held: usize = self.sent.values().map(|p| p.rgba.len()).sum();
        if held + picture.rgba.len() > BUDGET {
            self.sent.clear();
        }
        self.sent.insert(id, picture.clone());
    }

    fn delete(&mut self, keys: &Keys, on_screen: impl FnOnce() -> HashSet<u32>) {
        match (keys.delete, keys.id) {
            // What the screen shows; what is in the history stays.
            (b'a' | b'A', _) => {
                let shown = on_screen();
                self.placed.retain(|id, placed| {
                    placed.kitty.is_none() || placed.boxed.is_some() || !shown.contains(id)
                });
                if keys.delete == b'A' {
                    let placed = &self.placed;
                    self.sent
                        .retain(|&named, _| placed.values().any(|p| p.is(named)));
                }
            }
            (b'i' | b'I', Some(id)) => {
                self.remove(|placed| {
                    placed.is(id) && (keys.placement == 0 || placed.placement() == keys.placement)
                });
                if keys.delete == b'I' && !self.placed.values().any(|p| p.is(id)) {
                    self.sent.remove(&id);
                }
            }
            _ => {}
        }
    }
}

impl Placed {
    fn is(&self, named: u32) -> bool {
        self.kitty.is_some_and(|kitty| kitty.named == Some(named))
    }

    fn placement(&self) -> u32 {
        self.kitty.map_or(0, |kitty| kitty.placement)
    }
}

/// A picture that is to be put where the cursor is.
pub struct Put {
    pub picture: Arc<Picture>,
    pub wanted: Wanted,
    /// Of kitty's protocol.
    pub kitty: Option<Kitty>,
    /// Only the cells of U+10EEEE show it.
    pub unplaced: bool,
    /// The pixels in the first cell before the picture begins.
    pub offset: (u32, u32),
    /// The cursor stays where it was.
    pub stay: bool,
}

/// The keys of a sequence of kitty's protocol.
#[derive(Debug, Clone, Copy)]
// Each is a key of the protocol.
#[allow(clippy::struct_excessive_bools)]
struct Keys {
    action: u8,
    format: u32,
    width: u32,
    height: u32,
    id: Option<u32>,
    more: bool,
    compressed: bool,
    medium: u8,
    columns: Option<u16>,
    rows: Option<u16>,
    stay: bool,
    quiet: u32,
    delete: u8,
    /// Which part of a named file is meant.
    offset: u64,
    length: Option<u64>,
    /// The part of the picture that is shown: left, top, width and height, 0 for all of it.
    source: [u32; 4],
    /// The pixels in the first cell before the picture begins.
    shift: (u32, u32),
    placement: u32,
    z: i32,
    unplaced: bool,
}

impl Keys {
    fn read(keys: &[u8]) -> Self {
        let mut read = Self {
            action: b't',
            format: 32,
            width: 0,
            height: 0,
            id: None,
            more: false,
            compressed: false,
            medium: b'd',
            columns: None,
            rows: None,
            stay: false,
            quiet: 0,
            delete: b'a',
            offset: 0,
            length: None,
            source: [0; 4],
            shift: (0, 0),
            placement: 0,
            z: 0,
            unplaced: false,
        };
        for pair in String::from_utf8_lossy(keys).split(',') {
            let Some((key, value)) = pair.split_once('=') else {
                continue;
            };
            let letter = value.bytes().next().unwrap_or(0);
            let number = value.parse::<u32>().unwrap_or(0);
            match key {
                "a" => read.action = letter,
                "f" => read.format = number,
                "s" => read.width = number,
                "v" => read.height = number,
                "i" => read.id = (number > 0).then_some(number),
                "m" => read.more = number == 1,
                "o" => read.compressed = letter == b'z',
                "t" => read.medium = letter,
                "c" => read.columns = u16::try_from(number).ok().filter(|&n| n > 0),
                "r" => read.rows = u16::try_from(number).ok().filter(|&n| n > 0),
                "C" => read.stay = number == 1,
                "q" => read.quiet = number,
                "d" => read.delete = letter,
                "O" => read.offset = value.parse().unwrap_or(u64::MAX),
                "S" => read.length = value.parse().ok(),
                "x" => read.source[0] = number,
                "y" => read.source[1] = number,
                "w" => read.source[2] = number,
                "h" => read.source[3] = number,
                "X" => read.shift.0 = number,
                "Y" => read.shift.1 = number,
                "p" => read.placement = number,
                "z" => read.z = value.parse().unwrap_or(0),
                "U" => read.unplaced = number == 1,
                _ => {}
            }
        }
        read
    }

    /// Only a picture with a number is answered, and as quietly as was asked.
    fn answer(&self, said: &str) -> Option<String> {
        let silent = if said == "OK" { 1 } else { 2 };
        let id = self.id.filter(|_| self.quiet < silent)?;
        Some(format!("\x1b_Gi={id};{said}\x1b\\"))
    }

    fn put(&self, picture: Arc<Picture>) -> Put {
        Put {
            picture: cropped(picture, self.source),
            wanted: Wanted {
                columns: self.columns.map(f32::from),
                rows: self.rows.map(f32::from),
                stretch: true,
            },
            kitty: Some(Kitty {
                named: self.id,
                placement: self.placement,
                z: self.z,
            }),
            unplaced: self.unplaced,
            offset: self.shift,
            stay: self.stay,
        }
    }

    fn decode(
        &self,
        data: &[u8],
        files: Option<&[std::path::PathBuf]>,
    ) -> Result<Picture, &'static str> {
        let mut data = BASE64.decode(data).map_err(|_| "EINVAL")?;
        match self.medium {
            b'd' => {}
            b'f' => {
                let roots = files.ok_or("ENOTSUP")?;
                data = kitty_files::read(&data, self.offset, self.length, roots).ok_or("EINVAL")?;
            }
            // Temporary files, which would be removed, and shared memory are not taken, as in Orca.
            _ => return Err("EINVAL"),
        }
        if self.compressed {
            let mut whole = Vec::new();
            flate2::read::ZlibDecoder::new(data.as_slice())
                .take(LONGEST as u64 * 4)
                .read_to_end(&mut whole)
                .map_err(|_| "EINVAL")?;
            data = whole;
        }
        match self.format {
            100 => decode(&data).ok_or("EINVAL"),
            24 | 32 => {
                let (width, height) = (self.width, self.height);
                if width == 0 || height == 0 || width > LARGEST_SIDE || height > LARGEST_SIDE {
                    return Err("EINVAL");
                }
                let pixels = width as usize * height as usize;
                let each = self.format as usize / 8;
                let data = data.get(..pixels * each).ok_or("ENODATA")?;
                let rgba = if each == 4 {
                    data.to_vec()
                } else {
                    data.as_chunks::<3>()
                        .0
                        .iter()
                        .flat_map(|&[r, g, b]| [r, g, b, 255])
                        .collect()
                };
                Ok(Picture {
                    width,
                    height,
                    rgba,
                })
            }
            _ => Err("EINVAL"),
        }
    }
}

/// The part of `picture` from `x` and `y` that is `width` and `height` large; 0 takes the rest.
fn cropped(picture: Arc<Picture>, [x, y, width, height]: [u32; 4]) -> Arc<Picture> {
    let x = x.min(picture.width.saturating_sub(1));
    let y = y.min(picture.height.saturating_sub(1));
    let width = Some(width).filter(|&w| w > 0).unwrap_or(u32::MAX);
    let height = Some(height).filter(|&h| h > 0).unwrap_or(u32::MAX);
    let width = width.min(picture.width - x);
    let height = height.min(picture.height - y);
    if (x, y, width, height) == (0, 0, picture.width, picture.height) {
        return picture;
    }
    let row = picture.width as usize * 4;
    let rgba = picture
        .rgba
        .chunks_exact(row)
        .skip(y as usize)
        .take(height as usize)
        .flat_map(|line| &line[x as usize * 4..(x + width) as usize * 4])
        .copied()
        .collect();
    Arc::new(Picture {
        width,
        height,
        rgba,
    })
}

/// The picture in a file of a usual format.
fn decode(data: &[u8]) -> Option<Picture> {
    let mut reader = image::ImageReader::new(Bytes::new(data))
        .with_guessed_format()
        .ok()?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(LARGEST_SIDE);
    limits.max_image_height = Some(LARGEST_SIDE);
    reader.limits(limits);
    let picture = reader.decode().ok()?.into_rgba8();
    Some(Picture {
        width: picture.width(),
        height: picture.height(),
        rgba: picture.into_raw(),
    })
}

/// The picture of an `OSC 1337 ; File=` sequence that is to be shown, on a screen of `columns` and `rows` cells of
/// `cell` pixels.
pub fn iterm(body: &[u8], screen: (u16, u16), cell: (u16, u16)) -> Option<Put> {
    let colon = body.iter().position(|&b| b == b':')?;
    let arguments = std::str::from_utf8(&body[..colon]).ok()?;
    let value = |name: &str| {
        arguments
            .split(';')
            .filter_map(|pair| pair.split_once('='))
            .find_map(|(key, value)| (key == name).then_some(value))
    };
    // Anything else is a file to be saved, which a terminal is not asked to do here.
    if value("inline") != Some("1") {
        return None;
    }
    // `N` cells, `Npx` pixels or `N%` of the screen.
    let cells = |said: &str, screen: u16, cell: u16| {
        let (number, unit) = match (said.strip_suffix("px"), said.strip_suffix('%')) {
            (Some(number), _) => (number, 1.0 / f32::from(cell)),
            (_, Some(number)) => (number, f32::from(screen) / 100.0),
            _ => (said, 1.0),
        };
        let number: f32 = number.parse().ok()?;
        (number > 0.0 && number.is_finite()).then_some(number * unit)
    };
    let wanted = Wanted {
        columns: value("width").and_then(|said| cells(said, screen.0, cell.0)),
        rows: value("height").and_then(|said| cells(said, screen.1, cell.1)),
        stretch: value("preserveAspectRatio") == Some("0"),
    };
    let data = BASE64.decode(&body[colon + 1..]).ok()?;
    Some(Put {
        picture: Arc::new(decode(&data)?),
        wanted,
        kitty: None,
        unplaced: false,
        offset: (0, 0),
        stay: false,
    })
}

/// The colors a Sixel picture may use without saying what they are, as those of a VT340.
const VT340: [[u8; 3]; 16] = [
    [0, 0, 0],
    [51, 51, 204],
    [204, 36, 36],
    [51, 204, 51],
    [204, 51, 204],
    [51, 204, 204],
    [204, 204, 51],
    [120, 120, 120],
    [69, 69, 69],
    [87, 87, 153],
    [153, 69, 69],
    [87, 153, 87],
    [153, 87, 153],
    [87, 153, 153],
    [153, 153, 87],
    [204, 204, 204],
];

/// A Sixel picture: columns of six pixels, each in the color chosen last.
// The names are those of the coordinates and the parts of a color.
#[allow(clippy::many_single_char_names)]
pub fn sixel(body: &[u8]) -> Option<Picture> {
    let mut colors = [[0; 3]; 256];
    colors[..16].copy_from_slice(&VT340);
    let mut rows: Vec<Vec<[u8; 4]>> = Vec::new();
    let (mut x, mut y, mut color, mut times) = (0_u32, 0_u32, 0_usize, 1_u32);
    let (mut width, mut drawn) = (0, 0_usize);
    let mut at = 0;
    let numbers = |at: &mut usize| {
        let mut numbers = vec![0_u32];
        while let Some(&byte) = body.get(*at) {
            match byte {
                b'0'..=b'9' => {
                    let last = numbers.len() - 1;
                    numbers[last] = numbers[last]
                        .saturating_mul(10)
                        .saturating_add(u32::from(byte - b'0'));
                }
                b';' if numbers.len() < 8 => numbers.push(0),
                _ => break,
            }
            *at += 1;
        }
        numbers
    };
    while let Some(&byte) = body.get(at) {
        at += 1;
        match byte {
            b'"' => {
                // The size that is said, which may be more than what is drawn.
                if let [_, _, wide, high] = numbers(&mut at)[..] {
                    width = width.max(wide.min(LARGEST_SIDE));
                    let high = high.min(LARGEST_SIDE) as usize;
                    rows.resize_with(rows.len().max(high), Vec::new);
                }
            }
            b'#' => match numbers(&mut at)[..] {
                [number] => color = number as usize % 256,
                [number, space, a, b, c] => {
                    color = number as usize % 256;
                    colors[color] = if space == 1 {
                        hls(a, b, c)
                    } else {
                        [percent(a), percent(b), percent(c)]
                    };
                }
                _ => {}
            },
            b'!' => times = numbers(&mut at)[0].max(1),
            b'$' => x = 0,
            b'-' => (x, y) = (0, y.saturating_add(6).min(LARGEST_SIDE)),
            b'?'..=b'~' => {
                let bits = byte - b'?';
                let end = x.saturating_add(times).min(LARGEST_SIDE);
                // A long run costs as much as the pixels it sets.
                drawn = drawn.saturating_add((end - x) as usize);
                if drawn > (LARGEST_SIDE * LARGEST_SIDE) as usize {
                    return None;
                }
                for bit in 0..6 {
                    let row = (y + bit) as usize;
                    if bits & (1 << bit) == 0 || row >= LARGEST_SIDE as usize || end == x {
                        continue;
                    }
                    rows.resize_with(rows.len().max(row + 1), Vec::new);
                    let line = &mut rows[row];
                    line.resize(line.len().max(end as usize), [0; 4]);
                    let [r, g, b] = colors[color];
                    line[x as usize..end as usize].fill([r, g, b, 255]);
                    width = width.max(end);
                }
                (x, times) = (end, 1);
            }
            _ => {}
        }
    }
    let height = u32::try_from(rows.len()).ok()?;
    if width == 0 || height == 0 {
        return None;
    }
    let mut rgba = Vec::with_capacity(width as usize * height as usize * 4);
    for mut line in rows {
        line.resize(width as usize, [0; 4]);
        rgba.extend(line.into_iter().flatten());
    }
    Some(Picture {
        width,
        height,
        rgba,
    })
}

fn percent(value: u32) -> u8 {
    u8::try_from(value.min(100) * 255 / 100).unwrap_or(u8::MAX)
}

/// The color of a hue in degrees, which starts at blue, a lightness and a saturation in percent.
fn hls(hue: u32, lightness: u32, saturation: u32) -> [u8; 3] {
    #[allow(clippy::cast_precision_loss)]
    let (hue, lightness, saturation) = (
        ((hue % 360 + 240) % 360) as f32,
        lightness.min(100) as f32 / 100.0,
        saturation.min(100) as f32 / 100.0,
    );
    let chroma = (1.0 - 2.0_f32.mul_add(lightness, -1.0).abs()) * saturation;
    let part = |n: f32| {
        let k = (n + hue / 30.0) % 12.0;
        let part = (chroma / 2.0).mul_add(-(k - 3.0).min(9.0 - k).clamp(-1.0, 1.0), lightness);
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let part = (part * 255.0).round().clamp(0.0, 255.0) as u8;
        part
    };
    [part(0.0), part(8.0), part(4.0)]
}

#[cfg(test)]
mod tests {
    use base64::Engine as _;

    use super::{BASE64, Gallery, Kitty, Put, Scanner, Seen, iterm, sixel};

    fn said(gallery: &mut Gallery, body: &[u8]) -> (Option<String>, Option<Put>) {
        gallery.kitty(body, Default::default)
    }

    fn look(scanner: &mut Scanner, bytes: &[u8]) -> Vec<String> {
        let mut found = Vec::new();
        scanner.feed(bytes, true, |seen| {
            found.push(match seen {
                Seen::Text(text) => format!("text {}", text.escape_ascii()),
                Seen::Kitty(body) => format!("kitty {}", body.escape_ascii()),
                Seen::Sixel(body) => format!("sixel {}", body.escape_ascii()),
                Seen::Iterm(body) => format!("iterm {}", body.escape_ascii()),
                Seen::Device => "device".to_owned(),
            });
        });
        found
    }

    #[test]
    fn sequences_of_pictures_are_taken_out_of_the_output() {
        let mut scanner = Scanner::default();
        let found = look(
            &mut scanner,
            b"a\x1b_Ga=T;AAAA\x1b\\b\x1bP0;1q#0~\x1b\\\x1b]1337;File=inline=1:QQ==\x07c\x1b[c",
        );
        assert_eq!(
            found,
            [
                "text a",
                "kitty a=T;AAAA",
                "text b",
                "sixel #0~",
                "iterm inline=1:QQ==",
                "text c",
                "device"
            ]
        );
    }

    #[test]
    fn other_sequences_pass_as_they_came_even_in_pieces() {
        let mut scanner = Scanner::default();
        let all = b"\x1b[1;31mred\x1b]0;title\x07\x1bP$qm\x1b\\\x1b\x1b[0m\x1b_X\x1b\\";
        let mut passed = Vec::new();
        for piece in all.chunks(1) {
            scanner.feed(piece, true, |seen| match seen {
                Seen::Text(text) => passed.extend_from_slice(text),
                _ => panic!("none is a picture"),
            });
        }
        assert_eq!(passed, all);
    }

    #[test]
    fn keyboard_modes_are_not_pushed_without_end() {
        let mut scanner = Scanner::default();
        let mut popped = 0;
        for _ in 0..5000 {
            scanner.feed(b"\x1b[>1u", false, |seen| {
                if let Seen::Text(text) = seen {
                    popped += usize::from(text.starts_with(b"\x1b[<1u"));
                }
            });
        }
        assert_eq!(popped, 4000);
    }

    #[test]
    fn a_sixel_picture_has_its_colors_and_size() {
        // Two columns of six in red, then one row of six further down in green.
        let picture = sixel(b"#1;2;100;0;0#1!2~-#2;2;0;100;0@").expect("a picture");
        assert_eq!((picture.width, picture.height), (2, 7));
        assert_eq!(picture.rgba[..4], [255, 0, 0, 255]);
        assert_eq!(picture.rgba[6 * 2 * 4..6 * 2 * 4 + 4], [0, 255, 0, 255]);
        assert_eq!(picture.rgba[6 * 2 * 4 + 4..6 * 2 * 4 + 8], [0, 0, 0, 0]);
        assert!(sixel(b"").is_none());
    }

    #[test]
    fn kitty_sends_in_pieces_asks_and_deletes() {
        let mut gallery = Gallery::default();
        let pixels = BASE64.encode([1, 2, 3, 4, 5, 6]);
        let (first, rest) = pixels.split_at(4);
        let (answer, put) = said(
            &mut gallery,
            format!("a=T,f=24,s=2,v=1,i=7,m=1;{first}").as_bytes(),
        );
        assert!(answer.is_none() && put.is_none());
        let (answer, put) = said(&mut gallery, format!("m=0;{rest}").as_bytes());
        assert_eq!(answer.as_deref(), Some("\x1b_Gi=7;OK\x1b\\"));
        let picture = put.expect("shown").picture;
        assert_eq!(picture.rgba, [1, 2, 3, 255, 4, 5, 6, 255]);
        let kitty = Kitty {
            named: Some(7),
            placement: 0,
            z: 0,
        };
        let id = gallery.place(picture, 1.0, 1.0, Some(kitty));

        // A question keeps nothing, and a file is not read before folders are named.
        let (answer, put) = said(&mut gallery, b"a=q,i=9,s=1,v=1,f=24;AAAA");
        assert_eq!(answer.as_deref(), Some("\x1b_Gi=9;OK\x1b\\"));
        assert!(put.is_none());
        let (answer, _) = said(&mut gallery, b"a=T,i=9,t=f;L2V0Yy9wYXNzd2Q=");
        assert_eq!(answer.as_deref(), Some("\x1b_Gi=9;ENOTSUP\x1b\\"));

        let file = std::env::temp_dir().join(format!("orcxide-kitty-rgb-{}", std::process::id()));
        std::fs::write(&file, [9, 8, 7]).expect("written");
        gallery.files = Some(crate::kitty_files::roots(None));
        let named = BASE64.encode(file.as_os_str().as_encoded_bytes());
        let (answer, put) = said(
            &mut gallery,
            format!("a=T,i=9,t=f,f=24,s=1,v=1;{named}").as_bytes(),
        );
        assert_eq!(answer.as_deref(), Some("\x1b_Gi=9;OK\x1b\\"));
        assert_eq!(put.expect("shown").picture.rgba, [9, 8, 7, 255]);
        std::fs::remove_file(file).expect("removed");

        said(&mut gallery, b"a=d,d=i,i=7");
        assert!(gallery.get(id).is_none());
    }

    #[test]
    fn iterm_shows_what_is_inline_in_the_size_it_says() {
        // A picture of one red pixel.
        let png = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR4nGP4z8DwHwAFAAH/iZk9HQAAAABJRU5ErkJggg==";
        let shown = format!("inline=1;width=50%;height=32px:{png}");
        let put = iterm(shown.as_bytes(), (80, 24), (8, 16)).expect("shown");
        assert_eq!(put.wanted.columns, Some(40.0));
        assert_eq!(put.wanted.rows, Some(2.0));
        assert_eq!(put.picture.rgba, [255, 0, 0, 255]);
        let saved = format!("inline=0:{png}");
        assert!(iterm(saved.as_bytes(), (80, 24), (8, 16)).is_none());
    }
}
