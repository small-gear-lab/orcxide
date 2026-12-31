// The forms of Bitbucket and Gitea follow Orca (https://github.com/stablyai/orca), commit 2f0351315a:
//   src/renderer/src/components/integrations/source-control/bitbucket-credentials-dialog.tsx
//   src/renderer/src/components/integrations/source-control/bitbucket-integration-card.tsx
//   src/renderer/src/components/integrations/source-control/GiteaServerUrlForm.tsx
//   src/main/bitbucket/user-request.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! Connecting Bitbucket and naming the Gitea server from Settings.

use std::path::PathBuf;

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::{
    AppContext as _, Context, Div, Entity, InteractiveElement as _, ParentElement as _,
    SharedString, Stateful, StatefulInteractiveElement as _, Styled as _, Window, div,
};

use super::super::Workbench;
use super::super::confirm::{Choice, Confirmation, Line};
use super::super::dialog::button;
use super::card;
use crate::forge_sign_in::{self, BITBUCKET_API, Bitbucket};
use crate::github::forges::call;
use crate::i18n::{tr, trf};

const API_TOKEN_DOCS: &str = "https://support.atlassian.com/bitbucket-cloud/docs/using-api-tokens/";

#[derive(Default)]
pub(in crate::workbench) struct Forms {
    bitbucket: Option<BitbucketForm>,
    gitea: Option<GiteaForm>,
}

struct BitbucketForm {
    access_token: bool,
    email: Entity<InputState>,
    token: Entity<InputState>,
    base_url: Entity<InputState>,
    checking: bool,
    problem: Option<SharedString>,
}

struct GiteaForm {
    url: Entity<InputState>,
    problem: Option<SharedString>,
}

/// Ask Bitbucket who the token belongs to; the name, when it says one.
fn verify(sign_in: &Bitbucket, token: &str) -> Result<Option<String>, &'static str> {
    const REJECTED: &str =
        "Bitbucket rejected these credentials. Check the email and token, then try again.";
    const UNREACHABLE: &str =
        "Could not reach Bitbucket. Check your connection or the API base URL, then try again.";
    let api = sign_in.base_url.as_deref().unwrap_or(BITBUCKET_API);
    let url = format!("{}/user", api.trim_end_matches('/'));
    match call(&url, &sign_in.authorization(token), None) {
        Ok(user) => Ok(["username", "display_name", "account_id"]
            .iter()
            .find_map(|key| user[*key].as_str())
            .map(str::to_owned)),
        // It took the credential and only keeps the account to itself, as it does for every access token.
        Err(failure) if failure.status == Some(403) => Ok(None),
        Err(failure) if failure.status == Some(401) => Err(REJECTED),
        Err(_) => Err(UNREACHABLE),
    }
}

impl Workbench {
    fn forge_file(&self) -> Option<PathBuf> {
        let file = self.settings.integrations.file.as_deref()?;
        Some(forge_sign_in::file_beside(file))
    }

    pub(super) fn bitbucket_card(&self, from_environment: bool, cx: &Context<Self>) -> Div {
        let kept = self
            .forge_file()
            .and_then(|file| forge_sign_in::load(&file).bitbucket);
        let state = if from_environment || kept.is_some() {
            tr("Configured")
        } else {
            tr("Not configured")
        };
        let card = card("Bitbucket", "Pull requests and their checks", state, cx);
        if from_environment {
            return card.child(tr(
                "Set by ORCXIDE_BITBUCKET_* environment variables. Unset them to save one here.",
            ));
        }
        if let Some(form) = &self.settings.integrations.forms.bitbucket {
            return card.child(Self::bitbucket_form(form, cx));
        }
        let action = if let Some(kept) = kept {
            let who = kept.account.or(kept.email);
            let action = button("bitbucket-disconnect", tr("Disconnect"), false, cx)
                .debug_selector(|| "bitbucket-disconnect".to_owned())
                .on_click(cx.listener(|this, _, window, cx| {
                    this.ask_disconnect_bitbucket(window, cx);
                }));
            return card
                .children(who)
                .child(div().flex().justify_end().child(action));
        } else {
            button("bitbucket-connect", tr("Connect"), false, cx)
                .debug_selector(|| "bitbucket-connect".to_owned())
                .on_click(cx.listener(|this, _, window, cx| {
                    this.open_bitbucket_form(window, cx);
                }))
        };
        card.child(div().flex().justify_end().child(action))
    }

