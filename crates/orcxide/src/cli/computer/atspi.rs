//! The accessibility bus of the desktop (AT-SPI), through which the applications say what their windows hold.
//!
//! Ported from Orca (<https://github.com/stablyai/orca>) at commit 219953a35ee6, what is asked of a node and done
//! with it: `native/computer-use-linux/runtime.py`.
//! Copyright (c) 2026 Lovecast Inc., MIT License: see `licenses/orca-MIT.txt`.

use std::time::Duration;

use serde::Serialize;
use zbus::blocking::Connection;
use zbus::zvariant::{DynamicType, OwnedObjectPath, OwnedValue, Value as Variant};

use super::tree::{Said, Source};

/// How long one question to an application may take, as in Orca.
const PATIENCE: Duration = Duration::from_millis(800);
/// A text is cut here.
const LONGEST: i32 = 500;

const ACCESSIBLE: &str = "org.a11y.atspi.Accessible";
const ACTION: &str = "org.a11y.atspi.Action";
const COMPONENT: &str = "org.a11y.atspi.Component";
const EDITABLE: &str = "org.a11y.atspi.EditableText";
const TEXT: &str = "org.a11y.atspi.Text";
const VALUE: &str = "org.a11y.atspi.Value";

// The bits of `AtspiStateType`.
const ENABLED: u32 = 8;
const FOCUSED: u32 = 12;
const SENSITIVE: u32 = 24;

/// An object of an application: the name of its connection and its path.
pub type Node = (String, OwnedObjectPath);

pub struct Bus {
    connection: Connection,
}

impl Bus {
    /// Reach the accessibility bus that the session bus knows of.
    pub fn reach() -> Result<Self, String> {
        let unreachable =
            |error: zbus::Error| format!("the accessibility bus cannot be reached: {error}");
        let session = Connection::session().map_err(unreachable)?;
        let address: String = session
            .call_method(
                Some("org.a11y.Bus"),
                "/org/a11y/bus",
                Some("org.a11y.Bus"),
                "GetAddress",
                &(),
            )
            .map_err(unreachable)?
            .body()
            .deserialize()
            .map_err(unreachable)?;
        let connection = zbus::blocking::connection::Builder::address(address.as_str())
            .map_err(unreachable)?
            .method_timeout(PATIENCE)
            .build()
            .map_err(unreachable)?;
        Ok(Self { connection })
    }

    #[cfg(test)]
    pub const fn over(connection: Connection) -> Self {
        Self { connection }
    }

    fn call<B, R>(&self, node: &Node, interface: &str, method: &str, body: &B) -> Result<R, String>
    where
        B: Serialize + DynamicType,
        R: for<'d> serde::Deserialize<'d> + zbus::zvariant::Type,
    {
        let (name, path) = node;
        self.connection
            .call_method(Some(name.as_str()), path, Some(interface), method, body)
            .and_then(|reply| reply.body().deserialize::<R>())
            .map_err(|error| format!("{method}: {error}"))
    }

    fn property<T: TryFrom<OwnedValue>>(
        &self,
        node: &Node,
        interface: &str,
        name: &str,
    ) -> Option<T> {
        let value: OwnedValue = self
            .call(
                node,
                "org.freedesktop.DBus.Properties",
                "Get",
                &(interface, name),
            )
            .ok()?;
        T::try_from(value).ok()
    }

    /// The applications that are on the bus.
    pub fn applications(&self) -> Result<Vec<Node>, String> {
        let root = OwnedObjectPath::try_from("/org/a11y/atspi/accessible/root")
            .map_err(|error| error.to_string())?;
        let registry = ("org.a11y.atspi.Registry".to_owned(), root);
        self.call(&registry, ACCESSIBLE, "GetChildren", &())
    }

    /// The process of the application; none where the bus does not tell.
    pub fn process(&self, node: &Node) -> Option<u32> {
        let reply = self.connection.call_method(
            Some("org.freedesktop.DBus"),
            "/org/freedesktop/DBus",
            Some("org.freedesktop.DBus"),
            "GetConnectionUnixProcessID",
            &node.0.as_str(),
        );
        reply.ok()?.body().deserialize().ok()
    }

    pub fn name(&self, node: &Node) -> String {
        self.property(node, ACCESSIBLE, "Name").unwrap_or_default()
    }

