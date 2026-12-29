// The secrets in the settings of a project follow Orca (https://github.com/stablyai/orca), commit f1b33602821c:
//   src/renderer/src/components/settings/repository/project/ProjectSecretsSection.tsx
//   src/renderer/src/components/settings/repository/project/ProjectSecretRow.tsx
//   src/renderer/src/components/settings/repository/project/ProjectSecretBindingDialog.tsx
//   src/renderer/src/components/settings/repository/project/ProjectSecretBindingFields.tsx
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! The secrets of a project: added, changed, checked and removed. Each change is saved as it is made.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::*;
use orcxide_core::{
    Project, ProjectSecret, RepositoryConfig, SecretSource, SecretTools, check_secrets,
    env_name_is_valid, secret_name_is_allowed,
};

use super::Workbench;
use super::dialog::button;
use crate::backend::Change;
use crate::i18n::{tr, trf};

/// The programs that hold the values.
pub(super) struct Keyring(pub(super) SecretTools);

impl Default for Keyring {
    fn default() -> Self {
        let mut tools = SecretTools::default();
        // Tests must not touch the keyring of whoever runs them.
        if cfg!(test) {
            tools.secret_tool = "/nonexistent/secret-tool".into();
        }
        Self(tools)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Value,
    Aws,
    OnePassword,
}

const KINDS: [(Kind, &str, &str); 3] = [
    (Kind::Value, "secret-value", "Value"),
    (Kind::Aws, "secret-aws", "AWS Secrets Manager"),
    (Kind::OnePassword, "secret-op", "1Password"),
];

/// The fields of the secret that is added or changed.
struct Editing {
    /// The name of the one that is changed; none is a new one.
    of: Option<String>,
    kind: Kind,
    shown: bool,
    name: Entity<InputState>,
    value: Entity<InputState>,
    /// The name or ARN of AWS, or the reference of 1Password.
    reference: Entity<InputState>,
    json_key: Entity<InputState>,
    region: Entity<InputState>,
    profile: Entity<InputState>,
    account: Entity<InputState>,
}

impl Editing {
    fn new(of: Option<&ProjectSecret>, window: &mut Window, cx: &mut App) -> Self {
        let mut line = |text: &str, placeholder: &'static str, masked: bool| {
            cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder(placeholder)
                    .masked(masked)
                    .default_value(text.to_owned())
            })
        };
        let source = of.and_then(|secret| secret.source.clone());
        let (mut reference, mut json_key, mut region, mut profile, mut account) =
            Default::default();
        let kind = match source {
            Some(SecretSource::AwsSecretsManager {
                secret_id,
                json_key: key,
                region: of_region,
                profile: of_profile,
            }) => {
                (reference, json_key, region, profile) = (secret_id, key, of_region, of_profile);
                Kind::Aws
            }
            Some(SecretSource::OnePassword {
                reference: at,
                account: of_account,
            }) => {
                (reference, account) = (at, of_account);
                Kind::OnePassword
            }
            Some(SecretSource::Value) | None => Kind::Value,
        };
        let name = of.map(|secret| secret.name.clone());
        Self {
            kind,
            shown: false,
            name: line("", "DATABASE_URL", false),
            // A kept value is never put back in the field.
            value: line("", "Paste secret value", true),
            reference: line(&reference, "op://vault/item/field", false),
            json_key: line(&json_key, "", false),
            region: line(&region, "us-east-1", false),
            profile: line(&profile, "", false),
            account: line(&account, "", false),
            of: name,
        }
    }
}

/// What the settings of a project show of its secrets.
#[derive(Default)]
pub(super) struct Secrets {
    editing: Option<Editing>,
    /// What "Check" found, by name.
    checked: BTreeMap<String, Result<(), String>>,
    checking: bool,
    problem: Option<SharedString>,
    /// What the `orca.yaml` of the project declares.
    declared: Vec<String>,
}

impl Secrets {
    pub(super) fn declaring(declared: Vec<String>) -> Self {
        Self {
            declared,
            ..Self::default()
        }
    }
}

/// The secrets of a project with what its `orca.yaml` declares: a declared one that is not set up stands with no
/// value.
fn listed(declared: &[String], kept: &[ProjectSecret]) -> Vec<ProjectSecret> {
    let mut all = kept.to_vec();
    for one in declared {
        if !all.iter().any(|secret| &secret.name == one) {
            all.push(ProjectSecret {
                name: one.clone(),
                source: None,
            });
        }
    }
    all
}

