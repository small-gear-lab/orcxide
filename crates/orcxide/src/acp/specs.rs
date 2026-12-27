// How each agent is started to speak the Agent Client Protocol, and how it is signed in, are ported from Orca
// (https://github.com/stablyai/orca), commit 7873f6ff7468:
//   src/main/agent-acp/acp-launch-registry.ts
//   src/main/{antigravity/acp,auggie,cline,codebuddy,copilot,cursor,devin,droid,gemini,goose,hermes,kilo,kimi,kiro,
//     mimo,minimax-code,muse,qoder-cn,qwen-code}/*-acp-launch-spec.ts
//   src/shared/agent-launch/catalog/acp-chat-command-display.ts
//   src/shared/agent-session/lifecycle/launch/agent-session-setup-commands.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! The agents that are driven over the Agent Client Protocol.

/// An agent that speaks the protocol on its input and output.
pub struct Spec {
    /// Its id in the catalog.
    pub agent: &'static str,
    /// What follows its command.
    pub arguments: &'static [&'static str],
    /// The flag with which it never asks, and the place among the arguments it goes to. Without one the
    /// requests of the agent are allowed one by one.
    pub full_access: Option<(usize, &'static str)>,
    pub environment: &'static [(&'static str, &'static str)],
    /// The command that signs it in, for when it says that it is not.
    pub login: &'static str,
}

impl Spec {
    pub fn arguments(&self, full_access: bool) -> Vec<String> {
        let mut arguments: Vec<String> = self.arguments.iter().map(|a| (*a).to_owned()).collect();
        if let Some((at, flag)) = self.full_access.filter(|_| full_access) {
            arguments.insert(at, flag.to_owned());
        }
        arguments
    }
}

/// An agent that always asks and needs nothing in its environment.
const fn spec(
    agent: &'static str,
    arguments: &'static [&'static str],
    login: &'static str,
) -> Spec {
    Spec {
        agent,
        arguments,
        full_access: None,
        environment: &[],
        login,
    }
}

impl Spec {
    const fn with(self, environment: &'static [(&'static str, &'static str)]) -> Self {
        Self {
            environment,
            ..self
        }
    }

    const fn never_asks(self, at: usize, flag: &'static str) -> Self {
        Self {
            full_access: Some((at, flag)),
            ..self
        }
    }
}

const OPENCODE: &[(&str, &str)] = &[
    ("OPENCODE_CLIENT", "acp"),
    ("OPENCODE_ENABLE_QUESTION_TOOL", "false"),
];

/// Every agent that Orca drives this way. Pi it drives over a protocol of Pi's own.
pub const SPECS: [Spec; 24] = [
    spec("grok", &["agent", "stdio"], "grok login").never_asks(1, "--always-approve"),
    spec("opencode", &["acp"], "opencode auth login").with(OPENCODE),
    spec("opencode2", &["acp"], "opencode2 auth login").with(OPENCODE),
    spec("omp", &["acp"], "omp, then /login").with(&[("PI_NO_PTY", "1")]),
    spec("antigravity", &["acp"], "agy")
        .never_asks(1, "--dangerously-skip-permissions")
        .with(&[("AGY_CLI_DISABLE_AUTO_UPDATE", "true")]),
    spec("copilot", &["--acp"], "copilot login"),
    spec("kimi", &["acp"], "kimi login").with(&[("KIMI_CODE_NO_AUTO_UPDATE", "1")]),
    spec(
        "cursor",
        &["--disable-auto-update", "acp"],
        "cursor-agent login",
    ),
    spec("hermes", &["acp"], "hermes model"),
    spec(
        "kiro",
        &["acp", "--agent-engine", "v3", "--auth-method", "cli"],
        "kiro-cli login",
    ),
    spec("goose", &["acp"], "goose configure"),
    spec("aug", &["--acp"], "auggie auth login --headless"),
    spec("kilo", &["acp"], "kilo auth login").with(&[("KILO_ENABLE_QUESTION_TOOL", "false")]),
    spec("mimo-code", &["acp"], "mimo auth login")
        .with(&[("MIMOCODE_ENABLE_QUESTION_TOOL", "false")]),
    spec("minimax-code", &["acp"], "mcode login"),
    spec(
        "gemini",
        &["--acp", "--approval-mode", "default"],
        "gemini, then /auth",
    )
    .with(&[("NO_BROWSER", "true")]),
    spec(
        "droid",
        &["exec", "--output-format", "acp"],
        "droid, then /login",
    )
    .with(&[
        ("DROID_DISABLE_AUTO_UPDATE", "true"),
        ("FACTORY_DROID_AUTO_UPDATE_ENABLED", "false"),
    ]),
    spec("qwen-code", &["--acp"], "qwen, then /auth"),
    spec("cline", &["--acp"], "cline auth").with(&[("CLINE_SESSION_BACKEND_MODE", "local")]),
    spec(
        "devin",
        &["acp", "--process-model", "in-process"],
        "devin auth login",
    ),
    spec("codebuddy", &["--acp"], "codebuddy, then /login"),
    spec("muse", &["acp"], "muse login").with(&[("MUSE_DISABLE_APPROVAL_JUDGE", "1")]),
    spec("dsh", &["--profile", "acp"], "dsh web"),
    spec("qoder-cn", &["--acp"], "qoderclicn, then /login"),
];

pub fn spec_of(agent: &str) -> Option<&'static Spec> {
    let agent = agent.split(':').next()?;
    SPECS.iter().find(|spec| spec.agent == agent)
}

#[cfg(test)]
mod tests {
    use orcxide_core::AGENTS;

    use super::{SPECS, spec_of};

    #[test]
    fn every_agent_that_is_driven_is_one_of_the_catalog() {
        for spec in &SPECS {
            assert!(AGENTS.iter().any(|a| a.id == spec.agent), "{}", spec.agent);
        }
        let grok = spec_of("grok").expect("grok");
        assert_eq!(grok.arguments(true), ["agent", "--always-approve", "stdio"]);
        assert_eq!(grok.arguments(false), ["agent", "stdio"]);
        assert!(spec_of("claude").is_none());
    }
}