    pub fn role(&self, node: &Node) -> String {
        self.call(node, ACCESSIBLE, "GetRoleName", &())
            .unwrap_or_default()
    }

    fn interfaces(&self, node: &Node) -> Vec<String> {
        self.call(node, ACCESSIBLE, "GetInterfaces", &())
            .unwrap_or_default()
    }

    /// The names of the actions, in their order.
    pub fn actions(&self, node: &Node) -> Vec<String> {
        let count: i32 = self.property(node, ACTION, "NActions").unwrap_or_default();
        (0..count.clamp(0, 32))
            .map(|at| {
                self.call(node, ACTION, "GetName", &(at,))
                    .unwrap_or_default()
            })
            .collect()
    }

    pub fn act(&self, node: &Node, at: usize) -> Result<(), String> {
        let at = i32::try_from(at).map_err(|error| error.to_string())?;
        let done: bool = self.call(node, ACTION, "DoAction", &(at,))?;
        done.then_some(())
            .ok_or_else(|| "the application did not do the action".to_owned())
    }

    /// Put `value` in place of what the element holds: its text, or else its number.
    pub fn set(&self, node: &Node, value: &str) -> Result<(), String> {
        let interfaces = self.interfaces(node);
        let has = |name: &str| interfaces.iter().any(|interface| interface == name);
        if has(EDITABLE) {
            let done: bool = self.call(node, EDITABLE, "SetTextContents", &(value,))?;
            if done {
                return Ok(());
            }
        }
        if has(VALUE)
            && let Ok(number) = value.parse::<f64>()
        {
            let body = (VALUE, "CurrentValue", Variant::from(number));
            return self.call(node, "org.freedesktop.DBus.Properties", "Set", &body);
        }
        Err("element value is not settable".to_owned())
    }

    pub fn grab_focus(&self, node: &Node) -> Result<(), String> {
        let done: bool = self.call(node, COMPONENT, "GrabFocus", &())?;
        done.then_some(())
            .ok_or_else(|| "the element did not take the focus".to_owned())
    }

    /// Left, top, width and height within its window.
    pub fn extents(&self, node: &Node) -> Option<(i32, i32, i32, i32)> {
        // 1 is `ATSPI_COORD_TYPE_WINDOW`.
        let extents: (i32, i32, i32, i32) =
            self.call(node, COMPONENT, "GetExtents", &(1_u32,)).ok()?;
        (extents.2 > 0 && extents.3 > 0).then_some(extents)
    }

    fn value(&self, node: &Node) -> String {
        let interfaces = self.interfaces(node);
        let has = |name: &str| interfaces.iter().any(|interface| interface == name);
        if has(TEXT) {
            let count: i32 = self
                .property(node, TEXT, "CharacterCount")
                .unwrap_or_default();
            if count > 0 {
                let mut text: String = self
                    .call(node, TEXT, "GetText", &(0_i32, count.min(LONGEST)))
                    .unwrap_or_default();
                if count > LONGEST {
                    text.push_str("...");
                }
                return text;
            }
        }
        if has(VALUE)
            && let Some(number) = self.property::<f64>(node, VALUE, "CurrentValue")
        {
            return number.to_string();
        }
        String::new()
    }
}

impl Source for Bus {
    type Node = Node;

    fn said(&self, node: &Node) -> Said {
        let states: Vec<u32> = self
            .call(node, ACCESSIBLE, "GetState", &())
            .unwrap_or_default();
        let has = |bit: u32| {
            let word = states.get(usize::try_from(bit / 32).unwrap_or_default());
            word.is_some_and(|word| word & (1 << (bit % 32)) != 0)
        };
        Said {
            role: self.role(node),
            name: self.name(node),
            id: self
                .property(node, ACCESSIBLE, "AccessibleId")
                .unwrap_or_default(),
            value: self.value(node),
            actions: self.actions(node),
            // Toolkits set both on what can be used; of a node whose states cannot be read nothing is said.
            disabled: !states.is_empty() && !has(ENABLED) && !has(SENSITIVE),
            focused: has(FOCUSED),
        }
    }

