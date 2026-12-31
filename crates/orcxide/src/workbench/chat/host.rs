//! The chat of an agent on an SSH host. Its conversation is a file of the host, whose path its hooks say through the
//! terminal; what is new in it is fetched into a file of this machine, which is then read as that of a local agent.

use std::collections::BTreeMap;
use std::collections::hash_map::DefaultHasher;
use std::fs::{self, OpenOptions};
use std::hash::{Hash as _, Hasher as _};
use std::io::{self, Write as _};
use std::os::unix::fs::{DirBuilderExt as _, OpenOptionsExt as _};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use gpui_kit::{AppContext as _, Context, Window};
use orcxide_core::{
    CustomCommand, Message, Picture, Reader, Skill, command_description, command_name,
    front_matter, pasted_path, plugins_in,
};

use super::super::Workbench;
use super::rows::{self, Drawn, Ready};
use crate::remotes::{Reach, quoted};
use crate::terminal_view::HostFiles;

/// The most of a conversation that is fetched when it is opened; its start is left out when it is longer.
const MOST: u64 = 8 * 1024 * 1024;

/// Say how long the file is and from where it is given, then give that: all that is new, or the end of a long one.
const FETCH: &str = r#"f=$1; h=$2; c=$3; s=$(wc -c < "$f") || exit 1; s=$((s)); [ "$s" -ge "$h" ] || h=0; from=$h; if [ "$h" -eq 0 ] && [ "$s" -gt "$c" ]; then from=$((s - c)); fi; echo "$s $from"; tail -c "+$((from + 1))" "$f" | head -c "$((s - from))""#;

/// The largest picture of a conversation that is fetched, in bytes.
const LARGEST_PICTURE: u64 = 20 * 1024 * 1024;

/// The files of the workspace `$1`, without what git ignores; all of them where it is no checkout.
const FILES: &str = r#"cd -- "$1" && { git ls-files -z --cached --others --exclude-standard 2>/dev/null || find . -type f -not -path './.git/*' -print0; } | head -c 4194304"#;

/// The start of every `SKILL.md` of the user and of the workspace `$1`, each after a line with its reader and the name
/// of its directory.
const SKILLS: &str = r#"each() { for f in "$2"/*/SKILL.md; do [ -f "$f" ] || continue; d=${f%/SKILL.md}; printf '\036%s\t%s\n' "$1" "${d##*/}"; head -c 4096 "$f"; printf '\n'; done; }; each claude "${CLAUDE_CONFIG_DIR:-$HOME/.claude}/skills"; each codex "${CODEX_HOME:-$HOME/.codex}/skills"; each shared "$HOME/.agents/skills"; if [ -n "$1" ] && [ "$1" != "$HOME" ]; then each claude "$1/.claude/skills"; each codex "$1/.codex/skills"; each shared "$1/.agents/skills"; fi"#;

/// The folder of Claude Code on a host, then what says which plugins are on for the workspace `$1`, each after a mark.
const PLUGINS: &str = r#"c=${CLAUDE_CONFIG_DIR:-$HOME/.claude}; printf '%s' "$c"; for f in "$c/plugins/installed_plugins.json" "$c/settings.json" "${1:+$1/.claude/settings.json}" "${1:+$1/.claude/settings.local.json}"; do printf ''; [ -f "$f" ] && head -c 262144 "$f"; done; :"#;

/// The start of every command (`c:` before the folder) and of every skill of a plugin (`s:`), each after a line with
/// which of the folders it is in and where in that folder.
const COMMANDS: &str = r#"n=0; for a; do d=${a#*:}; case $a in c:*) find "$d" -type f -name '*.md' ;; *) find "$d" -mindepth 2 -maxdepth 2 -type f -name SKILL.md ;; esac 2>/dev/null | sed -n '1,1000p' | while IFS= read -r f; do printf '%s	%s
' "$n" "${f#"$d"/}"; head -c 4096 "$f"; printf '
'; done; n=$((n + 1)); done"#;

