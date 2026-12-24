// The count of unread workspaces on the launcher follows Orca (https://github.com/stablyai/orca), commit f1b336028:
//   src/main/dock/unread-badge.ts
//   src/main/dock/linux-launcher-badge.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! A number on the icon in the launcher, over the `LauncherEntry` interface that Unity began and that the docks of
//! GNOME and Plasma speak. A desktop without such a dock shows nothing.

use std::collections::HashMap;
use std::sync::mpsc;
use std::thread;

use zbus::blocking::connection::Builder;
use zbus::zvariant::Value;

/// The desktop file a dock knows orcxide by.
const ENTRY: &str = "application://orcxide.desktop";

#[derive(Default)]
pub struct LauncherBadge {
    count: usize,
    /// To the thread that holds the connection: a dock drops the number as soon as that is gone.
    counts: Option<mpsc::Sender<usize>>,
}

impl LauncherBadge {
    /// Show `count`, none when it is 0; `address` is that of another bus than that of the session.
    pub fn show(&mut self, count: usize, address: Option<&str>) {
        if count == self.count {
            return;
        }
        self.count = count;
        // Tests must not mark the launcher of whoever runs them.
        if cfg!(test) && address.is_none() {
            return;
        }
        let counts = self
            .counts
            .get_or_insert_with(|| publish(address.map(str::to_owned)));
        // Nobody listens where there is no bus.
        let _ = counts.send(count);
    }
}

fn publish(address: Option<String>) -> mpsc::Sender<usize> {
    let (counts, wanted) = mpsc::channel::<usize>();
    thread::spawn(move || {
        let connection = address.map_or_else(Builder::session, |a| Builder::address(a.as_str()));
        let Ok(connection) = connection.and_then(Builder::build) else {
            return;
        };
        for count in wanted {
            let properties = HashMap::from([
                (
                    "count",
                    Value::from(i64::try_from(count).unwrap_or(i64::MAX)),
                ),
                ("count-visible", Value::from(count > 0)),
            ]);
            let sent = connection.emit_signal(
                None::<&str>,
                "/com/canonical/unity/launcherentry/orcxide",
                "com.canonical.Unity.LauncherEntry",
                "Update",
                &(ENTRY, properties),
            );
            if let Err(error) = sent {
                eprintln!("orcxide: the unread badge: {error}");
            }
        }
    });
    counts
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use zbus::blocking::connection::Builder;
    use zbus::blocking::{MessageIterator, Proxy};
    use zbus::zvariant::OwnedValue;

    use super::{ENTRY, LauncherBadge};
    use crate::tray::tests::Bus;

    #[test]
    fn the_launcher_is_told_the_number() {
        let Some(bus) = Bus::start() else {
            eprintln!("skipped: no dbus-daemon");
            return;
        };
        let desktop = Builder::address(bus.1.as_str())
            .and_then(Builder::build)
            .expect("desktop");
        Proxy::new(
            &desktop,
            "org.freedesktop.DBus",
            "/org/freedesktop/DBus",
            "org.freedesktop.DBus",
        )
        .and_then(|proxy| {
            proxy.call_method(
                "AddMatch",
                &("interface='com.canonical.Unity.LauncherEntry'",),
            )
        })
        .expect("match");
        let messages = MessageIterator::from(&desktop);
        let mut badge = LauncherBadge::default();
        for count in [2, 0] {
            badge.show(count, Some(&bus.1));
        }
        let told: Vec<(i64, bool)> = messages
            .filter_map(Result::ok)
            .filter(|m| m.header().member().is_some_and(|m| m.as_str() == "Update"))
            .take(2)
            .map(|message| {
                let body = message.body();
                let (entry, mut told): (String, HashMap<String, OwnedValue>) =
                    body.deserialize().expect("body");
                assert_eq!(entry, ENTRY);
                let mut take = |key: &str| told.remove(key).expect(key);
                (
                    i64::try_from(take("count")).expect("number"),
                    bool::try_from(take("count-visible")).expect("flag"),
                )
            })
            .collect();
        assert_eq!(told, [(2, true), (0, false)]);
    }
}