    fn children(&self, node: &Node) -> Vec<Node> {
        self.call(node, ACCESSIBLE, "GetChildren", &())
            .unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    use std::os::unix::net::UnixStream;
    use std::sync::{Arc, Mutex};

    use zbus::blocking::connection;
    use zbus::{Guid, interface};

    use super::*;
    use crate::cli::computer::tree;

    /// What was done to the stand-in.
    type Done = Arc<Mutex<Vec<String>>>;

    struct Element {
        role: &'static str,
        name: &'static str,
        children: Vec<&'static str>,
        interfaces: Vec<&'static str>,
    }

    #[allow(clippy::unused_self)]
    #[interface(name = "org.a11y.atspi.Accessible")]
    impl Element {
        #[zbus(property)]
        fn name(&self) -> String {
            self.name.to_owned()
        }

        #[zbus(property)]
        fn accessible_id(&self) -> String {
            String::new()
        }

        fn get_role_name(&self) -> String {
            self.role.to_owned()
        }

        fn get_state(&self) -> Vec<u32> {
            vec![1 << ENABLED, 0]
        }

        fn get_interfaces(&self) -> Vec<String> {
            self.interfaces
                .iter()
                .map(|&name| name.to_owned())
                .collect()
        }

        fn get_children(&self) -> Vec<(String, OwnedObjectPath)> {
            self.children
                .iter()
                .map(|path| {
                    (
                        ":1.1".to_owned(),
                        OwnedObjectPath::try_from(*path).expect("path"),
                    )
                })
                .collect()
        }
    }

    struct Press(Done);

    #[allow(clippy::unused_self)]
    #[interface(name = "org.a11y.atspi.Action")]
    impl Press {
        #[zbus(property, name = "NActions")]
        fn n_actions(&self) -> i32 {
            1
        }

        fn get_name(&self, at: i32) -> String {
            if at == 0 { "click" } else { "" }.to_owned()
        }

        fn do_action(&self, at: i32) -> bool {
            self.0.lock().expect("done").push(format!("action {at}"));
            true
        }
    }

    struct Entry(Done);

    #[interface(name = "org.a11y.atspi.EditableText")]
    impl Entry {
        fn set_text_contents(&self, text: &str) -> bool {
            self.0.lock().expect("done").push(format!("set {text}"));
            true
        }
    }

    fn element(
        role: &'static str,
        name: &'static str,
        children: &[&'static str],
        interfaces: &[&'static str],
    ) -> Element {
        Element {
            role,
            name,
            children: children.to_vec(),
            interfaces: interfaces.to_vec(),
        }
    }

    #[test]
    fn a_window_is_read_and_acted_on_over_the_bus() {
        let done = Done::default();
        let (ours, theirs) = UnixStream::pair().expect("pair");
        let acted = done.clone();
        let serving = std::thread::spawn(move || {
            connection::Builder::async_io_unix_stream(theirs)
                .server(Guid::generate())
                .and_then(|builder| {
                    builder
                        .p2p()
                        .serve_at("/w", element("frame", "Window", &["/b", "/e"], &[]))
                })
                .and_then(|builder| {
                    builder.serve_at("/b", element("push button", "Save", &[], &[ACTION]))
                })
                .and_then(|builder| builder.serve_at("/b", Press(acted.clone())))
                .and_then(|builder| {
                    builder.serve_at("/e", element("entry", "Name", &[], &[EDITABLE]))
                })
                .and_then(|builder| builder.serve_at("/e", Entry(acted)))
                .and_then(connection::Builder::build)
                .expect("server")
        });
        let client = connection::Builder::async_io_unix_stream(ours)
            .p2p()
            .method_timeout(PATIENCE)
            .build()
            .expect("client");
        let _served = serving.join().expect("served");
        let bus = Bus::over(client);
        let window = (
            ":1.1".to_owned(),
            OwnedObjectPath::try_from("/w").expect("path"),
        );

        let listing = tree::list(&bus, &window, &[]);
        assert_eq!(
            listing.text(None, None),
            "0 frame Window\n\t1 push button Save\n\t2 entry Name"
        );

        let children = bus.children(&window);
        bus.act(&children[0], 0).expect("press");
        bus.set(&children[1], "Ada").expect("set");
        assert!(bus.set(&children[0], "Ada").is_err());
        assert_eq!(*done.lock().expect("done"), ["action 0", "set Ada"]);
    }
}
