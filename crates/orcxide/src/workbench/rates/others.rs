//! The providers that have no account of orcxide: where each keeps its sign-in here, and how it is asked.
//!
//! Which providers there are and when each is shown is ported from Orca (<https://github.com/stablyai/orca>), commit
//! 9e2ada721b08, `src/renderer/src/components/status-bar/composition/status-bar-provider-visibility.ts`.
//! Copyright (c) 2026 Lovecast Inc., MIT License: see `licenses/orca-MIT.txt`.

use std::collections::BTreeSet;
use std::path::PathBuf;

use orcxide_core::find_command;
use orcxide_core::rate_limits::{
    Reading, antigravity, copilot, cursor, deepseek, gemini, minimax, mistral, muse, opencode_go,
    zcode,
};

use super::Provider;
use super::keys::{Secret, Secrets};
use crate::config::UsageAccounts;

/// The home of the user and the programs that the providers are asked with. Without a home none of them is asked.
#[derive(Debug, Clone, Default)]
pub struct Others {
    pub home: Option<PathBuf>,
    /// The `PATH` that `muse`, `agy` and `gemini` are looked for in.
    pub path: std::ffi::OsString,
    pub gh: Vec<String>,
    pub secret_tool: Vec<String>,
}

fn env(name: &str) -> Option<String> {
    std::env::var(name).ok()
}

/// The folder that `variable` names, else `usual` in the home.
fn folder(home: &std::path::Path, variable: &str, usual: &str) -> PathBuf {
    env(variable)
        .filter(|value| !value.trim().is_empty())
        .map_or_else(|| home.join(usual), PathBuf::from)
}

/// The words of a command, as the readers take them.
fn words(command: &[String]) -> Vec<&str> {
    command.iter().map(String::as_str).collect()
}

/// How one of these providers is asked.
pub(super) type Question = Box<dyn FnOnce(u64) -> Reading>;

/// Where the sign-ins of these providers are, with the settings and what was found on the `PATH`.
struct Places {
    others: Others,
    keys: UsageAccounts,
    secrets: Secrets,
    home: PathBuf,
    data: PathBuf,
    config: PathBuf,
    vibe: PathBuf,
}

impl Places {
    fn program(&self, name: &str) -> Option<PathBuf> {
        find_command(name, &self.others.path)
    }

    /// Whether there is anything here to ask `provider` with.
    fn signed_in(&self, provider: Provider, refusals: u32) -> bool {
        let (keys, home) = (&self.keys, &self.home);
        match provider {
            Provider::Claude | Provider::Codex | Provider::Kimi | Provider::Grok => false,
            Provider::DeepSeek => {
                !self.secrets.get(Secret::DeepSeek).is_empty() || env("DEEPSEEK_API_KEY").is_some()
            }
            Provider::MistralVibe => self.vibe.is_dir() || env("MISTRAL_API_KEY").is_some(),
            Provider::Muse => self.program("muse").is_some(),
            Provider::Antigravity => self.program("agy").is_some(),
            Provider::Gemini => keys.gemini_cli_oauth,
            Provider::MiniMax => {
                !self.secrets.get(Secret::MiniMaxKey).is_empty()
                    || !self.secrets.get(Secret::MiniMaxCookie).is_empty()
            }
            Provider::Copilot => copilot::Ask {
                home,
                gh: &[],
                env: &env,
            }
            .signed_in(),
            Provider::Cursor => cursor::Ask {
                curl: &[],
                config: &self.config,
                secret_tool: &[],
                refusals,
            }
            .signed_in(),
            Provider::OpenCodeGo => opencode_go::Ask {
                curl: &[],
                key: self.secrets.get(Secret::OpenCodeGoKey),
                cookie: self.secrets.get(Secret::OpenCodeGoCookie),
                workspace: "",
                data: &self.data,
                env: &env,
            }
            .signed_in(),
            Provider::ZCode => zcode::Ask {
                curl: &[],
                home,
                key: self.secrets.get(Secret::ZCode),
                zhipu: keys.zcode_zhipu,
                refusals,
            }
            .signed_in(),
        }
    }