/// The commands that Claude Code of a host finds beside its built-in ones, as [`orcxide_core::custom_commands`] finds
/// those of this machine.
pub(in crate::workbench) fn commands_there(files: &HostFiles) -> Vec<CustomCommand> {
    let run = |script: &str, arguments: &[String]| {
        let mut command = format!("sh -c {} sh", quoted(script));
        for argument in arguments {
            command.push(' ');
            command.push_str(&quoted(argument));
        }
        let given = files.reach.run(&files.ssh, &command).unwrap_or_default();
        String::from_utf8_lossy(&given).into_owned()
    };
    let directory = files.directory.as_deref().and_then(Path::to_str);
    let said = run(PLUGINS, &[directory.unwrap_or_default().to_owned()]);
    let mut said = said.split('\u{1e}');
    let Some(claude) = said.next().filter(|claude| !claude.is_empty()) else {
        return Vec::new();
    };
    let installed = said.next().unwrap_or_default();
    let settings: Vec<Vec<u8>> = said.map(|text| text.as_bytes().to_vec()).collect();
    // The folders, the project before the user before the plugins: a command that is named already stays.
    let mut folders: Vec<(bool, String, Option<String>)> = Vec::new();
    if let Some(directory) = directory {
        folders.push((false, format!("{directory}/.claude/commands"), None));
    }
    folders.push((false, format!("{claude}/commands"), None));
    let plugins = plugins_in(installed.as_bytes(), &settings, files.directory.as_deref());
    for (plugin, path) in plugins {
        let path = path.display();
        folders.push((false, format!("{path}/commands"), Some(plugin.clone())));
        folders.push((true, format!("{path}/skills"), Some(plugin)));
    }
    let arguments: Vec<String> = folders
        .iter()
        .map(|(skills, folder, _)| format!("{}:{folder}", if *skills { "s" } else { "c" }))
        .collect();
    commands_in(&run(COMMANDS, &arguments), &folders)
}

/// What [`COMMANDS`] printed of `folders`.
fn commands_in(given: &str, folders: &[(bool, String, Option<String>)]) -> Vec<CustomCommand> {
    let mut found = BTreeMap::new();
    for block in given.split('\u{1e}') {
        let Some((head, text)) = block.split_once('\n') else {
            continue;
        };
        let Some((at, relative)) = head.split_once('\t') else {
            continue;
        };
        let folder = at.parse::<usize>().ok().and_then(|at| folders.get(at));
        let Some((skill, _, plugin)) = folder else {
            continue;
        };
        let (name, description) = if *skill {
            let (name, description) = front_matter(text);
            let folder = relative.split('/').next().unwrap_or_default();
            let name = name.unwrap_or_else(|| folder.to_owned());
            let plugin = plugin.as_deref().unwrap_or_default();
            (Some(format!("{plugin}:{name}")), description)
        } else {
            let name = command_name(Path::new(relative), plugin.as_deref());
            (name, command_description(text))
        };
        if let Some(name) = name {
            found
                .entry(crate::remotes::clean(&name))
                .or_insert_with(|| crate::remotes::clean(&description));
        }
    }
    found
        .into_iter()
        .map(|(name, description)| CustomCommand { name, description })
        .collect()
}

/// The files of a directory of a host, for `@`; none when the host does not answer.
pub(in crate::workbench) fn files_there(files: &HostFiles) -> Vec<String> {
    let Some(directory) = files.directory.as_deref().and_then(Path::to_str) else {
        return Vec::new();
    };
    let command = format!("sh -c {} sh {}", quoted(FILES), quoted(directory));
    let given = files.reach.run(&files.ssh, &command).unwrap_or_default();
    let mut found: Vec<String> = given
        .split(|&b| b == 0)
        .filter_map(|name| std::str::from_utf8(name).ok())
        .map(|name| name.strip_prefix("./").unwrap_or(name))
        .filter(|name| !name.is_empty() && !name.chars().any(char::is_control))
        .map(str::to_owned)
        .collect();
    found.sort_unstable();
    found.dedup();
    found
}

