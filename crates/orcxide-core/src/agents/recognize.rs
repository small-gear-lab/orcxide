// How an agent is recognised from its command line is ported from Orca (https://github.com/stablyai/orca), commit
// 5958ef38f8c1:
//   src/shared/agent-status/process/agent-process-recognition.ts
//   src/shared/agent-status/process/agent-command-line-entrypoint.ts
//   src/shared/agent-status/process/agent-node-package-entrypoints.ts
//   src/shared/agent-status/process/agent-node-entrypoint-identities.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! Which agent of the catalog a process is, for those that were not started from the list but typed into a shell.

use super::AGENTS;

/// The name a program is known by: of the file, without what says how it is run.
fn program(word: &str) -> String {
    let name = word
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or(word)
        .to_lowercase();
    [".exe", ".cmd", ".js", ".mjs", ".cjs"]
        .iter()
        .find_map(|end| name.strip_suffix(end))
        .unwrap_or(&name)
        .to_owned()
}

/// The agent that is installed under this name.
fn named(name: &str) -> Option<&'static str> {
    let exact = AGENTS
        .iter()
        // `acli` is many things; only `acli rovodev` is Rovo.
        .find(|agent| agent.id != "rovo" && agent.commands.contains(&name));
    if let Some(agent) = exact {
        return Some(agent.id);
    }
    let versioned = |prefix: &str| {
        name.strip_prefix(prefix)
            .is_some_and(|rest| rest.starts_with(|c: char| c.is_ascii_digit()))
    };
    if name.starts_with("codex-") {
        Some("codex")
    } else if versioned("qoderclicn-") || versioned("qodercn-") {
        Some("qoder-cn")
    } else if versioned("qodercli-") {
        Some("qoder")
    } else if name.starts_with("grok-") {
        Some("grok")
    } else if ["jcode-linux-", "jcode-macos-", "jcode-freebsd-"]
        .iter()
        .any(|prefix| name.starts_with(prefix))
    {
        Some("jcode")
    } else {
        name.starts_with("muse-bin-").then_some("muse")
    }
}

/// Agents whose Node program has a name that says nothing, by where their package is.
const PATHS: [(&str, &str); 9] = [
    ("/cursor-agent/versions/", "cursor"),
    ("node_modules/@anthropic-ai/claude-code/", "claude"),
    ("node_modules/@earendil-works/pi-coding-agent/", "pi"),
    ("node_modules/@mariozechner/pi-coding-agent/", "pi"),
    ("node_modules/prime-agent/", "prime-agent"),
    ("node_modules/@qwen-code/qwen-code/", "qwen-code"),
    ("node_modules/@moonshot-ai/kimi-code/", "kimi"),
    ("node_modules/command-code/", "command-code"),
    ("node_modules/@deepseek-ai/dsh/", "dsh"),
];
const PACKAGES: [(&str, &str); 4] = [
    ("node_modules/@openai/codex/", "codex"),
    ("node_modules/@tencent-ai/codebuddy-code/", "codebuddy"),
    ("node_modules/@google/gemini-cli/", "gemini"),
    ("node_modules/@zcode/cli/", "zcode"),
];

enum Script<'a> {
    File(&'a str),
    Module(&'a str),
}

/// What an interpreter runs, when it runs a script or a module rather than code of its command line.
fn script<'a>(interpreter: &str, arguments: &[&'a str]) -> Option<Script<'a>> {
    let python = interpreter.starts_with("python");
    let node = interpreter == "node";
    // Whether the word may be the value of the option before it.
    let mut after_option = false;
    let mut words = arguments.iter();
    while let Some(&word) = words.next() {
        if word == "--" {
            return words.next().map(|word| Script::File(word));
        }
        if let Some(option) = word.strip_prefix('-') {
            let inline = if node {
                matches!(
                    word,
                    "-e" | "-p" | "-c" | "-pe" | "--eval" | "--print" | "--check"
                )
            } else {
                !word.starts_with("--") && option.contains('c')
            };
            if inline {
                return None;
            }
            if python && option == "m" {
                return words.next().map(|module| Script::Module(module));
            }
            after_option = !option.is_empty();
        } else if word.contains('/') {
            return Some(Script::File(word));
        } else if after_option {
            after_option = false;
        } else {
            return None;
        }
    }
    None
}

