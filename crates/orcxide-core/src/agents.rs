// The table of agents below is ported from Orca (https://github.com/stablyai/orca), commit 825c89df6db8:
//   src/shared/agent-launch/catalog/tui-agent-config.ts
//   src/shared/agent-launch/catalog/tui-agent-display-names.ts
//   src/shared/agent-launch/permissions/tui-agent-permissions.ts
//   src/shared/agent-session/lifecycle/launch/agent-session-setup-commands.ts (the install commands)
// The home pages are from these files at commit 9e2ada721b08:
//   src/renderer/src/lib/agent-catalog/agent-catalog-entries-primary.ts
//   src/renderer/src/lib/agent-catalog/agent-catalog-entries-secondary.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! The command line agents that can be started in a terminal.

mod recognize;

pub use recognize::agent_of;

use std::ffi::OsStr;
use std::os::unix::fs::PermissionsExt as _;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

/// What an agent may do without asking: Orca's choices, with full access unless said otherwise.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Permissions {
    /// No flag is added: the agent's own settings decide. `manual` in older files.
    #[serde(alias = "manual")]
    Own,
    /// It asks before edits and commands, where the agent has a flag for that.
    Ask,
    /// It approves file edits and asks for the rest, where the agent can do that.
    AcceptEdits,
    /// It does what it judges safe and asks for the rest, where the agent can do that.
    Auto,
    /// It never asks. `yolo` in older files.
    #[default]
    #[serde(alias = "yolo")]
    FullAccess,
}

impl Permissions {
    pub const ALL: [Self; 5] = [
        Self::Own,
        Self::Ask,
        Self::AcceptEdits,
        Self::Auto,
        Self::FullAccess,
    ];
}

#[derive(Debug, Clone, Copy)]
pub struct Agent {
    pub id: &'static str,
    pub name: &'static str,
    /// Any of these on the search path means that it is installed.
    commands: &'static [&'static str],
    /// Other commands that have to be there too.
    requires: &'static [&'static str],
    /// What follows the command to start it.
    arguments: &'static [&'static str],
    /// Added for [`Permissions::Ask`].
    ask: &'static [&'static str],
    /// Added for [`Permissions::AcceptEdits`].
    accept_edits: &'static [&'static str],
    /// Added for [`Permissions::Auto`].
    auto: &'static [&'static str],
    /// Added for [`Permissions::FullAccess`].
    yolo: &'static [&'static str],
    yolo_environment: &'static [(&'static str, &'static str)],
}

const BASE: Agent = Agent {
    id: "",
    name: "",
    commands: &[],
    requires: &[],
    arguments: &[],
    ask: &[],
    accept_edits: &[],
    auto: &[],
    yolo: &[],
    yolo_environment: &[],
};

macro_rules! agent {
    ($id:literal, $name:literal, $commands:expr $(, $field:ident: $value:expr)*) => {
        Agent { id: $id, name: $name, commands: &$commands, $($field: &$value,)* ..BASE }
    };
}

/// Set where an agent approves by itself what it still asks its hooks about.
pub const AUTO_APPROVES: &str = "ORCXIDE_AUTO_APPROVES";
const SKIP: &str = "--dangerously-skip-permissions";

