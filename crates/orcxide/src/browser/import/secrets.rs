//! The keys of the browsers of this computer, read from the keyring of the desktop over D-Bus: the Secret Service,
//! `KWallet`, and what the desktop portal keeps.
//!
//! Ported from Orca (<https://github.com/stablyai/orca>) at commit 7873f6ff7468:
//! `src/main/browser/cookies/sources/linux-browser-secrets.ts`, `linux-browser-kwallet.ts`,
//! `linux-browser-secret-lookup.ts` and `src/main/linux-secret-service/secret-service-unlock.ts`.
//! Copyright (c) 2026 Lovecast Inc., MIT License: see `licenses/orca-MIT.txt`.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError, mpsc};
use std::time::Duration;

use zbus::blocking::{Connection, MessageIterator, Proxy, connection};
use zbus::zvariant::{OwnedObjectPath, OwnedValue, Value};

use super::sources::Chromium;

/// How long the whole lookup is waited for: unlock prompts and wallet dialogs wait for a person.
const LOOKUP_TIME: Duration = Duration::from_secs(25);

const SERVICE: &str = "org.freedesktop.secrets";
const PATH: &str = "/org/freedesktop/secrets";
const WALLET_FOLDER_OF_THE_PORTAL: &str = "xdg-desktop-portal";
/// What the wallet is told who asks.
const APP: &str = "orcxide";

/// What the keyring gave. It is not `Debug`, so that it is never written to a log.
#[derive(Default, Clone)]
pub struct Secrets {
    /// The "Safe Storage" password of the browser.
    pub password: Option<Vec<u8>>,
    /// What the desktop portal keeps for it.
    pub portal: Vec<Vec<u8>>,
}

impl Secrets {
    fn add_portal(&mut self, secret: Vec<u8>) {
        if !secret.is_empty() && !self.portal.contains(&secret) {
            self.portal.push(secret);
        }
    }
}

/// Where the keyring is asked.
#[derive(Clone, Default)]
pub enum Bus {
    /// The session bus of the desktop.
    #[default]
    Session,
    /// There is none: nothing is asked. For tests, which must not touch the keyring of whoever runs them.
    None,
    /// A stand-in at the other end of a socket.
    #[cfg(test)]
    Given(Connection),
}

impl Bus {
    /// Ask for the secrets of `browser`; what could not be read is missing.
    pub fn read(&self, browser: &'static Chromium) -> Secrets {
        let connection = match self {
            Self::Session => connection::Builder::session()
                .and_then(|builder| builder.method_timeout(LOOKUP_TIME).build())
                .ok(),
            Self::None => None,
            #[cfg(test)]
            Self::Given(connection) => Some(connection.clone()),
        };
        let Some(connection) = connection else {
            return Secrets::default();
        };
        let kde = matches!(self, Self::Session) && kde_session();
        read_within(connection, browser, kde, LOOKUP_TIME)
    }
}

fn kde_session() -> bool {
    let said = |name| std::env::var(name).unwrap_or_default().to_lowercase();
    let desktop = format!(
        "{} {}",
        said("XDG_CURRENT_DESKTOP"),
        said("DESKTOP_SESSION")
    );
    said("KDE_FULL_SESSION") == "true"
        || desktop
            .split(|c: char| !c.is_ascii_alphanumeric())
            .any(|word| word == "kde" || word == "plasma")
}

/// What was read by the time `patience` is up.
fn read_within(
    connection: Connection,
    browser: &'static Chromium,
    kde: bool,
    patience: Duration,
) -> Secrets {
    let found = Arc::new(Mutex::new(Secrets::default()));
    let (done, waited) = mpsc::channel();
    let (asking, filled) = (connection.clone(), found.clone());
    std::thread::spawn(move || {
        // One backend failing must not hide the other.
        let _ = secret_service(&asking, browser, &filled);
        let lacking = {
            let found = lock(&filled);
            found.password.is_none() || kde && found.portal.is_empty()
        };
        if lacking {
            kwallet(&asking, browser, kde, &filled);
        }
        let _ = done.send(());
    });
    if waited.recv_timeout(patience).is_err() {
        // Ends what still waits for a dialog that nobody answers.
        let _ = connection.close();
    }
    lock(&found).clone()
}

fn lock(found: &Mutex<Secrets>) -> std::sync::MutexGuard<'_, Secrets> {
    found.lock().unwrap_or_else(PoisonError::into_inner)
}

/// A secret as the service sends it: the session, the parameters, the value and its content type.
type Sent = (OwnedObjectPath, Vec<u8>, Vec<u8>, String);

struct Service<'a> {
    proxy: Proxy<'a>,
    session: OwnedObjectPath,
    /// A prompt that was dismissed is not shown again.
    dismissed: bool,
}