/// The skills that the agents of a host read.
pub(in crate::workbench) fn skills_there(files: &HostFiles) -> Vec<Skill> {
    let directory = files.directory.as_deref().and_then(Path::to_str);
    let command = format!(
        "sh -c {} sh {}",
        quoted(SKILLS),
        quoted(directory.unwrap_or_default())
    );
    let given = files.reach.run(&files.ssh, &command).unwrap_or_default();
    skills_in(&String::from_utf8_lossy(&given))
}

/// What [`SKILLS`] printed.
fn skills_in(given: &str) -> Vec<Skill> {
    let one = |block: &str| {
        let (head, text) = block.split_once('\n')?;
        let (reader, directory) = head.split_once('\t')?;
        let (name, description) = front_matter(text);
        Some(Skill {
            name: crate::remotes::clean(&name.unwrap_or_else(|| directory.to_owned())),
            description: crate::remotes::clean(&description),
            path: PathBuf::from(directory),
            reader: Reader::named(reader)?,
            of_project: false,
            kind: orcxide_core::SourceKind::Home,
            source: String::new(),
            agents: Vec::new(),
            linked: Vec::new(),
        })
    };
    let mut found: Vec<Skill> = given.split('\u{1e}').filter_map(one).collect();
    found.sort_by(|a, b| (&a.name, a.reader).cmp(&(&b.name, b.reader)));
    found
}

/// Where the copy of the picture at `there` is kept: under its own name, which saving it offers.
fn picture_copy(status_file: &Path, there: &Path) -> Option<PathBuf> {
    let extension = there.extension()?.to_str()?.to_ascii_lowercase();
    if !["png", "jpg", "jpeg", "gif", "webp", "bmp"].contains(&extension.as_str())
        || !there.is_absolute()
    {
        return None;
    }
    let mut hasher = DefaultHasher::new();
    there.hash(&mut hasher);
    let directory = status_file.with_extension("pictures");
    Some(
        directory
            .join(format!("{:016x}", hasher.finish()))
            .join(there.file_name()?),
    )
}

/// Copy the picture at `there` to this machine, once.
fn fetch_picture(reach: &Reach, ssh: &Path, status_file: &Path, there: &Path) -> Option<PathBuf> {
    let copy = picture_copy(status_file, there)?;
    if copy.is_file() {
        return Some(copy);
    }
    let command = format!(
        "head -c {} -- {}",
        LARGEST_PICTURE + 1,
        quoted(there.to_str()?)
    );
    let given = reach.run(ssh, &command).ok()?;
    if given.is_empty() || given.len() as u64 > LARGEST_PICTURE {
        return None;
    }
    let directory = copy.parent()?;
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(directory)
        .ok()?;
    fs::write(&copy, given).ok()?;
    Some(copy)
}

/// The pictures of a conversation of a host, those of its files fetched.
pub(super) fn pictures(
    reach: &Reach,
    ssh: &Path,
    status_file: &Path,
    messages: &[Message],
) -> Vec<Vec<Drawn>> {
    let one = |picture: &Picture| match picture {
        Picture::File(there) => fetch_picture(reach, ssh, status_file, there).map(Ready::File),
        data @ Picture::Data { .. } => rows::drawn_one(data),
    };
    let of = |message: &Message| message.pictures.iter().map(one).collect();
    messages.iter().map(of).collect()
}

/// What was fetched of the conversation.
#[derive(Debug, Default)]
pub(in crate::workbench) struct Mirror {
    /// Where the conversation is on the host.
    there: String,
    /// How many bytes of it were seen.
    have: u64,
}

/// What the chat of an agent on a host needs besides.
pub(in crate::workbench) struct OnHostChat {
    pub(in crate::workbench) files: HostFiles,
    mirror: Arc<Mutex<Mirror>>,
    /// The skills of the host; nothing until they were asked for.
    pub(in crate::workbench) skills: Option<Vec<Skill>>,
    /// The custom commands of Claude Code there, asked for with the skills.
    pub(in crate::workbench) commands: Vec<CustomCommand>,
}

impl OnHostChat {
    pub(super) fn new(files: HostFiles) -> Self {
        Self {
            files,
            mirror: Arc::default(),
            skills: None,
            commands: Vec::new(),
        }
    }

