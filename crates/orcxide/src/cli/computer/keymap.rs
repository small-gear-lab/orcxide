//! What the keyboard layout of the seat has keys for. GNOME presses the key of the layout that has the keysym that is
//! asked for, and drops the keysym without a word when there is none: it is looked for before anything is typed.

use std::collections::HashSet;
use std::fs::File;
use std::os::unix::fs::FileExt as _;

use wayland_client::globals::{GlobalListContents, registry_queue_init};
use wayland_client::protocol::{wl_keyboard, wl_registry, wl_seat};
use wayland_client::{Connection, Dispatch, QueueHandle, WEnum};
use xkbcommon::xkb;

/// The keysyms of every key of a keymap, in all its layouts and levels.
fn keysyms(text: String) -> Option<HashSet<u32>> {
    let context = xkb::Context::new(xkb::CONTEXT_NO_FLAGS);
    let keymap = xkb::Keymap::new_from_string(
        &context,
        text,
        xkb::KEYMAP_FORMAT_TEXT_V1,
        xkb::KEYMAP_COMPILE_NO_FLAGS,
    )?;
    let mut found = HashSet::new();
    for code in keymap.min_keycode().raw()..=keymap.max_keycode().raw() {
        let key = xkb::Keycode::new(code);
        for layout in 0..keymap.num_layouts_for_key(key) {
            for level in 0..keymap.num_levels_for_key(key, layout) {
                let syms = keymap.key_get_syms_by_level(key, layout, level);
                found.extend(syms.iter().map(|sym| sym.raw()));
            }
        }
    }
    Some(found)
}

/// The first of `wanted` that no key has, as the character it writes.
pub fn missing(wanted: impl IntoIterator<Item = u32>, layout: &HashSet<u32>) -> Option<String> {
    let sym = wanted.into_iter().find(|sym| !layout.contains(sym))?;
    let character = char::from_u32(xkb::keysym_to_utf32(xkb::Keysym::new(sym)));
    Some(match character {
        Some(character) if !character.is_control() => format!("“{character}”"),
        _ => format!("the keysym {sym:#x}"),
    })
}

#[derive(Default)]
struct Asked {
    keyboard: bool,
    keymap: Option<String>,
}

impl Dispatch<wl_registry::WlRegistry, GlobalListContents> for Asked {
    fn event(
        _: &mut Self,
        _: &wl_registry::WlRegistry,
        _: wl_registry::Event,
        _: &GlobalListContents,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<wl_seat::WlSeat, ()> for Asked {
    fn event(
        state: &mut Self,
        _: &wl_seat::WlSeat,
        event: wl_seat::Event,
        (): &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let wl_seat::Event::Capabilities {
            capabilities: WEnum::Value(capabilities),
        } = event
        {
            state.keyboard = capabilities.contains(wl_seat::Capability::Keyboard);
        }
    }
}

impl Dispatch<wl_keyboard::WlKeyboard, ()> for Asked {
    fn event(
        state: &mut Self,
        _: &wl_keyboard::WlKeyboard,
        event: wl_keyboard::Event,
        (): &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let wl_keyboard::Event::Keymap {
            format: WEnum::Value(wl_keyboard::KeymapFormat::XkbV1),
            fd,
            size,
        } = event
        {
            let mut bytes = vec![0; size as usize];
            if File::from(fd).read_exact_at(&mut bytes, 0).is_ok() {
                // It ends with a zero byte.
                bytes.pop_if(|byte| *byte == 0);
                state.keymap = String::from_utf8(bytes).ok();
            }
        }
    }
}

/// The keysyms the seat has keys for, when the compositor says.
pub fn of_the_seat() -> Option<HashSet<u32>> {
    let connection = Connection::connect_to_env().ok()?;
    let (globals, mut queue) = registry_queue_init::<Asked>(&connection).ok()?;
    let handle = queue.handle();
    let seat: wl_seat::WlSeat = globals.bind(&handle, 1..=7, ()).ok()?;
    let mut asked = Asked::default();
    queue.roundtrip(&mut asked).ok()?;
    if !asked.keyboard {
        return None;
    }
    seat.get_keyboard(&handle, ());
    queue.roundtrip(&mut asked).ok()?;
    keysyms(asked.keymap?)
}

#[cfg(test)]
mod tests {
    use super::{keysyms, missing};

    #[test]
    fn what_no_key_has_is_named() {
        let keymap = r#"xkb_keymap {
            xkb_keycodes "k" { minimum = 8; maximum = 255; <AE01> = 10; };
            xkb_types "t" {
                type "TWO_LEVEL" { modifiers = Shift; map[Shift] = Level2; };
            };
            xkb_compat "c" { };
            xkb_symbols "s" { key <AE01> { type = "TWO_LEVEL", [ 1, exclam ] }; };
        };"#;
        let layout = keysyms(keymap.to_owned()).expect("the keymap compiles");
        assert_eq!(missing([0x31, 0x21], &layout), None);
        assert_eq!(missing([0x31, 0xe9], &layout).as_deref(), Some("“é”"));
        assert_eq!(
            missing([0xff0d], &layout).as_deref(),
            Some("the keysym 0xff0d")
        );
    }
}