    fn read(&self, provider: Provider, curl: &[String], refusals: u32, now: u64) -> Reading {
        let curl = words(curl);
        let gh = words(&self.others.gh);
        let secret_tool = words(&self.others.secret_tool);
        match provider {
            Provider::DeepSeek => deepseek::read(
                &deepseek::Ask {
                    curl: &curl,
                    key: self.secrets.get(Secret::DeepSeek),
                    env: &env,
                    refusals,
                },
                now,
            ),
            Provider::MistralVibe => mistral::read(
                &mistral::Ask {
                    curl: &curl,
                    home: &self.vibe,
                    secret_tool: &secret_tool,
                    env: &env,
                    refusals,
                },
                now,
            ),
            Provider::Muse => self.program("muse").map_or_else(Reading::default, |muse| {
                muse::read(&muse::Ask { muse: &muse }, now)
            }),
            Provider::Antigravity => self.program("agy").map_or_else(Reading::default, |agy| {
                antigravity::read(
                    &antigravity::Ask {
                        agy: &agy,
                        home: &self.home,
                        secret_tool: &secret_tool,
                        env: &env,
                    },
                    now,
                )
            }),
            Provider::Gemini => gemini::read(
                &gemini::Ask {
                    curl: &curl,
                    home: &self.home,
                    data: &self.data,
                    gemini: self.program("gemini").as_deref(),
                    allowed: self.keys.gemini_cli_oauth,
                },
                now,
            ),
            Provider::MiniMax => minimax::read(
                &minimax::Ask {
                    curl: &curl,
                    key: self.secrets.get(Secret::MiniMaxKey),
                    cookie: self.secrets.get(Secret::MiniMaxCookie),
                    group: &self.keys.minimax_group_id,
                    models: &self.keys.minimax_models,
                    mainland: self.keys.minimax_mainland,
                },
                now,
            ),
            Provider::Copilot => copilot::read(
                &copilot::Ask {
                    home: &self.home,
                    gh: &gh,
                    env: &env,
                },
                now,
            ),
            Provider::Cursor => cursor::read(
                &cursor::Ask {
                    curl: &curl,
                    config: &self.config,
                    secret_tool: &secret_tool,
                    refusals,
                },
                now,
            ),
            Provider::OpenCodeGo => opencode_go::read(
                &opencode_go::Ask {
                    curl: &curl,
                    key: self.secrets.get(Secret::OpenCodeGoKey),
                    cookie: self.secrets.get(Secret::OpenCodeGoCookie),
                    workspace: &self.keys.opencode_go_workspace,
                    data: &self.data,
                    env: &env,
                },
                now,
            ),
            Provider::ZCode => zcode::read(
                &zcode::Ask {
                    curl: &curl,
                    home: &self.home,
                    key: self.secrets.get(Secret::ZCode),
                    zhipu: self.keys.zcode_zhipu,
                    refusals,
                },
                now,
            ),
            Provider::Claude | Provider::Codex | Provider::Kimi | Provider::Grok => {
                Reading::default()
            }
        }
    }
}

/// How one of these providers is asked; none for one that has nothing to be asked with here.
pub(super) fn ask(
    provider: Provider,
    others: &Others,
    keys: &UsageAccounts,
    secrets: &Secrets,
    curl: &[&str],
    refusals: u32,
) -> Option<Question> {
    let home = others.home.clone()?;
    let places = Places {
        data: folder(&home, "XDG_DATA_HOME", ".local/share"),
        config: folder(&home, "XDG_CONFIG_HOME", ".config"),
        vibe: folder(&home, "VIBE_HOME", ".vibe"),
        others: others.clone(),
        keys: keys.clone(),
        secrets: secrets.clone(),
        home,
    };
    if !places.signed_in(provider, refusals) {
        return None;
    }
    let curl: Vec<String> = curl.iter().map(|word| (*word).to_owned()).collect();
    Some(Box::new(move |now| {
        places.read(provider, &curl, refusals, now)
    }))
}

/// Those that have something to be asked with here.
pub(super) fn found(
    others: &Others,
    keys: &UsageAccounts,
    secrets: &Secrets,
) -> BTreeSet<Provider> {
    Provider::ALL
        .into_iter()
        .filter(|&provider| ask(provider, others, keys, secrets, &[], 0).is_some())
        .collect()
}