impl<'a> Service<'a> {
    fn open(connection: &'a Connection) -> zbus::Result<Self> {
        let proxy = Proxy::new(connection, SERVICE, PATH, "org.freedesktop.Secret.Service")?;
        let (_, session): (OwnedValue, OwnedObjectPath) =
            proxy.call("OpenSession", &("plain", Value::from("")))?;
        Ok(Self {
            proxy,
            session,
            dismissed: false,
        })
    }

    /// The items that have `attributes`: those that are unlocked and those that are locked.
    fn search(
        &self,
        attributes: &HashMap<&str, &str>,
    ) -> zbus::Result<(Vec<OwnedObjectPath>, Vec<OwnedObjectPath>)> {
        self.proxy.call("SearchItems", &(attributes,))
    }

    fn values(&self, items: &[OwnedObjectPath]) -> Vec<Vec<u8>> {
        if items.is_empty() {
            return Vec::new();
        }
        let sent: zbus::Result<HashMap<OwnedObjectPath, Sent>> =
            self.proxy.call("GetSecrets", &(items, &self.session));
        let mut sent = sent.unwrap_or_default();
        items
            .iter()
            .filter_map(|item| sent.remove(item))
            .map(|(_, _, value, _)| value)
            .filter(|value| !value.is_empty())
            .collect()
    }

    /// Have the items unlocked, which shows the prompt of the keyring when it needs one.
    fn unlock(&mut self, items: &[OwnedObjectPath]) -> zbus::Result<Vec<OwnedObjectPath>> {
        if self.dismissed {
            return Ok(Vec::new());
        }
        let (mut unlocked, prompt): (Vec<OwnedObjectPath>, OwnedObjectPath) =
            self.proxy.call("Unlock", &(items,))?;
        if prompt.as_str() == "/" {
            return Ok(unlocked);
        }
        let connection = self.proxy.connection();
        let rule = zbus::MatchRule::builder()
            .msg_type(zbus::message::Type::Signal)
            .interface("org.freedesktop.Secret.Prompt")?
            .member("Completed")?
            .path(prompt.as_str())?
            .build();
        // Before the prompt is shown, so that its answer is not missed.
        let mut answers = MessageIterator::for_match_rule(rule, connection, None)?;
        let asked = Proxy::new(
            connection,
            SERVICE,
            prompt.as_str(),
            "org.freedesktop.Secret.Prompt",
        )?;
        asked.call::<_, _, ()>("Prompt", &("",))?;
        if let Some(answer) = answers.next() {
            let (dismissed, result): (bool, OwnedValue) = answer?.body().deserialize()?;
            self.dismissed = dismissed;
            if !dismissed {
                // Only the items that the prompt unlocked, not those that were already open.
                unlocked.extend(Vec::<OwnedObjectPath>::try_from(result).unwrap_or_default());
            }
        }
        Ok(unlocked)
    }

    fn close(&self) {
        let session = Proxy::new(
            self.proxy.connection(),
            SERVICE,
            self.session.as_str(),
            "org.freedesktop.Secret.Session",
        );
        if let Ok(session) = session {
            let _ = session.call::<_, _, ()>("Close", &());
        }
    }
}

fn secret_service(
    connection: &Connection,
    browser: &Chromium,
    found: &Mutex<Secrets>,
) -> zbus::Result<()> {
    let mut service = Service::open(connection)?;
    let by_name = HashMap::from([("service", browser.service), ("account", browser.account)]);
    let passwords = std::iter::once(by_name).chain(
        browser
            .applications
            .iter()
            .map(|application| HashMap::from([("application", *application)])),
    );
    // gnome-keyring keeps what the portal gives out so.
    let portals = browser.portal_ids.iter().map(|id| {
        HashMap::from([
            ("xdg:schema", "org.freedesktop.portal.Secret"),
            ("app_id", *id),
        ])
    });
    let mut locked = Vec::new();
    // Everything that is open is read first, before any prompt can use up the time.
    for attributes in passwords {
        if lock(found).password.is_some() {
            break;
        }
        let Ok((open, shut)) = service.search(&attributes) else {
            continue;
        };
        let value = service.values(&open).into_iter().next();
        if value.is_none() && !shut.is_empty() {
            locked.push((false, shut));
        }
        let mut found = lock(found);
        found.password = found.password.take().or(value);
    }
    for attributes in portals {
        let Ok((open, shut)) = service.search(&attributes) else {
            continue;
        };
        for value in service.values(&open) {
            lock(found).add_portal(value);
        }
        if !shut.is_empty() {
            locked.push((true, shut));
        }
    }
    for (portal, items) in locked {
        if !portal && lock(found).password.is_some() {
            continue;
        }
        let Ok(items) = service.unlock(&items) else {
            // One that failed is not asked again.
            break;
        };
        let values = service.values(&items);
        let mut found = lock(found);
        if portal {
            for value in values {
                found.add_portal(value);
            }
        } else {
            found.password = values.into_iter().next();
        }
    }
    service.close();
    Ok(())
}