/// The required secrets of the project in front that can not be had, as the Source Control panel says them.
#[derive(Debug, Default)]
pub(super) struct Missing {
    /// The project and the secrets that were looked at.
    of: Option<(PathBuf, Vec<ProjectSecret>)>,
    /// Without a value.
    unbound: Vec<String>,
    /// With one that could not be had.
    failed: Vec<String>,
}

/// What the fields say: the secret, and the value to keep in the keyring. Or what is wrong with them.
fn typed(
    editing: &Editing,
    secrets: &[ProjectSecret],
    cx: &App,
) -> Result<(ProjectSecret, Option<String>), String> {
    let text = |input: &Entity<InputState>| input.read(cx).value().trim().to_owned();
    let name = editing.of.clone().unwrap_or_else(|| text(&editing.name));
    let name = name.to_uppercase();
    let required = || tr("This field is required.").to_owned();
    if editing.of.is_none() {
        if name.is_empty() {
            return Err(required());
        }
        if !env_name_is_valid(&name) {
            return Err(tr("Use A–Z, 0–9, and _").to_owned());
        }
        if !secret_name_is_allowed(&name) {
            return Err(trf("{} is a reserved name", &[&name]));
        }
        if secrets.iter().any(|secret| secret.name == name) {
            return Err(trf("{} already exists", &[&name]));
        }
    }
    let mut value = None;
    let source = match editing.kind {
        Kind::Value => {
            let typed = editing.value.read(cx).value().to_string();
            if !typed.is_empty() && typed.trim().is_empty() {
                return Err(tr("Secret value cannot be only spaces.").to_owned());
            }
            if typed.is_empty() {
                // A new one may get its value later.
                if editing.of.is_some() {
                    return Err(required());
                }
                None
            } else {
                value = Some(typed);
                Some(SecretSource::Value)
            }
        }
        Kind::Aws => Some(SecretSource::AwsSecretsManager {
            secret_id: text(&editing.reference),
            json_key: text(&editing.json_key),
            region: text(&editing.region),
            profile: text(&editing.profile),
        }),
        Kind::OnePassword => Some(SecretSource::OnePassword {
            reference: text(&editing.reference),
            account: text(&editing.account),
        }),
    };
    if source.as_ref().is_some_and(|s| !s.is_well_formed()) {
        return Err(if editing.kind == Kind::Aws {
            tr("Check the secret name, the region and the profile.").to_owned()
        } else {
            tr("Use op://<vault>/<item>/<field>").to_owned()
        });
    }
    Ok((ProjectSecret { name, source }, value))
}

/// Where the value of a secret is, in words.
fn said(secret: &ProjectSecret) -> String {
    match &secret.source {
        None => tr("Not set").to_owned(),
        Some(SecretSource::Value) => tr("Saved on this device").to_owned(),
        Some(SecretSource::AwsSecretsManager {
            secret_id,
            json_key,
            ..
        }) if json_key.is_empty() => format!("AWS · {secret_id}"),
        Some(SecretSource::AwsSecretsManager {
            secret_id,
            json_key,
            ..
        }) => format!("AWS · {secret_id}#{json_key}"),
        Some(SecretSource::OnePassword { reference, .. }) => format!("1Password · {reference}"),
    }
}

fn link(id: &'static str, at: usize, label: &'static str) -> Stateful<Div> {
    div()
        .id((id, at))
        .debug_selector(move || format!("{id}-{at}"))
        .px_1()
        .cursor_pointer()
        .child(tr(label))
}

impl Workbench {
    fn secrets_form(&mut self, repository: &Path) -> Option<&mut Secrets> {
        let form = self.project_form.as_mut();
        let form = form.filter(|form| form.repository == repository)?;
        Some(&mut form.secrets)
    }

    fn secrets_of(&self, repository: &Path) -> Vec<ProjectSecret> {
        let mut projects = self.sidebar.projects.iter();
        let project = projects.find(|p| p.repository.path == repository);
        project.map_or_else(Vec::new, |p| p.repository.settings.secrets.clone())
    }

