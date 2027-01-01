//! `orcxide computer` through `xdg-desktop-portal`, for desktops such as COSMIC and GNOME: a picture of the screen
//! from the Screenshot portal, keys and the pointer through a `RemoteDesktop` session. The desktop asks the person
//! before it allows either.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::thread;
use std::time::Duration;

use zbus::blocking::{Connection, Proxy};
use zbus::zvariant::{DynamicType, ObjectPath, OwnedValue, Value};

use super::keymap;
use super::outputs::{self, Stream};

const DESTINATION: &str = "org.freedesktop.portal.Desktop";
const PATH: &str = "/org/freedesktop/portal/desktop";
const REMOTE: &str = "org.freedesktop.portal.RemoteDesktop";

/// How long the person has to answer a dialog of the desktop.
const PATIENCE: Duration = Duration::from_mins(2);

/// Something to be done in a session.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Input {
    /// A key by what it writes, pressed or released.
    Keysym(i32, bool),
    /// A key by where it is, for the modifiers.
    Keycode(i32, bool),
    /// Move to this point of a picture of the screen.
    Move(u16, u16),
    /// A step of the wheel: across or not, and which way.
    Scroll(bool, i32),
    /// A button of the pointer, pressed or released.
    Button(i32, bool),
}

/// The keysym of a character.
fn keysym_of(character: char) -> Result<i32, String> {
    let code = u32::from(character);
    let keysym = match character {
        '\n' => 0xff0d,
        '\t' => 0xff09,
        _ if character.is_control() => {
            return Err(format!("the character U+{code:04X} cannot be typed"));
        }
        _ if code < 0x100 => code,
        _ => 0x0100_0000 + code,
    };
    i32::try_from(keysym).map_err(|error| error.to_string())
}

/// The keysym of the name of a key, as `wtype` takes it.
fn keysym_named(name: &str) -> Result<i32, String> {
    let mut characters = name.chars();
    if let (Some(only), None) = (characters.next(), characters.next()) {
        return keysym_of(only);
    }
    let keysym = match name {
        "Return" => 0xff0d,
        "Tab" => 0xff09,
        "Escape" => 0xff1b,
        "BackSpace" => 0xff08,
        "Delete" => 0xffff,
        "Insert" => 0xff63,
        "Home" => 0xff50,
        "Left" => 0xff51,
        "Up" => 0xff52,
        "Right" => 0xff53,
        "Down" => 0xff54,
        "Prior" | "Page_Up" => 0xff55,
        "Next" | "Page_Down" => 0xff56,
        "End" => 0xff57,
        "space" => 0x20,
        "plus" => 0x2b,
        "minus" => 0x2d,
        _ => {
            let function: Option<i32> = name.strip_prefix('F').and_then(|n| n.parse().ok());
            match function {
                Some(n @ 1..=12) => 0xffbd + n,
                _ => return Err(format!("{name} is not the name of a key")),
            }
        }
    };
    Ok(keysym)
}

/// The inputs that type a text.
pub fn typing(text: &str) -> Result<Vec<Input>, String> {
    let mut all = Vec::new();
    for character in text.chars() {
        let keysym = keysym_of(character)?;
        all.extend([Input::Keysym(keysym, true), Input::Keysym(keysym, false)]);
    }
    Ok(all)
}

/// The press or the release of a modifier, by where its key is.
pub fn modifier(name: &str, pressed: bool) -> Result<Input, String> {
    chord(&format!("{name}+a"))?
        .into_iter()
        .next()
        .map(|input| match input {
            Input::Keycode(code, _) => Input::Keycode(code, pressed),
            other => other,
        })
        .ok_or_else(|| format!("{name} is not a modifier"))
}

/// The inputs of a chord such as `ctrl+shift+t`.
pub fn chord(chord: &str) -> Result<Vec<Input>, String> {
    let mut parts: Vec<&str> = chord.split('+').collect();
    let key = parts.pop().unwrap_or_default();
    let keysym = keysym_named(key)?;
    // Where these keys are, by the numbers of Linux.
    let held = parts
        .iter()
        .map(|modifier| match *modifier {
            "ctrl" => Ok(29),
            "shift" => Ok(42),
            "alt" => Ok(56),
            "logo" => Ok(125),
            other => Err(format!("{other} is not shift, ctrl, alt or logo")),
        })
        .collect::<Result<Vec<i32>, String>>()?;
    let mut all: Vec<Input> = held.iter().map(|&k| Input::Keycode(k, true)).collect();
    all.extend([Input::Keysym(keysym, true), Input::Keysym(keysym, false)]);
    all.extend(held.iter().rev().map(|&k| Input::Keycode(k, false)));
    Ok(all)
}