impl Agent {
    /// What the maker calls the command line tool, for those whose updates are looked for; else empty.
    #[must_use]
    pub fn cli_product(&self) -> &'static str {
        match self.id {
            "claude" => "Claude Code",
            "codex" => "Codex CLI",
            "grok" => "Grok Build",
            "opencode" => "OpenCode",
            "opencode2" => "OpenCode 2",
            "omp" => "OMP",
            "copilot" => "Copilot CLI",
            "kimi" => "Kimi Code",
            "cursor" => "Cursor CLI",
            "hermes" => "Hermes Agent",
            "goose" => "Goose CLI",
            "aug" => "Auggie",
            "kilo" => "Kilo CLI",
            "mimo-code" => "MiMo Code",
            "qwen-code" => "Qwen Code",
            "devin" => "Devin CLI",
            "codebuddy" => "CodeBuddy Code",
            "antigravity" => "Antigravity CLI",
            "dsh" => "DeepSeek Harness",
            _ => "",
        }
    }

    /// The command line with which its maker says to install it, where Orca knows one.
    #[must_use]
    pub fn install_command(&self) -> Option<&'static str> {
        Some(match self.id {
            "claude" => "curl -fsSL https://claude.ai/install.sh | bash",
            "codex" => "curl -fsSL https://chatgpt.com/codex/install.sh | sh",
            "opencode" => "curl -fsSL https://opencode.ai/install | bash",
            "copilot" => "curl -fsSL https://gh.io/copilot-install | bash",
            "kimi" => "curl -fsSL https://code.kimi.com/kimi-code/install.sh | bash",
            "cursor" => "curl https://cursor.com/install -fsS | bash",
            "hermes" => "curl -fsSL https://hermes-agent.nousresearch.com/install.sh | bash",
            "kiro" => "curl -fsSL https://cli.kiro.dev/install | bash",
            "goose" => {
                "curl -fsSL https://github.com/aaif-goose/goose/releases/download/stable/download_cli.sh | bash"
            }
            "aug" => "npm install -g @augmentcode/auggie",
            "kilo" => "curl -fsSL https://kilo.ai/cli/install | bash",
            "mimo-code" => "curl -fsSL https://mimo.xiaomi.com/install | bash",
            "droid" => "curl -fsSL https://app.factory.ai/cli | sh",
            "qwen-code" => {
                "curl -fsSL https://qwen-code-assets.oss-cn-hangzhou.aliyuncs.com/installation/install-qwen-standalone.sh | bash"
            }
            "cline" => "npm install -g cline",
            "devin" => "curl -fsSL https://cli.devin.ai/install.sh | bash",
            "codebuddy" => "npm install -g @tencent-ai/codebuddy-code",
            "dsh" => "npm install -g @deepseek-ai/dsh",
            "qoder-cn" => "curl -fsSL https://qoder.com.cn/install | bash",
            "antigravity" => "curl -fsSL https://antigravity.google/cli/install.sh | bash",
            _ => return None,
        })
    }

    /// Where Orca sends one who wants to read about it.
    #[must_use]
    pub fn homepage(&self) -> Option<&'static str> {
        Some(match self.id {
            "claude" => "https://code.claude.com/docs",
            "codex" => "https://github.com/openai/codex",
            "copilot" => "https://docs.github.com/en/copilot/how-tos/set-up/install-copilot-cli",
            "opencode" => "https://opencode.ai/docs/cli/",
            "opencode2" => "https://opencode.ai/v2/docs/",
            "gemini" => "https://github.com/google-gemini/gemini-cli",
            "antigravity" => "https://antigravity.google/docs/getting-started?tab=cli",
            "cursor" => "https://cursor.com/cli",
            "grok" => "https://x.ai/cli",
            "droid" => "https://docs.factory.ai/cli/getting-started/quickstart",
            "amp" => "https://ampcode.com/manual#install",
            "aider" => "https://aider.chat/docs/",
            "goose" => "https://goose-docs.ai/docs/quickstart/",
            "openclaude" => "https://openclaude.gitlawb.com/",
            "codebuddy" => "https://www.codebuddy.ai/cli",
            "devin" => "https://devin.ai/cli",
            "ante" => "https://github.com/AntigmaLabs/ante-preview",
            "trae" => "https://docs.trae.cn/cli_get-started-with-trae-cli",
            "muse" => "https://dev.meta.ai/docs/muse-code",
            "dsh" => "https://deepseek-harness.github.io/deepseek-harness/",
            "reasonix" => "https://github.com/esengine/DeepSeek-Reasonix",
            "zcode" => "https://zcode.z.ai/en/docs",
            "autohand" => "https://github.com/autohandai/code-cli",
            "mimo-code" => "https://mimo.xiaomi.com/coder",
            "minimax-code" => "https://agent.minimax.io/download",
            "pi" => "https://pi.dev",
            "omp" => "https://omp.sh",
            "prime-agent" => "https://github.com/PrimeIntellect-ai/prime-agent",
            "qoder" => "https://docs.qoder.com/cli/overview",
            "qoder-cn" => "https://docs.qoder.cn/cli/overview",
            "kilo" => "https://kilo.ai/docs/cli",
            "kiro" => "https://kiro.dev/docs/cli/",
            "crush" => "https://github.com/charmbracelet/crush",
            "aug" => "https://docs.augmentcode.com/cli/overview",
            "cline" => "https://docs.cline.bot/cline-cli/overview",
            "codebuff" => "https://www.codebuff.com/docs/help/quick-start",
            "freebuff" => "https://freebuff.com/cli",
            "command-code" => "https://commandcode.ai/docs/quickstart",
            "continue" => "https://docs.continue.dev/cli/quickstart",
            "kimi" => "https://www.kimi.com/code/docs/en/kimi-code-cli/getting-started.html",
            "mistral-vibe" => "https://github.com/mistralai/mistral-vibe",
            "qwen-code" => "https://github.com/QwenLM/qwen-code",
            "rovo" => {
                "https://support.atlassian.com/rovo/docs/install-and-run-rovo-dev-cli-on-your-device/"
            }
            "hermes" => "https://hermes-agent.nousresearch.com/docs/",
            "openclaw" => "https://github.com/openclaw/openclaw",
            "jcode" => "https://github.com/1jehuang/jcode",
            _ => return None,
        })
    }

    /// What makes an installed one update itself; only for those whose help was seen to offer it.
    #[must_use]
    pub fn update_arguments(&self) -> Option<&'static [&'static str]> {
        matches!(self.id, "claude" | "codex").then_some(&["update"])
    }
}

