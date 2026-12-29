//! The pull request that is written in the panel.

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::component::input::{Input, Textarea};
use gpui_kit::*;

use crate::github::hosted::Provider;
use crate::github::images::Repository;
use crate::i18n::{tr, trf};
use crate::workbench::Workbench;
use crate::workbench::dialog::button;
use crate::workbench::write::{Form, create_label};

impl Workbench {
    pub(super) fn checks_form(&self, form: &Form, cx: &Context<Self>) -> Div {
        let Some(pull) = &form.pull else {
            return div();
        };
        let unpushed = match pull.unpushed {
            None => Some(tr("The branch is pushed first. It is not forced.").to_owned()),
            Some(0) => None,
            Some(count) => Some(trf("Commits not yet pushed: {}", &[&count.to_string()])),
        };
        let draft = if pull.draft {
            tr("Draft: on")
        } else {
            tr("Draft: off")
        };
        let toggle = button("checks-draft", draft, pull.draft, cx)
            .debug_selector(|| "checks-draft".to_owned())
            .on_click(cx.listener(|this, _, _, cx| {
                let form = this.checks.form.as_mut();
                if let Some(pull) = form.and_then(|form| form.pull.as_mut()) {
                    pull.draft = !pull.draft;
                    cx.notify();
                }
            }));
        // Orca asks Bitbucket for no drafts.
        let toggle = (pull.provider != Provider::Bitbucket).then_some(toggle);
        let heading = if pull.provider == Provider::GitLab {
            tr("New merge request")
        } else {
            tr("New pull request")
        };
        let cancel = button("checks-cancel", tr("Cancel"), false, cx).on_click(cx.listener(
            |this, _, _, cx| {
                this.checks.form = None;
                this.review.said = None;
                cx.notify();
            },
        ));
        let create = button("checks-create", create_label(form), true, cx)
            .debug_selector(|| "checks-create".to_owned())
            .on_click(cx.listener(|this, _, window, cx| {
                if let Some(form) = this.checks.form.clone() {
                    this.ask_create_of(form, window, cx);
                }
            }));
        div()
            .flex()
            .flex_col()
            .gap_2()
            .child(div().font_weight(FontWeight::SEMIBOLD).child(heading))
            .child(trf("From {} into:", &[&pull.head]))
            .children(self.review.lines.get(&form.base_field()).map(Input::new))
            .children(self.stack_choice(form, cx))
            .children(unpushed.map(|said| div().text_color(cx.theme().danger).child(said)))
            .child(tr("Title"))
            .children(self.review.lines.get(&form.title_field()).map(Input::new))
            .child(tr("Description"))
            .children(self.review.texts.get(&form.body_field()).map(|input| {
                if pull.provider == Provider::GitHub {
                    Self::github_field(input, Repository::named(&form.repository), cx)
                } else {
                    div().child(Textarea::new(input))
                }
            }))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .justify_end()
                    .gap_2()
                    .children(toggle)
                    .child(cancel)
                    .child(create),
            )
    }
}
