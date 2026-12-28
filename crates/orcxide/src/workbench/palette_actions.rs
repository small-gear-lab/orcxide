// The actions of the list to jump with, which of them are offered and what they are called follow Orca
// (https://github.com/stablyai/orca), commit 2f15851a3:
//   src/renderer/src/components/cmd-j/quick-actions.ts
//   src/renderer/src/components/cmd-j/quick-action-context.ts
//   src/renderer/src/components/cmd-j/native-chat-split-quick-actions.ts
//   src/renderer/src/components/cmd-j/editor-reload-quick-action.ts
//   src/renderer/src/components/cmd-j/plugin-quick-actions.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! What the list to jump with can do besides going somewhere.

use std::path::Path;

use gpui_kit::{App, Context, Window};
use orcxide_core::templates::new_untitled;

use super::file_view::external::Outside;
use super::jump::{Entry, Part};
use super::palette::Target;
use super::side::Side as Panel;
use super::{Overlay, Workbench};
use crate::groups::{Item, Side};
use crate::i18n::{tr, trf};
use crate::layout::Direction;
use crate::layout::Id;
use crate::plugins;
use crate::saved::Untitled;

/// An action of the list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Do {
    PullRequest,
    BrowserSplit,
    NewMarkdown,
    SplitChat(Direction),
    Reload(Id),
    QuickCommand,
    Restart,
    Onboarding,
    GitGraph,
    /// A file of a plugin, by the names of the plugin and of its kind of file.
    NewFile {
        plugin: String,
        title: String,
    },
}

fn entry(title: String, words: &str, action: Do) -> Entry {
    Entry {
        part: Part::Actions,
        title,
        known: vec![("", words.to_owned())],
        target: Target::Do(action),
        recent: false,
    }
}

impl Workbench {
    /// Those that can be done from here.
    pub(super) fn palette_actions(&self, cx: &App) -> Vec<Entry> {
        let mut entries = Vec::new();
        let here = self.workspace().path.as_ref();
        if self.sidebar.repository_of(here).is_some() {
            entries.push(entry(
                tr("Open pull request").to_owned(),
                "open pull request pr checks",
                Do::PullRequest,
            ));
        }
        entries.push(entry(
            tr("New Browser Tab in Right Split").to_owned(),
            "browser right split browser split",
            Do::BrowserSplit,
        ));
        // A file of this computer is what can be made.
        let local = self.host_workspace().is_none() && self.files_root(cx).is_some();
        if local {
            entries.push(entry(
                tr("New Markdown File").to_owned(),
                "new markdown file new mark new file markdown file",
                Do::NewMarkdown,
            ));
        }
        if self.overlay == Some(Overlay::Chat) {
            entries.push(entry(
                tr("Split Right").to_owned(),
                "split chat right chat pane right",
                Do::SplitChat(Direction::Right),
            ));
            entries.push(entry(
                tr("Split Down").to_owned(),
                "split chat down chat pane below",
                Do::SplitChat(Direction::Down),
            ));
        }
        if let Some(file) = self
            .file()
            .filter(|file| self.overlay == Some(Overlay::File) && file.outside != Outside::Deleted)
        {
            entries.push(entry(
                tr("Reload File from Disk").to_owned(),
                "reload file reload from disk refresh file revert file",
                Do::Reload(file.id),
            ));
        }
        entries.push(entry(
            tr("Add Quick Command").to_owned(),
            "add quick command new quick command",
            Do::QuickCommand,
        ));
        entries.push(entry(
            tr("Restart orcxide").to_owned(),
            "restart orcxide restart",
            Do::Restart,
        ));
        entries.push(entry(
            tr("Onboarding").to_owned(),
            "onboarding welcome setup wizard",
            Do::Onboarding,
        ));
        if self.sidebar.repository_of(here).is_some() {
            entries.push(entry(
                tr("Git Graph").to_owned(),
                "git graph commit history branches",
                Do::GitGraph,
            ));
        }
        if local {
            for plugin in plugins::enabled() {
                entries.extend(plugin.manifest.new_files.iter().map(|new| {
                    let words = format!("{} {} new file", new.extension, plugin.name);
                    let action = Do::NewFile {
                        plugin: plugin.name.clone(),
                        title: new.title.clone(),
                    };
                    entry(new.title.clone(), &words, action)
                }));
            }
        }
        entries
    }

    pub(super) fn do_from_palette(
        &mut self,
        action: Do,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match action {
            Do::Restart => self.restart(cx),
            Do::Onboarding => self.show_onboarding(window, cx),
            Do::GitGraph => {
                self.open_graph(window, cx);
            }
            Do::PullRequest => {
                if self.shown_side() != Some(Panel::Checks) {
                    self.toggle_side(Panel::Checks, window, cx);
                }
            }
            Do::BrowserSplit => self.browser_to_the_right(window, cx),
            Do::NewMarkdown => self.add_markdown(None, window, cx),
            Do::SplitChat(direction) => self.split(direction, window, cx),
            Do::Reload(id) => self.reload_asked(id, window, cx),
            Do::QuickCommand => self.open_quick_form(None, window, cx),
            Do::NewFile { plugin, title } => {
                if let Some(directory) = plugins::directory() {
                    self.new_plugin_file(&directory, &plugin, &title, window, cx);
                }
            }
        }
        cx.notify();
    }

