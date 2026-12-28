//! Cloning a repository on an SSH host, to add it as a project.
//!
//! Ported from Orca: `src/renderer/src/components/new-workspace/project-location/SetProjectLocationForms.tsx`,
//! `SetProjectLocationDialog.tsx` and `src/renderer/src/components/sidebar/project-admission/clone-folder/`,
//! at commit ac959917b. Copyright (c) 2026 Lovecast Inc. See `licenses/orca-MIT.txt`.

use std::path::Path;

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::*;
use orcxide_core::folder_of_url;

use super::{HostForm, browse::Browse, dim};
use crate::i18n::{tr, trf};
use crate::remotes::{Remote, quoted};
use crate::workbench::Workbench;
use crate::workbench::dialog::button;

/// What a clone takes besides the folder to clone into.
pub(in crate::workbench) struct Fields {
    pub(super) url: Entity<InputState>,
    /// The name of the new folder, asked once the one of the URL turned out to be taken, and that taken name.
    pub(super) folder: Option<(Entity<InputState>, String)>,
    _events: Subscription,
}

/// Clone `url` to `target` on the host, or say which number makes the folder free.
fn command(url: &str, parent: &str, target: &str) -> String {
    let (url, parent, target) = (quoted(url), quoted(parent), quoted(target));
    format!(
        "if [ -e {target} ] && {{ [ ! -d {target} ] || [ -n \"$(ls -A -- {target})\" ]; }}; then \
         n=2; while [ -e {target}-$n ]; do n=$((n+1)); done; printf 'taken %s' $n; \
         else mkdir -p -- {parent} && GIT_TERMINAL_PROMPT=0 git clone --quiet -- {url} {target} >/dev/null \
         && printf cloned; fi"
    )
}

fn is_url(url: &str) -> bool {
    !url.is_empty() && !url.starts_with('-') && !url.chars().any(char::is_control)
}

fn is_folder_name(name: &str) -> bool {
    !matches!(name, "" | "." | "..") && !name.contains('/') && !name.chars().any(char::is_control)
}

impl Workbench {
    /// Turn the dialog of a project on a host into the one that clones, or back.
    pub(super) fn set_host_clone(
        &mut self,
        cloning: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let fields = cloning.then(|| {
            let url = cx.new(|cx| InputState::new(window, cx).placeholder(tr("Repository URL")));
            let events = cx.subscribe_in(&url, window, |this, _, event, window, cx| {
                if matches!(event, InputEvent::PressEnter { .. }) {
                    this.clone_on_host(window, cx);
                }
            });
            url.update(cx, |url, cx| url.focus(window, cx));
            Fields {
                url,
                folder: None,
                _events: events,
            }
        });
        let Some(HostForm::Project {
            clone,
            path,
            browse,
            error,
            waiting: None,
            ..
        }) = &mut self.hosts.form
        else {
            return;
        };
        *clone = fields;
        *browse = None;
        *error = None;
        let placeholder = if cloning {
            tr("/destination/on/host")
        } else {
            tr("/home/user/project")
        };
        path.update(cx, |path, cx| path.set_placeholder(placeholder, window, cx));
        cx.notify();
    }

