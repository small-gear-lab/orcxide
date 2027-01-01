//! What the agent of a chat gets of the variables of the login shell.
//!
//! The rule is that of Orca (<https://github.com/stablyai/orca>), commit 219953a35,
//! `src/main/runtime/agent-session/environment/structured-agent-shell-environment.ts` and
//! `src/shared/native-chat/settings/native-chat-shell-environment.ts`.
//! Copyright (c) 2026 Lovecast Inc., MIT License: see `licenses/orca-MIT.txt`.

use std::collections::BTreeMap;
use std::ffi::{OsStr, OsString};
use std::io::Read;
use std::os::unix::ffi::OsStringExt;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

/// What is passed from the shell whatever is chosen: where programs are found, the locale and the ssh agent.
const ALWAYS: &[&str] = &["PATH", "LANG", "LC_ALL", "LC_CTYPE", "SSH_AUTH_SOCK"];
/// What says how the shell that was asked was run, which is nothing to hand on.
const OF_THE_SHELL: &[&str] = &["_", "SHLVL", "PWD", "OLDPWD"];
const MARK: &[u8] = b"__ORCXIDE_ENV__";

type Variables = BTreeMap<OsString, OsString>;

/// The variables that the login shell exports; nothing when it does not answer in time.
pub fn of_login_shell(shell: &OsStr) -> Option<Variables> {
    // Without a terminal of its own: an interactive shell would take the one of the chat from it.
    let mut child = Command::new("setsid")
        .arg(shell)
        .arg("-ilc")
        .arg("printf __ORCXIDE_ENV__; env -0; printf __ORCXIDE_ENV__")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    // On a thread of its own: what a profile prints on the way must not fill the pipe and stop the shell.
    let mut out = child.stdout.take()?;
    let (send, receive) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut said = Vec::new();
        let mut piece = [0; 4096];
        while let Ok(read @ 1..) = out.read(&mut piece) {
            said.extend_from_slice(&piece[..read]);
            // What a profile starts may keep the pipe open; the second mark is the end.
            if let Some(variables) = between_marks(&said) {
                let _ = send.send(variables);
                break;
            }
        }
    });
    let variables = receive.recv_timeout(Duration::from_secs(5)).ok();
    let waited = Instant::now();
    while child.try_wait().ok()?.is_none() && waited.elapsed() < Duration::from_millis(200) {
        std::thread::sleep(Duration::from_millis(10));
    }
    let _ = child.kill();
    let _ = child.wait();
    variables
}

/// What `env -0` said between the two marks.
fn between_marks(said: &[u8]) -> Option<Variables> {
    let find = |within: &[u8]| within.windows(MARK.len()).position(|w| w == MARK);
    let from = find(said)? + MARK.len();
    let until = from + find(&said[from..])?;
    let entries = said[from..until].split(|&b| b == 0);
    Some(
        entries
            .filter_map(|entry| {
                let at = entry.iter().position(|&b| b == b'=')?;
                let (name, value) = (&entry[..at], &entry[at + 1..]);
                Some((
                    OsString::from_vec(name.to_vec()),
                    OsString::from_vec(value.to_vec()),
                ))
            })
            .collect(),
    )
}

/// What is to be set for the agent beside `own`, the environment that it would start with.
///
/// What is set already stays: orcxide says there which session and which account the agent is of. The search path
/// is the exception, which gets the directories of the shell that it lacks.
pub fn to_set(shell: &Variables, own: &Variables, share_all: bool, names: &[String]) -> Variables {
    let wanted = |name: &OsString| {
        let Some(name) = name.to_str() else {
            return false;
        };
        let of_a_session = name.starts_with("ORCXIDE_") || name.starts_with("CLAUDE_CODE_SESSION");
        if of_a_session || name == "CLAUDECODE" || OF_THE_SHELL.contains(&name) {
            return false;
        }
        share_all || ALWAYS.contains(&name) || names.iter().any(|chosen| chosen == name)
    };
    let mut set = Variables::new();
    for (name, value) in shell.iter().filter(|(name, _)| wanted(name)) {
        match own.get(name) {
            None => {
                set.insert(name.clone(), value.clone());
            }
            Some(had) if name == "PATH" => {
                let mut directories: Vec<_> = std::env::split_paths(had).collect();
                let more = std::env::split_paths(value);
                let more: Vec<_> = more.filter(|d| !directories.contains(d)).collect();
                if !more.is_empty() {
                    directories.extend(more);
                    if let Ok(joined) = std::env::join_paths(directories) {
                        set.insert(name.clone(), joined);
                    }
                }
            }
            Some(_) => {}
        }
    }
    set
}

#[cfg(test)]
mod tests {
    use super::{Variables, of_login_shell, to_set};

    fn of(pairs: &[(&str, &str)]) -> Variables {
        pairs.iter().map(|&(k, v)| (k.into(), v.into())).collect()
    }

    #[test]
    fn what_is_set_already_stays_and_the_search_path_grows() {
        let shell = of(&[
            ("PATH", "/a:/b"),
            ("TOKEN", "t"),
            ("HOME", "/shell"),
            ("PWD", "/x"),
            ("ORCXIDE_SESSION", "9"),
        ]);
        let own = of(&[("PATH", "/b:/c"), ("HOME", "/own")]);
        assert_eq!(
            to_set(&shell, &own, true, &[]),
            of(&[("PATH", "/b:/c:/a"), ("TOKEN", "t")])
        );
        assert_eq!(
            to_set(&shell, &own, false, &[]),
            of(&[("PATH", "/b:/c:/a")])
        );
        let chosen = vec!["TOKEN".to_owned()];
        assert_eq!(to_set(&shell, &own, false, &chosen).len(), 2);
    }

    #[test]
    fn the_variables_of_a_shell_are_read_between_their_marks() {
        let root = std::env::temp_dir().join(format!("orcxide-shell-env-{}", std::process::id()));
        std::fs::create_dir_all(&root).expect("directory");
        let shell = root.join("shell");
        std::fs::write(
            &shell,
            "#!/bin/sh\necho greeting\nFIRST='two\nlines' exec sh -c \"$2\"\n",
        )
        .expect("write");
        let executable = std::os::unix::fs::PermissionsExt::from_mode(0o755);
        std::fs::set_permissions(&shell, executable).expect("executable");
        let read = of_login_shell(shell.as_os_str()).expect("answered");
        assert_eq!(
            read.get(std::ffi::OsStr::new("FIRST")),
            Some(&"two\nlines".into())
        );
        let _ = std::fs::remove_dir_all(&root);
    }
}
