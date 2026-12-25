// The icon of the tray, its menu and what it says while something waits follow Orca
// (https://github.com/stablyai/orca), commit f1b336028:
//   src/main/tray/system-tray.ts
//   src/main/tray/system-tray-menu.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! An icon in the tray of the desktop, as a `StatusNotifierItem` with its menu. A desktop without a tray shows
//! nothing, and nothing is missed.

// The methods and properties of a D-Bus interface take the object, whether they read it or not.
#![allow(
    clippy::unused_self,
    clippy::missing_const_for_fn,
    clippy::unnecessary_literal_bound,
    clippy::used_underscore_binding
)]

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;

use zbus::blocking::connection::Builder;
use zbus::blocking::{Connection, Proxy};
use zbus::object_server::SignalEmitter;
use zbus::zvariant::{ObjectPath, OwnedValue, Value};

use crate::i18n::tr;

const ITEM: &str = "/StatusNotifierItem";
const MENU: &str = "/MenuBar";
const WATCHER: &str = "org.kde.StatusNotifierWatcher";
/// The entries of the menu; 0 is the menu itself.
const OPEN: i32 = 1;
const LINE: i32 = 2;
const QUIT: i32 = 3;
const SETTINGS: i32 = 4;
const UPDATES: i32 = 5;
const SECOND_LINE: i32 = 6;
/// The entries as they are listed.
const ENTRIES: [i32; 6] = [OPEN, LINE, SETTINGS, UPDATES, SECOND_LINE, QUIT];
/// The width and height of the icon.
const SIZE: i32 = 22;

/// What was chosen in the tray.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Asked {
    Open,
    Settings,
    CheckForUpdates,
    Quit,
}

type Asking = async_channel::Sender<Asked>;
/// Width, height and the points, four bytes each: alpha, red, green, blue.
type Pixmap = (i32, i32, Vec<u8>);

/// The icon: a prompt in a square, with an amber dot while something waits.
fn picture(waiting: bool) -> Pixmap {
    let points = (0..SIZE)
        .flat_map(|y| (0..SIZE).map(move |x| (x, y)))
        .flat_map(|(x, y)| {
            let (dx, dy) = (x - (SIZE - 5), y - 4);
            if waiting && dx * dx + dy * dy <= 16 {
                return [0xff, 0xf5, 0x9e, 0x0b];
            }
            let corner = !(3..SIZE - 3).contains(&x) && !(3..SIZE - 3).contains(&y);
            if !(1..SIZE - 1).contains(&x) || !(1..SIZE - 1).contains(&y) || corner {
                return [0; 4];
            }
            // The sign ">" and the line under the cursor.
            let arrow = (5..=15).contains(&y) && (x - (10 - (y - 10).abs())).abs() <= 1;
            let line = (15..=16).contains(&y) && (11..=17).contains(&x);
            if arrow || line {
                [0xff, 0xfa, 0xfa, 0xfa]
            } else {
                [0xff, 0x27, 0x27, 0x2a]
            }
        })
        .collect();
    (SIZE, SIZE, points)
}

fn title(waiting: bool) -> String {
    if waiting {
        tr("orcxide - activity waiting").to_owned()
    } else {
        "orcxide".to_owned()
    }
}

struct Item {
    waiting: Arc<AtomicBool>,
    asking: Asking,
}

impl Item {
    fn ask(&self, asked: Asked) {
        // Nobody listens only while the program ends.
        let _ = self.asking.try_send(asked);
    }

    fn waiting(&self) -> bool {
        self.waiting.load(Ordering::Relaxed)
    }
}

#[zbus::interface(name = "org.kde.StatusNotifierItem")]
impl Item {
    #[zbus(property)]
    fn category(&self) -> &str {
        "ApplicationStatus"
    }

    #[zbus(property)]
    fn id(&self) -> &str {
        "orcxide"
    }

    #[zbus(property)]
    fn title(&self) -> String {
        "orcxide".to_owned()
    }

    #[zbus(property)]
    fn status(&self) -> &str {
        "Active"
    }

    #[zbus(property)]
    fn icon_name(&self) -> &str {
        ""
    }

    #[zbus(property)]
    fn icon_pixmap(&self) -> Vec<Pixmap> {
        vec![picture(self.waiting())]
    }

    #[zbus(property)]
    fn tool_tip(&self) -> (String, Vec<Pixmap>, String, String) {
        let said = title(self.waiting());
        (String::new(), Vec::new(), said, String::new())
    }

    #[zbus(property)]
    fn item_is_menu(&self) -> bool {
        false
    }