/// In the order they are offered.
// In the order that Orca offers them: `TUI_AGENT_AUTO_PICK_ORDER` of
// src/shared/agent-launch/catalog/tui-agent-selection.ts of Orca (https://github.com/stablyai/orca), commit 544803b9c.
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.
pub const AGENTS: &[Agent] = &[
    agent!("claude", "Claude", ["claude"], ask: ["--permission-mode", "default"], accept_edits: ["--permission-mode", "acceptEdits"], auto: ["--permission-mode", "auto"], yolo: [SKIP]),
    agent!("openclaude", "OpenClaude", ["openclaude"], yolo: [SKIP]),
    agent!("codex", "Codex", ["codex"], ask: ["-a", "on-request", "-s", "read-only", "-c", "approvals_reviewer=user"], auto: ["--approve-for-me"], yolo: ["--dangerously-bypass-approvals-and-sandbox"]),
    agent!("antigravity", "Antigravity", ["agy"], auto: ["--mode", "auto"], yolo: [SKIP], yolo_environment: [(AUTO_APPROVES, "1")]),
    agent!("grok", "Grok", ["grok"], ask: ["--permission-mode", "default"], yolo: ["--permission-mode", "bypassPermissions"]),
    agent!("copilot", "GitHub Copilot", ["copilot"], yolo: ["--yolo"]),
    agent!("opencode2", "OpenCode 2", ["opencode2"], arguments: ["--standalone"]),
    agent!("opencode", "OpenCode", ["opencode"]),
    agent!("mimo-code", "MiMo Code", ["mimo"]),
    agent!("minimax-code", "MiniMax Code", ["mcode"]),
    agent!("ante", "Ante", ["ante"], yolo: ["--yolo"]),
    agent!("trae", "Trae", ["traecli"], yolo: ["--yolo"]),
    agent!("muse", "Muse", ["muse"], arguments: ["--trust-workspace"], yolo: ["--yolo"]),
    agent!("dsh", "DeepSeek Harness", ["dsh-tui", "dst"], requires: ["dsh"], arguments: ["."], yolo_environment: [("DSH_PERMISSION_MODE", "danger-full-access")]),
    agent!("reasonix", "Reasonix", ["reasonix"]),
    agent!("qoder", "Qoder CLI", ["qodercli", "qoder"], yolo: [SKIP]),
    agent!("qoder-cn", "Qoder CLI China", ["qoderclicn", "qodercn"], yolo: [SKIP]),
    agent!("zcode", "ZCode", ["zcode"], yolo: ["--mode", "yolo"]),
    agent!("pi", "Pi", ["pi"]),
    agent!("omp", "OMP", ["omp"]),
    agent!("prime-agent", "Prime Agent", ["prime-agent"]),
    agent!("gemini", "Gemini", ["gemini"], yolo: ["--yolo"]),
    agent!("aider", "Aider", ["aider"], yolo: ["--yes-always"]),
    agent!("goose", "Goose", ["goose"], yolo_environment: [("GOOSE_MODE", "auto")]),
    agent!("amp", "Amp", ["amp"], yolo: ["--dangerously-allow-all"]),
    agent!("kilo", "Kilocode", ["kilo"]),
    agent!("kiro", "Kiro", ["kiro-cli"], arguments: ["chat", "--tui"], yolo: ["--trust-all-tools"]),
    agent!("crush", "Charm", ["crush"], yolo: ["--yolo"]),
    agent!("aug", "Auggie", ["auggie"]),
    agent!("autohand", "Autohand Code", ["autohand"], yolo: ["--unrestricted"]),
    agent!("cline", "Cline", ["cline"], yolo: ["--auto-approve", "true"]),
    agent!("codebuff", "Codebuff", ["codebuff"]),
    agent!("freebuff", "Freebuff", ["freebuff"]),
    agent!("command-code", "Command Code", ["command-code"], arguments: ["--trust"], yolo: ["--yolo"]),
    agent!("continue", "Continue", ["cn"], yolo: ["--allow", "*"]),
    agent!("cursor", "Cursor", ["cursor-agent"], auto: ["--auto-review"], yolo: ["--yolo"]),
    agent!("droid", "Droid", ["droid"], yolo: ["--auto", "high"]),
    agent!("kimi", "Kimi", ["kimi", "kimi-code"], yolo: ["--auto"]),
    agent!("mistral-vibe", "Mistral Vibe", ["vibe", "mistral-vibe"], yolo: ["--agent", "auto-approve"]),
    agent!("qwen-code", "Qwen Code", ["qwen"], yolo: ["--approval-mode", "yolo"]),
    agent!("rovo", "Rovo Dev", ["acli"], arguments: ["rovodev", "run"], yolo: ["--yolo"]),
    agent!("hermes", "Hermes", ["hermes"], arguments: ["--tui"], yolo: ["--yolo"]),
    agent!("devin", "Devin", ["devin"], yolo: ["--permission-mode", "bypass", "--respect-workspace-trust", "false"]),
    agent!("openclaw", "OpenClaw", ["openclaw"]),
    agent!("codebuddy", "CodeBuddy", ["codebuddy", "cbc"], yolo: [SKIP]),
    agent!("jcode", "Jcode", ["jcode"]),
];

