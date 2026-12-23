//! Bots: agents with a soul and a memory that stay on this machine, each in a directory of its own.

use std::fs;
use std::io::Write;
use std::os::unix::fs::DirBuilderExt as _;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::json;

use super::agent::{self, Context};
use super::usage;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Settings {
    agent: String,
    /// Where it works; its own directory when there is none.
    #[serde(default)]
    directory: Option<PathBuf>,
}

const SOUL: &str = "# Who you are\n\nSay here what this bot is for and how it behaves.\n";
const MEMORY: &str = "# Memory\n\nWhat the bot has learned and should keep.\n";

fn home() -> Result<PathBuf, String> {
    let variable = |name| {
        std::env::var_os(name)
            .map(PathBuf::from)
            .filter(|path| path.is_absolute())
    };
    variable("XDG_DATA_HOME")
        .or_else(|| variable("HOME").map(|home| home.join(".local/share")))
        .map(|data| data.join("orcxide/bots"))
        .ok_or_else(|| "HOME is not set".to_owned())
}

/// The directory of the bot `name`, which is a plain name and nothing that leads elsewhere.
fn directory_of(bots: &Path, name: &str) -> Result<PathBuf, String> {
    let plain = |c: char| c.is_alphanumeric() || c == '-' || c == '_';
    if name.is_empty() || name.starts_with('-') || !name.chars().all(plain) {
        return Err(format!("{name:?}: a name of letters, digits, - and _"));
    }
    Ok(bots.join(name))
}

fn settings(bot: &Path) -> Result<Settings, String> {
    let file = bot.join("bot.toml");
    let text = fs::read_to_string(&file).map_err(|error| format!("{}: {error}", file.display()))?;
    toml::from_str(&text).map_err(|error| format!("{}: {error}", file.display()))
}

/// What a bot is told when it starts.
fn brief(bot: &Path, task: Option<&str>) -> String {
    let soul = bot.join("SOUL.md");
    let memory = bot.join("MEMORY.md");
    let task = task.map_or_else(
        || "Then wait for what is asked of you.".to_owned(),
        |task| format!("Then do this:\n{task}"),
    );
    format!(
        "You are a bot. Read {} for who you are and {} for what you remember. When you learn something that is worth \
         keeping, add it to that memory file. {task}",
        soul.display(),
        memory.display()
    )
}

fn create(bot: &Path, settings: &Settings) -> Result<(), String> {
    let failed = |error: std::io::Error| format!("{}: {error}", bot.display());
    if bot.exists() {
        return Err(format!("{} is there already", bot.display()));
    }
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(bot)
        .map_err(failed)?;
    let text = toml::to_string(settings).map_err(|error| error.to_string())?;
    [
        ("bot.toml", text.as_str()),
        ("SOUL.md", SOUL),
        ("MEMORY.md", MEMORY),
    ]
    .iter()
    .try_for_each(|(name, text)| fs::write(bot.join(name), text))
    .map_err(failed)
}

fn act(
    bots: &Path,
    context: impl FnOnce() -> Result<Context, String>,
    here: &Path,
    words: &[String],
    as_json: bool,
    out: &mut impl Write,
) -> Result<(), String> {
    let words: Vec<&str> = words.iter().map(String::as_str).collect();
    let said = |error: std::io::Error| error.to_string();
    match words[..] {
        ["create", name, ref options @ ..] => {
            let mut chosen = Settings {
                agent: "claude".to_owned(),
                directory: None,
            };
            for pair in options.chunks(2) {
                match *pair {
                    ["--agent", agent] => agent.clone_into(&mut chosen.agent),
                    ["--cwd", directory] => {
                        chosen.directory = Some(super::absolute(here, directory)?);
                    }
                    _ => return Err(usage()),
                }
            }
            let bot = directory_of(bots, name)?;
            create(&bot, &chosen)?;
            writeln!(out, "{}", bot.display()).map_err(said)
        }
        ["list"] => {
            let mut found: Vec<(String, Settings)> = fs::read_dir(bots)
                .into_iter()
                .flatten()
                .flatten()
                .filter_map(|entry| {
                    let name = entry.file_name().into_string().ok()?;
                    Some((name, settings(&entry.path()).ok()?))
                })
                .collect();
            found.sort_by(|a, b| a.0.cmp(&b.0));
            if as_json {
                let list: Vec<_> = found
                    .iter()
                    .map(|(name, s)| json!({"name": name, "agent": s.agent, "directory": s.directory}))
                    .collect();
                return writeln!(out, "{}", json!(list)).map_err(said);
            }
            found
                .iter()
                .try_for_each(|(name, s)| writeln!(out, "{name}\t{}", s.agent))
                .map_err(said)
        }
        // Its files are edited with any editor.
        ["show", name] => {
            let bot = directory_of(bots, name)?;
            settings(&bot)?;
            ["bot.toml", "SOUL.md", "MEMORY.md"]
                .iter()
                .try_for_each(|file| writeln!(out, "{}", bot.join(file).display()))
                .map_err(said)
        }
        ["start", name, ref task @ ..] if task.len() <= 1 => {
            let bot = directory_of(bots, name)?;
            let chosen = settings(&bot)?;
            let directory = chosen.directory.unwrap_or_else(|| bot.clone());
            let brief = brief(&bot, task.first().copied());
            let words = [chosen.agent.as_str(), "--", brief.as_str()];
            agent::start_in(&context()?, &directory, &words, out)
        }
        // Only what `create` made, so that nothing of the user goes with it.
        ["remove", name] => {
            let bot = directory_of(bots, name)?;
            settings(&bot)?;
            fs::remove_dir_all(&bot).map_err(said)
        }
        _ => Err(usage()),
    }
}

pub fn run(
    here: &Path,
    words: &[String],
    as_json: bool,
    out: &mut impl Write,
) -> Result<(), String> {
    act(&home()?, Context::of_user, here, words, as_json, out)
}

#[cfg(test)]
mod tests {
    use super::{act, brief};
    use std::path::Path;

    #[test]
    fn a_bot_is_made_listed_and_removed() {
        let root = std::env::temp_dir().join(format!("orcxide-bots-{}", std::process::id()));
        let ask = |words: &[&str]| {
            let words: Vec<String> = words.iter().map(|&w| w.to_owned()).collect();
            let mut out = Vec::new();
            let none = || Err("no daemon here".to_owned());
            act(&root, none, Path::new("/"), &words, false, &mut out)
                .map(|()| String::from_utf8(out).expect("text"))
        };
        assert_eq!(ask(&["list"]).expect("none"), "");
        ask(&["create", "triage", "--agent", "codex"]).expect("create");
        assert!(ask(&["create", "triage"]).is_err());
        assert!(ask(&["create", "../out"]).is_err());
        assert_eq!(ask(&["list"]).expect("one"), "triage\tcodex\n");
        assert!(ask(&["show", "triage"]).expect("files").contains("SOUL.md"));
        // Starting needs a daemon; what it is told does not.
        assert_eq!(ask(&["start", "triage"]), Err("no daemon here".to_owned()));
        let told = brief(&root.join("triage"), Some("Sort the issues"));
        assert!(told.contains("triage/MEMORY.md") && told.ends_with("Sort the issues"));
        std::fs::create_dir_all(root.join("mine")).expect("directory");
        assert!(ask(&["remove", "mine"]).is_err());
        ask(&["remove", "triage"]).expect("remove");
        assert_eq!(ask(&["list"]).expect("none"), "");
        let _ = std::fs::remove_dir_all(&root);
    }
}