    fn open_bitbucket_form(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let mut field = |placeholder: &'static str, secret: bool| {
            cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder(tr(placeholder))
                    .masked(secret)
            })
        };
        let email = field("you@example.com", false);
        let token = field("Atlassian API token", true);
        let base_url = field(BITBUCKET_API, false);
        email.update(cx, |input, cx| input.focus(window, cx));
        self.settings.integrations.forms.bitbucket = Some(BitbucketForm {
            access_token: false,
            email,
            token,
            base_url,
            checking: false,
            problem: None,
        });
        cx.notify();
    }

    /// The other way to sign in. What was typed as a secret goes, so that one kind is not sent as the other.
    fn bitbucket_mode(&mut self, access_token: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(form) = &mut self.settings.integrations.forms.bitbucket else {
            return;
        };
        if form.checking || form.access_token == access_token {
            return;
        }
        let placeholder = if access_token {
            "Repository, project, or workspace access token"
        } else {
            "Atlassian API token"
        };
        form.access_token = access_token;
        form.problem = None;
        form.token = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(tr(placeholder))
                .masked(true)
        });
        cx.notify();
    }

    fn bitbucket_form(form: &BitbucketForm, cx: &Context<Self>) -> Div {
        let labelled = |label: &'static str, input: &Entity<InputState>| {
            div()
                .flex()
                .flex_col()
                .gap_1()
                .child(tr(label))
                .child(Input::new(input))
        };
        let mode = |access_token: bool, label: &'static str| -> Stateful<Div> {
            let id = if access_token {
                "bitbucket-mode-token"
            } else {
                "bitbucket-mode-basic"
            };
            button(id, tr(label), form.access_token == access_token, cx)
                .debug_selector(move || id.to_owned())
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.bitbucket_mode(access_token, window, cx);
                }))
        };
        let fields = if form.access_token {
            div()
                .flex()
                .flex_col()
                .gap_2()
                .child(labelled("Access token", &form.token))
                .child(tr("Needs read access to pull requests."))
        } else {
            let docs = button("bitbucket-create-token", tr("Create one"), false, cx)
                .on_click(|_, _, cx| cx.open_url(API_TOKEN_DOCS));
            div()
                .flex()
                .flex_col()
                .gap_2()
                .child(labelled("Atlassian email", &form.email))
                .child(labelled("API token", &form.token))
                .child(div().flex().child(docs))
        };
        let cancel = button("bitbucket-cancel", tr("Cancel"), false, cx).on_click(cx.listener(
            |this, _, _, cx| {
                this.settings.integrations.forms.bitbucket = None;
                cx.notify();
            },
        ));
        let verify = if form.checking {
            tr("Verifying…")
        } else {
            tr("Connect")
        };
        let connect = button("bitbucket-save", verify, true, cx)
            .debug_selector(|| "bitbucket-save".to_owned())
            .on_click(cx.listener(|this, _, window, cx| this.connect_bitbucket(window, cx)));
        div()
            .flex()
            .flex_col()
            .gap_2()
            .child(tr("Connect Bitbucket"))
            .child(
                div()
                    .flex()
                    .gap_2()
                    .child(mode(false, "Email & API token"))
                    .child(mode(true, "Access token")),
            )
            .child(fields)
            .child(labelled("API base URL", &form.base_url))
            .child(tr("Kept in the keyring of the desktop."))
            .children(
                form.problem
                    .clone()
                    .map(|said| div().text_color(cx.theme().danger).child(said)),
            )
            .child(
                div()
                    .flex()
                    .justify_end()
                    .gap_2()
                    .child(cancel)
                    .child(connect),
            )
    }

    fn connect_bitbucket(&mut self, window: &Window, cx: &mut Context<Self>) {
        let Some(file) = self.forge_file() else {
            return;
        };
        let Some(form) = &mut self.settings.integrations.forms.bitbucket else {
            return;
        };
        if form.checking {
            return;
        }
        let typed = |input: &Entity<InputState>| input.read(cx).value().trim().to_owned();
        let (email, token, base_url) = (
            typed(&form.email),
            typed(&form.token),
            typed(&form.base_url),
        );
        if token.is_empty() || (!form.access_token && email.is_empty()) {
            let said = if form.access_token {
                "Enter an access token."
            } else {
                "Enter both an email and an API token."
            };
            form.problem = Some(tr(said).into());
            cx.notify();
            return;
        }
        let sign_in = Bitbucket {
            access_token: form.access_token,
            email: (!form.access_token).then_some(email),
            base_url: (!base_url.is_empty()).then_some(base_url),
            account: None,
        };
        form.checking = true;
        form.problem = None;
        cx.notify();
        let tools = self.prefs.keyring.0.clone();
        let asking = cx.background_spawn(async move {
            let account = verify(&sign_in, &token).map_err(|said| tr(said).to_owned())?;
            let sign_in = Bitbucket { account, ..sign_in };
            forge_sign_in::connect(&file, &tools, &sign_in, &token)
        });
        cx.spawn_in(window, async move |this, cx| {
            let done = asking.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.read_tokens(window, cx);
                let forms = &mut this.settings.integrations.forms;
                // Given up in the meantime.
                let Some(form) = forms.bitbucket.as_mut() else {
                    return;
                };
                match done {
                    Ok(()) => forms.bitbucket = None,
                    Err(error) => {
                        form.checking = false;
                        form.problem = Some(error.into());
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn ask_disconnect_bitbucket(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let forget = Choice::new("disconnect", "Disconnect", true, |this, window, cx| {
            let Some(file) = this.forge_file() else {
                return;
            };
            let tools = this.prefs.keyring.0.clone();
            let removing =
                cx.background_spawn(async move { forge_sign_in::disconnect(&file, &tools) });
            cx.spawn_in(window, async move |this, cx| {
                let done = removing.await;
                let _ = this.update_in(cx, |this, window, cx| {
                    this.settings.integrations.said = done.err().map(SharedString::from);
                    this.read_tokens(window, cx);
                    cx.notify();
                });
            })
            .detach();
        });
        let lines = vec![Line::Text(
            tr("Its token is removed from this computer. Nothing changes at the service.")
                .to_owned(),
        )];
        let ticket = self.next_id();
        let title = trf("Disconnect {}?", &["Bitbucket"]);
        let confirmation = Confirmation::new(title, lines, vec![forget], ticket, cx);
        self.ask_confirmation(confirmation, window, cx);
    }

    pub(super) fn gitea_card(&self, token_set: bool, cx: &Context<Self>) -> Div {
        let saved = self
            .forge_file()
            .and_then(|file| forge_sign_in::load(&file).gitea_url);
        let said = self.forge_vars.in_environment("ORCXIDE_GITEA_URL");
        let state = if token_set && (saved.is_some() || said.is_some()) {
            tr("Configured")
        } else {
            tr("Not configured")
        };
        let card = card("Gitea", "Pull requests and their checks", state, cx)
            .child(trf("Set {} in the environment.", &["ORCXIDE_GITEA_TOKEN"]))
            .children(said.map(|_| {
                trf(
                    "{} is set in this environment and overrides the URL saved in Settings.",
                    &["ORCXIDE_GITEA_URL"],
                )
            }));
        if let Some(form) = &self.settings.integrations.forms.gitea {
            let save = button("gitea-save", tr("Save"), true, cx)
                .debug_selector(|| "gitea-save".to_owned())
                .on_click(cx.listener(|this, _, window, cx| this.save_gitea(window, cx)));
            let cancel = button("gitea-cancel", tr("Cancel"), false, cx).on_click(cx.listener(
                |this, _, _, cx| {
                    this.settings.integrations.forms.gitea = None;
                    cx.notify();
                },
            ));
            return card
                .child(tr("Gitea server URL"))
                .child(Input::new(&form.url))
                .children(
                    form.problem
                        .clone()
                        .map(|said| div().text_color(cx.theme().danger).child(said)),
                )
                .child(div().flex().justify_end().gap_2().child(cancel).child(save));
        }
        let edit = button("gitea-edit", tr("Gitea server URL"), false, cx)
            .debug_selector(|| "gitea-edit".to_owned())
            .on_click(cx.listener(|this, _, window, cx| this.open_gitea_form(window, cx)));
        card.children(saved)
            .child(div().flex().justify_end().child(edit))
    }

    fn open_gitea_form(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let saved = self
            .forge_file()
            .and_then(|file| forge_sign_in::load(&file).gitea_url)
            .unwrap_or_default();
        let url = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("https://git.company.com")
                .default_value(saved)
        });
        url.update(cx, |input, cx| input.focus(window, cx));
        self.settings.integrations.forms.gitea = Some(GiteaForm { url, problem: None });
        cx.notify();
    }

    fn save_gitea(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(file) = self.forge_file() else {
            return;
        };
        let Some(form) = &mut self.settings.integrations.forms.gitea else {
            return;
        };
        let typed = form.url.read(cx).value().trim().to_owned();
        let url = forge_sign_in::gitea_url(&typed);
        if !typed.is_empty() && url.is_none() {
            form.problem = Some(tr("Enter a valid http:// or https:// Gitea server URL.").into());
            cx.notify();
            return;
        }
        let saved = forge_sign_in::load(&file).gitea_url;
        let Some(before) = saved.filter(|before| Some(before) != url.as_ref()) else {
            self.keep_gitea_url(url, window, cx);
            return;
        };
        let replace = Choice::new("replace", "Replace", true, move |this, window, cx| {
            this.keep_gitea_url(url.clone(), window, cx);
        });
        let lines = vec![Line::Text(trf(
            "The saved Gitea server URL {} will be forgotten.",
            &[&before],
        ))];
        let ticket = self.next_id();
        let title = tr("Replace the Gitea server URL?").to_owned();
        let confirmation = Confirmation::new(title, lines, vec![replace], ticket, cx);
        self.ask_confirmation(confirmation, window, cx);
    }

    fn keep_gitea_url(&mut self, url: Option<String>, window: &Window, cx: &mut Context<Self>) {
        let Some(file) = self.forge_file() else {
            return;
        };
        match forge_sign_in::save_gitea_url(&file, url) {
            Ok(()) => self.settings.integrations.forms.gitea = None,
            Err(error) => {
                if let Some(form) = &mut self.settings.integrations.forms.gitea {
                    let said = trf("Failed to save Gitea server URL. {}", &[&error]);
                    form.problem = Some(said.into());
                }
            }
        }
        self.read_tokens(window, cx);
        cx.notify();
    }
}