    pub(super) fn mirror(&self) -> (Reach, PathBuf, Arc<Mutex<Mirror>>) {
        (
            self.files.reach.clone(),
            self.files.ssh.clone(),
            Arc::clone(&self.mirror),
        )
    }
}

/// Where what an agent on a host says of its conversation is kept, beside its status.
fn said_path(status_file: &Path) -> PathBuf {
    status_file.with_extension("remote")
}

/// The copy of the conversation on this machine.
pub(super) fn copy_of(status_file: &Path) -> PathBuf {
    status_file.with_extension("mirror")
}

/// Remove what was kept of a conversation on a host.
pub(in crate::workbench) fn forget(status_file: &Path) {
    for file in [said_path(status_file), copy_of(status_file)] {
        // It may never have been there.
        let _ = fs::remove_file(file);
    }
    // Only copies of pictures are in it.
    let _ = fs::remove_dir_all(status_file.with_extension("pictures"));
}

/// Whether what came through the terminal can be the path of a conversation.
fn is_conversation(path: &str) -> bool {
    path.starts_with('/')
        && Path::new(path).extension().is_some_and(|e| e == "jsonl")
        && path.len() < 4096
        && !path.chars().any(char::is_control)
}

/// Add to the copy what is new on the host; `copy` is there afterwards. A fetch waits for the one before it.
pub(super) fn fetch(
    reach: &Reach,
    ssh: &Path,
    mirror: &Mutex<Mirror>,
    status_file: &Path,
) -> Option<PathBuf> {
    let there = fs::read_to_string(said_path(status_file)).ok()?;
    // One after another: what was said last must not be missed because an earlier fetch still ran.
    let mut mirror = mirror.lock().ok()?;
    let copy = copy_of(status_file);
    if mirror.there != there {
        *mirror = Mirror { there, have: 0 };
    }
    let command = format!(
        "sh -c {} sh {} {} {MOST}",
        quoted(FETCH),
        quoted(&mirror.there),
        mirror.have
    );
    // A host that does not answer now is asked again at the next turn of the agent.
    let given = reach.run(ssh, &command).ok()?;
    keep(&copy, &given, &mut mirror.have).ok()?;
    // What reads whether a turn was interrupted looks for the conversation here.
    fs::write(
        status_file.with_extension("transcript"),
        copy.to_str()?.as_bytes(),
    )
    .ok()?;
    // Held until here: two fetches would write the same bytes twice.
    drop(mirror);
    Some(copy)
}

/// Write what `given` adds to the copy: the line of [`FETCH`] and the bytes after it.
fn keep(copy: &Path, given: &[u8], have: &mut u64) -> io::Result<()> {
    let bad = || io::Error::from(io::ErrorKind::InvalidData);
    let end = given.iter().position(|&b| b == b'\n').ok_or_else(bad)?;
    let said = std::str::from_utf8(&given[..end]).map_err(|_| bad())?;
    let (size, from) = said.split_once(' ').ok_or_else(bad)?;
    let size: u64 = size.parse().map_err(|_| bad())?;
    let from: u64 = from.parse().map_err(|_| bad())?;
    let mut bytes = &given[end + 1..];
    let anew = from != *have || *have == 0;
    // Nothing new: the copy is left alone, so that it is not read again.
    if !anew && bytes.is_empty() {
        return Ok(());
    }
    if anew && from > 0 {
        // It starts in the middle of a line.
        let first = bytes.iter().position(|&b| b == b'\n');
        bytes = first.map_or(&[], |at| &bytes[at + 1..]);
    }
    let mut file = OpenOptions::new()
        .create(true)
        .write(true)
        .append(!anew)
        .truncate(anew)
        .mode(0o600)
        .open(copy)?;
    file.write_all(bytes)?;
    *have = size;
    Ok(())
}