/// The inputs of a press of a button at a point.
pub fn click(x: u16, y: u16, button: &str) -> Vec<Input> {
    let button = match button {
        "right" => 0x111,
        "middle" => 0x112,
        _ => 0x110,
    };
    vec![
        Input::Move(x, y),
        Input::Button(button, true),
        Input::Button(button, false),
    ]
}

fn said(error: impl std::fmt::Display) -> String {
    format!("the desktop portal: {error}")
}

/// A connection to the portal, and the names of what is asked of it.
struct Portal {
    connection: Connection,
    sender: String,
    asked: u32,
}

impl Portal {
    fn connect() -> Result<Self, String> {
        let connection = Connection::session().map_err(said)?;
        let sender = connection
            .unique_name()
            .ok_or_else(|| said("no name on the bus"))?
            .trim_start_matches(':')
            .replace('.', "_");
        Ok(Self {
            connection,
            sender,
            asked: 0,
        })
    }

    fn token(&mut self) -> String {
        self.asked += 1;
        format!("orcxide_{}_{}", std::process::id(), self.asked)
    }

    /// Make a request and wait for its answer. `body` is given the token that names the request.
    fn request<B>(
        &mut self,
        interface: &str,
        method: &str,
        body: impl FnOnce(String) -> B,
    ) -> Result<HashMap<String, OwnedValue>, String>
    where
        B: serde::Serialize + DynamicType,
    {
        let token = self.token();
        let path = format!("{PATH}/request/{}/{token}", self.sender);
        let proxy = Proxy::new(
            &self.connection,
            DESTINATION,
            path,
            "org.freedesktop.portal.Request",
        )
        .map_err(said)?;
        // Listen before asking, so that a quick answer is not missed.
        let mut responses = proxy.receive_signal("Response").map_err(said)?;
        self.connection
            .call_method(
                Some(DESTINATION),
                PATH,
                Some(interface),
                method,
                &body(token),
            )
            .map_err(said)?;
        let (answer, answered) = mpsc::channel();
        thread::spawn(move || {
            let _ = answer.send(responses.next());
        });
        let message = answered
            .recv_timeout(PATIENCE)
            .map_err(|_| format!("{method}: the dialog of the desktop was not answered"))?
            .ok_or_else(|| said("the connection ended"))?;
        let (code, results): (u32, HashMap<String, OwnedValue>) =
            message.body().deserialize().map_err(said)?;
        match code {
            0 => Ok(results),
            1 => Err(format!(
                "{method}: not allowed by the person at the desktop"
            )),
            _ => Err(format!("{method}: the desktop did not do it")),
        }
    }
}

/// The path that a `file://` address names.
fn path_of(uri: &str) -> Option<PathBuf> {
    use std::os::unix::ffi::OsStringExt;

    let mut left = uri.strip_prefix("file://")?.bytes();
    let mut path = Vec::new();
    while let Some(byte) = left.next() {
        if byte == b'%' {
            let digits = [left.next()?, left.next()?];
            path.push(u8::from_str_radix(std::str::from_utf8(&digits).ok()?, 16).ok()?);
        } else {
            path.push(byte);
        }
    }
    Some(std::ffi::OsString::from_vec(path).into())
}

/// Write a picture of the screen to `file`.
pub fn screenshot(file: &Path) -> Result<(), String> {
    let mut portal = Portal::connect()?;
    let results = portal.request("org.freedesktop.portal.Screenshot", "Screenshot", |token| {
        let options = HashMap::from([
            ("handle_token", Value::from(token)),
            ("interactive", Value::from(false)),
        ]);
        ("", options)
    })?;
    let uri = results
        .get("uri")
        .and_then(|uri| <&str>::try_from(uri).ok())
        .and_then(path_of)
        .ok_or_else(|| said("no picture was given"))?;
    std::fs::copy(&uri, file).map_err(|error| format!("{}: {error}", file.display()))?;
    // The picture that the desktop made is not left behind.
    let _ = std::fs::remove_file(uri);
    Ok(())
}

/// The streams in what `Start` answered.
fn streams(results: &HashMap<String, OwnedValue>) -> Vec<Stream> {
    type Given = Vec<(u32, HashMap<String, OwnedValue>)>;
    let given = results
        .get("streams")
        .and_then(|value| value.try_clone().ok())
        .and_then(|value| Given::try_from(value).ok());
    let pair = |properties: &HashMap<String, OwnedValue>, name: &str| {
        let value = properties.get(name)?.try_clone().ok()?;
        <(i32, i32)>::try_from(value).ok()
    };
    given
        .into_iter()
        .flatten()
        .map(|(node, properties)| Stream {
            node,
            position: pair(&properties, "position"),
            size: pair(&properties, "size").unwrap_or_default(),
        })
        .collect()
}