/// The agent whose process has these arguments, the program first.
#[must_use]
pub fn agent_of(arguments: &[&str]) -> Option<&'static str> {
    let (&first, rest) = arguments.split_first()?;
    // Some set their title to one line.
    let name = program(first.split(' ').next().unwrap_or(first));
    let found = named(&name).or_else(|| named(&program(first)));
    // `claude -p` answers and ends; it is a tool of a script rather than an agent someone talks to.
    let once = |agent: &str| {
        matches!(agent, "claude" | "qoder" | "trae")
            && rest.iter().any(|&word| word == "-p" || word == "--print")
    };
    if let Some(agent) = found {
        return (!once(agent)).then_some(agent);
    }
    if name == "acli" {
        return (rest.first() == Some(&"rovodev")).then_some("rovo");
    }
    let interpreter = matches!(
        name.as_str(),
        "node" | "bash" | "zsh" | "sh" | "dash" | "fish"
    ) || name.starts_with("python");
    if !interpreter {
        return None;
    }
    let agent = match script(&name, rest)? {
        Script::Module(module) => named(module.split('.').next()?),
        Script::File(path) => {
            let lower = path.to_lowercase();
            let within = |table: &[(&str, &'static str)]| {
                table
                    .iter()
                    .find(|(part, _)| lower.contains(part))
                    .map(|&(_, agent)| agent)
            };
            // A script of the name of an agent in a Node application is not the agent.
            let generic =
                name == "node" && [".js", ".mjs", ".cjs"].iter().any(|e| lower.ends_with(e));
            let python = std::path::Path::new(&lower)
                .extension()
                .is_some_and(|extension| extension == "py")
                && !["/bin/", "/scripts/", "/site-packages/"]
                    .iter()
                    .any(|part| lower.contains(part));
            within(&PATHS).or_else(|| within(&PACKAGES)).or_else(|| {
                if generic || python {
                    None
                } else {
                    named(&program(path.strip_suffix(".py").unwrap_or(path)))
                }
            })
        }
    }?;
    (!once(agent)).then_some(agent)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn agents_are_recognised_however_they_are_run() {
        for (line, agent) in [
            (&["claude"][..], "claude"),
            (&["/usr/bin/codex", "--model", "x"], "codex"),
            (&["codex-x86_64-unknown-linux-musl"], "codex"),
            (
                &[
                    "node",
                    "/usr/lib/node_modules/@google/gemini-cli/dist/index.js",
                ],
                "gemini",
            ),
            (&["node", "--no-warnings", "/usr/bin/gemini"], "gemini"),
            (
                &["node", "/h/.local/share/cursor-agent/versions/1/index.js"],
                "cursor",
            ),
            (&["/usr/bin/python3", "/usr/bin/aider"], "aider"),
            (&["python", "-m", "aider.main"], "aider"),
            (&["/bin/sh", "/opt/stand-ins/gemini"], "gemini"),
            (&["acli", "rovodev", "run"], "rovo"),
            (&["cursor-agent"], "cursor"),
        ] {
            assert_eq!(agent_of(line), Some(agent), "{line:?}");
        }
    }

    #[test]
    fn other_programs_are_not_agents() {
        for line in [
            &["vim", "codex"][..],
            &["sh", "-c", "codex"],
            &["bash"],
            &["node", "/home/me/app/codex.js"],
            &["node", "-e", "/usr/bin/codex"],
            &["python", "/home/me/app/aider.py"],
            &["acli", "jira"],
            &["claude", "-p", "say"],
            &[],
        ] {
            assert_eq!(agent_of(line), None, "{line:?}");
        }
    }
}