impl Workbench {
    /// Keep the path of the conversation that the agent in `pane` says, when that pane is of a host.
    pub(in crate::workbench) fn told_conversation(
        &self,
        pane: super::super::Id,
        path: &str,
        window: &Window,
        cx: &Context<Self>,
    ) {
        let on_host = self.workspaces.iter().flat_map(|w| &w.tabs).any(|tab| {
            let agent = tab.host.as_ref().is_some_and(|host| host.agent.is_some());
            agent && tab.layout.panes().contains(&pane)
        });
        let file = self.panes.get(&pane).and_then(|p| p.status_file.clone());
        if let Some(file) = file
            && on_host
            && is_conversation(path)
            && fs::write(said_path(&file), path).is_ok()
        {
            self.read_chat(window, cx);
        }
    }

    /// Copy files to the host of the chat, then attach them by where they are there.
    pub(in crate::workbench) fn attach_on_host(
        &mut self,
        files: HostFiles,
        paths: Vec<PathBuf>,
        cx: &mut Context<Self>,
    ) {
        let Some(chat) = self.chat.as_mut() else {
            return;
        };
        let pane = chat.pane;
        chat.composer.copying += 1;
        let sending = cx.background_spawn(async move {
            let sent = paths.iter().map(|path| files.send(path));
            sent.collect::<Vec<_>>()
        });
        cx.spawn(async move |this, cx| {
            let sent = sending.await;
            let _ = this.update(cx, |this, cx| {
                let mut chats = this.chat.iter_mut().chain(&mut this.care.beside);
                let Some(chat) = chats.find(|chat| chat.pane == pane) else {
                    return;
                };
                chat.composer.copying = chat.composer.copying.saturating_sub(1);
                for sent in sent {
                    match sent {
                        Ok(there) if pasted_path(&there).is_some() => {
                            chat.composer.attached.push(there);
                        }
                        Ok(there) => this.sidebar.report(crate::i18n::trf(
                            "{} cannot be attached",
                            &[&format!("{:?}", there.display().to_string())],
                        )),
                        Err(why) => this.sidebar.report(crate::i18n::trf(
                            "Not copied to the host: {}",
                            &[&crate::remotes::clean(&why)],
                        )),
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::{
        HostFiles, Reach, Reader, commands_there, fetch_picture, files_there, is_conversation,
        keep, picture_copy, skills_in, skills_there,
    };

    #[test]
    fn what_is_new_is_added_and_a_cut_start_is_left_out() {
        let copy = std::env::temp_dir().join(format!("orcxide-mirror-{}", std::process::id()));
        let _ = std::fs::remove_file(&copy);
        let read = || std::fs::read_to_string(&copy).expect("copy");
        let mut have = 0;
        keep(&copy, b"4 0\none\n", &mut have).expect("first");
        keep(&copy, b"8 4\ntwo\n", &mut have).expect("more");
        keep(&copy, b"8 8\n", &mut have).expect("nothing");
        assert_eq!((read().as_str(), have), ("one\ntwo\n", 8));
        // It became shorter, and is long: from the middle of a line.
        keep(&copy, b"6 2\ne\nsix\n", &mut have).expect("anew");
        assert_eq!((read().as_str(), have), ("six\n", 6));
        assert!(keep(&copy, b"nothing", &mut have).is_err());
        std::fs::remove_file(&copy).expect("removed");
    }

    #[test]
    fn only_a_path_of_a_conversation_is_taken() {
        assert!(is_conversation("/home/u/.claude/projects/p/s.jsonl"));
        assert!(!is_conversation("s.jsonl"));
        assert!(!is_conversation("/etc/passwd"));
        assert!(!is_conversation("/a/\u{7}.jsonl"));
    }

    #[test]
    fn skills_of_a_host_are_read_from_what_it_printed() {
        let found = skills_in(
            "\u{1e}claude\tdeploy\n---\nname: ship\ndescription: Ships it\n---\n\u{1e}codex\tlint\nno front matter\n",
        );
        let said: Vec<_> = found
            .iter()
            .map(|s| (s.name.as_str(), s.description.as_str(), s.reader))
            .collect();
        assert_eq!(
            said,
            [
                ("lint", "", Reader::Codex),
                ("ship", "Ships it", Reader::Claude)
            ]
        );
    }

    #[test]
    fn only_pictures_of_an_absolute_path_are_fetched() {
        let status = std::path::Path::new("/run/s/status");
        let copy = |there: &str| picture_copy(status, there.as_ref());
        let kept = copy("/home/u/shot.PNG").expect("a picture");
        assert!(kept.starts_with("/run/s/status.pictures"));
        assert_eq!(kept.file_name().expect("name"), "shot.PNG");
        assert_eq!(copy("/home/u/.ssh/id_ed25519"), None);
        assert_eq!(copy("shot.png"), None);
    }

    #[test]
    fn a_host_is_asked_for_its_files_skills_and_pictures() {
        let root = std::env::temp_dir().join(format!("orcxide-host-ask-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let project = root.join("home/project");
        std::fs::create_dir_all(project.join(".claude/skills/ship")).expect("directories");
        std::fs::write(project.join("main file.rs"), "").expect("file");
        std::fs::write(
            project.join(".claude/skills/ship/SKILL.md"),
            "---\ndescription: Ships it\n---\n",
        )
        .expect("skill");
        std::fs::write(project.join("shot.png"), "png").expect("picture");
        // It runs here what would run on the host.
        let ssh = root.join("ssh");
        crate::stand_in::write(
            &ssh,
            &format!(
                "#!/bin/sh\nfor last; do :; done\nHOME={}/home; export HOME\nunset CLAUDE_CONFIG_DIR CODEX_HOME\neval \"$last\"\n",
                root.display()
            ),
        );
        let files = HostFiles {
            reach: Reach {
                destination: "box".to_owned(),
                ..Reach::default()
            },
            ssh: ssh.clone(),
            directory: Some(project.clone()),
        };
        let found = files_there(&files);
        assert!(found.contains(&"main file.rs".to_owned()), "{found:?}");
        let skills = skills_there(&files);
        assert_eq!(skills.len(), 1, "{skills:?}");
        assert_eq!(skills[0].name, "ship");
        assert_eq!(skills[0].description, "Ships it");
        // The commands of the project, the user and the plugins that are on.
        let claude = root.join("home/.claude");
        let plugin = root.join("home/plugin");
        let write = |path: std::path::PathBuf, text: &str| {
            std::fs::create_dir_all(path.parent().expect("parent")).expect("directories");
            std::fs::write(path, text).expect("write");
        };
        write(project.join(".claude/commands/db/reset it.md"), "No");
        write(
            project.join(".claude/commands/db/seed.md"),
            "# Fill the base\n",
        );
        write(
            claude.join("commands/note.md"),
            "---\ndescription: Take a note\n---\n",
        );
        write(plugin.join("commands/go.md"), "Go\n");
        write(
            plugin.join("skills/look/SKILL.md"),
            "---\ndescription: Looks\n---\n",
        );
        write(
            claude.join("plugins/installed_plugins.json"),
            &serde_json::json!({"plugins": {"tools@shop": [{"installPath": plugin}]}}).to_string(),
        );
        write(
            claude.join("settings.json"),
            r#"{"enabledPlugins": {"tools@shop": true}}"#,
        );
        let commands = commands_there(&files);
        let named: Vec<(&str, &str)> = commands
            .iter()
            .map(|c| (c.name.as_str(), c.description.as_str()))
            .collect();
        assert_eq!(
            named,
            [
                ("db:seed", "Fill the base"),
                ("note", "Take a note"),
                ("tools:go", "Go"),
                ("tools:look", "Looks"),
            ]
        );
        let status = root.join("status");
        let shot = project.join("shot.png");
        let copy = fetch_picture(&files.reach, &ssh, &status, &shot).expect("fetched");
        assert_eq!(std::fs::read(&copy).expect("copy"), b"png");
        let missing = project.join("gone.png");
        assert_eq!(fetch_picture(&files.reach, &ssh, &status, &missing), None);
        super::forget(&status);
        assert!(!copy.exists() && shot.exists());
        std::fs::remove_dir_all(&root).expect("removed");
    }
}
