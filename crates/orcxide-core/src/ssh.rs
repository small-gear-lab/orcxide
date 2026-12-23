//! The hosts that the SSH configuration of the user names.

use std::fs;
use std::path::{Path, PathBuf};

/// How deep `Include` is followed.
const DEPTH: usize = 4;

/// The files that an `Include` names: a path, whose last part may hold one `*`. Relative ones are from `home`.
fn included(pattern: &str, directory: &Path, home: &Path) -> Vec<PathBuf> {
    let path = pattern
        .strip_prefix("~/")
        .map_or_else(|| directory.join(pattern), |rest| home.join(rest));
    let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
        return Vec::new();
    };
    let Some((before, after)) = name.split_once('*') else {
        return vec![path];
    };
    let Some(Ok(entries)) = path.parent().map(fs::read_dir) else {
        return Vec::new();
    };
    let mut found: Vec<PathBuf> = entries
        .flatten()
        .filter(|entry| {
            entry.file_name().to_str().is_some_and(|name| {
                name.len() >= before.len() + after.len()
                    && name.starts_with(before)
                    && name.ends_with(after)
                    && !name.starts_with('.')
            })
        })
        .map(|entry| entry.path())
        .collect();
    found.sort();
    found
}

fn read(file: &Path, home: &Path, depth: usize, hosts: &mut Vec<String>) {
    let Ok(text) = fs::read_to_string(file) else {
        return;
    };
    for line in text.lines() {
        let line = line.trim();
        let Some((key, rest)) = line.split_once([' ', '\t', '=']) else {
            continue;
        };
        let words = rest
            .split([' ', '\t', '='])
            .map(|w| w.trim_matches('"'))
            .filter(|w| !w.is_empty());
        if key.eq_ignore_ascii_case("host") {
            for host in words {
                // A pattern is no host to go to, and one with `-` in front would be an option of `ssh`.
                let plain = !host.contains(['*', '?', '!']) && !host.starts_with('-');
                if plain && !hosts.iter().any(|known| known == host) {
                    hosts.push(host.to_owned());
                }
            }
        } else if key.eq_ignore_ascii_case("include") && depth > 0 {
            let directory = home.join(".ssh");
            for pattern in words {
                for file in included(pattern, &directory, home) {
                    read(&file, home, depth - 1, hosts);
                }
            }
        }
    }
}

/// The hosts of `~/.ssh/config` under `home`, in the order they are written.
#[must_use]
pub fn ssh_hosts(home: &Path) -> Vec<String> {
    let mut hosts = Vec::new();
    read(&home.join(".ssh/config"), home, DEPTH, &mut hosts);
    hosts
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hosts_are_read_with_what_is_included() {
        let home = std::env::temp_dir().join(format!("orcxide-ssh-{}", std::process::id()));
        fs::create_dir_all(home.join(".ssh/conf.d")).expect("directories");
        fs::write(
            home.join(".ssh/config"),
            "Include conf.d/*.conf\nHost web db\n  HostName 10.0.0.1\nHost *.internal !no -x\nhost=last\n",
        )
        .expect("write");
        fs::write(home.join(".ssh/conf.d/a.conf"), "Host \"first\"\n").expect("write");
        fs::write(home.join(".ssh/conf.d/b.other"), "Host no\n").expect("write");
        assert_eq!(ssh_hosts(&home), ["first", "web", "db", "last"]);
        assert_eq!(ssh_hosts(&home.join("nobody")), Vec::<String>::new());
        let _ = fs::remove_dir_all(&home);
    }
}