    #[zbus(property)]
    fn menu(&self) -> ObjectPath<'_> {
        ObjectPath::from_static_str_unchecked(MENU)
    }

    fn activate(&self, _x: i32, _y: i32) {
        self.ask(Asked::Open);
    }

    fn secondary_activate(&self, _x: i32, _y: i32) {
        self.ask(Asked::Open);
    }

    // The menu is drawn by the tray from `menu`.
    fn context_menu(&self, _x: i32, _y: i32) {}

    fn scroll(&self, _delta: i32, _orientation: &str) {}

    #[zbus(signal)]
    async fn new_icon(emitter: &SignalEmitter<'_>) -> zbus::Result<()>;

    #[zbus(signal)]
    async fn new_tool_tip(emitter: &SignalEmitter<'_>) -> zbus::Result<()>;
}

type Properties = HashMap<String, OwnedValue>;
/// An entry: its number, what it is, and the entries in it.
type Entry = (i32, Properties, Vec<OwnedValue>);

fn owned(value: Value<'_>) -> Option<OwnedValue> {
    value.try_into().ok()
}

fn properties(id: i32) -> Properties {
    let entries: &[(&str, Value<'_>)] = &match id {
        OPEN => vec![("label", Value::from(tr("Open orcxide")))],
        LINE | SECOND_LINE => vec![("type", Value::from("separator"))],
        SETTINGS => vec![("label", Value::from(tr("Settings")))],
        UPDATES => vec![("label", Value::from(tr("Check for Updates...")))],
        QUIT => vec![("label", Value::from(tr("Quit")))],
        _ => vec![("children-display", Value::from("submenu"))],
    };
    entries
        .iter()
        .filter_map(|(key, value)| Some(((*key).to_owned(), owned(value.try_clone().ok()?)?)))
        .collect()
}

struct Menu {
    asking: Asking,
}

impl Menu {
    fn chosen(&self, id: i32, event: &str) {
        if event != "clicked" {
            return;
        }
        let asked = match id {
            OPEN => Asked::Open,
            SETTINGS => Asked::Settings,
            UPDATES => Asked::CheckForUpdates,
            QUIT => Asked::Quit,
            _ => return,
        };
        let _ = self.asking.try_send(asked);
    }
}

#[zbus::interface(name = "com.canonical.dbusmenu")]
impl Menu {
    #[zbus(property)]
    fn version(&self) -> u32 {
        3
    }

    #[zbus(property)]
    fn status(&self) -> &str {
        "normal"
    }

    #[zbus(out_args("revision", "layout"))]
    fn get_layout(&self, parent: i32, _depth: i32, _names: Vec<String>) -> (u32, Entry) {
        let children = if parent == 0 {
            ENTRIES
                .into_iter()
                .filter_map(|id| {
                    let entry: Entry = (id, properties(id), Vec::new());
                    owned(Value::from(entry))
                })
                .collect()
        } else {
            Vec::new()
        };
        (1, (parent, properties(parent), children))
    }

    fn get_group_properties(&self, ids: Vec<i32>, _names: Vec<String>) -> Vec<(i32, Properties)> {
        ids.into_iter().map(|id| (id, properties(id))).collect()
    }

    fn event(&self, id: i32, event: &str, _data: Value<'_>, _time: u32) {
        self.chosen(id, event);
    }

    fn event_group(&self, events: Vec<(i32, String, OwnedValue, u32)>) -> Vec<i32> {
        for (id, event, ..) in events {
            self.chosen(id, &event);
        }
        Vec::new()
    }

    fn about_to_show(&self, _id: i32) -> bool {
        false
    }

    fn about_to_show_group(&self, _ids: Vec<i32>) -> (Vec<i32>, Vec<i32>) {
        (Vec::new(), Vec::new())
    }
}

/// Tell the watcher of the tray of the item; without one there is nothing to tell.
fn register(connection: &Connection, name: &str) {
    let watcher = Proxy::new(connection, WATCHER, "/StatusNotifierWatcher", WATCHER);
    let _ = watcher.and_then(|watcher| watcher.call_method("RegisterStatusNotifierItem", &(name,)));
}

/// Register now, and again whenever a tray comes to be, as after the panel was started anew.
fn keep_registered(connection: &Connection, name: String) -> zbus::Result<()> {
    let bus = Proxy::new(
        connection,
        "org.freedesktop.DBus",
        "/org/freedesktop/DBus",
        "org.freedesktop.DBus",
    )?;
    let owners = bus.receive_signal_with_args("NameOwnerChanged", &[(0, WATCHER)])?;
    register(connection, &name);
    let connection = connection.clone();
    thread::spawn(move || {
        for changed in owners {
            let body = changed.body();
            if body
                .deserialize::<(&str, &str, &str)>()
                .is_ok_and(|(_, _, owner)| !owner.is_empty())
            {
                register(&connection, &name);
            }
        }
    });
    Ok(())
}

pub struct Tray {
    connection: Connection,
    waiting: Arc<AtomicBool>,
}

impl Tray {
    /// Put the icon on the bus of the session, or on that at `address`.
    pub fn start(address: Option<&str>) -> zbus::Result<(Self, async_channel::Receiver<Asked>)> {
        let (asking, asked) = async_channel::unbounded();
        let waiting = Arc::new(AtomicBool::new(false));
        let item = Item {
            waiting: Arc::clone(&waiting),
            asking: asking.clone(),
        };
        let name = format!("org.kde.StatusNotifierItem-{}-1", std::process::id());
        let builder = match address {
            Some(address) => Builder::address(address)?,
            None => Builder::session()?,
        };
        let connection = builder
            .serve_at(ITEM, item)?
            .serve_at(MENU, Menu { asking })?
            .name(name.as_str())?
            .build()?;
        keep_registered(&connection, name)?;
        Ok((
            Self {
                connection,
                waiting,
            },
            asked,
        ))
    }

    /// Whether a tray shows the icon; asks the bus, so not for the thread of the window.
    pub fn probe(&self) -> impl FnOnce() -> bool + Send + 'static {
        let connection = self.connection.clone();
        move || {
            Proxy::new(&connection, WATCHER, "/StatusNotifierWatcher", WATCHER)
                .and_then(|watcher| watcher.get_property("IsStatusNotifierHostRegistered"))
                .unwrap_or(false)
        }
    }

    /// Mark the icon while something waits for the user.
    pub fn set_waiting(&self, waiting: bool) {
        if self.waiting.swap(waiting, Ordering::Relaxed) == waiting {
            return;
        }
        let Ok(item) = self.connection.object_server().interface::<_, Item>(ITEM) else {
            return;
        };
        let emitter = item.signal_emitter();
        // A tray that misses it shows the icon from before.
        zbus::block_on(async {
            let _ = Item::new_icon(emitter).await;
            let _ = Item::new_tool_tip(emitter).await;
        });
    }
}

#[cfg(test)]
pub mod tests {
    use std::io::{BufRead as _, BufReader};
    use std::process::{Child, Command, Stdio};
    use std::sync::mpsc;
    use std::time::Duration;

    use super::*;

    /// A bus of its own, so that nothing reaches the desktop of whoever runs the test.
    pub struct Bus(Child, pub String);

    impl Bus {
        pub fn start() -> Option<Self> {
            let mut child = Command::new("dbus-daemon")
                .args(["--session", "--nofork", "--print-address"])
                .stdout(Stdio::piped())
                .spawn()
                .ok()?;
            let mut address = String::new();
            BufReader::new(child.stdout.take()?)
                .read_line(&mut address)
                .ok()?;
            Some(Self(child, address.trim().to_owned()))
        }
    }

    impl Drop for Bus {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }

    /// Stands in for the tray of a desktop.
    struct Watcher(mpsc::Sender<String>);

    #[zbus::interface(name = "org.kde.StatusNotifierWatcher")]
    impl Watcher {
        fn register_status_notifier_item(&self, service: String) {
            let _ = self.0.send(service);
        }

        #[zbus(property)]
        fn is_status_notifier_host_registered(&self) -> bool {
            true
        }
    }

    #[test]
    fn the_icon_is_registered_and_its_menu_is_chosen_from() {
        let Some(bus) = Bus::start() else {
            eprintln!("skipped: no dbus-daemon");
            return;
        };
        let (tray, asked) = Tray::start(Some(&bus.1)).expect("tray");
        assert!(!tray.probe()(), "no tray shows the icon yet");
        // The tray of the desktop comes after the program.
        let (registered, items) = mpsc::channel();
        let desktop = Builder::address(bus.1.as_str())
            .and_then(|b| b.serve_at("/StatusNotifierWatcher", Watcher(registered)))
            .and_then(|b| b.name(WATCHER))
            .and_then(Builder::build)
            .expect("watcher");
        let item = items
            .recv_timeout(Duration::from_secs(10))
            .expect("registered");
        assert!(tray.probe()());

        let menu =
            Proxy::new(&desktop, item.as_str(), MENU, "com.canonical.dbusmenu").expect("menu");
        let layout: (u32, Entry) = menu
            .call("GetLayout", &(0, -1, Vec::<&str>::new()))
            .expect("layout");
        assert_eq!(layout.1.2.len(), 6);
        for id in [OPEN, SETTINGS, UPDATES, QUIT] {
            let _: () = menu
                .call("Event", &(id, "clicked", Value::from(0), 0_u32))
                .expect("event");
        }
        assert_eq!(asked.recv_blocking(), Ok(Asked::Open));
        assert_eq!(asked.recv_blocking(), Ok(Asked::Settings));
        assert_eq!(asked.recv_blocking(), Ok(Asked::CheckForUpdates));
        assert_eq!(asked.recv_blocking(), Ok(Asked::Quit));

        let proxy =
            Proxy::new(&desktop, item.as_str(), ITEM, "org.kde.StatusNotifierItem").expect("item");
        let before: Vec<Pixmap> = proxy.get_property("IconPixmap").expect("icon");
        let plain = picture(false);
        assert_eq!(
            plain.2.len(),
            usize::try_from(SIZE * SIZE * 4).expect("size")
        );
        tray.set_waiting(true);
        // What a proxy keeps is renewed only for properties that say their changes.
        let marked = Proxy::new(&desktop, item.as_str(), ITEM, "org.kde.StatusNotifierItem")
            .and_then(|proxy| proxy.get_property::<Vec<Pixmap>>("IconPixmap"))
            .expect("icon");
        assert_eq!(marked, vec![picture(true)]);
        assert_eq!(before, vec![plain]);
        assert_ne!(marked, before);
    }
}
