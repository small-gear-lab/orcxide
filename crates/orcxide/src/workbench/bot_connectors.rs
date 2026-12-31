// The Connectors of a bot's settings follow Orca (https://github.com/stablyai/orca), commit ff0a65441:
//   src/renderer/src/components/bots/connectors/BotConnectorsPanel.tsx
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! What a bot may use of the accounts of this computer: Google, on or off, and with which accounts.

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::*;

use super::Workbench;
use super::bot_settings::{group, row};
use super::confirm::{Choice, Confirmation, Line};
use super::settings::switch;
use crate::google::store::Access;
use crate::i18n::{tr, trf};

/// Google for one bot, as the files say.
#[derive(Debug, Clone, Default)]
pub(super) struct GoogleOfBot {
    /// The accounts that are signed in here.
    accounts: Vec<String>,
    access: Option<Access>,
}

/// The accounts that the bot has after `email` is picked or taken off; with none left, Google stays on with none.
fn toggled(all: &[String], chosen: Option<&Vec<String>>, email: &str) -> Vec<String> {
    let mut list = chosen.map_or_else(|| all.to_vec(), Clone::clone);
    if let Some(at) = list.iter().position(|one| one.eq_ignore_ascii_case(email)) {
        list.remove(at);
    } else {
        list.push(email.to_owned());
    }
    list
}

impl Workbench {
    /// Read what Google is for the bot whose settings are shown.
    pub(super) fn read_bot_google(&mut self) {
        let Some(folder) = self.bot_here().map(|bot| bot.folder.clone()) else {
            return;
        };
        let read = self.settings.google.host().and_then(|host| {
            let accounts = host.store.accounts()?;
            Ok(GoogleOfBot {
                accounts: accounts.into_iter().map(|account| account.email).collect(),
                access: host.bot_access(&folder)?,
            })
        });
        if let Some(page) = self.page_mut() {
            page.google = read.ok();
        }
    }

    fn set_bot_google(&mut self, access: Option<Access>, cx: &mut Context<Self>) {
        let Some(folder) = self.bot_here().map(|bot| bot.folder.clone()) else {
            return;
        };
        let set = self
            .settings
            .google
            .host()
            .and_then(|host| host.store.set_bot(&folder, access));
        self.settings.google.changed();
        self.read_bot_google();
        if let Some(page) = self.page_mut() {
            page.problem = set.err();
        }
        cx.notify();
    }

    /// Change what Google is for the bot, asking first where a chosen list of accounts would be lost.
    fn change_bot_google(
        &mut self,
        access: Option<Access>,
        title: &'static str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let lost = self
            .page_mut()
            .and_then(|page| page.google.as_ref()?.access.clone()?.accounts)
            .filter(|list| !list.is_empty());
        let Some((lost, bot)) = lost.zip(self.bot_here().map(|bot| bot.name.clone())) else {
            self.set_bot_google(access, cx);
            return;
        };
        let title = trf(title, &[&bot]);
        let lines = vec![Line::Warning(trf(
            "The choice of accounts is lost: {}.",
            &[&lost.join(", ")],
        ))];
        let go = Choice::new("bot-google-forget", "Continue", true, move |this, _, cx| {
            this.set_bot_google(access.clone(), cx);
        });
        let ticket = self.next_id();
        let confirmation = Confirmation::new(title, lines, vec![go], ticket, cx);
        self.ask_confirmation(confirmation, window, cx);
    }

    /// The Connectors tab of the right sidebar: the accounts, apps and places of the bot (Orca's
    /// `BotConnectorsPanel`).
    pub(super) fn bot_connectors_panel(&self, cx: &Context<Self>) -> AnyElement {
        let Some((bot, page)) = self.page_here() else {
            return div().into_any_element();
        };
        let problem = page.problem.clone().map(|said| {
            div()
                .px_2()
                .text_xs()
                .text_color(cx.theme().danger)
                .child(said)
        });
        let content = div()
            .flex()
            .flex_col()
            .gap_3()
            .px_3()
            .pt_2()
            .pb_4()
            .children(problem)
            .child(self.bot_connectors_group(bot, page, cx))
            .child(Self::telegram_card(bot, &page.telegram, cx))
            .child(Self::lark_card(bot, &page.lark, cx))
            .child(Self::composio_card(&page.composio, cx))
            .child(Self::tools_and_apps(bot, page, cx))
            .child(Self::places_group(cx))
            .children(Self::webhooks_card(bot, page, cx));
        div()
            .id("bot-connectors-panel")
            .debug_selector(|| "bot-connectors-panel".to_owned())
            .size_full()
            .overflow_y_scroll()
            .child(content)
            .into_any_element()
    }

    /// "Connectors" in the settings of a bot.
    pub(super) fn connectors_group(
        google: Option<&GoogleOfBot>,
        askers: &[String],
        name: &str,
        cx: &Context<Self>,
    ) -> Div {
        let muted = cx.theme().muted_foreground;
        let small = move |words: String| div().px_2().text_xs().text_color(muted).child(words);
        let connectors = group(Some("Connectors"), cx);
        let Some(google) = google else {
            return connectors;
        };
        let on = google.access.is_some();
        let switched = row("bot-connector-google", "Google", None, cx)
            .child(switch(on, cx))
            .on_click(cx.listener(move |this, _, window, cx| {
                if on {
                    this.change_bot_google(None, "Turn Google off for {}?", window, cx);
                } else {
                    this.set_bot_google(Some(Access { accounts: None }), cx);
                }
            }));
        let connectors = connectors.child(switched);
        if google.accounts.is_empty() {
            return connectors.child(small(
                tr("Connect an account in Settings › Google.").to_owned(),
            ));
        }
        let Some(access) = &google.access else {
            return connectors;
        };
        let every = access.accounts.is_none();
        let all = row("bot-google-all", tr("All accounts"), None, cx)
            .child(switch(every, cx))
            .on_click(cx.listener(move |this, _, window, cx| {
                if !every {
                    let all = Some(Access { accounts: None });
                    this.change_bot_google(all, "Give {} every account?", window, cx);
                }
            }));
        let accounts = google.accounts.iter().enumerate().map(|(at, email)| {
            let allowed = access.may_use(email);
            let (all, chosen, email) = (
                google.accounts.clone(),
                access.accounts.clone(),
                email.clone(),
            );
            row(format!("bot-google-account-{at}"), email.clone(), None, cx)
                .child(switch(allowed, cx))
                .on_click(cx.listener(move |this, _, _, cx| {
                    let list = toggled(&all, chosen.as_ref(), &email);
                    this.set_bot_google(
                        Some(Access {
                            accounts: Some(list),
                        }),
                        cx,
                    );
                }))
        });
        connectors
            .child(all)
            .children(accounts)
            .children(crate::google::who_can_ask_warning(name, askers).map(small))
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn taking_an_account_off_all_of_them_leaves_the_others() {
        let all = ["a@x.com".to_owned(), "b@x.com".to_owned()];
        assert_eq!(super::toggled(&all, None, "A@x.com"), ["b@x.com"]);
        let one = vec!["b@x.com".to_owned()];
        assert_eq!(
            super::toggled(&all, Some(&one), "a@x.com"),
            ["b@x.com", "a@x.com"]
        );
        assert_eq!(super::toggled(&all, Some(&one), "b@x.com"), [""; 0]);
    }
}