    /// Clone on the host and list what was cloned, also when the dialog is closed meanwhile, as in Orca.
    pub(super) fn clone_on_host(&mut self, window: &Window, cx: &mut Context<Self>) {
        let ticket = self.next_id();
        let Some(HostForm::Project {
            host,
            path,
            clone: Some(fields),
            waiting: waiting @ None,
            error,
            ..
        }) = &mut self.hosts.form
        else {
            return;
        };
        let host = host.clone();
        let url = fields.url.read(cx).value().trim().to_owned();
        let parent = path.read(cx).value().trim().to_owned();
        let name = match &fields.folder {
            Some((folder, _)) => Ok(folder.read(cx).value().trim().to_owned()),
            None => folder_of_url(&url).map_err(|why| why.to_string()),
        };
        let asked = Remote {
            host: host.clone(),
            repository: parent.clone().into(),
            forward: Vec::new(),
        };
        let name = name.and_then(|name| {
            if !is_url(&url) {
                Err(tr("Repository URL").to_owned())
            } else if !is_folder_name(&name) {
                Err(tr("Folder name").to_owned())
            } else {
                asked.check().map(|()| name)
            }
        });
        let name = match name {
            Ok(name) => name,
            Err(why) => {
                *error = Some(why);
                cx.notify();
                return;
            }
        };
        *error = None;
        *waiting = Some(ticket);
        cx.notify();
        let Some(ssh) = self.ssh() else {
            self.project_failed(tr("ssh is not installed").to_owned(), cx);
            return;
        };
        let reach = self.reach(&host);
        let target = Path::new(&parent).join(&name);
        let command = command(&url, &parent, &target.to_string_lossy());
        let cloning = cx.background_spawn(async move { reach.run(&ssh, &command) });
        cx.spawn_in(window, async move |this, cx| {
            let done = cloning.await;
            let _ = this.update_in(cx, |this, window, cx| {
                let still = matches!(
                    &this.hosts.form,
                    Some(HostForm::Project { waiting, .. }) if *waiting == Some(ticket)
                );
                let listed = done.and_then(|said| {
                    let said = String::from_utf8_lossy(&said).into_owned();
                    if let Some(number) = said.strip_prefix("taken ") {
                        if still {
                            this.ask_clone_folder(&name, number, window, cx);
                        }
                        return Ok(false);
                    }
                    this.list_remote(&host, target.clone(), window, cx)
                        .map(|()| true)
                });
                match listed {
                    Ok(true) if still => this.close_host_form(window, cx),
                    Ok(_) => {}
                    Err(why) if still => this.project_failed(why, cx),
                    Err(why) => this.sidebar.report(why),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// The folder `taken` is in the way: ask for another name, suggesting one that is free.
    fn ask_clone_folder(
        &mut self,
        taken: &str,
        number: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let suggested = format!("{taken}-{number}");
        let folder = cx.new(|cx| InputState::new(window, cx).default_value(suggested));
        let Some(HostForm::Project {
            clone: Some(fields),
            waiting,
            ..
        }) = &mut self.hosts.form
        else {
            return;
        };
        *waiting = None;
        fields.folder = Some((folder, taken.to_owned()));
        cx.notify();
    }

    /// The button between the two ways to name a project on a host.
    pub(super) fn clone_switch(cloning: bool, cx: &Context<Self>) -> Stateful<Div> {
        let (label, id) = if cloning {
            (tr("Clone from URL"), "host-clone")
        } else {
            (tr("Existing folder"), "host-existing")
        };
        button(id, label, false, cx)
            .debug_selector(move || id.to_owned())
            .on_click(cx.listener(move |this, _, window, cx| {
                this.set_host_clone(cloning, window, cx);
            }))
    }

    pub(super) fn host_clone_form(
        (host, path, browse): (&str, &Entity<InputState>, Option<&Browse>),
        fields: &Fields,
        cloning: bool,
        error: Option<&String>,
        cx: &Context<Self>,
    ) -> AnyElement {
        let label = if cloning {
            tr("Cloning...")
        } else {
            tr("Clone")
        };
        let confirm = button("confirm", label, true, cx)
            .debug_selector(|| "host-clone-save".to_owned())
            .on_click(cx.listener(|this, _, window, cx| this.clone_on_host(window, cx)));
        let open = button("browse", tr("Browse host filesystem"), false, cx)
            .debug_selector(|| "host-browse".to_owned())
            .on_click(cx.listener({
                let path = path.clone();
                move |this, _, window, cx| {
                    let typed = path.read(cx).value().trim().to_owned();
                    this.browse_host(&typed, window, cx);
                }
            }));
        let mut content = vec![
            div().font_weight(FontWeight::MEDIUM).child(host.to_owned()),
            dim(tr("Repository URL"), cx),
            div().child(Input::new(&fields.url)),
            dim(tr("Parent folder"), cx),
            div().child(Input::new(path)),
            div()
                .flex()
                .gap_2()
                .child(open)
                .child(Self::clone_switch(false, cx)),
        ];
        content.extend(browse.map(|browse| Self::browse_view(browse, cx)));
        if let Some((folder, taken)) = &fields.folder {
            content.push(dim(tr("Folder name"), cx));
            content.push(div().child(Input::new(folder)));
            content.push(
                div()
                    .text_xs()
                    .text_color(cx.theme().muted_foreground)
                    .child(trf(
                        "{} already exists in this folder, so this clone needs its own folder.",
                        &[&format!("\"{taken}\"")],
                    )),
            );
        }
        Self::host_dialog(content, error, confirm, cx)
    }
}