/// Whether someone on the bus answers to `name` already.
fn owned(connection: &Connection, name: &str) -> bool {
    let bus = Proxy::new(
        connection,
        "org.freedesktop.DBus",
        "/org/freedesktop/DBus",
        "org.freedesktop.DBus",
    );
    bus.and_then(|bus| bus.call::<_, _, bool>("NameHasOwner", &(name,)))
        .unwrap_or_default()
}

fn kwallet(connection: &Connection, browser: &Chromium, kde: bool, found: &Mutex<Secrets>) {
    for version in ["kwalletd6", "kwalletd5"] {
        let name = format!("org.kde.{version}");
        // Outside KDE a wallet that is not running is not started.
        if !kde && !owned(connection, &name) {
            continue;
        }
        let path = format!("/modules/{version}");
        let Ok(wallet) = Proxy::new(connection, name, path, "org.kde.KWallet") else {
            continue;
        };
        if read_wallet(&wallet, browser, kde, found) {
            // Both serve the same files: one that was opened is enough.
            return;
        }
    }
}

/// Read what the network wallet holds of `browser`; false when the next wallet may be tried.
fn read_wallet(wallet: &Proxy<'_>, browser: &Chromium, kde: bool, found: &Mutex<Secrets>) -> bool {
    if !wallet.call("isEnabled", &()).unwrap_or(false) {
        return false;
    }
    let Ok(name) = wallet.call::<_, _, String>("networkWallet", &()) else {
        return false;
    };
    // This reads the index of the wallet, which is not locked: it never prompts.
    let exists = |folder: &str, key: &str| {
        let missing: zbus::Result<bool> = wallet.call("keyDoesNotExist", &(&name, folder, key));
        matches!(missing, Ok(false))
    };
    let (folder, entry) = browser.wallet;
    let (no_password, no_portal) = {
        let found = lock(found);
        (found.password.is_none(), found.portal.is_empty())
    };
    let password = no_password && exists(folder, entry);
    let portals: Vec<&str> = browser
        .portal_ids
        .iter()
        .copied()
        // KWallet's portal backend serves KDE sessions only.
        .filter(|id| kde && no_portal && exists(WALLET_FOLDER_OF_THE_PORTAL, id))
        .collect();
    // Opening can show the unlock dialog: only for entries that the wallet really has.
    if !password && portals.is_empty() {
        return false;
    }
    let Ok(handle) = wallet.call::<_, _, i32>("open", &(&name, 0_i64, APP)) else {
        return false;
    };
    if handle < 0 {
        return true;
    }
    if password {
        let read: zbus::Result<String> = wallet.call("readPassword", &(handle, folder, entry, APP));
        if let Ok(read) = read
            && !read.is_empty()
        {
            lock(found).password = Some(read.into_bytes());
        }
    }
    for id in portals {
        let read: zbus::Result<Vec<u8>> =
            wallet.call("readEntry", &(handle, WALLET_FOLDER_OF_THE_PORTAL, id, APP));
        if let Ok(read) = read {
            lock(found).add_portal(read);
        }
    }
    let _ = wallet.call::<_, _, i32>("close", &(handle, false, APP));
    true
}

#[cfg(test)]
pub mod tests {
    use std::os::unix::net::UnixStream;

    use zbus::interface;
    use zbus::zvariant::ObjectPath;

    use super::*;

    /// An item of the stand-in: its attributes, its value, and whether it is locked until a prompt is answered.
    type Item = (Vec<(String, String)>, Vec<u8>, bool);

    /// A keyring of the Secret Service that holds what a test gives it.
    #[derive(Clone, Default)]
    pub struct Keyring {
        items: Arc<Mutex<Vec<Item>>>,
        /// Whether the person dismisses the prompt.
        dismiss: bool,
        prompts: Arc<Mutex<usize>>,
    }

    impl Keyring {
        pub fn with(self, attributes: &[(&str, &str)], value: &[u8], locked: bool) -> Self {
            let attributes = attributes
                .iter()
                .map(|(key, value)| ((*key).to_owned(), (*value).to_owned()))
                .collect();
            self.items
                .lock()
                .expect("items")
                .push((attributes, value.to_vec(), locked));
            self
        }

        /// A connection to a service that serves this keyring, at the other end of a socket.
        pub fn bus(&self) -> (Bus, Connection) {
            let (ours, theirs) = UnixStream::pair().expect("sockets");
            let guid = zbus::Guid::generate();
            let served = self.clone();
            let listening = std::thread::spawn(move || {
                connection::Builder::async_io_unix_stream(theirs)
                    .server(guid)
                    .and_then(|builder| builder.p2p().serve_at(PATH, served.clone()))
                    .and_then(|builder| builder.serve_at("/prompt", Prompt(served)))
                    .and_then(connection::Builder::build)
                    .expect("server")
            });
            let client = connection::Builder::async_io_unix_stream(ours)
                .p2p()
                .method_timeout(LOOKUP_TIME)
                .build()
                .expect("client");
            (Bus::Given(client), listening.join().expect("served"))
        }
    }

