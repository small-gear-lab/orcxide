//! What is asked over the window: one card at a time, on a veil.

use std::path::{Path, PathBuf};

use gpui_kit::assets::IconName;
use gpui_kit::component::button::Button;
use gpui_kit::component::input::{IndentInline, Input, InputState, MoveDown, MoveUp, Textarea};
use gpui_kit::component::menu::{DropdownMenu as _, PopupMenuItem};
use gpui_kit::component::{ActiveTheme as _, Icon, Sizable as _};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use super::bot_folders::FolderAsk;
use super::bot_settings::{permission_choices, permission_label};
use super::sidebar::{Field, Question};
use super::tours::TourTarget;
use super::{Overlay, Workbench};
use crate::i18n::{tr, trf};
use orcxide_core::{models, names_a_model};

/// A button of a dialog; the one that does what was asked for is filled.
pub(super) fn button(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    primary: bool,
    cx: &App,
) -> Stateful<Div> {
    let theme = cx.theme();
    div()
        .id(id)
        .px_3()
        .py_1()
        .rounded_md()
        .border_1()
        .cursor_pointer()
        .font_weight(FontWeight::MEDIUM)
        .when(primary, |button| {
            button
                .bg(theme.primary)
                .border_color(theme.primary)
                .text_color(theme.primary_foreground)
        })
        .when(!primary, |button| button.border_color(theme.border))
        .child(label.into())
}

/// The directories offered for a path being typed, under its field.
fn completion_list(field: &Field, cx: &Context<Workbench>) -> Option<Div> {
    let rows = field.completions.iter().enumerate().map(|(index, path)| {
        div()
            .id(("completion", index))
            .px_2()
            .py_0p5()
            .rounded_md()
            .cursor_pointer()
            .truncate()
            .when(field.chosen == Some(index), |row| {
                row.bg(cx.theme().secondary)
            })
            .hover(|row| row.bg(cx.theme().secondary))
            .child(path.clone())
            .on_click(cx.listener(move |this, _, window, cx| {
                this.take_completion(index, window, cx);
            }))
    });
    (!field.completions.is_empty()).then(|| div().flex().flex_col().children(rows))
}

/// The veil over the window, and the card with `content` in its middle.
fn modal(title: &str, content: AnyElement, cx: &App) -> Div {
    let theme = cx.theme();
    div()
        .absolute()
        .top_0()
        .left_0()
        .size_full()
        .flex()
        .items_center()
        .justify_center()
        .py_4()
        .occlude()
        .bg(hsla(0., 0., 0., 0.4))
        .child(
            div()
                .w(px(480.))
                .max_h_full()
                .flex()
                .flex_col()
                .gap_3()
                .p_5()
                .rounded_xl()
                .border_1()
                .border_color(theme.border)
                .bg(theme.popover)
                .text_color(theme.popover_foreground)
                .text_sm()
                .shadow_lg()
                .child(
                    div()
                        .text_base()
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(title.to_owned()),
                )
                // What is taller than the window can be scrolled to.
                .child(
                    div()
                        .id("modal-body")
                        .min_h_0()
                        .overflow_y_scroll()
                        .child(content),
                ),
        )
}