/// Where a command is on a search path like `PATH`.
#[must_use]
pub fn find_command(command: &str, search: &OsStr) -> Option<PathBuf> {
    std::env::split_paths(search)
        .filter(|directory| directory.is_absolute())
        .map(|directory| directory.join(command))
        .find(|path| {
            path.metadata()
                .is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
        })
}

impl Agent {
    /// The program, when it is installed.
    #[must_use]
    pub fn installed(&self, search: &OsStr) -> Option<PathBuf> {
        if !self
            .requires
            .iter()
            .all(|c| find_command(c, search).is_some())
        {
            return None;
        }
        self.commands
            .iter()
            .find_map(|command| find_command(command, search))
    }

    /// Whether it is installed where `has` tells the commands that are there, as on another machine.
    #[must_use]
    pub fn installed_where(&self, has: impl Fn(&str) -> bool) -> bool {
        self.requires.iter().all(|c| has(c)) && self.commands.iter().any(|c| has(c))
    }

    /// The names it is installed under and those it needs besides.
    pub fn commands(&self) -> impl Iterator<Item = &'static str> {
        self.commands.iter().chain(self.requires).copied()
    }

    /// Whether the choice does something for this agent; its own settings are always a choice.
    #[must_use]
    pub fn offers(&self, permissions: Permissions) -> bool {
        let (added, environment) = self.launch(permissions);
        permissions == Permissions::Own
            || added.len() > self.arguments.len()
            || !environment.is_empty()
    }

    /// Whether the arguments of the user already say what may be done without asking: then theirs are used, as in
    /// Orca.
    #[must_use]
    pub fn permission_is_set_by(&self, arguments: &[String]) -> bool {
        let ours = [self.ask, self.accept_edits, self.auto, self.yolo].concat();
        let more: &[&str] = match self.id {
            "codex" => &["--ask-for-approval", "--sandbox", "--full-auto"],
            _ => &[],
        };
        arguments
            .iter()
            .take_while(|argument| *argument != "--")
            .any(|argument| {
                let name = argument.split('=').next().unwrap_or(argument);
                // `-c` of Codex sets anything.
                let flag = |one: &&str| one.starts_with('-') && *one != "-c" && *one == name;
                ours.iter().any(flag) || more.iter().any(flag)
            })
    }

    /// The arguments and variables to start it with.
    #[must_use]
    pub fn launch(&self, permissions: Permissions) -> (Vec<String>, Vec<(String, String)>) {
        let (added, environment): (&[&str], &[(&str, &str)]) = match permissions {
            Permissions::Own => (&[], &[]),
            Permissions::Ask => (self.ask, &[]),
            Permissions::AcceptEdits => (self.accept_edits, &[]),
            Permissions::Auto => (self.auto, &[]),
            Permissions::FullAccess => (self.yolo, self.yolo_environment),
        };
        let arguments = self.arguments.iter().chain(added);
        (
            arguments.map(|a| (*a).to_owned()).collect(),
            environment
                .iter()
                .map(|(name, value)| ((*name).to_owned(), (*value).to_owned()))
                .collect(),
        )
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;
    use std::fs;

    use super::*;

    #[test]
    fn every_agent_has_its_own_id_and_a_command() {
        let ids: HashSet<&str> = AGENTS.iter().map(|a| a.id).collect();
        assert_eq!(ids.len(), AGENTS.len());
        assert!(AGENTS.iter().all(|a| !a.commands.is_empty()));
    }

    #[test]
    fn an_agent_is_installed_when_a_program_of_its_name_can_be_run() {
        let directory = std::env::temp_dir().join(format!("orcxide-agents-{}", std::process::id()));
        fs::create_dir_all(&directory).expect("directory");
        let search = directory.as_os_str();
        let claude = &AGENTS[0];
        fs::write(directory.join("claude"), "").expect("write");
        assert_eq!(claude.installed(search), None);
        fs::set_permissions(directory.join("claude"), fs::Permissions::from_mode(0o755))
            .expect("mode");
        assert_eq!(claude.installed(search), Some(directory.join("claude")));
        assert_eq!(claude.installed(OsStr::new(".")), None);
        let _ = fs::remove_dir_all(&directory);
    }

    #[test]
    fn every_agent_has_a_home_page() {
        assert!(AGENTS.iter().all(|a| a.homepage().is_some()));
    }

    #[test]
    fn everything_is_allowed_unasked_unless_chosen() {
        let claude = &AGENTS[0];
        assert_eq!(claude.launch(Permissions::default()).0, [SKIP]);
        assert_eq!(claude.launch(Permissions::Own).0.len(), 0);
        assert_eq!(
            claude.launch(Permissions::Ask).0,
            ["--permission-mode", "default"]
        );
        assert!(claude.permission_is_set_by(&["--permission-mode=plan".to_owned()]));
        assert!(!claude.permission_is_set_by(&["--model".to_owned(), "opus".to_owned()]));
        assert!(!claude.permission_is_set_by(&["--".to_owned(), SKIP.to_owned()]));
    }
}