/// Send one input.
fn tell<B>(connection: &Connection, method: &str, body: &B) -> Result<(), String>
where
    B: serde::Serialize + DynamicType,
{
    connection
        .call_method(Some(DESTINATION), PATH, Some(REMOTE), method, body)
        .map(drop)
        .map_err(|error| format!("{method}: {error}"))
}

/// Where the token is kept that stands for what the person allowed, so that they are not asked at every command.
fn token_file(state: Option<PathBuf>, home: Option<PathBuf>) -> Option<PathBuf> {
    let state = state
        .filter(|path| path.is_absolute())
        .or_else(|| Some(home?.join(".local/state")))?;
    Some(
        state
            .join("orcxide")
            .join(orcxide_protocol::profile()?)
            .join("computer-token"),
    )
}

fn kept_token_file() -> Option<PathBuf> {
    let variable = |name| std::env::var_os(name).map(PathBuf::from);
    token_file(variable("XDG_STATE_HOME"), variable("HOME"))
}

/// Keep the token for the next command; only the user may read it.
fn keep(file: &Path, token: &str) -> std::io::Result<()> {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;

    if let Some(parent) = file.parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(file)?
        .write_all(token.as_bytes())
}

/// Do `inputs` in a session that the person allows.
pub fn send(inputs: &[Input], cosmic: bool) -> Result<(), String> {
    let mut portal = Portal::connect()?;
    let session_token = portal.token();
    let created = portal.request(REMOTE, "CreateSession", |token| {
        (HashMap::from([
            ("handle_token", Value::from(token)),
            ("session_handle_token", Value::from(session_token)),
        ]),)
    })?;
    let session = created
        .get("session_handle")
        .and_then(|value| <&str>::try_from(value).ok())
        .and_then(|path| ObjectPath::try_from(path.to_owned()).ok())
        .ok_or_else(|| said("no session was made"))?;
    let done = in_session(&mut portal, &session, inputs, cosmic);
    let closed = portal.connection.call_method(
        Some(DESTINATION),
        &session,
        Some("org.freedesktop.portal.Session"),
        "Close",
        &(),
    );
    done?;
    closed.map(drop).map_err(said)
}

/// Send each input of a session that was started.
fn perform(
    connection: &Connection,
    session: &ObjectPath<'_>,
    inputs: &[Input],
    streams: &[Stream],
    cosmic: bool,
) -> Result<(), String> {
    let options = HashMap::<&str, Value<'_>>::new();
    for input in inputs {
        let state = |pressed: bool| u32::from(pressed);
        match *input {
            Input::Keysym(key, pressed) => {
                let body = (session, &options, key, state(pressed));
                tell(connection, "NotifyKeyboardKeysym", &body)?;
            }
            Input::Keycode(key, pressed) => {
                let body = (session, &options, key, state(pressed));
                tell(connection, "NotifyKeyboardKeycode", &body)?;
            }
            Input::Button(button, pressed) => {
                let body = (session, &options, button, state(pressed));
                tell(connection, "NotifyPointerButton", &body)?;
            }
            Input::Scroll(across, steps) => {
                let body = (session, &options, u32::from(across), steps);
                tell(connection, "NotifyPointerAxisDiscrete", &body)?;
            }
            Input::Move(x, y) => {
                let (node, across, down) =
                    outputs::locate((x, y), &outputs::list()?, streams, cosmic)?;
                let body = (session, &options, node, across, down);
                tell(connection, "NotifyPointerMotionAbsolute", &body)?;
                // So that the window under the pointer knows of it before a button is pressed.
                thread::sleep(Duration::from_millis(50));
            }
        }
    }
    Ok(())
}