impl Workbench {
    /// The dialog that is waited for, when there is one.
    pub(super) fn dialog(&self, cx: &Context<Self>) -> Option<Div> {
        // Before all: `ssh` waits for it, whatever else is open.
        if let Some((title, content)) = self.question_of_ssh(cx) {
            return Some(modal(title, content, cx));
        }
        if let Some((title, content)) = self.crash_dialog(cx) {
            return Some(modal(title, content, cx));
        }
        if let Some((title, content)) = self.jira_move_view(cx) {
            return Some(modal(&title, content, cx));
        }
        if let Some((title, content)) = self.confirmation_view(cx) {
            return Some(modal(&title, content, cx));
        }
        if let Some((title, content)) = self.local_base_dialog(cx) {
            return Some(modal(title, content, cx));
        }
        if let Some(content) = self.share_view(cx) {
            return Some(modal(tr("Share usage"), content, cx));
        }
        if let Some((title, content)) = self.kept_review_view(cx) {
            return Some(modal(title, content, cx));
        }
        if let Some((title, content)) = self.password_form_view(cx) {
            return Some(modal(title, content, cx));
        }
        if let Some(content) = self.setup_review_view(cx) {
            return Some(modal(tr("Review setup script"), content, cx));
        }
        if let Some(content) = self.browser_import_view(cx) {
            return Some(modal(self.browser_import_title(), content, cx));
        }
        if let Some(content) = self.suppress_view(cx) {
            return Some(modal(tr("Hide external worktrees?"), content, cx));
        }
        if let Some(content) = self.outside_list_view(cx) {
            return Some(modal(tr("Non-orcxide worktrees"), content, cx));
        }
        if let Some(content) = self.hand_off_view(cx) {
            return Some(modal(tr("Hand off to another agent"), content, cx));
        }
        if let Some(prompt) = self.prompt(cx) {
            return Some(modal(
                tr("Run the commands of this repository?"),
                prompt,
                cx,
            ));
        }
        if let Some((title, content)) = self.host_form_view(cx) {
            return Some(modal(title, content, cx));
        }
        if let Some((title, content)) = self.forward_form_view(cx) {
            return Some(modal(title, content, cx));
        }
        if let Some((title, content)) = self.question(cx) {
            return Some(modal(&title, content, cx));
        }
        if let Some(pasted) = self.pasted_view(cx) {
            return Some(pasted);
        }
        if let Some(templates) = self.templates_view(cx) {
            return Some(templates);
        }
        if let Some((title, content)) = self.plugin_question(cx) {
            return Some(modal(&title, content, cx));
        }
        if let Some((title, content)) = self.mcp_form_view(cx) {
            return Some(modal(title, content, cx));
        }
        if let Some((title, content)) = self.account_form_view(cx) {
            return Some(modal(title, content, cx));
        }
        if let Some((title, content)) = self.quick_form_view(cx) {
            return Some(modal(title, content, cx));
        }
        if let Some((title, content)) = self.chosen_view(cx) {
            return Some(modal(&title, content, cx));
        }
        if let Some(content) = self.launch_picker_view(cx) {
            return Some(modal(tr("New agent"), content, cx));
        }
        if let Some((title, content)) = self.failure_details(cx) {
            return Some(modal(title, content, cx));
        }
        if let Some(review) = self.review_view(cx) {
            return Some(modal(tr("Import repositories from folder"), review, cx));
        }
        if let Some(form) = self.form(cx) {
            return Some(modal(tr("Edit workspace"), form, cx));
        }
        if let Some((title, content)) = self.tip_view(cx) {
            return Some(modal(&title, content, cx));
        }
        match self.overlay {
            Some(Overlay::Guide) => Some(self.guide_view(cx)),
            Some(Overlay::SetupGuide) => Some(self.setup_guide_view(cx)),
            Some(Overlay::FeatureTour) => Some(self.feature_tour_view(cx)),
            Some(Overlay::StartPage) => self
                .start_page_view(cx)
                .map(|page| modal(tr("New"), page, cx)),
            _ => None,
        }
    }

    /// The title and the button of "Hand to bot", and whether it can be pressed.
    fn hand_over_titles(&self, path: &Path) -> (SharedString, SharedString, bool) {
        let name = self.labels_of(path).1;
        let (confirm, ready) = self.hand_over_button(path);
        (trf("Hand {} to a bot", &[&name]).into(), confirm, ready)
    }