    /// A new tab of the browser, in a group to the right of the one it was asked in.
    fn browser_to_the_right(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.sync_groups();
        let from = self.workspace().groups.focused_id();
        self.open_browser_tab(window, cx);
        self.sync_groups();
        // A browser that is in another group already stays where it is.
        if self.workspace().groups.of(Item::Browser) == Some(from) {
            self.move_to_split(Item::Browser, from, Side::Right, window, cx);
        }
    }

    /// Read the file of a tab again. What was typed and not saved stays: a change on disk is then said above the
    /// text, where it can be compared and taken.
    fn reload_asked(&mut self, id: Id, window: &mut Window, cx: &mut Context<Self>) {
        let Some(file) = self.files.iter().find(|file| file.id == id) else {
            return;
        };
        if file.same_as_disk() {
            self.sidebar.report(tr("No changes on disk").to_owned());
        } else if file.unsaved(cx) {
            self.follow_file(id, true, window, cx);
        } else {
            self.reload_from_disk(id, window, cx);
        }
    }

    /// Make `untitled` of the kind that a plugin names, with what its template holds, and open it.
    pub(super) fn new_plugin_file(
        &mut self,
        plugins: &Path,
        plugin: &str,
        title: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(root) = self.files_root(cx) else {
            return;
        };
        let Some((extension, content)) = plugins::new_file(plugins, plugin, title) else {
            let said = trf(
                "{} is no longer available. Turn its plugin back on.",
                &[title],
            );
            self.sidebar.report(said);
            return;
        };
        match new_untitled(&root, &extension, &content) {
            Ok(path) => {
                self.view_file(&path, window, cx);
                self.mark_untitled(if content.is_empty() {
                    Untitled::Empty
                } else {
                    Untitled::Filled
                });
            }
            Err(error) => {
                eprintln!("orcxide: a new file: {error}");
                self.sidebar
                    .report(tr("Couldn't create the file.").to_owned());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use gpui_kit::{AppContext as _, Entity, TestAppContext, VisualTestContext};

    use super::super::tests::workbench;
    use super::{Outside, Overlay, Workbench};
    use crate::groups::Item;

    /// Open the list to jump with and type `text`; what it lists.
    fn jump(view: &Entity<Workbench>, text: &str, cx: &mut VisualTestContext) -> Vec<String> {
        cx.simulate_keystrokes("ctrl-k");
        cx.run_until_parked();
        cx.simulate_input(text);
        cx.run_until_parked();
        cx.read_entity(view, |workbench, _| workbench.palette_titles())
    }

    fn choose(view: &Entity<Workbench>, title: &str, cx: &mut VisualTestContext) {
        let listed = jump(view, title, cx);
        assert_eq!(
            listed.first().map(String::as_str),
            Some(title),
            "{listed:?}"
        );
        cx.simulate_keystrokes("enter");
        cx.run_until_parked();
    }

    fn scratch(name: &str) -> std::path::PathBuf {
        let root = std::env::temp_dir().join(format!("orcxide-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).expect("directory");
        root
    }

    #[gpui_kit::test]
    fn reload_keeps_what_was_typed_and_says_what_is_on_disk(cx: &mut TestAppContext) {
        let root = scratch("reload-action");
        let file = root.join("notes.txt");
        std::fs::write(&file, "one\n").expect("written");
        let (view, cx) = workbench(cx);
        // Only a file that is in front can be read again.
        assert!(!jump(&view, "Reload File", cx).contains(&"Reload File from Disk".to_owned()));
        cx.simulate_keystrokes("escape");
        cx.update(|window, cx| {
            view.update(cx, |workbench, cx| {
                workbench.workspaces[0].path = Some(root.clone());
                workbench.view_file(&file, window, cx);
            });
        });
        cx.run_until_parked();
        let text = |cx: &mut VisualTestContext| cx.read_entity(&view, Workbench::file_text);
        choose(&view, "Reload File from Disk", cx);
        let said = cx.read_entity(&view, |w, _| w.sidebar.problem().map(str::to_owned));
        assert_eq!(said.as_deref(), Some("No changes on disk"));

        cx.simulate_input("mine ");
        std::fs::write(&file, "two\n").expect("written");
        choose(&view, "Reload File from Disk", cx);
        assert_eq!(text(cx), "mine one\n");
        assert!(cx.read_entity(&view, |w, _| {
            w.file().is_some_and(|f| f.outside != Outside::default())
        }));
        assert_eq!(std::fs::read_to_string(&file).expect("read"), "two\n");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[gpui_kit::test]
    fn a_new_markdown_file_and_a_quick_command_are_made_from_the_list(cx: &mut TestAppContext) {
        let root = scratch("new-action");
        let (view, cx) = workbench(cx);
        cx.update(|_, cx| {
            view.update(cx, |workbench, _| {
                workbench.workspaces[0].path = Some(root.clone());
            });
        });
        // No repository, so no pull request.
        assert!(!jump(&view, "pull request", cx).contains(&"Open pull request".to_owned()));
        cx.simulate_keystrokes("escape");
        choose(&view, "New Markdown File", cx);
        assert!(root.join("untitled.md").is_file());
        choose(&view, "Add Quick Command", cx);
        assert!(view.update(cx, |w, cx| w.quick_form_view(cx).is_some()));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[gpui_kit::test]
    fn a_new_browser_tab_is_made_to_the_right(cx: &mut TestAppContext) {
        let (view, cx) = workbench(cx);
        choose(&view, "New Browser Tab in Right Split", cx);
        let groups = cx.read_entity(&view, |workbench, _| {
            let groups = &workbench.workspace().groups;
            let holds = |group: &crate::groups::Group| group.items.contains(&Item::Browser);
            (
                groups.iter().map(holds).collect::<Vec<_>>(),
                workbench.overlay,
            )
        });
        assert_eq!(groups, (vec![false, true], Some(Overlay::Browser)));
    }

    #[gpui_kit::test]
    fn a_typed_address_is_offered_first(cx: &mut TestAppContext) {
        let (view, cx) = workbench(cx);
        let listed = jump(&view, "example.com", cx);
        assert_eq!(
            listed.first().map(String::as_str),
            Some("Go to example.com")
        );
        assert!(
            !jump(&view, "App.vue", cx)
                .iter()
                .any(|row| row.starts_with("Go to"))
        );
    }

    #[gpui_kit::test]
    fn a_plugin_file_is_made_from_its_template(cx: &mut TestAppContext) {
        let root = scratch("plugin-file");
        let (plugins, workspace) = (root.join("plugins"), root.join("workspace"));
        std::fs::create_dir_all(plugins.join("draw")).expect("directory");
        std::fs::create_dir_all(&workspace).expect("directory");
        std::fs::write(plugins.join("draw/empty"), "{}\n").expect("written");
        let text =
            "[[new_files]]\ntitle = \"Drawing\"\nextension = \".draw\"\ntemplate = \"empty\"\n";
        std::fs::write(plugins.join("draw/plugin.toml"), text).expect("written");
        let (view, cx) = workbench(cx);
        let make = |cx: &mut VisualTestContext| {
            cx.update(|window, cx| {
                view.update(cx, |this, cx| {
                    this.workspaces[0].path = Some(workspace.clone());
                    this.new_plugin_file(&plugins, "draw", "Drawing", window, cx);
                });
            });
            cx.run_until_parked();
        };
        make(cx);
        assert!(!workspace.join("untitled.draw").exists());
        let said = cx.read_entity(&view, |w, _| w.sidebar.problem().map(str::to_owned));
        assert_eq!(
            said.as_deref(),
            Some("Drawing is no longer available. Turn its plugin back on.")
        );
        crate::plugins::agree(&plugins, "draw", Some(text)).expect("agreed");
        make(cx);
        make(cx);
        for name in ["untitled.draw", "untitled-2.draw"] {
            let held = std::fs::read_to_string(workspace.join(name));
            assert_eq!(held.expect("made"), "{}\n");
        }
        let _ = std::fs::remove_dir_all(&root);
    }

    #[gpui_kit::test]
    fn splitting_a_chat_splits_its_pane(cx: &mut TestAppContext) {
        let root = scratch("split-chat");
        let claude = root.join("claude");
        crate::stand_in::write(&claude, "#!/bin/sh\necho started\nexec cat\n");
        let (view, cx) = workbench(cx);
        cx.update(|window, cx| {
            view.update(cx, |workbench, cx| {
                workbench.agent_path = Some(root.clone().into_os_string());
                workbench.status_directory = Some(root.join("status"));
                let launch = workbench.launches().remove(0);
                workbench.start_agent(launch, window, cx);
                workbench.toggle_chat(window, cx);
            });
        });
        cx.run_until_parked();
        let agent = cx.read_entity(&view, |workbench, _| {
            workbench.chat.as_ref().expect("a chat").pane
        });
        cx.refresh().expect("drawn");
        let whole = cx.debug_bounds("chat").expect("the chat").size.width;
        choose(&view, "Split Right", cx);
        cx.read_entity(&view, |workbench, _| {
            let tab = workbench.tab().expect("a tab");
            let panes = tab.layout.panes();
            // The pane is split: the chat stays over its own, and the new terminal has the keys beside it.
            assert_eq!(panes.len(), 2);
            assert_eq!(panes[0], agent);
            assert_eq!(tab.active, panes[1]);
            assert_eq!(workbench.chat.as_ref().map(|chat| chat.pane), Some(agent));
        });
        cx.refresh().expect("drawn");
        let chat = cx.debug_bounds("chat").expect("the chat");
        assert!(
            chat.size.width < whole * 0.6,
            "the chat covers one pane only"
        );
        let _ = std::fs::remove_dir_all(&root);
    }
}