    /// Save the secrets of a project, with the rest of its settings as they are saved.
    fn store_secrets(
        &mut self,
        repository: &Path,
        secrets: Vec<ProjectSecret>,
        window: &Window,
        cx: &mut Context<Self>,
    ) {
        let mut projects = self.sidebar.projects.iter();
        let Some(project) = projects.find(|p| p.repository.path == repository) else {
            return;
        };
        let mut settings = project.repository.settings.clone();
        settings.secrets = secrets;
        let change = Change::Configure {
            repository: repository.to_owned(),
            name: project.repository.name.clone(),
            settings: Box::new(settings),
        };
        self.change(change, window, cx, |this, _, _, cx| {
            this.check_missing_secrets(cx);
        });
    }

    /// Look whether the required secrets of the project in front can be had, when they or the project are others
    /// than at the last look.
    pub(super) fn check_missing_secrets(&mut self, cx: &mut Context<Self>) {
        let front = self.sidebar.repository_of(self.workspace().path.as_ref());
        let project = front.and_then(|repository| {
            let mut projects = self.sidebar.projects.iter();
            projects.find(|p| p.repository.path == repository)
        });
        let of = project.and_then(|project| {
            let secrets = &project.repository.settings.secrets;
            (!secrets.is_empty()).then(|| (project.repository.path.clone(), secrets.clone()))
        });
        if of == self.sidebar.missing_secrets.of {
            return;
        }
        self.sidebar.missing_secrets = Missing {
            of: of.clone(),
            ..Missing::default()
        };
        cx.notify();
        let Some((repository, secrets)) = of.clone() else {
            return;
        };
        let tools = self.prefs.keyring.0.clone();
        let looked = cx.background_spawn(async move {
            // As Orca, which looks at what was added here, not at what only the file declares.
            let declared = RepositoryConfig::load(&repository).map_or_default(|c| c.secrets);
            let required = secrets
                .into_iter()
                .filter(|secret| !declared.contains(&secret.name));
            let (bound, unbound): (Vec<_>, Vec<_>) = required.partition(|s| s.source.is_some());
            let failed: Vec<String> = check_secrets(&tools, &repository, &bound)
                .into_iter()
                .filter_map(|(name, result)| result.is_err().then_some(name))
                .collect();
            let unbound: Vec<String> = unbound.into_iter().map(|s| s.name).collect();
            (unbound, failed)
        });
        cx.spawn(async move |this, cx| {
            let (unbound, failed) = looked.await;
            let _ = this.update(cx, |this, cx| {
                if this.sidebar.missing_secrets.of == of {
                    this.sidebar.missing_secrets.unbound = unbound;
                    this.sidebar.missing_secrets.failed = failed;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    /// What the Source Control panel says of them, with the way to the settings.
    pub(super) fn missing_secrets_banner(&self, cx: &Context<Self>) -> Option<Div> {
        let missing = &self.sidebar.missing_secrets;
        let (repository, _) = missing.of.as_ref()?;
        // What was looked at for another project is not said here.
        let front = self.sidebar.repository_of(self.workspace().path.as_ref());
        if front.as_ref() != Some(repository) {
            return None;
        }
        let (unbound, failed) = (&missing.unbound, &missing.failed);
        let names: Vec<&str> = unbound.iter().chain(failed).map(String::as_str).collect();
        if names.is_empty() {
            return None;
        }
        let title = if failed.is_empty() {
            trf(
                "{} required secret(s) unbound",
                &[&unbound.len().to_string()],
            )
        } else if unbound.is_empty() {
            trf(
                "{} required secret(s) failed to resolve",
                &[&failed.len().to_string()],
            )
        } else {
            trf(
                "{} required secret(s) need attention",
                &[&names.len().to_string()],
            )
        };
        let repository = repository.clone();
        let configure = button("secrets-configure", tr("Configure"), false, cx)
            .debug_selector(|| "secrets-configure".to_owned())
            .on_click(cx.listener(move |this, _, window, cx| {
                this.open_project_settings(repository.clone(), window, cx);
            }));
        Some(
            div()
                .debug_selector(|| "secrets-missing".to_owned())
                .flex()
                .items_start()
                .justify_between()
                .gap_2()
                .px_2()
                .py_2()
                .rounded_md()
                .border_1()
                .border_color(cx.theme().warning.opacity(0.35))
                .bg(cx.theme().warning.opacity(0.1))
                .child(
                    div()
                        .min_w_0()
                        .child(div().text_xs().font_weight(FontWeight::MEDIUM).child(title))
                        .child(
                            div()
                                .truncate()
                                .text_xs()
                                .text_color(cx.theme().muted_foreground)
                                .child(names.join(", ")),
                        ),
                )
                .child(configure),
        )
    }

    /// Ask the keyring for something off the window, and go on when it worked.
    fn with_keyring(
        &self,
        repository: PathBuf,
        ask: impl FnOnce(SecretTools, &Path) -> Result<(), String> + Send + 'static,
        then: impl FnOnce(&mut Self, &Path, &mut Window, &mut Context<Self>) + 'static,
        window: &Window,
        cx: &Context<Self>,
    ) {
        let tools = self.prefs.keyring.0.clone();
        let at = repository.clone();
        let asked = cx.background_spawn(async move { ask(tools, &at) });
        cx.spawn_in(window, async move |this, cx| {
            let answer = asked.await;
            let _ = this.update_in(cx, |this, window, cx| {
                match answer {
                    Ok(()) => then(this, &repository, window, cx),
                    Err(problem) => {
                        if let Some(secrets) = this.secrets_form(&repository) {
                            secrets.problem = Some(problem.into());
                        }
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn save_secret(&mut self, repository: &Path, window: &Window, cx: &mut Context<Self>) {
        let all = self.secrets_of(repository);
        let Some(secrets) = self.secrets_form(repository) else {
            return;
        };
        let Some(editing) = &secrets.editing else {
            return;
        };
        let (secret, value) = match typed(editing, &all, cx) {
            Ok(typed) => typed,
            Err(problem) => {
                secrets.problem = Some(problem.into());
                cx.notify();
                return;
            }
        };
        secrets.problem = None;
        secrets.checked.remove(&secret.name);
        let mut next = all;
        let was = next.iter().position(|s| s.name == secret.name);
        let kept_before =
            was.is_some_and(|at| next[at].source == Some(SecretSource::Value)) && value.is_none();
        match was {
            Some(at) => next[at] = secret.clone(),
            None => next.push(secret.clone()),
        }
        let name = secret.name;
        self.with_keyring(
            repository.to_owned(),
            move |tools, repository| match value {
                Some(value) => tools.store(repository, &name, &value),
                // It comes from somewhere else now.
                None if kept_before => tools.clear(repository, &name),
                None => Ok(()),
            },
            move |this, repository, window, cx| {
                if let Some(secrets) = this.secrets_form(repository) {
                    // With it goes the field that held the value.
                    secrets.editing = None;
                }
                this.store_secrets(repository, next, window, cx);
            },
            window,
            cx,
        );
        cx.notify();
    }

    /// Forget the value of a secret, and the secret with it when `remove` says so.
    fn drop_secret(
        &mut self,
        repository: &Path,
        name: &str,
        remove: bool,
        window: &Window,
        cx: &Context<Self>,
    ) {
        let mut next = self.secrets_of(repository);
        let Some(at) = next.iter().position(|s| s.name == name) else {
            return;
        };
        let kept = next[at].source == Some(SecretSource::Value);
        if remove {
            next.remove(at);
        } else {
            next[at].source = None;
        }
        if let Some(secrets) = self.secrets_form(repository) {
            secrets.checked.remove(name);
            secrets.problem = None;
        }
        let name = name.to_owned();
        self.with_keyring(
            repository.to_owned(),
            move |tools, repository| {
                if kept {
                    tools.clear(repository, &name)
                } else {
                    Ok(())
                }
            },
            move |this, repository, window, cx| {
                this.store_secrets(repository, next, window, cx);
            },
            window,
            cx,
        );
    }

    fn check_project_secrets(&mut self, repository: &Path, cx: &mut Context<Self>) {
        let kept = self.secrets_of(repository);
        let tools = self.prefs.keyring.0.clone();
        let Some(secrets) = self.secrets_form(repository) else {
            return;
        };
        let all = listed(&secrets.declared, &kept);
        secrets.checking = true;
        // What the Source Control panel said is looked at anew too.
        self.sidebar.missing_secrets.of = None;
        cx.notify();
        let repository = repository.to_owned();
        let at = repository.clone();
        let checking = cx.background_spawn(async move { check_secrets(&tools, &at, &all) });
        cx.spawn(async move |this, cx| {
            let checked = checking.await;
            let _ = this.update(cx, |this, cx| {
                if let Some(secrets) = this.secrets_form(&repository) {
                    secrets.checking = false;
                    secrets.checked = checked.into_iter().collect();
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn edit_secret(
        &mut self,
        repository: &Path,
        of: Option<&ProjectSecret>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let editing = Editing::new(of, window, cx);
        if let Some(secrets) = self.secrets_form(repository) {
            secrets.editing = Some(editing);
            secrets.problem = None;
            cx.notify();
        }
    }

    fn secret_row(
        at: usize,
        repository: &Path,
        secret: &ProjectSecret,
        (checked, declared): (Option<&Result<(), String>>, bool),
        cx: &Context<Self>,
    ) -> Div {
        let muted = cx.theme().muted_foreground;
        let (edited, shown) = (repository.to_owned(), secret.clone());
        let (cleared, name) = (repository.to_owned(), secret.name.clone());
        let (removed, gone) = (repository.to_owned(), secret.name.clone());
        let edit = if secret.source.is_some() {
            "Edit"
        } else {
            "Set value"
        };
        let state = checked.map(|result| match result {
            Ok(()) => div().child(tr("Ready")),
            Err(_) => div().text_color(cx.theme().danger).child(tr("Failed")),
        });
        let clear = secret.source.is_some().then(|| {
            link("secret-clear", at, "Clear value").on_click(cx.listener(
                move |this, _, window, cx| {
                    this.drop_secret(&cleared, &name, false, window, cx);
                },
            ))
        });
        let row = div()
            .flex()
            .items_center()
            .gap_2()
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(secret.name.clone())
                    .child(div().truncate().text_color(muted).child(said(secret))),
            )
            .children(state)
            .child(link("secret-edit", at, edit).on_click(cx.listener(
                move |this, _, window, cx| {
                    this.edit_secret(&edited, Some(&shown), window, cx);
                },
            )))
            .children(clear)
            // One that the file declares can not be taken out here.
            .child(if declared {
                div()
                    .text_xs()
                    .text_color(muted)
                    .child(tr("Declared in orca.yaml"))
                    .into_any_element()
            } else {
                link("secret-remove", at, "Remove secret")
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.drop_secret(&removed, &gone, true, window, cx);
                    }))
                    .into_any_element()
            });
        let problem = checked.and_then(|result| result.as_ref().err());
        div()
            .child(row)
            .children(problem.map(|said| div().text_color(cx.theme().danger).child(said.clone())))
    }

    fn secret_fields(editing: &Editing, repository: &Path, cx: &Context<Self>) -> Div {
        let muted = cx.theme().muted_foreground;
        let kinds = KINDS.map(|(kind, id, label)| {
            let repository = repository.to_owned();
            button(id, tr(label), kind == editing.kind, cx)
                .debug_selector(move || id.to_owned())
                .on_click(cx.listener(move |this, _, _, cx| {
                    let secrets = this.secrets_form(&repository);
                    if let Some(editing) = secrets.and_then(|s| s.editing.as_mut()) {
                        editing.kind = kind;
                        cx.notify();
                    }
                }))
        });
        let field = |label: &'static str, input: &Entity<InputState>| {
            div().child(tr(label)).child(Input::new(input))
        };
        let fields = match editing.kind {
            Kind::Value => {
                let repository = repository.to_owned();
                let label = if editing.of.is_none() {
                    "Value (optional)"
                } else {
                    "Value"
                };
                let show = if editing.shown {
                    "Hide value"
                } else {
                    "Show value"
                };
                let toggle = link("secret-show", 0, show).on_click(cx.listener(
                    move |this, _, window, cx| {
                        let secrets = this.secrets_form(&repository);
                        if let Some(editing) = secrets.and_then(|s| s.editing.as_mut()) {
                            editing.shown = !editing.shown;
                            let masked = !editing.shown;
                            editing.value.update(cx, |input, cx| {
                                input.set_masked(masked, window, cx);
                            });
                            cx.notify();
                        }
                    },
                ));
                vec![
                    div().child(tr(label)).child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(div().flex_1().child(Input::new(&editing.value)))
                            .child(toggle),
                    ),
                    div()
                        .text_color(muted)
                        .child(tr("Values are kept in the keyring of the desktop.")),
                ]
            }
            Kind::Aws => vec![
                field("Secret name or ARN", &editing.reference),
                field("JSON key (optional)", &editing.json_key),
                field("AWS region (optional)", &editing.region),
                field("AWS profile (optional)", &editing.profile),
            ],
            Kind::OnePassword => vec![
                field("Secret reference", &editing.reference),
                field("1Password account (optional)", &editing.account),
            ],
        };
        div()
            .flex()
            .flex_col()
            .gap_1()
            .child(div().child(tr("Source")))
            .child(div().flex().gap_2().children(kinds))
            .children(fields)
    }

    fn secret_editor(editing: &Editing, repository: &Path, cx: &Context<Self>) -> Div {
        let title = editing.of.as_ref().map_or_else(
            || tr("Add secret").to_owned(),
            |name| trf("Edit {}", &[name]),
        );
        let name = editing
            .of
            .is_none()
            .then(|| div().child(tr("Name")).child(Input::new(&editing.name)));
        let (cancelled, saved) = (repository.to_owned(), repository.to_owned());
        let save = if editing.of.is_none() {
            "Add secret"
        } else {
            "Save"
        };
        div()
            .flex()
            .flex_col()
            .gap_2()
            .p_2()
            .rounded_md()
            .border_1()
            .border_color(cx.theme().border)
            .child(div().font_weight(FontWeight::MEDIUM).child(title))
            .children(name)
            .child(Self::secret_fields(editing, repository, cx))
            .child(
                div()
                    .flex()
                    .justify_end()
                    .gap_2()
                    .child(
                        button("secret-cancel", tr("Cancel"), false, cx).on_click(cx.listener(
                            move |this, _, _, cx| {
                                if let Some(secrets) = this.secrets_form(&cancelled) {
                                    secrets.editing = None;
                                    secrets.problem = None;
                                    cx.notify();
                                }
                            },
                        )),
                    )
                    .child(
                        button("secret-save", tr(save), true, cx)
                            .debug_selector(|| "secret-save".to_owned())
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.save_secret(&saved, window, cx);
                            })),
                    ),
            )
    }

    pub(super) fn secrets_section(secrets: &Secrets, project: &Project, cx: &Context<Self>) -> Div {
        let muted = cx.theme().muted_foreground;
        let repository = &project.repository.path;
        let all = listed(&secrets.declared, &project.repository.settings.secrets);
        let rows = all.iter().enumerate().map(|(at, secret)| {
            let checked = secrets.checked.get(&secret.name);
            let declared = secrets.declared.contains(&secret.name);
            Self::secret_row(at, repository, secret, (checked, declared), cx)
        });
        let ready = (!secrets.checked.is_empty()).then(|| {
            let ready = secrets.checked.values().filter(|r| r.is_ok()).count();
            trf(
                "{} of {} ready",
                &[&ready.to_string(), &all.len().to_string()],
            )
        });
        let check = (!all.is_empty()).then(|| {
            let repository = repository.clone();
            let label = if secrets.checking {
                "Checking…"
            } else {
                "Check"
            };
            button("secret-check", tr(label), false, cx)
                .debug_selector(|| "secret-check".to_owned())
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.check_project_secrets(&repository, cx);
                }))
        });
        let added = repository.clone();
        let add = button("secret-add", tr("Add secret"), false, cx)
            .debug_selector(|| "secret-add".to_owned())
            .on_click(cx.listener(move |this, _, window, cx| {
                this.edit_secret(&added, None, window, cx);
            }));
        let editor = secrets
            .editing
            .as_ref()
            .map(|editing| Self::secret_editor(editing, repository, cx));
        div()
            .flex()
            .flex_col()
            .gap_2()
            .child(
                div()
                    .child(div().font_weight(FontWeight::MEDIUM).child(tr("Secrets")))
                    .child(
                        div()
                            .text_color(muted)
                            .child(tr("Resolved on each host when a terminal or agent starts.")),
                    ),
            )
            .children(
                all.is_empty()
                    .then(|| div().text_color(muted).child(tr("No secrets yet"))),
            )
            .children(ready)
            .children(rows)
            .children(editor)
            .children(
                secrets
                    .problem
                    .clone()
                    .map(|said| div().text_color(cx.theme().danger).child(said)),
            )
            .child(
                div()
                    .flex()
                    .gap_2()
                    .children(secrets.editing.is_none().then_some(add))
                    .children(check),
            )
    }

    #[cfg(test)]
    pub(super) fn fill_secret(
        &mut self,
        repository: &Path,
        name: &str,
        value: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let secrets = self.secrets_form(repository);
        if let Some(editing) = secrets.and_then(|s| s.editing.as_ref()) {
            let (name, value) = (name.to_owned(), value.to_owned());
            editing
                .name
                .update(cx, |input, cx| input.set_value(name, window, cx));
            editing
                .value
                .update(cx, |input, cx| input.set_value(value, window, cx));
        }
    }
}