    /// The path of a repository, or the name and the agent of a new workspace.
    fn question(&self, cx: &Context<Self>) -> Option<(SharedString, AnyElement)> {
        let field = self.sidebar.field.as_ref()?;
        let (title, confirm, project) = Self::titles(field);
        let mut title = SharedString::from(title);
        let mut confirm = SharedString::from(confirm);
        // Which bot takes a task is picked before it is sent.
        let mut ready =
            !matches!(field.question, Question::SendToBot(_)) || !self.bots.picked.is_empty();
        if let Question::HandOver(path) = &field.question {
            (title, confirm, ready) = self.hand_over_titles(path);
        }
        let agents = (project.is_some()
            || matches!(field.question, Question::Bot | Question::Import))
        .then(|| self.agent_choice(cx));
        let confirm = if field.waiting {
            Self::project_words(field).1.into()
        } else {
            confirm
        };
        let content = div()
            .flex()
            .flex_col()
            .gap_3()
            .capture_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                if event.keystroke.key == "escape" {
                    cx.stop_propagation();
                    this.leave_field(window, cx);
                }
            }))
            // The keys of the field that go through the offered directories, when there are any.
            .capture_action(cx.listener(|this, _: &MoveDown, _, cx| {
                if this.move_in_names(true, cx) {
                    cx.stop_propagation();
                    return;
                }
                this.choose_completion(true, cx);
            }))
            .capture_action(cx.listener(|this, _: &MoveUp, _, cx| {
                if this.move_in_names(false, cx) {
                    cx.stop_propagation();
                    return;
                }
                this.choose_completion(false, cx);
            }))
            .capture_action(cx.listener(|this, _: &IndentInline, window, cx| {
                let Some(field) = &this.sidebar.field else {
                    return;
                };
                // With nothing offered the key is left to the field.
                if !field.completions.is_empty() {
                    let chosen = field.chosen.unwrap_or(0);
                    cx.stop_propagation();
                    this.take_completion(chosen, window, cx);
                }
            }))
            .children(project.map(|project| {
                div()
                    .text_color(cx.theme().muted_foreground)
                    .relative()
                    .child(project.display().to_string())
                    .child(self.tour_anchor(TourTarget::CreationProject))
            }))
            .children(self.above_field(field, cx))
            // The icon is changed without a field, which still has the keys.
            .child(match field.question {
                Question::Folder(FolderAsk::Icon(_)) => div()
                    .h_0()
                    .overflow_hidden()
                    .child(Input::new(&field.input)),
                Question::Worktree(_) => self.anchored_name(&field.input, cx),
                _ => div().child(Input::new(&field.input)),
            })
            .children(self.name_sources(cx))
            .children(self.folder_choice(&field.question, cx))
            .children(Self::project_fields(field, cx))
            .children(
                field
                    .work
                    .as_ref()
                    .filter(|work| !work.folder)
                    .map(|work| Self::branch_choice(work, cx)),
            )
            .children(completion_list(field, cx))
            .children(Self::member_section(field, cx))
            .children(agents.map(|agents| self.anchored_agents(&field.question, agents)))
            .children(self.preset_choice(field, cx))
            .children(Self::setup_section(field, cx))
            .children(self.bot_choice(&field.question, cx))
            .children(
                field
                    .work
                    .as_ref()
                    .filter(|_| self.sidebar.agent.is_some())
                    .map(Self::prompt_field),
            )
            .children(field.work.as_ref().map(Self::workspace_note_field))
            .children(
                field
                    .error
                    .clone()
                    .map(|error| div().text_color(cx.theme().danger).child(error)),
            )
            .child(Self::answers(field, confirm, ready, cx));
        Some((title, content.into_any_element()))
    }

    /// The title of the dialog, what its button says, and the project it is about.
    fn titles(field: &Field) -> (&'static str, &'static str, Option<&Path>) {
        match &field.question {
            Question::ProjectGroup(naming) => {
                let (title, _, confirm) = naming.title();
                (tr(title), tr(confirm), None)
            }
            Question::Repository => {
                let (confirm, _) = Self::project_words(field);
                (tr("Add a project"), confirm, None)
            }
            Question::Bot => (tr("New bot"), tr("Create"), None),
            Question::Import => (tr("Import from another app"), tr("Import"), None),
            Question::RenameChat(_) => (tr("Rename"), tr("Save"), None),
            Question::Folder(_) | Question::Group(_) | Question::ThreadName(..) => {
                let (title, action) = listed_words(&field.question);
                (title, action, None)
            }
            Question::HandOver(_) => (tr("Hand to bot"), tr("Hand over"), None),
            Question::SendToBot(_) => (tr("Send to bot in a new chat"), tr("Send"), None),
            Question::Worktree(repository) => (
                tr("Create a workspace"),
                tr("Create"),
                repository.file_name().map(Path::new),
            ),
        }
    }

    /// What is chosen above the field: the kind of a new project, or the bot that takes a workspace.
    fn above_field(&self, field: &Field, cx: &Context<Self>) -> Option<Div> {
        match &field.question {
            Question::HandOver(path) => Some(self.hand_over_choice(path, cx)),
            Question::SendToBot(task) => Some(self.send_choice(task, cx)),
            Question::Worktree(repository) => {
                let parts = [self.run_on_of(repository, cx), Some(self.nest_under(cx))];
                let gap = div().flex().flex_col().gap_3();
                Some(gap.children(parts.into_iter().flatten()))
            }
            Question::ProjectGroup(naming) => Some(div().child(tr(naming.title().1))),
            _ => field.project.as_ref().map(|p| Self::project_kinds(p, cx)),
        }
    }

    fn folder_words(ask: &FolderAsk) -> (&'static str, &'static str) {
        match ask {
            FolderAsk::New(_) => (tr("New folder"), tr("Create folder")),
            FolderAsk::Rename(_) => (tr("Rename folder"), tr("Save")),
            FolderAsk::Icon(_) => (tr("Change icon"), tr("Save")),
            FolderAsk::Add(_) => (tr("Add bots or group chats"), tr("Move")),
        }
    }

    /// What the dialog of a folder or of a group asks for beside its name.
    fn folder_choice(&self, question: &Question, cx: &Context<Self>) -> Option<Div> {
        match question {
            Question::Folder(FolderAsk::New(_) | FolderAsk::Icon(_)) => Some(self.folder_look(cx)),
            Question::Folder(FolderAsk::Add(id)) => Some(self.folder_members(id, cx)),
            Question::Group(_) => Some(self.group_choice(cx)),
            Question::Import => self.import_choice(cx),
            _ => None,
        }
    }

    /// The buttons under a question.
    fn answers(field: &Field, confirm: SharedString, ready: bool, cx: &Context<Self>) -> Div {
        let repository = matches!(field.question, Question::Repository);
        div()
            .flex()
            .justify_end()
            .gap_2()
            .children(repository.then(|| {
                div().mr_auto().child(
                    button("browse", tr("Browse…"), false, cx).on_click(
                        cx.listener(|_, _, window, cx| Self::browse_repository(window, cx)),
                    ),
                )
            }))
            .children(repository.then(|| Self::add_ssh_host(cx)))
            .children(field.work.as_ref().map(|work| Self::create_more(work, cx)))
            .child(
                button("cancel", tr("Cancel"), false, cx)
                    .on_click(cx.listener(|this, _, window, cx| this.leave_field(window, cx))),
            )
            .child(
                button("confirm", confirm, true, cx)
                    .when(!ready, |confirm| confirm.opacity(0.5))
                    .on_click(cx.listener(|this, _, window, cx| this.confirm_field(window, cx))),
            )
    }

    /// The way from adding a project to adding a host, under which projects can be on it.
    fn add_ssh_host(cx: &Context<Self>) -> Stateful<Div> {
        button("add-ssh-host", tr("Add SSH host"), false, cx)
            .debug_selector(|| "add-ssh-host".to_owned())
            .on_click(cx.listener(|this, _, window, cx| {
                this.close_field(window, cx);
                this.ask_host(None, window, cx);
            }))
    }

    fn anchored_name(&self, input: &Entity<InputState>, cx: &Context<Self>) -> Div {
        self.emoji_input(input, cx)
            .relative()
            .child(self.tour_anchor(TourTarget::CreationName))
    }

    /// The choice of the agent, as a tour of a new workspace points at it.
    fn anchored_agents(&self, question: &Question, agents: Div) -> Div {
        let worktree = matches!(question, Question::Worktree(_));
        agents
            .relative()
            .children(worktree.then(|| self.tour_anchor(TourTarget::CreationAgent)))
    }

    /// Which agent starts in the workspace that is made, if any.
    fn agent_choice(&self, cx: &Context<Self>) -> Div {
        let chosen = self.sidebar.agent.clone();
        let bot = matches!(
            self.sidebar.field,
            Some(Field {
                question: Question::Bot | Question::Import,
                ..
            })
        );
        // A bot always has an agent, one of the catalog.
        let launches = if bot {
            self.bot_launches()
        } else {
            self.launches()
        };
        let names = (!bot)
            .then_some(None)
            .into_iter()
            .chain(launches.into_iter().map(|l| Some(l.name)));
        let choices = names.enumerate().map(|(index, name)| {
            let shown = name.clone().unwrap_or_else(|| tr("No agent").to_owned());
            div()
                .id(("agent", index))
                .px_2()
                .py_1()
                .rounded_md()
                .border_1()
                .border_color(cx.theme().border)
                .cursor_pointer()
                .when(chosen == name, |choice| {
                    choice
                        .bg(cx.theme().secondary)
                        .font_weight(FontWeight::MEDIUM)
                })
                .child(shown)
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.sidebar.agent.clone_from(&name);
                    this.sidebar.model = None;
                    cx.notify();
                }))
        });
        div()
            .flex()
            .flex_col()
            .gap_2()
            .child(div().flex().flex_wrap().gap_1().children(choices))
            .children(self.model_choice(cx))
    }

    /// The template a new bot starts from, and the way to the list of them.
    fn template_choice(&self, cx: &Context<Self>) -> Div {
        let chosen = self.bots.template;
        let shown = chosen.map_or_else(|| tr("Browse templates"), |template| tr(template.name));
        let link = button("bot-template", shown, false, cx)
            .debug_selector(|| "bot-template".to_owned())
            .on_click(cx.listener(|this, _, window, cx| {
                if this.bots.browser.is_some() {
                    this.close_field(window, cx);
                } else {
                    this.browse_templates(window, cx);
                }
            }));
        div()
            .flex()
            .flex_col()
            .gap_1()
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap_2()
                    .child(tr("Start from a template"))
                    .child(link),
            )
            .children(self.template_parts(cx))
    }

    /// Under a name that another bot holds, one that is free.
    fn free_name_offer(&self, cx: &Context<Self>) -> Option<Div> {
        let field = self.sidebar.field.as_ref()?;
        let typed = field.input.read(cx).value().trim().to_owned();
        let free = self.free_bot_name(&typed)?;
        let input = field.input.clone();
        let taken = free.clone();
        let offer = button("bot-free-name", trf("Use {}", &[&free]), false, cx)
            .debug_selector(|| "bot-free-name".to_owned())
            .on_click(cx.listener(move |_, _, window, cx| {
                input.update(cx, |input, cx| input.set_value(taken.clone(), window, cx));
                cx.notify();
            }));
        Some(div().flex().child(offer))
    }

    /// What a new bot may do, and what it is for.
    fn bot_choice(&self, question: &Question, cx: &Context<Self>) -> Option<Div> {
        if !matches!(question, Question::Bot) {
            return None;
        }
        let muted = cx.theme().muted_foreground;
        let titled = |title: &'static str| div().text_xs().text_color(muted).child(title);
        let chosen = self
            .launches()
            .into_iter()
            .find(|launch| Some(&launch.name) == self.sidebar.agent.as_ref());
        let agent = chosen.and_then(|launch| launch.key).unwrap_or_default();
        let choices = permission_choices(&agent).map(|(index, level, _)| {
            let chosen = self.bots.permissions == level;
            let name = level.map_or_else(
                || tr("Default").to_owned(),
                |level| permission_label(level, None),
            );
            div()
                .id(("permissions", index))
                .debug_selector(move || format!("permissions-{index}"))
                .px_2()
                .py_1()
                .rounded_md()
                .border_1()
                .border_color(cx.theme().border)
                .cursor_pointer()
                .when(chosen, |choice| {
                    choice
                        .bg(cx.theme().secondary)
                        .font_weight(FontWeight::BOLD)
                })
                .child(name)
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.bots.permissions = level;
                    cx.notify();
                }))
        });
        let choices: Vec<_> = choices.collect();
        let identity = self.bots.purpose.as_ref();
        Some(
            div()
                .flex()
                .flex_col()
                .gap_1()
                // Who proposed the bot that is edited here.
                .children(self.bots.offer_edit.as_ref().map(|edit| {
                    div()
                        .debug_selector(|| "offer-origin".to_owned())
                        .text_xs()
                        .text_color(muted)
                        .child(edit.origin.clone())
                }))
                // Where a bot made from "Hand to bot" comes from.
                .children(self.bots.hand_over.as_ref().map(|(path, _)| {
                    let said = "From {}. It takes the workspace over when you create it.";
                    div()
                        .text_xs()
                        .text_color(muted)
                        .child(trf(said, &[&self.labels_of(path).1]))
                }))
                .children(self.nudge_line(cx))
                .children(self.free_name_offer(cx))
                .child(self.template_choice(cx))
                .children(self.new_bot_project(cx))
                .child(
                    div().flex().child(
                        button("bot-from-file", tr("From a file…"), false, cx)
                            .debug_selector(|| "bot-from-file".to_owned())
                            .on_click(cx.listener(|_, _, window, cx| {
                                Self::pick_copy(window, cx);
                            })),
                    ),
                )
                .child(titled(tr("Permissions")))
                .child(div().flex().flex_wrap().gap_1().children(choices))
                .children(identity.map(|input| {
                    div()
                        .flex()
                        .flex_col()
                        .gap_1()
                        .pt_2()
                        .debug_selector(|| "bot-identity".to_owned())
                        .child(titled(tr("Identity")))
                        .child(Textarea::new(input))
                }))
                .children(self.offer_lines(cx)),
        )
    }

    /// The project a new bot is linked to: one of the list, or none.
    fn new_bot_project(&self, cx: &Context<Self>) -> Option<Div> {
        let projects: Vec<PathBuf> = self
            .picker_projects(None)
            .map(|project| project.repository.path.clone())
            .collect();
        if projects.is_empty() {
            return None;
        }
        let named = |path: &Path| {
            path.file_name()
                .map_or_default(|name| name.to_string_lossy().into_owned())
        };
        let chosen = self.bots.new_project.clone();
        let shown = chosen
            .as_deref()
            .map_or_else(|| tr("Link to a project").to_owned(), named);
        let workbench = cx.weak_entity();
        let choose = Button::new("new-bot-project")
            .debug_selector(|| "new-bot-project".to_owned())
            .label(shown)
            .outline()
            .xsmall()
            .dropdown_menu(move |menu, _, _| {
                let all = std::iter::once(None).chain(projects.iter().cloned().map(Some));
                all.fold(menu, |menu, project| {
                    let workbench = workbench.clone();
                    let label = project
                        .as_deref()
                        .map_or_else(|| tr("None (standalone)").to_owned(), named);
                    let item = PopupMenuItem::new(label).checked(project == chosen);
                    menu.item(item.on_click(move |_, _, cx| {
                        let project = project.clone();
                        let _ = workbench.update(cx, |this, cx| {
                            this.bots.new_project = project;
                            cx.notify();
                        });
                    }))
                })
            });
        Some(div().flex().child(choose))
    }

    /// What a proposed bot watches, does and reports, and the workspaces it takes over.
    fn offer_lines(&self, cx: &Context<Self>) -> Option<Div> {
        let edit = self.bots.offer_edit.as_ref()?;
        let muted = cx.theme().muted_foreground;
        let titled = |title: &'static str| div().text_xs().text_color(muted).child(title);
        // A template says these itself.
        let lines = self.bots.template.is_none().then(|| {
            let labels = ["Watches", "Does", "Reports"];
            let lines = labels.into_iter().zip(&edit.lines).map(|(label, line)| {
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(titled(tr(label)))
                    .child(Textarea::new(line))
            });
            div().flex().flex_col().gap_1().children(lines)
        });
        let offers = self.bots.offers.get(&edit.proposer);
        let offer = offers.into_iter().flatten().find(|o| o.id == edit.id);
        let worktrees = offer.map(|offer| &offer.worktrees);
        let taken_over = worktrees.filter(|w| !w.is_empty()).map(|worktrees| {
            let chips = worktrees.iter().map(|worktree| {
                div()
                    .flex()
                    .items_center()
                    .gap_1()
                    .px_2()
                    .rounded_full()
                    .border_1()
                    .border_color(cx.theme().border)
                    .text_xs()
                    .child(Icon::new(IconName::GitBranch).size_3())
                    .child(worktree.name.clone())
            });
            div()
                .debug_selector(|| "offer-takes-over".to_owned())
                .flex()
                .flex_col()
                .gap_1()
                .child(titled(tr("Takes over")))
                .child(div().flex().flex_wrap().gap_1().children(chips))
                .child(titled(tr("Their agents keep running.")))
        });
        Some(
            div()
                .flex()
                .flex_col()
                .gap_2()
                .children(lines)
                .children(taken_over),
        )
    }

    /// Which model the chosen agent starts with, where its models are known.
    fn model_choice(&self, cx: &Context<Self>) -> Option<Div> {
        let launch = self
            .launches()
            .into_iter()
            .find(|l| Some(&l.name) == self.sidebar.agent.as_ref())?;
        let agent = launch.id?;
        let models = models(agent);
        if models.is_empty() || names_a_model(agent, &launch.arguments) {
            return None;
        }
        let chosen = self.sidebar.model;
        let own = std::iter::once((None, tr("Default model")));
        let all = own.chain(models.iter().map(|model| (Some(model.id), model.name)));
        let choices = all.enumerate().map(|(index, (id, name))| {
            div()
                .id(("model", index))
                .debug_selector(move || format!("model-{index}"))
                .px_2()
                .py_1()
                .rounded_md()
                .border_1()
                .border_color(cx.theme().border)
                .cursor_pointer()
                .text_sm()
                .when(chosen == id, |choice| {
                    choice
                        .bg(cx.theme().secondary)
                        .font_weight(FontWeight::MEDIUM)
                })
                .child(name)
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.sidebar.model = id;
                    cx.notify();
                }))
        });
        Some(div().flex().flex_wrap().gap_1().children(choices))
    }
}

/// The title and the button of the questions about the folders and group chats of bots.
fn listed_words(question: &Question) -> (&'static str, &'static str) {
    match question {
        Question::Folder(ask) => Workbench::folder_words(ask),
        Question::Group(None) => (tr("New group"), tr("Create")),
        Question::ThreadName(..) => (tr("Rename thread"), tr("Save")),
        _ => (tr("Manage members"), tr("Save")),
    }
}