    fn item(at: usize) -> OwnedObjectPath {
        OwnedObjectPath::try_from(format!("/item/{at}")).expect("path")
    }

    // What a method of the service takes is said by the protocol, whether the stand-in reads it or not.
    #[allow(clippy::unused_self, clippy::needless_pass_by_value)]
    #[interface(name = "org.freedesktop.Secret.Service")]
    impl Keyring {
        fn open_session(&self, algorithm: &str, input: Value<'_>) -> (OwnedValue, OwnedObjectPath) {
            let _ = (algorithm, input);
            let none = OwnedValue::try_from(Value::from("")).expect("value");
            (none, OwnedObjectPath::try_from("/session").expect("path"))
        }

        fn search_items(
            &self,
            attributes: HashMap<String, String>,
        ) -> (Vec<OwnedObjectPath>, Vec<OwnedObjectPath>) {
            let items = self.items.lock().expect("items");
            let of = |shut: bool| {
                items
                    .iter()
                    .enumerate()
                    .filter(|(_, (held, _, locked))| {
                        *locked == shut
                            && attributes.iter().all(|(k, v)| {
                                held.iter().any(|(key, value)| key == k && value == v)
                            })
                    })
                    .map(|(at, _)| item(at))
                    .collect()
            };
            (of(false), of(true))
        }

        fn get_secrets(
            &self,
            asked: Vec<OwnedObjectPath>,
            session: OwnedObjectPath,
        ) -> HashMap<OwnedObjectPath, Sent> {
            let items = self.items.lock().expect("items");
            (0..items.len())
                .filter(|&at| asked.contains(&item(at)) && !items[at].2)
                .map(|at| {
                    let sent = (
                        session.clone(),
                        Vec::new(),
                        items[at].1.clone(),
                        "text".into(),
                    );
                    (item(at), sent)
                })
                .collect()
        }

        fn unlock(&self, items: Vec<OwnedObjectPath>) -> (Vec<OwnedObjectPath>, OwnedObjectPath) {
            let _ = items;
            let prompt = OwnedObjectPath::try_from("/prompt").expect("path");
            (Vec::new(), prompt)
        }
    }

    struct Prompt(Keyring);

    #[interface(name = "org.freedesktop.Secret.Prompt")]
    impl Prompt {
        async fn prompt(
            &self,
            window: &str,
            #[zbus(signal_emitter)] emitter: zbus::object_server::SignalEmitter<'_>,
        ) -> zbus::fdo::Result<()> {
            let _ = window;
            *self.0.prompts.lock().expect("prompts") += 1;
            let mut unlocked: Vec<ObjectPath<'_>> = Vec::new();
            if !self.0.dismiss {
                let mut items = self.0.items.lock().expect("items");
                for (at, held) in items.iter_mut().enumerate() {
                    if std::mem::replace(&mut held.2, false) {
                        unlocked.push(item(at).into_inner());
                    }
                }
            }
            Self::completed(&emitter, self.0.dismiss, Value::from(unlocked)).await?;
            Ok(())
        }

        #[zbus(signal)]
        async fn completed(
            emitter: &zbus::object_server::SignalEmitter<'_>,
            dismissed: bool,
            result: Value<'_>,
        ) -> zbus::Result<()>;
    }

    const CHROME: &Chromium = &super::super::sources::CHROMIUM[0];

    #[test]
    fn the_password_and_the_secret_of_the_portal_are_read_and_locked_ones_after_a_prompt() {
        let keyring = Keyring::default()
            .with(&[("application", "chrome")], b"made-up password", true)
            .with(
                &[
                    ("xdg:schema", "org.freedesktop.portal.Secret"),
                    ("app_id", "com.google.Chrome"),
                ],
                b"made-up portal secret",
                false,
            );
        let (bus, _server) = keyring.bus();
        let found = bus.read(CHROME);
        assert_eq!(found.password.as_deref(), Some(&b"made-up password"[..]));
        assert_eq!(found.portal, [b"made-up portal secret".to_vec()]);
        assert_eq!(*keyring.prompts.lock().expect("prompts"), 1);
    }

    #[test]
    fn a_dismissed_prompt_gives_nothing() {
        let mut keyring = Keyring::default().with(&[("application", "chrome")], b"x", true);
        keyring.dismiss = true;
        let (bus, _server) = keyring.bus();
        assert!(bus.read(CHROME).password.is_none());
        assert_eq!(*keyring.prompts.lock().expect("prompts"), 1);
    }
}