fn in_session(
    portal: &mut Portal,
    session: &ObjectPath<'_>,
    inputs: &[Input],
    cosmic: bool,
) -> Result<(), String> {
    let file = kept_token_file();
    let kept = file
        .as_deref()
        .and_then(|file| std::fs::read_to_string(file).ok());
    portal.request(REMOTE, "SelectDevices", |token| {
        let mut options = HashMap::from([
            ("handle_token", Value::from(token)),
            // The keyboard and the pointer.
            ("types", Value::from(3_u32)),
            // Until the person withdraws it.
            ("persist_mode", Value::from(2_u32)),
        ]);
        if let Some(kept) = kept {
            options.insert("restore_token", Value::from(kept));
        }
        (session, options)
    })?;
    // The pointer is placed within a stream of a screen. Asked for even when only keys are sent, so that what the
    // person allowed once stands for both.
    portal.request(
        "org.freedesktop.portal.ScreenCast",
        "SelectSources",
        |token| {
            let options = HashMap::from([
                ("handle_token", Value::from(token)),
                ("types", Value::from(1_u32)),
                ("multiple", Value::from(true)),
            ]);
            (session, options)
        },
    )?;
    let started = portal.request(REMOTE, "Start", |token| {
        (
            session,
            "",
            HashMap::from([("handle_token", Value::from(token))]),
        )
    })?;
    // GNOME lets the person share the screen without letting keys and the pointer through.
    let devices = started
        .get("devices")
        .and_then(|devices| u32::try_from(devices).ok())
        .unwrap_or_default();
    if devices & 3 != 3 {
        return Err(
            "keys and the pointer were not allowed: turn on remote interaction in the dialog of the desktop"
                .to_owned(),
        );
    }
    // A token serves once: the next one is given with the answer.
    if let (Some(file), Some(next)) = (
        file,
        started
            .get("restore_token")
            .and_then(|token| <&str>::try_from(token).ok()),
    ) {
        keep(&file, next).map_err(|error| format!("{}: {error}", file.display()))?;
    }
    let streams = streams(&started);

    let options = HashMap::<&str, Value<'_>>::new();
    let connection = &portal.connection;
    // Desktops make their virtual devices at the first input of a session, and lose it: COSMIC drops what arrives
    // before the devices are there, and on GNOME the first key never reaches the window. Send what does nothing
    // first, a pointer that does not move and a tap of Shift, and give each device time.
    let nowhere = (session, &options, 0.0_f64, 0.0_f64);
    tell(connection, "NotifyPointerMotion", &nowhere)?;
    for pressed in [1_u32, 0] {
        let shift = (session, &options, 42_i32, pressed);
        tell(connection, "NotifyKeyboardKeycode", &shift)?;
    }
    thread::sleep(Duration::from_millis(300));
    // Asked now: without a keyboard plugged in, the seat has one only since the Shift above.
    if !cosmic && let Some(layout) = keymap::of_the_seat() {
        let wanted = inputs.iter().filter_map(|input| match *input {
            Input::Keysym(key, true) => u32::try_from(key).ok(),
            _ => None,
        });
        if let Some(what) = keymap::missing(wanted, &layout) {
            return Err(format!(
                "{what} cannot be typed: no key of the keyboard layout has it, so nothing was typed"
            ));
        }
    }
    perform(connection, session, inputs, &streams, cosmic)?;
    // Closing the session drops what the desktop has not handled yet.
    thread::sleep(Duration::from_millis(200));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_and_chords_become_keys() {
        assert_eq!(
            typing("é\n"),
            Ok(vec![
                Input::Keysym(0xe9, true),
                Input::Keysym(0xe9, false),
                Input::Keysym(0xff0d, true),
                Input::Keysym(0xff0d, false),
            ])
        );
        assert_eq!(
            typing("あ").expect("typed")[0],
            Input::Keysym(0x0100_3042, true)
        );
        assert!(typing("\u{1}").is_err());
        assert_eq!(
            chord("ctrl+shift+F5"),
            Ok(vec![
                Input::Keycode(29, true),
                Input::Keycode(42, true),
                Input::Keysym(0xffc2, true),
                Input::Keysym(0xffc2, false),
                Input::Keycode(42, false),
                Input::Keycode(29, false),
            ])
        );
        assert!(chord("hyper+a").is_err());
        assert!(chord("ctrl+Nothing").is_err());
        assert_eq!(click(1, 2, "right")[1], Input::Button(0x111, true));
    }

    #[test]
    fn the_token_is_kept_for_the_user_alone() {
        use std::os::unix::fs::PermissionsExt;

        let root =
            std::env::temp_dir().join(format!("orcxide-portal-token-{}", std::process::id()));
        assert!(
            token_file(Some(root.clone()), None)
                .expect("path")
                .ends_with("computer-token")
        );
        assert_eq!(
            token_file(None, Some("/home/u".into())),
            token_file(Some("/home/u/.local/state".into()), None)
        );
        let file = root.join("a/computer-token");
        keep(&file, "one").expect("kept");
        keep(&file, "2").expect("kept again");
        assert_eq!(std::fs::read_to_string(&file).expect("read"), "2");
        let mode = std::fs::metadata(&file)
            .expect("there")
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o600);
        std::fs::remove_dir_all(root).expect("removed");
    }

    #[test]
    fn a_file_address_is_read() {
        assert_eq!(
            path_of("file:///tmp/a%20b.png"),
            Some(PathBuf::from("/tmp/a b.png"))
        );
        assert_eq!(path_of("https://example.org"), None);
    }
}
