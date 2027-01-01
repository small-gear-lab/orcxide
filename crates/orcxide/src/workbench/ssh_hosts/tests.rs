//! Hosts in a window without a display, with a stand-in for `ssh` that runs what it is sent on this machine.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui_kit::{
    AppContext as _, Entity, Modifiers, MouseButton, TestAppContext, VisualTestContext,
};
use orcxide_core::{Places, Projects};
use orcxide_terminal::SpawnOptions;

use super::super::listing::GroupBy;
use super::super::settings::SettingsFiles;
use super::super::{Workbench, bind_keys};
use crate::backend::Backend;
use crate::config::{Config, FontConfig};

/// Drops the options and the host, and runs the command as `sshd` does; a shell without one.
const STAND_IN: &str = r#"#!/bin/sh
while [ "$1" != "--" ]; do shift; done
shift 2
# The host has a shell of its own, not the one of whoever runs the tests.
export SHELL=/bin/sh
[ $# -eq 0 ] && exec sh
exec sh -c "$1"
"#;

/// The stand-in `script` of a host whose home is `home`: what a terminal writes there stays out of the home of who
/// runs the tests.
fn at_home(script: &str, home: &Path) -> String {
    fs::create_dir_all(home).expect("a home");
    let user = "[user]\nname = t\nemail = t@example.com\n";
    fs::write(home.join(".gitconfig"), user).expect("write");
    let home = crate::remotes::quoted(&home.to_string_lossy());
    script.replacen('\n', &format!("\nexport HOME={home}\n"), 1)
}

struct Fixture {
    root: PathBuf,
    user: PathBuf,
    repository: PathBuf,
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

fn git(directory: &Path, arguments: &[&str]) {
    let done = Command::new("git")
        .arg("-C")
        .arg(directory)
        .args([
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@example.com",
            "-c",
            "commit.gpgsign=false",
            "-c",
            "core.hooksPath=none",
        ])
        .args(arguments)
        .output()
        .expect("git");
    assert!(done.status.success(), "{arguments:?}");
}

impl Fixture {
    fn new(name: &str) -> Self {
        let root = std::env::temp_dir().join(format!("orcxide-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let repository = root.join("far's side $(x)/tool");
        fs::create_dir_all(&repository).expect("directories");
        fs::create_dir_all(root.join("bin")).expect("directories");
        let ssh = root.join("bin/ssh");
        crate::stand_in::write(&ssh, &at_home(STAND_IN, &root.join("host-home")));
        git(&repository, &["init", "-q", "-b", "trunk"]);
        fs::write(repository.join("read.me"), "one\n").expect("write");
        git(&repository, &["add", "read.me"]);
        git(&repository, &["commit", "-qm", "one"]);
        let user = root.join("config.toml");
        fs::write(&user, "# mine\nautosave = true\n").expect("write");
        Self {
            root,
            user,
            repository,
        }
    }

    fn window<'a>(
        &self,
        cx: &'a mut TestAppContext,
    ) -> (Entity<Workbench>, &'a mut VisualTestContext) {
        self.window_of(Backend::Local(None), cx)
    }

    /// [`Self::window`], with the projects of `backend`.
    fn window_of<'a>(
        &self,
        backend: Backend,
        cx: &'a mut TestAppContext,
    ) -> (Entity<Workbench>, &'a mut VisualTestContext) {
        cx.executor().allow_parking();
        cx.update(|cx| {
            gpui_kit::init(cx);
            crate::terminal_view::bind_keys(cx);
            bind_keys(cx);
        });
        let options = SpawnOptions {
            environment: Vec::new(),
            command: Some(("sh".to_owned(), Vec::new())),
            working_directory: Some("/".into()),
        };
        let (view, cx) = cx.add_window_view(|window, cx| {
            Workbench::new(options, backend, FontConfig::default(), window, cx)
        });
        let files = SettingsFiles {
            user: self.user.clone(),
            managed: self.root.join("managed.toml"),
        };
        let path = format!("{}:/usr/bin:/bin", self.root.join("bin").display());
        view.update(cx, |this, _| {
            this.set_settings_files(Some(files));
            this.agent_path = Some(path.into());
        });
        cx.run_until_parked();
        (view, cx)
    }

    fn written(&self) -> String {
        fs::read_to_string(&self.user).expect("settings")
    }

    fn config(&self) -> Config {
        Config::load_from(Some(&self.user), &self.root.join("managed.toml")).expect("read")
    }
}

fn wait_until(view: &Entity<Workbench>, cx: &VisualTestContext, done: impl Fn(&Workbench) -> bool) {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        cx.executor().run_until_parked();
        if cx.read_entity(view, |this, _| done(this)) {
            return;
        }
        assert!(Instant::now() < deadline, "it did not happen");
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn open(
    view: &Entity<Workbench>,
    cx: &mut VisualTestContext,
    ask: impl FnOnce(&mut Workbench, &mut gpui_kit::Window, &mut gpui_kit::Context<Workbench>),
) {
    cx.update(|window, cx| view.update(cx, |this, cx| ask(this, window, cx)));
    cx.run_until_parked();
}

fn click(cx: &mut VisualTestContext, selector: &'static str) {
    cx.run_until_parked();
    cx.update(|window, _| window.refresh());
    cx.run_until_parked();
    let bounds = cx.debug_bounds(selector).expect(selector);
    cx.simulate_click(bounds.center(), Modifiers::default());
    cx.run_until_parked();
}

fn typed_and_entered(cx: &mut VisualTestContext, text: &str) {
    cx.simulate_input(text);
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
}

#[gpui_kit::test]
fn a_host_and_its_project_are_added_and_removed_in_the_window(cx: &mut TestAppContext) {
    let fixture = Fixture::new("added-host");
    let (view, cx) = fixture.window(cx);

    // What `ssh` would take for an option is not saved.
    open(&view, cx, |this, window, cx| {
        this.ask_host(None, window, cx);
    });
    typed_and_entered(cx, "-oProxyCommand=x");
    assert!(view.read_with(cx, |this, _| this.hosts.form.is_some()));
    assert_eq!(fixture.written(), "# mine\nautosave = true\n");
    cx.simulate_keystrokes("escape");
    assert!(view.read_with(cx, |this, _| this.hosts.form.is_none()));

    open(&view, cx, |this, window, cx| {
        this.ask_host(None, window, cx);
    });
    typed_and_entered(cx, "me@box:2222");
    assert!(view.read_with(cx, |this, _| this.hosts.form.is_none()));
    let hosts = fixture.config().ssh_hosts;
    assert_eq!(hosts.len(), 1);
    assert_eq!(hosts[0].label, "me@box:2222");
    assert_eq!((hosts[0].host.as_str(), hosts[0].port), ("box", 2222));
    assert!(fixture.written().starts_with("# mine\nautosave = true\n"));

    // The same machine is not added twice.
    open(&view, cx, |this, window, cx| {
        this.ask_host(None, window, cx);
    });
    typed_and_entered(cx, "me@BOX:2222");
    assert_eq!(fixture.config().ssh_hosts.len(), 1);
    cx.simulate_keystrokes("escape");

    // A path that is no repository is refused.
    let label = "me@box:2222";
    open(&view, cx, |this, window, cx| {
        this.ask_host_project(label, window, cx);
    });
    typed_and_entered(cx, &fixture.root.join("bin").display().to_string());
    wait_until(&view, cx, |this| {
        matches!(
            &this.hosts.form,
            Some(super::HostForm::Project {
                error: Some(_),
                waiting: None,
                ..
            })
        )
    });
    cx.simulate_keystrokes("escape");

    open(&view, cx, |this, window, cx| {
        this.ask_host_project(label, window, cx);
    });
    typed_and_entered(cx, &fixture.repository.display().to_string());
    wait_until(&view, cx, |this| this.hosts.form.is_none());
    let remotes = fixture.config().remotes;
    assert_eq!(remotes.len(), 1);
    assert_eq!(remotes[0].repository, fixture.repository);
    wait_until(&view, cx, |this| this.hosts.listed.len() == 1);
    let listed = view.read_with(cx, |this, _| {
        this.hosts.listed[0].1.clone().expect("listed")
    });
    assert_eq!(listed[0].branch.as_deref(), Some("trunk"));

    // A terminal on the host.
    open(&view, cx, |this, window, cx| {
        let remote = this.remotes[0].clone();
        let path = remote.repository.clone();
        this.open_on_host(&remote, &path, window, cx);
    });
    let tabs = |cx: &VisualTestContext| view.read_with(cx, |this, _| this.workspace().tabs.len());
    assert_eq!(tabs(cx), 2);

    // Removing asks, and names what goes.
    open(&view, cx, |this, window, cx| {
        this.ask_host_removal(label, window, cx);
    });
    let asked = view.read_with(cx, |this, _| this.asked()).expect("asked");
    for wanted in [
        "Remove SSH target",
        label,
        &fixture.repository.display().to_string(),
        "Terminals and agents that will be closed: 1",
    ] {
        assert!(asked.contains(wanted), "{wanted:?} in {asked}");
    }
    // Cancel is chosen at the start: a key pressed by habit removes nothing.
    cx.simulate_keystrokes("enter");
    assert_eq!(fixture.config().ssh_hosts.len(), 1);
    assert_eq!(tabs(cx), 2);

    open(&view, cx, |this, window, cx| {
        this.ask_host_removal(label, window, cx);
    });
    cx.simulate_keystrokes("tab enter");
    cx.run_until_parked();
    assert_eq!(fixture.written(), "# mine\nautosave = true\n");
    assert_eq!(tabs(cx), 1);
    assert!(view.read_with(cx, |this, _| this.hosts.targets.is_empty()
        && this.remotes.is_empty()));
    assert!(fixture.repository.join("read.me").exists());
}

#[gpui_kit::test]
fn a_renamed_host_keeps_its_projects_and_the_other_entries_stay(cx: &mut TestAppContext) {
    let fixture = Fixture::new("renamed-host");
    fs::write(
        &fixture.user,
        "remotes = [{ host = \"a\", repository = \"/r\", forward = [3000] }]\n\n\
         # the first\n[[ssh_hosts]]\nlabel = \"a\"\nhost = \"a.example\"\n\n\
         [[ssh_hosts]]\nlabel = \"b\"\nhost = \"b.example\"\n",
    )
    .expect("write");
    let (view, cx) = fixture.window(cx);
    let config = fixture.config();
    view.update(cx, |this, _| {
        this.set_hosts(config.ssh_hosts, config.remotes);
    });
    open(&view, cx, |this, window, cx| {
        this.ask_host(Some("a"), window, cx);
        let Some(super::HostForm::Host { fields, .. }) = &this.hosts.form else {
            panic!("no form");
        };
        let label = fields[0].1.clone();
        label.update(cx, |input, cx| input.set_value("A", window, cx));
    });
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    let config = fixture.config();
    let labels: Vec<_> = config.ssh_hosts.iter().map(|h| h.label.as_str()).collect();
    assert_eq!(labels, ["A", "b"]);
    assert_eq!(config.remotes[0].host, "A");
    assert_eq!(config.remotes[0].forward, [3000]);
    assert!(fixture.written().contains("# the first"));

    // Removing a project leaves the host.
    open(&view, cx, |this, window, cx| {
        let remote = this.remotes[0].clone();
        this.ask_project_removal(remote, window, cx);
    });
    cx.simulate_keystrokes("tab enter");
    cx.run_until_parked();
    let config = fixture.config();
    assert_eq!((config.ssh_hosts.len(), config.remotes.len()), (2, 0));

    // What the administrator sets is not written over.
    fs::write(fixture.root.join("managed.toml"), "ssh_hosts = []\n").expect("write");
    let before = fixture.written();
    open(&view, cx, |this, window, cx| {
        this.ask_host_removal("b", window, cx);
    });
    cx.simulate_keystrokes("tab enter");
    cx.run_until_parked();
    assert_eq!(fixture.written(), before);
}

/// A window that knows the repository of the fixture as that of the host `box`.
fn listing<'a>(
    fixture: &Fixture,
    cx: &'a mut TestAppContext,
) -> (Entity<Workbench>, &'a mut VisualTestContext) {
    let repository = toml::Value::from(fixture.repository.to_str().expect("UTF-8"));
    fs::write(
        &fixture.user,
        format!("[[remotes]]\nhost = \"box\"\nrepository = {repository}\n"),
    )
    .expect("write");
    let (view, cx) = fixture.window(cx);
    let config = fixture.config();
    open(&view, cx, |this, window, cx| {
        this.set_hosts(config.ssh_hosts, config.remotes);
        this.read_hosts(window, cx);
    });
    wait_until(&view, cx, |this| this.hosts.listed.len() == 1);
    (view, cx)
}

fn worktrees(view: &Entity<Workbench>, cx: &VisualTestContext) -> usize {
    view.read_with(cx, |this, _| {
        this.hosts.listed[0].1.as_ref().map_or(0, Vec::len)
    })
}

fn ask_to_remove(view: &Entity<Workbench>, cx: &mut VisualTestContext, path: &Path) -> String {
    let path = path.to_owned();
    open(view, cx, |this, window, cx| {
        let remote = this.remotes[0].clone();
        this.ask_host_worktree_removal(remote, path, window, cx);
    });
    wait_until(view, cx, |this| {
        this.asked()
            .is_some_and(|said| !said.contains("Checking for changes"))
    });
    view.read_with(cx, |this, _| this.asked()).expect("asked")
}

#[gpui_kit::test]
fn a_worktree_is_made_on_the_host_and_removed_once_agreed(cx: &mut TestAppContext) {
    let fixture = Fixture::new("host-worktree");
    let (view, cx) = listing(&fixture, cx);
    let ask = |view: &Entity<Workbench>, cx: &mut VisualTestContext| {
        open(view, cx, |this, window, cx| {
            let remote = this.remotes[0].clone();
            this.ask_host_worktree(remote, window, cx);
        });
    };

    // A name that git cannot take is said, and nothing is made.
    ask(&view, cx);
    typed_and_entered(cx, "!!!");
    wait_until(&view, cx, |this| {
        matches!(
            &this.hosts.form,
            Some(super::HostForm::Worktree { error: Some(_), .. })
        )
    });
    cx.simulate_keystrokes("escape");

    ask(&view, cx);
    typed_and_entered(cx, "fix;$(it)");
    wait_until(&view, cx, |this| this.hosts.form.is_none());
    let made = fixture.repository.with_file_name("tool-fix-it");
    assert!(made.join("read.me").exists());
    wait_until(&view, cx, |this| {
        this.hosts.listed[0].1.as_ref().is_ok_and(|w| w.len() == 2)
    });

    fs::write(made.join("read.me"), "two\n").expect("write");
    fs::write(made.join("new file"), "new\n").expect("write");
    let exclude = fixture.repository.join(".git/info/exclude");
    fs::write(exclude, "secret\n").expect("write");
    fs::write(made.join("secret"), "s\n").expect("write");
    open(&view, cx, |this, window, cx| {
        let remote = this.remotes[0].clone();
        let path = this.hosts.listed[0].1.as_ref().expect("listed")[1]
            .path
            .clone();
        this.open_on_host(&remote, &path, window, cx);
    });
    let tabs = |cx: &VisualTestContext| view.read_with(cx, |this, _| this.workspace().tabs.len());
    assert_eq!(tabs(cx), 2);

    let said = ask_to_remove(&view, cx, &made);
    for wanted in [
        "Remove tool-fix-it?",
        "Uncommitted changes that will be lost: 1\nread.me",
        "Untracked files that will be lost: 1\nnew file",
        "Ignored files that will be deleted: 1\nsecret",
        "Terminals and agents that will be closed: 1",
    ] {
        assert!(said.contains(wanted), "{wanted:?} in {said}");
    }
    cx.simulate_keystrokes("enter");
    assert!(made.join("new file").exists());

    // What appears after the question was asked is not thrown away unnamed: it is asked again.
    ask_to_remove(&view, cx, &made);
    fs::write(made.join("later"), "l\n").expect("write");
    cx.simulate_keystrokes("tab enter");
    wait_until(&view, cx, |this| {
        this.asked().is_some_and(|said| said.contains("later"))
    });
    assert!(made.join("later").exists());
    cx.simulate_keystrokes("tab enter");
    wait_until(&view, cx, |this| {
        this.hosts.listed[0].1.as_ref().is_ok_and(|w| w.len() == 1)
    });
    assert!(!made.exists());
    assert_eq!(tabs(cx), 1);
    assert_eq!(worktrees(&view, cx), 1);
    // The branch had nothing of its own, so it went too.
    let branch = Command::new("git")
        .arg("-C")
        .arg(&fixture.repository)
        .args(["rev-parse", "--verify", "--quiet", "refs/heads/fix-it"])
        .status()
        .expect("git");
    assert!(!branch.success());
}

#[gpui_kit::test]
fn what_cannot_be_looked_at_on_the_host_is_not_removed(cx: &mut TestAppContext) {
    let fixture = Fixture::new("host-unreached");
    let made = fixture.repository.with_file_name("tool-kept");
    let path = made.to_str().expect("UTF-8");
    git(
        &fixture.repository,
        &["worktree", "add", "-q", "-b", "kept", path],
    );
    let (view, cx) = listing(&fixture, cx);
    fs::write(
        fixture.root.join("bin/ssh"),
        "#!/bin/sh\necho 'no route' >&2\nexit 255\n",
    )
    .expect("write");
    let said = ask_to_remove(&view, cx, &made);
    assert!(said.contains("Changes could not be checked"), "{said}");
    assert!(said.contains("no route"), "{said}");
    cx.simulate_keystrokes("tab enter");
    cx.run_until_parked();
    assert!(made.join("read.me").exists());
}

fn holds(view: &Entity<Workbench>, cx: &VisualTestContext) -> (Vec<String>, String) {
    wait_until(view, cx, Workbench::host_view_is_read);
    view.read_with(cx, Workbench::host_view_holds)
        .expect("a view")
}

fn press(cx: &mut VisualTestContext, selector: &'static str) {
    cx.run_until_parked();
    let at = cx.debug_bounds(selector).expect(selector).center();
    cx.simulate_click(at, Modifiers::default());
}

#[gpui_kit::test]
fn the_files_and_changes_of_a_workspace_on_a_host_are_read(cx: &mut TestAppContext) {
    let fixture = Fixture::new("host-read");
    let made = fixture.repository.with_file_name("tool-work");
    git(
        &fixture.repository,
        &[
            "worktree",
            "add",
            "-q",
            "-b",
            "work",
            made.to_str().expect("UTF-8"),
        ],
    );
    fs::write(made.join("done.txt"), "done\n").expect("write");
    git(&made, &["add", "done.txt"]);
    git(&made, &["commit", "-qm", "done"]);
    fs::write(made.join("read.me"), "two\n").expect("write");
    fs::write(made.join("it's $(new)"), "new\n").expect("write");
    fs::write(made.join("blob"), "a\0b").expect("write");
    // A link is not followed: it could name any file of the host.
    std::os::unix::fs::symlink(&fixture.user, made.join("link")).expect("link");
    let (view, cx) = listing(&fixture, cx);
    cx.run_until_parked();

    press(cx, "host-worktree-files-0-1");
    let (names, content) = holds(&view, cx);
    assert_eq!(
        names,
        ["blob", "done.txt", "it's $(new)", "link", "read.me"]
    );
    assert_eq!(content, "");
    // In the order of the tree: by name.
    for (row, wanted) in [
        ("host-file-2", "new\n"),
        ("host-file-4", "two\n"),
        ("host-file-0", "unshown"),
        ("host-file-3", "unshown"),
    ] {
        press(cx, row);
        assert_eq!(holds(&view, cx).1, wanted, "{row}");
    }

    press(cx, "host-changes");
    let (names, content) = holds(&view, cx);
    assert_eq!(names, ["? blob", "? it's $(new)", "? link", "M read.me"]);
    assert_eq!(content, "diff of 1");
    press(cx, "host-file-3");
    assert_eq!(holds(&view, cx).1, "diff of 1");

    press(cx, "host-branch");
    let (names, _) = holds(&view, cx);
    assert!(names.contains(&"A done.txt".to_owned()), "{names:?}");

    // What the host says when it cannot be reached is shown, not an empty list as if nothing was changed.
    fs::write(
        fixture.root.join("bin/ssh"),
        "#!/bin/sh\necho 'no route' >&2\nexit 255\n",
    )
    .expect("write");
    press(cx, "host-reload");
    let (names, content) = holds(&view, cx);
    assert_eq!(names, Vec::<String>::new());
    assert!(
        content.starts_with("failed: ") && content.contains("no route"),
        "{content}"
    );

    // It goes with the project.
    open(&view, cx, |this, _, cx| {
        this.set_hosts(Vec::new(), Vec::new());
        cx.notify();
    });
    assert!(view.read_with(cx, |this, cx| this.host_view_holds(cx).is_none()));
}

/// A relay that writes down what it is asked, keeps an `attach` open, and lists what `left.json` says.
const RELAY: &str = r#"#!/bin/sh
echo "$@" >> "$HOME/relay.log"
case $1 in
attach) exec sleep 30 ;;
list) cat "$HOME/left.json" ;;
esac
"#;

#[gpui_kit::test]
fn a_terminal_of_a_host_stays_in_its_relay_until_it_is_ended(cx: &mut TestAppContext) {
    let fixture = Fixture::new("host-relay");
    let (view, cx) = listing(&fixture, cx);
    let far = fixture.root.join("far");
    // The host has a home of its own.
    let ssh = at_home(STAND_IN, &far);
    crate::stand_in::write(fixture.root.join("bin/ssh"), &ssh);
    let relay = fixture.root.join("orcxide-relay");
    crate::stand_in::write(&relay, RELAY);
    let log = || fs::read_to_string(far.join("relay.log")).unwrap_or_default();

    open(&view, cx, |this, window, cx| {
        this.set_relay(crate::relay::Relay::at(relay));
        let remote = this.remotes[0].clone();
        let path = remote.repository.clone();
        this.open_on_host(&remote, &path, window, cx);
    });
    wait_until(&view, cx, |_| log().contains("attach --key "));
    let key = view.read_with(cx, |this, _| {
        this.tab().and_then(|tab| tab.host.clone()?.session)
    });
    let key = key.expect("a key");
    assert!(log().contains(&format!("attach --key {key} ")), "{}", log());
    // A tab that is brought back joins the same session, also that of a worktree of its own.
    open(&view, cx, |this, _, _| {
        let place = this.tab().and_then(|tab| tab.host.clone()).expect("a host");
        let name = format!("box:{}", place.directory.as_ref().expect("in").display());
        let launch = this.again_on_host(&place, &name).expect("offered");
        let command = launch.arguments.last().expect("a command");
        let joined = place.session.clone().expect("a key");
        assert!(command.contains(&joined), "{command}");
        let elsewhere = crate::saved::OnHost {
            agent: None,
            host: "gone".to_owned(),
            ..place
        };
        assert!(this.again_on_host(&elsewhere, &name).is_none());
    });

    // It was copied there, for this user alone.
    let copied = fs::read_dir(far.join(".orcxide-remote"))
        .expect("directory")
        .flatten()
        .map(|entry| entry.path().join("orcxide-relay"))
        .find(|path| path.exists())
        .expect("copied");
    assert_eq!(fs::read_to_string(copied).expect("read"), RELAY);

    let entry = |key: &str, label: &str| {
        serde_json::json!({
            "key": key, "label": label, "started": 1,
            "shown": false, "session": 1, "process": 2,
        })
    };
    let left = serde_json::json!([entry("abc-1", "SSH: left behind")]);
    fs::write(far.join("left.json"), left.to_string()).expect("write");
    let show = |view: &Entity<Workbench>, cx: &mut VisualTestContext| {
        open(view, cx, |this, window, cx| {
            this.show_left("box", window, cx);
        });
        wait_until(view, cx, |this| this.left_names().is_some());
        view.read_with(cx, |this, _| this.left_names())
            .expect("listed")
    };
    assert_eq!(show(&view, cx), ["SSH: left behind"]);

    // Ending asks and names what ends; Cancel is chosen at the start.
    let ask = |view: &Entity<Workbench>, cx: &mut VisualTestContext| {
        let bounds = cx.debug_bounds("end-left-0").expect("a button");
        cx.simulate_click(bounds.center(), Modifiers::none());
        cx.run_until_parked();
        view.read_with(cx, |this, _| this.asked()).expect("asked")
    };
    let asked = ask(&view, cx);
    for wanted in [
        "Terminate sessions",
        "SSH: left behind",
        "their output is lost",
    ] {
        assert!(asked.contains(wanted), "{wanted:?} in {asked}");
    }
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    assert!(!log().contains("end "), "{}", log());
    show(&view, cx);
    ask(&view, cx);
    cx.simulate_keystrokes("tab enter");
    wait_until(&view, cx, |_| log().contains("end abc-1"));
    wait_until(&view, cx, |this| this.left_names().is_some());
    cx.simulate_keystrokes("escape");

    // Closing the tab ends its session on the host.
    assert!(!log().contains(&format!("end {key}")));
    open(&view, cx, |this, window, cx| {
        let panes = this.tab().expect("a tab").layout.panes();
        this.close_panes(&panes, window, cx);
    });
    wait_until(&view, cx, |_| log().contains(&format!("end {key}")));
}

/// A connection that stays is a file here; `refuse` makes every login fail.
fn with_connections(fixture: &Fixture) {
    let master = fixture.root.join("master");
    let refuse = fixture.root.join("refuse");
    let script = format!(
        r#"#!/bin/sh
if [ "$1" = -O ]; then
    [ -e "{master}" ] || {{ echo "no connection" >&2; exit 255; }}
    [ "$2" = exit ] && rm "{master}"
    exit 0
fi
[ -e "{refuse}" ] && {{ echo "Permission denied (publickey,password)." >&2; exit 255; }}
case "$*" in *ControlMaster=auto*) : > "{master}" ;; esac
{body}"#,
        master = master.display(),
        refuse = refuse.display(),
        body = STAND_IN.trim_start_matches("#!/bin/sh\n"),
    );
    crate::stand_in::write(fixture.root.join("bin/ssh"), &script);
}

#[gpui_kit::test]
fn a_host_is_tested_connected_and_disconnected_and_its_questions_are_asked(
    cx: &mut TestAppContext,
) {
    use super::connect::Link;

    let fixture = Fixture::new("connections");
    with_connections(&fixture);
    let state = fixture.root.join("ssh-connected.json");
    let (view, cx) = fixture.window(cx);
    let listening = fixture.root.join("run");
    let (askpass, questions) =
        crate::askpass::Askpass::listen(&listening, fixture.root.join("bin/ask")).expect("listens");
    let socket = askpass.socket().to_owned();
    let keeping = crate::connections::Keeping {
        directory: listening,
        remembered: state.clone(),
        askpass,
    };
    open(&view, cx, |this, window, cx| {
        this.set_ssh_connections(keeping, questions, window, cx);
        this.ask_host(None, window, cx);
    });
    let told = |this: &Workbench| match &this.hosts.form {
        Some(super::HostForm::Host {
            tested: Some((_, Some(result))),
            ..
        }) => Some(result.clone()),
        _ => None,
    };

    // A test says what `ssh` said, and leaves no connection behind.
    cx.simulate_input("box");
    fs::write(fixture.root.join("refuse"), "").expect("write");
    click(cx, "host-test");
    wait_until(&view, cx, |this| told(this).is_some());
    let said = view.read_with(cx, |this, _| told(this));
    assert_eq!(
        said,
        Some(Err("Permission denied (publickey,password).".to_owned()))
    );
    fs::remove_file(fixture.root.join("refuse")).expect("removed");
    click(cx, "host-test");
    wait_until(&view, cx, |this| told(this) == Some(Ok(())));
    assert!(!fixture.root.join("master").exists());
    cx.simulate_keystrokes("enter");

    // Connected, it is remembered; disconnected, it no longer is.
    click(cx, "status-hosts");
    click(cx, "link-0");
    wait_until(&view, cx, |this| {
        this.link_of("box") == Some(Link::Connected)
    });
    assert_eq!(crate::connections::remembered(&state), ["box"]);
    click(cx, "link-0");
    wait_until(&view, cx, |this| {
        this.link_of("box") == Some(Link::Disconnected)
    });
    assert_eq!(crate::connections::remembered(&state), [""; 0]);
    assert!(!fixture.root.join("master").exists());

    // With a terminal of the host open, it asks first.
    click(cx, "link-0");
    wait_until(&view, cx, |this| {
        this.link_of("box") == Some(Link::Connected)
    });
    open(&view, cx, |this, window, cx| {
        this.close_host_form(window, cx);
        let remote = crate::remotes::Remote {
            host: "box".to_owned(),
            repository: fixture.repository.clone(),
            forward: Vec::new(),
        };
        this.open_on_host(&remote, &fixture.repository, window, cx);
        this.ask_disconnect_host("box", window, cx);
    });
    let asked = view.read_with(cx, |this, _| this.asked()).expect("asked");
    assert!(asked.contains("lose their connection: 1"), "{asked}");
    cx.simulate_keystrokes("enter");
    assert!(fixture.root.join("master").exists());

    // What `ssh` asks is shown, and the answer goes back to it alone.
    let secret = "correct horse 7c1f";
    let asks = |attempt, prompt: &str| {
        let (socket, prompt) = (socket.clone(), prompt.to_owned());
        std::thread::spawn(move || crate::askpass::ask(socket.as_os_str(), attempt, prompt))
    };
    let answered = asks(7, "Enter passphrase for key '/k': ");
    wait_until(&view, cx, |this| this.hosts.links.asking().is_some());
    cx.run_until_parked();
    cx.simulate_input(secret);
    click(cx, "askpass-answer");
    let answer = answered.join().expect("asked").expect("answered");
    assert_eq!(answer.as_deref(), Some(secret));

    // Cancelled, the same attempt is not asked again.
    let answered = asks(8, "me@box's password: ");
    wait_until(&view, cx, |this| this.hosts.links.asking().is_some());
    cx.run_until_parked();
    cx.simulate_keystrokes("escape");
    assert_eq!(answered.join().expect("asked").expect("answered"), None);
    let answered = asks(8, "me@box's password: ");
    cx.background_executor.allow_parking();
    wait_until(&view, cx, |_| answered.is_finished());
    assert_eq!(answered.join().expect("asked").expect("answered"), None);
    assert!(view.read_with(cx, |this, _| this.hosts.links.asking().is_none()));

    // Nothing of the answer is on disk.
    let found = Command::new("grep")
        .args(["-rqF", "--devices=skip", secret])
        .arg(&fixture.root)
        .status()
        .expect("grep");
    assert_eq!(found.code(), Some(1));
}

#[gpui_kit::test]
fn a_directory_of_a_host_is_picked_from_what_is_on_it(cx: &mut TestAppContext) {
    let fixture = Fixture::new("browsed");
    let (view, cx) = fixture.window(cx);
    let above = fixture.repository.parent().expect("in").to_owned();
    fs::write(above.join("notes"), "").expect("write");
    open(&view, cx, |this, window, cx| {
        this.ask_host_project("box", window, cx);
    });
    cx.simulate_input(&above.display().to_string());
    click(cx, "host-browse");
    wait_until(&view, cx, |this| this.browsed().is_some());
    let found = view
        .read_with(cx, |this, _| this.browsed())
        .expect("listed");
    assert_eq!(found.path, above.display().to_string());
    assert_eq!(
        found.entries,
        [("tool".to_owned(), true), ("notes".to_owned(), false)]
    );

    // The field filters what is listed, and Enter goes into the only folder that is left.
    cx.simulate_input("TOO");
    cx.simulate_keystrokes("enter");
    let inside = fixture.repository.display().to_string();
    wait_until(&view, cx, |this| {
        this.browsed().is_some_and(|found| found.path == inside)
    });
    click(cx, "parent-folder");
    wait_until(&view, cx, |this| {
        this.browsed()
            .is_some_and(|found| found == found_above(&above))
    });
    click(cx, "entry-0");
    wait_until(&view, cx, |this| {
        this.browsed().is_some_and(|found| found.path == inside)
    });
    click(cx, "select-folder");
    let typed = view.read_with(cx, |this, cx| match &this.hosts.form {
        Some(super::HostForm::Project { path, .. }) => path.read(cx).value().to_string(),
        _ => String::new(),
    });
    assert_eq!(typed, inside);
    cx.simulate_keystrokes("enter");
    wait_until(&view, cx, |this| this.hosts.form.is_none());
    assert_eq!(fixture.config().remotes[0].repository, fixture.repository);
}

fn found_above(above: &Path) -> super::browse::Directory {
    super::browse::Directory {
        path: above.display().to_string(),
        entries: vec![("tool".to_owned(), true), ("notes".to_owned(), false)],
    }
}

fn said_of_git(directory: &Path, arguments: &[&str]) -> String {
    let done = Command::new("git")
        .arg("-C")
        .arg(directory)
        .args(arguments)
        .output()
        .expect("git");
    String::from_utf8_lossy(&done.stdout).into_owned()
}

fn set_identity(repository: &Path) {
    for (key, value) in [
        ("user.name", "t"),
        ("user.email", "t@example.com"),
        ("commit.gpgsign", "false"),
        ("core.hooksPath", "none"),
    ] {
        git(repository, &["config", key, value]);
    }
}

fn shown(this: &Workbench, cx: &gpui_kit::App) -> Option<String> {
    this.host_view_holds(cx).map(|(_, content)| content)
}

fn open_files(view: &Entity<Workbench>, cx: &mut VisualTestContext, repository: &Path, file: &str) {
    let repository = repository.to_owned();
    let file = file.to_owned();
    open(view, cx, |this, window, cx| {
        this.open_host_file(("box".to_owned(), repository), file, None, window, cx);
    });
}

#[gpui_kit::test]
fn a_file_of_a_host_is_edited_and_nothing_there_is_overwritten_unasked(cx: &mut TestAppContext) {
    let fixture = Fixture::new("edited");
    let file = fixture.repository.join("read.me");
    fs::write(&file, "one\r\ntwo\r\n").expect("write");
    let (view, cx) = listing(&fixture, cx);
    open_files(&view, cx, &fixture.repository, "read.me");
    wait_until(&view, cx, |this| this.unsaved_drafts().is_some());

    cx.update(|window, cx| {
        view.update(cx, |this, cx| this.type_in_draft("zero\n", window, cx));
    });
    assert_eq!(
        view.read_with(cx, |this, cx| this.unsaved_on_hosts(cx).len()),
        1
    );
    // The window does not go with it unasked.
    open(&view, cx, |this, window, cx| {
        assert!(!this.may_close_window(window, cx));
    });
    let asked = view.read_with(cx, |this, _| this.asked()).expect("asked");
    assert!(asked.contains("read.me"), "{asked}");
    cx.simulate_keystrokes("enter");

    click(cx, "host-save");
    wait_until(&view, cx, |this| this.draft_said() == Some("Saved".into()));
    assert_eq!(
        fs::read_to_string(&file).expect("read"),
        "zero\r\none\r\ntwo\r\n"
    );
    assert_eq!(
        view.read_with(cx, |this, cx| this.unsaved_on_hosts(cx).len()),
        0
    );

    // What was written there meanwhile is asked about, and named.
    fs::write(&file, "theirs\n").expect("write");
    cx.update(|window, cx| {
        view.update(cx, |this, cx| this.type_in_draft("mine\n", window, cx));
    });
    click(cx, "host-save");
    wait_until(&view, cx, |this| this.asked().is_some());
    let asked = view.read_with(cx, |this, _| this.asked()).expect("asked");
    for wanted in [
        "Overwrite file",
        "Lines of the host that are lost: 1",
        "theirs",
    ] {
        assert!(asked.contains(wanted), "{wanted:?} in {asked}");
    }
    cx.simulate_keystrokes("enter");
    assert_eq!(fs::read_to_string(&file).expect("read"), "theirs\n");
    click(cx, "host-save");
    wait_until(&view, cx, |this| this.asked().is_some());
    cx.simulate_keystrokes("tab");
    cx.simulate_keystrokes("enter");
    wait_until(&view, cx, |this| this.draft_said() == Some("Saved".into()));
    let written = fs::read_to_string(&file).expect("read");
    assert!(written.starts_with("mine\r\n"), "{written:?}");
}

#[gpui_kit::test]
fn a_file_of_a_host_keeps_its_encoding_and_every_byte_that_was_not_edited(cx: &mut TestAppContext) {
    let fixture = Fixture::new("encoded");
    let file = fixture.repository.join("sjis.txt");
    // "日本語の文章です。" and "改行も残します。" in Shift_JIS with line ends of both kinds, and 0xED40, which the
    // encoder would spell otherwise.
    let japanese = b"\x93\xfa\x96\x7b\x8c\xea\x82\xcc\x95\xb6\x8f\xcd\x82\xc5\x82\xb7\x81\x42";
    let held = [
        japanese.as_slice(),
        b"\r\n\xed\x40\n\x89\xfc\x8d\x73\x82\xe0\x8e\x63\x82\xb5\x82\xdc\x82\xb7\x81\x42\r\nend",
    ]
    .concat();
    fs::write(&file, &held).expect("write");
    let (view, cx) = listing(&fixture, cx);
    open_files(&view, cx, &fixture.repository, "sjis.txt");
    wait_until(&view, cx, |this| this.unsaved_drafts().is_some());
    assert!(
        view.read_with(cx, shown)
            .expect("shown")
            .starts_with("日本語の文章です。\n")
    );

    cx.update(|window, cx| {
        view.update(cx, |this, cx| this.type_in_draft("zero\n", window, cx));
    });
    click(cx, "host-save");
    wait_until(&view, cx, |this| this.draft_said() == Some("Saved".into()));
    let written = [b"zero\r\n".as_slice(), &held].concat();
    assert_eq!(fs::read(&file).expect("read"), written);

    // A character that the encoding cannot hold stops the save, and the file stays.
    cx.update(|window, cx| {
        view.update(cx, |this, cx| this.type_in_draft("\u{1f600}\n", window, cx));
    });
    click(cx, "host-save");
    wait_until(&view, cx, |this| {
        this.draft_said()
            .is_some_and(|said| said.contains("Shift JIS"))
    });
    assert_eq!(fs::read(&file).expect("read"), written);
}

#[gpui_kit::test]
fn changes_on_a_host_are_staged_discarded_once_agreed_committed_and_pushed(
    cx: &mut TestAppContext,
) {
    let fixture = Fixture::new("committed");
    let repository = &fixture.repository;
    set_identity(repository);
    let origin = fixture.root.join("origin.git");
    git(
        repository,
        &["init", "-q", "--bare", &origin.display().to_string()],
    );
    git(
        repository,
        &["remote", "add", "origin", &origin.display().to_string()],
    );
    fs::write(repository.join("read.me"), "two\n").expect("write");
    fs::write(repository.join("new file"), "n\n").expect("write");
    let (view, cx) = listing(&fixture, cx);
    let remote = crate::remotes::Remote {
        host: "box".to_owned(),
        repository: repository.clone(),
        forward: Vec::new(),
    };
    open(&view, cx, |this, window, cx| {
        this.open_host_view(remote, repository.clone(), super::Tab::Changes, window, cx);
    });
    let holds =
        |this: &Workbench, cx: &gpui_kit::App| this.host_view_holds(cx).map(|(names, _)| names);
    wait_for_view(&view, cx, |this, app| {
        holds(this, app).is_some_and(|names| names.len() == 2)
    });
    let choose = |cx: &mut VisualTestContext, name: &str| {
        let names = view
            .read_with(cx, |this, app| holds(this, app))
            .expect("listed");
        let at = names
            .iter()
            .position(|n| n.ends_with(name))
            .expect("listed");
        click(cx, ["host-file-0", "host-file-1", "host-file-2"][at]);
        wait_for_view(&view, cx, |this, app| shown(this, app).is_some());
    };

    // Discarding a file that git does not have says that it is deleted, and waits.
    choose(cx, "new file");
    click(cx, "host-discard");
    wait_until(&view, cx, |this| this.asked().is_some());
    let asked = view.read_with(cx, |this, _| this.asked()).expect("asked");
    assert!(asked.contains("The file is deleted"), "{asked}");
    cx.simulate_keystrokes("escape");
    assert!(repository.join("new file").exists());

    choose(cx, "read.me");
    click(cx, "host-discard");
    wait_until(&view, cx, |this| this.asked().is_some());
    let asked = view.read_with(cx, |this, _| this.asked()).expect("asked");
    assert!(asked.contains("1 added and 1 removed lines"), "{asked}");
    cx.simulate_keystrokes("escape");

    click(cx, "host-stage");
    wait_until(&view, cx, |_| {
        said_of_git(repository, &["diff", "--cached", "--name-only"]) == "read.me\n"
    });
    wait_for_view(&view, cx, |this, app| {
        shown(this, app).is_some() && !this.host_working()
    });
    click(cx, "host-unstage");
    wait_until(&view, cx, |_| {
        said_of_git(repository, &["diff", "--cached", "--name-only"]).is_empty()
    });
    wait_for_view(&view, cx, |this, app| {
        shown(this, app).is_some() && !this.host_working()
    });

    choose(cx, "new file");
    click(cx, "host-discard");
    wait_until(&view, cx, |this| this.asked().is_some());
    // As in Orca, the button that discards has the focus.
    cx.simulate_keystrokes("enter");
    wait_until(&view, cx, |_| !repository.join("new file").exists());
    wait_for_view(&view, cx, |this, app| {
        !this.host_working() && holds(this, app).is_some_and(|names| names.len() == 1)
    });

    click(cx, "host-stage-all");
    wait_until(&view, cx, |_| {
        said_of_git(repository, &["diff", "--cached", "--name-only"]) == "read.me\n"
    });
    wait_for_view(&view, cx, |this, app| {
        shown(this, app).is_some() && !this.host_working()
    });
    cx.update(|window, cx| {
        view.update(cx, |this, cx| {
            this.type_commit_message("it's $(two)", window, cx);
        });
    });
    click(cx, "host-commit");
    wait_until(&view, cx, |_| {
        said_of_git(repository, &["log", "-1", "--format=%s"]) == "it's $(two)\n"
    });
    wait_for_view(&view, cx, |this, _| !this.host_working());
    click(cx, "host-push");
    wait_until(&view, cx, |_| {
        said_of_git(&origin, &["log", "-1", "--format=%s", "trunk"]) == "it's $(two)\n"
    });
}

#[gpui_kit::test]
fn files_of_a_workspace_on_a_host_are_searched_and_opened_by_name(cx: &mut TestAppContext) {
    let fixture = Fixture::new("searched");
    fs::create_dir_all(fixture.repository.join("deep")).expect("made");
    fs::write(fixture.repository.join("deep/found.txt"), "a\nthe needle\n").expect("write");
    let (view, cx) = listing(&fixture, cx);
    open_files(&view, cx, &fixture.repository, "read.me");
    wait_until(&view, cx, |this| this.unsaved_drafts().is_some());

    cx.simulate_keystrokes("ctrl-shift-f");
    cx.run_until_parked();
    cx.simulate_input("needle");
    cx.simulate_keystrokes("enter");
    wait_until(&view, cx, |this| {
        this.search.as_ref().is_some_and(|s| s.hits.len() == 1)
    });
    open(&view, cx, |this, window, cx| this.open_hit(0, window, cx));
    wait_for_view(&view, cx, |this, app| {
        shown(this, app).is_some_and(|text| text.contains("needle"))
    });

    open_files(&view, cx, &fixture.repository, "read.me");
    wait_for_view(&view, cx, |this, app| {
        shown(this, app).is_some_and(|text| text.contains("one"))
    });
    cx.simulate_keystrokes("ctrl-p");
    cx.run_until_parked();
    cx.simulate_input("found");
    wait_until(&view, cx, |this| this.palette_selection().is_some());
    std::thread::sleep(Duration::from_millis(500));
    cx.run_until_parked();
    cx.simulate_keystrokes("enter");
    wait_for_view(&view, cx, |this, app| {
        shown(this, app).is_some_and(|text| text.contains("needle"))
    });
}

fn wait_for_view(
    view: &Entity<Workbench>,
    cx: &VisualTestContext,
    done: impl Fn(&Workbench, &gpui_kit::App) -> bool,
) {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        cx.executor().run_until_parked();
        if view.read_with(cx, |this, app| done(this, app)) {
            return;
        }
        assert!(Instant::now() < deadline, "it did not happen");
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[gpui_kit::test]
fn a_file_dropped_on_a_terminal_of_a_host_is_copied_there_and_typed(cx: &mut TestAppContext) {
    let fixture = Fixture::new("host-drop");
    let given = fixture.root.join("given to it.txt");
    fs::write(&given, "content\n").expect("write");
    let (view, cx) = listing(&fixture, cx);
    let repository = fixture.repository.clone();
    open(&view, cx, |this, window, cx| {
        let remote = this.remotes[0].clone();
        this.open_on_host(&remote, &repository, window, cx);
    });
    let pane = view.read_with(cx, |this, _| this.active_view().expect("a pane").clone());
    cx.update(|window, cx| {
        let paths = [given.clone(), fixture.root.clone()];
        pane.update(cx, |pane, cx| pane.drop_files(&paths, window, cx));
    });
    let drops = fixture.repository.join(".orcxide/drops");
    let deadline = Instant::now() + Duration::from_secs(10);
    let shown = loop {
        cx.executor().run_until_parked();
        let shown = pane.read_with(cx, |pane, _| pane.screen_text().replace('\n', ""));
        if shown.contains("given to it.txt'") {
            break shown;
        }
        assert!(Instant::now() < deadline, "not typed: {shown:?}");
        std::thread::sleep(Duration::from_millis(10));
    };
    // What was typed is where it is on the host.
    let there = fs::read_dir(&drops)
        .expect("drops")
        .flatten()
        .map(|entry| entry.path().join("given to it.txt"))
        .find(|path| path.is_file())
        .expect("copied");
    assert_eq!(fs::read_to_string(&there).expect("read"), "content\n");
    assert!(shown.contains("/.orcxide/drops/"), "{shown}");
    // git does not see the copies.
    assert_eq!(said_of_git(&repository, &["status", "--porcelain"]), "");
}

/// An `ssh` to a host where the login shell of the user finds the stand-in agents.
const WITH_AGENTS: &str = r#"#!/bin/sh
while [ "$1" != "--" ]; do shift; done
shift 2
export SHELL="${0%/*}/login"
# As `sshd` names the terminal of a connection that has one.
if t=$(tty); then export SSH_TTY="$t"; else unset SSH_TTY; fi
[ $# -eq 0 ] && exec sh
exec sh -c "$1"
"#;

/// A Claude Code that keeps its conversation in a file and says where that is, as its hooks do.
const CLAUDE_AFAR: &str = r#"#!/bin/sh
f=$PWD/talk.jsonl
printf '\033[?2004h'
printf '%s\n' '{"type":"user","message":{"role":"user","content":"asked from afar"}}' > "$f"
hook() { "$ORCXIDE_CLI" hook from claude "$1"; }
printf '{"session_id":"afar","transcript_path":"%s"}' "$f" | hook Stop
read -r line
printf '%s\n' '{"type":"assistant","message":{"role":"assistant","content":[{"type":"text","text":"answered from afar"}]}}' >> "$f"
echo '{"prompt":"go on"}' | hook UserPromptSubmit
echo '{}' | hook Stop
sleep 30
"#;

#[gpui_kit::test]
fn an_agent_on_a_host_is_shown_as_chat_and_given_files_there(cx: &mut TestAppContext) {
    let fixture = Fixture::new("host-chat");
    let bin = fixture.root.join("bin");
    let host_home = fixture.root.join("host-home");
    crate::stand_in::write(bin.join("ssh"), &at_home(WITH_AGENTS, &host_home));
    crate::stand_in::write(bin.join("claude"), CLAUDE_AFAR);
    let path = bin.display();
    crate::stand_in::write(
        bin.join("login"),
        &format!("#!/bin/sh\nPATH=\"{path}:$PATH\" exec /bin/sh -c \"$2\"\n"),
    );
    let given = fixture.root.join("given.txt");
    fs::write(&given, "content\n").expect("write");
    let (view, cx) = listing(&fixture, cx);
    let status = fixture.root.join("status");
    fs::create_dir_all(&status).expect("directory");
    open(&view, cx, |this, window, cx| {
        this.status_directory = Some(status.clone());
        this.agents.default_surface = crate::config::Surface::Chat;
        let launches = this.chores().into_iter();
        let mut claude = launches.filter(|l| l.name.starts_with("SSH: claude on box"));
        this.start_agent(claude.next().expect("claude there"), window, cx);
    });
    let said = |this: &Workbench, text: &str| {
        let chat = this.chat.as_ref();
        chat.is_some_and(|chat| format!("{:?}", chat.messages).contains(text))
    };
    wait_until(&view, cx, |this| said(this, "asked from afar"));
    // What is attached is copied to the host, and named by where it is there.
    open(&view, cx, |this, _, cx| {
        this.attach(std::slice::from_ref(&given), cx);
    });
    wait_until(&view, cx, |this| {
        let attached = this.chat.as_ref().map(|chat| &chat.composer.attached);
        attached.is_some_and(|attached| !attached.is_empty())
    });
    let there = view.read_with(cx, |this, _| {
        this.chat.as_ref().expect("chat").composer.attached[0].clone()
    });
    assert!(
        there.starts_with(fixture.repository.join(".orcxide/drops")),
        "{there:?}"
    );
    assert_eq!(fs::read_to_string(&there).expect("copied"), "content\n");
    // Saying something brings the answer from there.
    open(&view, cx, |this, window, cx| this.say(false, window, cx));
    // The keys of a message follow one another after a while.
    cx.executor().advance_clock(Duration::from_secs(5));
    wait_until(&view, cx, |this| said(this, "answered from afar"));
    // The hooks of the host told the id of the conversation too, and ran what was put there for them.
    let session = view.read_with(cx, |this, _| {
        let pane = this.tab().expect("a tab").active;
        this.conversation_of(pane)
    });
    assert_eq!(session.as_deref(), Some("afar"));
    assert!(host_home.join(".orcxide-remote/hook-cli").is_file());
}

/// A Claude Code on a host that is done at once, and says which conversation it was asked to go on with.
const CLAUDE_AFAR_IDLE: &str = r#"#!/bin/sh
case "$*" in
*"--resume afar"*) echo 'went on there' ;;
*) f=$PWD/talk.jsonl
   : > "$f"
   printf '{"session_id":"afar","transcript_path":"%s"}' "$f" | "$ORCXIDE_CLI" hook from claude Stop ;;
esac
exec cat
"#;

#[gpui_kit::test]
fn an_idle_agent_on_a_host_is_stopped_and_goes_on_there_when_shown(cx: &mut TestAppContext) {
    let fixture = Fixture::new("host-asleep");
    let bin = fixture.root.join("bin");
    let host_home = fixture.root.join("host-home");
    crate::stand_in::write(bin.join("ssh"), &at_home(WITH_AGENTS, &host_home));
    crate::stand_in::write(bin.join("claude"), CLAUDE_AFAR_IDLE);
    let path = bin.display();
    crate::stand_in::write(
        bin.join("login"),
        &format!("#!/bin/sh\nPATH=\"{path}:$PATH\" exec /bin/sh -c \"$2\"\n"),
    );
    let (view, cx) = listing(&fixture, cx);
    let status = fixture.root.join("status");
    fs::create_dir_all(&status).expect("directory");
    open(&view, cx, |this, window, cx| {
        this.status_directory = Some(status.clone());
        let launches = this.chores().into_iter();
        let mut claude = launches.filter(|l| l.name.starts_with("SSH: claude on box"));
        this.start_agent(claude.next().expect("claude there"), window, cx);
    });
    let agent = view.read_with(cx, |this, _| this.tab().expect("a tab").active);
    let done = |this: &Workbench| {
        let file = this.panes[&agent].status_file.as_deref();
        file.and_then(crate::status::Status::read) == Some(crate::status::Status::Done)
    };
    wait_until(&view, cx, done);
    open(&view, cx, |this, window, cx| {
        this.hibernation.after = Some(Duration::ZERO);
        this.hibernation.confirm = Duration::ZERO;
        this.show_tab(0, window, cx);
        this.hibernate(window, cx);
        this.hibernate(window, cx);
    });
    assert!(view.read_with(cx, |this, _| this.panes[&agent].hibernated.is_some()));
    open(&view, cx, |this, window, cx| {
        this.hibernation.after = None;
        this.show_tab(1, window, cx);
    });
    wait_until(&view, cx, |this| this.panes[&agent].hibernated.is_none());
    let shown = view.read_with(cx, |this, _| this.panes[&agent].view.clone());
    let deadline = Instant::now() + Duration::from_secs(10);
    while !shown.read_with(cx, |view, _| view.screen_text().contains("went on there")) {
        let screen = shown.read_with(cx, |view, _| view.screen_text());
        assert!(Instant::now() < deadline, "not resumed: {screen:?}");
        cx.executor().run_until_parked();
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// A relay that also tells what `front.json` says is in front.
const RELAY_TELLING: &str = r#"#!/bin/sh
echo "$@" >> "$HOME/relay.log"
case $1 in
attach) exec sleep 30 ;;
list) echo '[]' ;;
front) cat "$HOME/front.json" ;;
esac
"#;

#[gpui_kit::test]
fn an_agent_typed_into_a_shell_of_a_host_is_stopped_only_while_it_is_in_front(
    cx: &mut TestAppContext,
) {
    let fixture = Fixture::new("host-typed-asleep");
    let (view, cx) = listing(&fixture, cx);
    let far = fixture.root.join("far");
    crate::stand_in::write(fixture.root.join("bin/ssh"), &at_home(STAND_IN, &far));
    let relay = fixture.root.join("orcxide-relay");
    crate::stand_in::write(&relay, RELAY_TELLING);
    let status = fixture.root.join("status");
    fs::create_dir_all(&status).expect("directory");
    let log = || fs::read_to_string(far.join("relay.log")).unwrap_or_default();
    let said = |event: &str, payload: &str| {
        use base64::Engine as _;
        let payload = base64::engine::general_purpose::STANDARD.encode(payload);
        format!("claude:{event}:{payload}")
    };
    open(&view, cx, |this, window, cx| {
        this.status_directory = Some(status.clone());
        this.set_relay(crate::relay::Relay::at(relay));
        let remote = this.remotes[0].clone();
        let path = remote.repository.clone();
        this.open_on_host(&remote, &path, window, cx);
    });
    wait_until(&view, cx, |_| log().contains("attach --key "));
    let shell = view.read_with(cx, |this, _| this.tab().expect("a tab").active);
    let key = view.read_with(cx, |this, _| {
        this.tab().and_then(|tab| tab.host.clone()?.session)
    });
    let key = key.expect("a key");
    let done = said("Stop", r#"{"session_id":"typed","cwd":"/srv/work"}"#);
    let sleep = |this: &mut Workbench,
                 window: &mut gpui_kit::Window,
                 cx: &mut gpui_kit::Context<Workbench>| {
        this.hibernation.after = Some(Duration::ZERO);
        this.hibernation.confirm = Duration::ZERO;
        this.hibernate(window, cx);
        this.hibernate(window, cx);
    };
    // The shell is what is in front: the agent was left without saying so.
    fs::write(far.join("front.json"), r#"[["sh","-l"]]"#).expect("write");
    open(&view, cx, |this, window, cx| {
        this.told_hook(shell, &done, window, cx);
        this.open_shell_tab(window, cx);
        sleep(this, window, cx);
    });
    wait_until(&view, cx, |this| this.panes[&shell].typed_there.is_none());
    assert!(view.read_with(cx, |this, _| this.panes[&shell].hibernated.is_none()));
    // It is there: its session on the host is ended, and it goes on as one that was started.
    fs::write(far.join("front.json"), r#"[["claude"]]"#).expect("write");
    open(&view, cx, |this, window, cx| {
        this.told_hook(shell, &done, window, cx);
        sleep(this, window, cx);
    });
    wait_until(&view, cx, |this| this.panes[&shell].hibernated.is_some());
    wait_until(&view, cx, |_| log().contains(&format!("end {key}")));
    let place = view.read_with(cx, |this, _| {
        let mut tabs = this.workspaces.iter().flat_map(|w| &w.tabs);
        tabs.find(|tab| tab.layout.panes().contains(&shell))
            .and_then(|tab| tab.host.clone())
            .expect("a host")
    });
    assert_eq!(place.agent.as_deref(), Some("claude"));
    assert_eq!(place.directory.as_deref(), Some(Path::new("/srv/work")));
}

/// Give the repository an `orca.yaml`, what it shares and copies, two directories and a branch.
fn asking_for_setup(repository: &Path) {
    let file = |name: &str, content: &str| {
        let path = repository.join(name);
        fs::create_dir_all(path.parent().expect("inside")).expect("directory");
        fs::write(path, content).expect("write");
    };
    file(
        "orca.yaml",
        r#"scripts:
  setup: echo "$ORCA_ROOT_PATH" > setup.ran
  archive: cp setup.ran "$ORCA_ROOT_PATH/../archived"
defaultTabs:
  - title: Server
    command: echo tab > tab.ran
worktree:
  sharedDirectories:
    - cache
    - ../outside
"#,
    );
    file(".worktreeinclude", "local.env\nread.me\n");
    file("app/a.txt", "a\n");
    file("docs/b.txt", "b\n");
    git(repository, &["add", "."]);
    git(repository, &["commit", "-qm", "two"]);
    git(repository, &["branch", "release"]);
    file(".git/info/exclude", "cache\nlocal.env\n*.ran\n");
    file("cache/kept", "kept\n");
    file("local.env", "secret\n");
}

#[gpui_kit::test]
fn a_workspace_on_a_host_is_set_up_as_its_repository_asks(cx: &mut TestAppContext) {
    let fixture = Fixture::new("host-setup");
    let repository = &fixture.repository;
    asking_for_setup(repository);

    let (view, cx) = listing(&fixture, cx);
    open(&view, cx, |this, window, cx| {
        let remote = this.remotes[0].clone();
        this.ask_host_worktree(remote, window, cx);
    });
    wait_until(&view, cx, |this| {
        this.host_dialog_choices()
            .is_some_and(|choices| choices.repository.is_some())
    });
    // A preset is made in the dialog, and chosen.
    press(cx, "preset-new");
    open(&view, cx, |this, window, cx| {
        this.fill_preset("Only the app", "app", window, cx);
    });
    press(cx, "preset-save");
    let chosen = view.read_with(cx, |this, _| {
        this.host_dialog_choices()
            .map(|c| (c.preset.clone(), c.presets.len()))
    });
    assert_eq!(chosen, Some((Some("Only the app".to_owned()), 1)));

    open(&view, cx, |this, window, cx| {
        this.focus_host_form(window, cx);
    });
    typed_and_entered(cx, "fix");
    wait_until(&view, cx, |this| this.hosts.form.is_none());
    let made = repository.with_file_name("tool-fix");
    // Sparse.
    assert!(made.join("app/a.txt").exists());
    assert!(!made.join("docs/b.txt").exists());
    // Linked and copied, and what is tracked or outside is left alone.
    assert_eq!(
        fs::read_link(made.join("cache")).expect("a link"),
        repository.join("cache")
    );
    assert_eq!(
        fs::read_to_string(made.join("local.env")).expect("copied"),
        "secret\n"
    );
    assert!(!repository.with_file_name("outside").exists());

    // Nothing of orca.yaml runs before it is accepted.
    wait_until(&view, cx, |this| this.host_commands_asked().is_some());
    let asked = view
        .read_with(cx, |this, _| this.host_commands_asked())
        .expect("asked");
    assert!(asked.contains("setup.ran"), "{asked}");
    assert!(!made.join("setup.ran").exists());
    open(&view, cx, |this, window, cx| {
        this.answer_prompt(true, window, cx);
    });
    let ran = |name: &str| {
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            if fs::read_to_string(made.join(name)).is_ok_and(|c| c.ends_with('\n')) {
                return fs::read_to_string(made.join(name)).expect(name);
            }
            assert!(Instant::now() < deadline, "{name} did not appear");
            std::thread::sleep(Duration::from_millis(10));
        }
    };
    assert_eq!(
        ran("setup.ran").trim_end(),
        repository.display().to_string()
    );
    assert_eq!(ran("tab.ran"), "tab\n");
    wait_until(&view, cx, |this| {
        this.hosts.listed[0].1.as_ref().is_ok_and(|w| w.len() == 2)
    });

    // The archive script changed nothing that was accepted, but it is another command: asked before it runs.
    ask_to_remove(&view, cx, &made);
    cx.simulate_keystrokes("tab enter");
    wait_until(&view, cx, |this| this.host_commands_asked().is_some());
    assert!(made.exists());
    open(&view, cx, |this, window, cx| {
        this.answer_prompt(true, window, cx);
    });
    wait_until(&view, cx, |this| {
        this.hosts.listed[0].1.as_ref().is_ok_and(|w| w.len() == 1)
    });
    assert!(!made.exists());
    assert!(repository.with_file_name("archived").exists());
    assert!(repository.join("cache/kept").exists());
}

#[gpui_kit::test]
fn a_workspace_on_a_host_stays_when_its_archive_script_fails(cx: &mut TestAppContext) {
    let fixture = Fixture::new("host-archive");
    let repository = &fixture.repository;
    fs::write(
        repository.join("orca.yaml"),
        "scripts:\n  archive: exit 3\n",
    )
    .expect("write");
    git(repository, &["add", "."]);
    git(repository, &["commit", "-qm", "two"]);
    let made = repository.with_file_name("tool-kept");
    let path = made.to_str().expect("UTF-8");
    git(repository, &["worktree", "add", "-q", "-b", "kept", path]);
    let (view, cx) = listing(&fixture, cx);

    ask_to_remove(&view, cx, &made);
    cx.simulate_keystrokes("tab enter");
    wait_until(&view, cx, |this| this.host_commands_asked().is_some());
    open(&view, cx, |this, window, cx| {
        this.answer_prompt(true, window, cx);
    });
    wait_until(&view, cx, |this| {
        this.asked()
            .is_some_and(|said| said.contains("the archive script failed"))
    });
    assert!(made.exists());
    // Removed without it only when that is asked for.
    cx.simulate_keystrokes("tab enter");
    wait_until(&view, cx, |this| {
        this.hosts.listed[0].1.as_ref().is_ok_and(|w| w.len() == 1)
    });
    assert!(!made.exists());
}

/// What the stand-in does in front of [`STAND_IN`] for a server that refuses to forward.
const REFUSES_FORWARDING: &str = r#"#!/bin/sh
export SSH_CONNECTION='10.0.0.1 50000 10.0.0.2 22'
case " $* " in
*' -W '*) echo 'channel 0: open failed: administratively prohibited: open failed' >&2; exit 255 ;;
esac
"#;

#[gpui_kit::test]
fn an_ssh_workspace_whose_host_does_not_take_its_pages_waits_for_a_choice(cx: &mut TestAppContext) {
    let fixture = Fixture::new("route-gate");
    let script = REFUSES_FORWARDING.to_owned() + STAND_IN.trim_start_matches("#!/bin/sh\n");
    let home = fixture.root.join("host-home");
    crate::stand_in::write(fixture.root.join("bin/ssh"), &at_home(&script, &home));
    fs::write(
        &fixture.user,
        format!(
            "[browser]\nprogram = \"false\"\n\n[[ssh_hosts]]\nlabel = \"box\"\nhost = \"box\"\n\n\
             [[remotes]]\nhost = \"box\"\nrepository = {:?}\n",
            fixture.repository
        ),
    )
    .expect("write");
    let (view, cx) = listing(&fixture, cx);
    open(&view, cx, |this, window, cx| {
        let remote = this.remotes[0].clone();
        let path = remote.repository.clone();
        this.open_on_host(&remote, &path, window, cx);
    });
    open(&view, cx, |this, window, cx| {
        assert!(this.browser_spot().routed);
        this.open_in_browser("http://localhost:3000/".to_owned(), window, cx);
    });
    let gated = |cx: &mut VisualTestContext| {
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            cx.run_until_parked();
            cx.update(|window, _| window.refresh());
            cx.run_until_parked();
            if cx.debug_bounds("browser-route-gate").is_some() {
                return;
            }
            assert!(Instant::now() < deadline, "no gate");
            std::thread::sleep(Duration::from_millis(10));
        }
    };
    gated(cx);
    assert!(cx.debug_bounds("route-anyway").is_some());
    click(cx, "route-retry");
    gated(cx);

    // Only a choice of the person has the pages loaded from this computer.
    click(cx, "route-locally");
    let chosen = fixture.config().browser;
    assert_eq!(chosen.ssh_workspaces_from_this_device, ["box"]);
    assert!(view.read_with(cx, |this, _| !this.browser_spot().routed));
    cx.update(|window, _| window.refresh());
    cx.run_until_parked();
    assert!(cx.debug_bounds("browser-route-gate").is_none());
    assert!(cx.debug_bounds("egress-local").is_some());
}

#[gpui_kit::test]
fn a_page_of_a_host_moves_to_another_workspace_of_that_host(cx: &mut TestAppContext) {
    let fixture = Fixture::new("host-page-move");
    let (view, cx) = listing(&fixture, cx);
    open(&view, cx, |this, window, cx| {
        let remote = this.remotes[0].clone();
        let path = remote.repository.clone();
        this.open_on_host(&remote, &path, window, cx);
    });
    let (host, here) = view.read_with(cx, |this, _| {
        let host = this.remotes[0].host.clone();
        (host, this.browser_key())
    });
    let there = crate::browser::tabs::ssh_key(&host, Some(Path::new("/srv/other")));
    open(&view, cx, |this, window, cx| {
        this.give_page_for_test("p", "http://localhost:3000/");
        // Only workspaces of its host are offered, and its own is not one of them.
        let offered = this.page_move_targets(cx);
        assert!(offered.iter().all(|(label, _)| label.starts_with("box")));
        // None of this computer takes it.
        this.move_page("p", "/somewhere", window, cx);
        assert_eq!(
            this.page_owner_for_test("p").as_deref(),
            Some(here.as_str())
        );
        this.move_page("p", &there, window, cx);
        assert_eq!(
            this.page_owner_for_test("p").as_deref(),
            Some(there.as_str())
        );
    });
}

#[gpui_kit::test]
fn a_file_of_a_host_is_downloaded_from_its_menu(cx: &mut TestAppContext) {
    let fixture = Fixture::new("host-download");
    let (view, cx) = listing(&fixture, cx);
    cx.run_until_parked();
    press(cx, "host-worktree-files-0-0");
    let to = fixture.root.join("saved");
    fs::write(&to, "before").expect("write");
    let row = cx.debug_bounds("host-file-0").expect("a file").center();
    cx.simulate_mouse_down(row, MouseButton::Right, Modifiers::default());
    cx.simulate_mouse_up(row, MouseButton::Right, Modifiers::default());
    cx.run_until_parked();
    cx.simulate_keystrokes("down down down down down down enter");
    let target = to.clone();
    cx.simulate_new_path_selection(|_| Some(target));
    wait_until(&view, cx, |this| {
        this.hosts
            .view
            .as_ref()
            .is_some_and(|view| view.downloaded.is_some())
    });
    assert_ne!(fs::read_to_string(&to).expect("saved"), "before");
    assert!(cx.debug_bounds("host-open-downloaded").is_some());
}

#[gpui_kit::test]
fn a_repository_is_cloned_on_a_host_under_a_folder_that_is_free(cx: &mut TestAppContext) {
    let fixture = Fixture::new("host-clone");
    let (view, cx) = fixture.window(cx);
    open(&view, cx, |this, window, cx| {
        this.ask_host(None, window, cx);
    });
    typed_and_entered(cx, "me@box");
    let parent = fixture.root.join("cloned here");
    // A folder of the name that the URL gives is in the way.
    fs::create_dir_all(parent.join("tool")).expect("directories");
    fs::write(parent.join("tool/kept"), "kept").expect("write");

    let url = fixture.repository.display().to_string();
    let typed_parent = parent.display().to_string();
    open(&view, cx, |this, window, cx| {
        this.ask_host_project("me@box", window, cx);
        this.set_host_clone(true, window, cx);
        let Some(super::HostForm::Project {
            clone: Some(fields),
            path,
            ..
        }) = &this.hosts.form
        else {
            panic!("no form to clone with");
        };
        let (field, path) = (fields.url.clone(), path.clone());
        field.update(cx, |field, cx| field.set_value(url, window, cx));
        path.update(cx, |path, cx| path.set_value(typed_parent, window, cx));
        this.clone_on_host(window, cx);
    });
    wait_until(&view, cx, |this| {
        matches!(
            &this.hosts.form,
            Some(super::HostForm::Project { clone: Some(fields), waiting: None, .. })
                if fields.folder.is_some()
        )
    });
    assert_eq!(
        fs::read_to_string(parent.join("tool/kept")).expect("read"),
        "kept"
    );

    open(&view, cx, |this, window, cx| this.clone_on_host(window, cx));
    wait_until(&view, cx, |this| this.hosts.form.is_none());
    assert!(parent.join("tool-2/read.me").exists());
    let remotes = fixture.config().remotes;
    assert_eq!(remotes.len(), 1);
    assert!(remotes[0].repository.ends_with("tool-2"), "{remotes:?}");
}

/// Choose the `steps`th item of the menu of the row `selector`.
fn choose_of(cx: &mut VisualTestContext, selector: &'static str, steps: usize) {
    cx.run_until_parked();
    cx.update(|window, _| window.refresh());
    cx.run_until_parked();
    let row = cx.debug_bounds(selector).expect(selector).center();
    cx.simulate_mouse_down(row, MouseButton::Right, Modifiers::default());
    cx.simulate_mouse_up(row, MouseButton::Right, Modifiers::default());
    cx.run_until_parked();
    for _ in 0..steps {
        cx.simulate_keystrokes("down");
    }
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
}

#[gpui_kit::test]
fn files_of_a_host_are_made_renamed_copied_and_deleted_once_agreed(cx: &mut TestAppContext) {
    const ROWS: [&str; 6] = [
        "host-file-0",
        "host-file-1",
        "host-file-2",
        "host-file-3",
        "host-file-4",
        "host-file-5",
    ];
    let fixture = Fixture::new("host-files-menu");
    let (view, cx) = listing(&fixture, cx);
    cx.run_until_parked();
    press(cx, "host-worktree-files-0-0");
    let there = fixture.repository.clone();
    let listed = |view: &Entity<Workbench>, cx: &VisualTestContext| holds(view, cx).0;
    let row = |view: &Entity<Workbench>, cx: &VisualTestContext, name: &str| {
        let names = listed(view, cx);
        ROWS[names.iter().position(|n| n == name).expect("listed")]
    };
    let idle = |view: &Entity<Workbench>, cx: &VisualTestContext, done: &dyn Fn() -> bool| {
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            cx.executor().run_until_parked();
            let free = view.read_with(cx, |this, _| {
                (this.hosts.view.as_ref()).is_some_and(|view| !view.working)
            });
            if free && done() {
                break;
            }
            assert!(
                Instant::now() < deadline,
                "it did not happen: {:?}",
                view.read_with(cx, |this, _| this.hosts.view.as_ref().map(|v| {
                    (
                        v.said.clone(),
                        v.working,
                        v.naming.is_some(),
                        v.files.clone(),
                    )
                }))
            );
            std::thread::sleep(Duration::from_millis(10));
        }
        wait_until(view, cx, Workbench::host_view_is_read);
    };

    // New File, typed in the tree.
    let first = row(&view, cx, "read.me");
    choose_of(cx, first, 1);
    cx.simulate_input("made.txt");
    cx.simulate_keystrokes("enter");
    idle(&view, cx, &|| there.join("made.txt").is_file());
    assert!(listed(&view, cx).contains(&"made.txt".to_owned()));

    // New Folder, which is listed although git knows nothing in it. A name that leads out is refused.
    let first = row(&view, cx, "made.txt");
    choose_of(cx, first, 2);
    cx.simulate_input("../out");
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    assert!(!fixture.repository.join("../out").exists());
    let first = row(&view, cx, "made.txt");
    choose_of(cx, first, 2);
    cx.simulate_input("empty");
    cx.simulate_keystrokes("enter");
    idle(&view, cx, &|| there.join("empty").is_dir());
    assert!(listed(&view, cx).contains(&"empty/".to_owned()));

    // Duplicate.
    let first = row(&view, cx, "made.txt");
    choose_of(cx, first, 5);
    idle(&view, cx, &|| true);
    let names = listed(&view, cx);
    assert!(names.contains(&"made copy.txt".to_owned()), "{names:?}");

    // Rename, with the stem chosen.
    let at = row(&view, cx, "made.txt");
    choose_of(cx, at, 7);
    cx.simulate_input("moved");
    cx.simulate_keystrokes("enter");
    idle(&view, cx, &|| there.join("moved.txt").is_file());
    assert!(!there.join("made.txt").exists());

    // Delete, of the empty folder: asked first.
    choose_of(cx, ROWS[0], 6);
    wait_until(&view, cx, |this| {
        this.asked()
            .is_some_and(|said| said.contains("This permanently deletes"))
    });
    assert!(there.join("empty").is_dir());
    click(cx, "delete");
    idle(&view, cx, &|| !there.join("empty").exists());
}

#[gpui_kit::test]
fn the_keys_of_the_explorer_work_in_the_tree_of_a_host(cx: &mut TestAppContext) {
    let fixture = Fixture::new("host-files-keys");
    fs::write(fixture.repository.join("two"), "2\n").expect("write");
    let (view, cx) = listing(&fixture, cx);
    cx.run_until_parked();
    press(cx, "host-worktree-files-0-0");
    let cursor = |view: &Entity<Workbench>, cx: &VisualTestContext| {
        view.read_with(cx, |this, _| {
            this.hosts.view.as_ref().and_then(|v| v.cursor.clone())
        })
    };
    press(cx, "host-file-0");
    let first = cursor(&view, cx).expect("a row");
    cx.simulate_keystrokes("down");
    assert_ne!(cursor(&view, cx), Some(first.clone()));
    cx.simulate_keystrokes("up");
    assert_eq!(cursor(&view, cx), Some(first));

    // Return renames, and Escape gives the keys back to the tree.
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    let naming = |view: &Entity<Workbench>, cx: &VisualTestContext| {
        view.read_with(cx, |this, _| {
            (this.hosts.view.as_ref()).is_some_and(|v| v.naming.is_some())
        })
    };
    assert!(naming(&view, cx));
    cx.simulate_keystrokes("escape");
    cx.run_until_parked();
    assert!(!naming(&view, cx));
    cx.simulate_keystrokes("delete");
    wait_until(&view, cx, |this| {
        this.asked()
            .is_some_and(|said| said.contains("This permanently deletes"))
    });
}

fn a_copy_is_filtered_with_its_project(
    view: &Entity<Workbench>,
    repository: &Path,
    cx: &mut VisualTestContext,
) {
    // The copy on the host is chosen as the project, not as one of its own.
    let chosen = cx.read_entity(view, |this, _| {
        let choices = this.filter_choices();
        (choices.projects.len(), choices.hosts.len())
    });
    assert_eq!(chosen, (1, 2));
    // Where the list is not grouped by project, leaving the project out leaves the copy out too.
    for (wanted, listed) in [
        ("/elsewhere".into(), false),
        (repository.to_path_buf(), true),
    ] {
        view.update(cx, |this, cx| {
            this.arrange_window(
                |view| {
                    view.list.group_by = GroupBy::None;
                    view.list.filters.projects = vec![wanted];
                },
                cx,
            );
        });
        cx.run_until_parked();
        assert_eq!(cx.debug_bounds("host-worktree-0-0").is_some(), listed);
    }
    view.update(cx, |this, cx| {
        this.arrange_window(
            |view| {
                view.list.group_by = GroupBy::Project;
                view.list.filters.projects.clear();
            },
            cx,
        );
    });
    cx.run_until_parked();
}

#[gpui_kit::test]
fn a_clone_on_a_host_is_the_project_and_a_new_workspace_goes_to_the_chosen_host(
    cx: &mut TestAppContext,
) {
    let fixture = Fixture::new("one-project");
    let origin = "https://example.org/o/tool.git";
    git(&fixture.repository, &["remote", "add", "origin", origin]);
    let far = fixture.root.join("far/tool");
    let (from, to) = (fixture.repository.to_string_lossy(), far.to_string_lossy());
    git(&fixture.root, &["clone", "-q", &from, &to]);
    // The same repository under another form of its address.
    let same = "git@example.org:o/tool";
    git(&far, &["remote", "set-url", "origin", same]);
    let projects = Projects::open(Places {
        registry: fixture.root.join("registry.json"),
        worktrees: fixture.root.join("workspaces"),
    })
    .expect("projects");
    projects.add(&fixture.repository).expect("add");
    let backend = Backend::Local(Some(Arc::new(projects)));
    let (view, cx) = fixture.window_of(backend, cx);
    open(&view, cx, |this, window, cx| {
        this.ask_host(None, window, cx);
    });
    typed_and_entered(cx, "me@box");
    open(&view, cx, |this, window, cx| {
        this.ask_host_project("me@box", window, cx);
    });
    typed_and_entered(cx, &far.display().to_string());
    wait_until(&view, cx, |this| {
        let remote = this.remotes.first();
        remote.is_some_and(|remote| this.project_of_remote(remote).is_some())
    });
    let repository = view.read_with(cx, |this, _| this.project_paths()[0].clone());
    let on_host = |cx: &VisualTestContext| {
        cx.read_entity(&view, |this, _| {
            this.preferred_remote(&repository).is_some()
        })
    };
    // Following the workspace that is shown, which is here.
    assert!(!on_host(cx));
    cx.run_until_parked();
    assert!(cx.debug_bounds("host-worktree-0-0").is_some());
    a_copy_is_filtered_with_its_project(&view, &repository, cx);
    // The list spans two hosts now, so each workspace says which it is on, until "Host" is not asked for.
    assert!(cx.debug_bounds("host-badge-0-0").is_some());
    assert!(cx.debug_bounds("card-host-0").is_some());
    view.update(cx, |this, cx| {
        this.arrange_window(
            |view| view.cards.toggle(super::super::card::Property::Host),
            cx,
        );
    });
    cx.run_until_parked();
    assert!(cx.debug_bounds("host-badge-0-0").is_none());
    assert!(cx.debug_bounds("card-host-0").is_none());

    // "Run on" goes from the dialog here to that of the host, and back, with the name.
    let asked = repository.clone();
    open(&view, cx, |this, window, cx| {
        this.start_workspace(asked, window, cx);
    });
    assert!(view.read_with(cx, |this, _| this.hosts.form.is_none()));
    cx.simulate_input("topic");
    click(cx, "run-on-1");
    let typed = cx.read_entity(&view, |this, cx| match &this.hosts.form {
        Some(super::HostForm::Worktree { name, .. }) => name.read(cx).value().to_string(),
        _ => String::new(),
    });
    assert_eq!(typed, "topic");
    click(cx, "run-on-0");
    assert!(view.read_with(cx, |this, _| this.hosts.form.is_none()));
    cx.simulate_keystrokes("escape");

    // The setting chooses the host where the project is there.
    for (chosen, expected) in [("ssh:me@box", true), ("ssh:gone", false), ("local", false)] {
        open(&view, cx, |this, window, cx| {
            let key = "workspaces.default_host";
            this.put_setting(key, Some(chosen.into()), window, cx);
        });
        assert_eq!(fixture.config().workspaces.default_host, chosen);
        assert_eq!(on_host(cx), expected, "{chosen}");
    }
    open(&view, cx, |this, window, cx| {
        this.put_setting(
            "workspaces.default_host",
            Some("ssh:me@box".into()),
            window,
            cx,
        );
    });
    let asked = repository.clone();
    open(&view, cx, |this, window, cx| {
        this.start_workspace(asked, window, cx);
    });
    assert!(view.read_with(cx, |this, _| {
        matches!(this.hosts.form, Some(super::HostForm::Worktree { .. }))
    }));
}

#[gpui_kit::test]
fn an_issue_is_worked_on_in_a_workspace_of_a_host_which_keeps_its_link(cx: &mut TestAppContext) {
    use super::items::ForHost;

    let fixture = Fixture::new("host-item");
    let (view, cx) = listing(&fixture, cx);
    let issue = orcxide_core::Link {
        source: orcxide_core::LinkSource::Issue,
        key: "#7".to_owned(),
        url: "https://github.com/o/tool/issues/7".to_owned(),
    };
    open(&view, cx, |this, window, cx| {
        let remote = this.remotes[0].clone();
        let item = ForHost {
            link: issue.clone(),
            title: "Make it quicker".to_owned(),
            draft: String::new(),
        };
        this.ask_host_item(remote, item, window, cx);
    });
    wait_until(&view, cx, |this| {
        this.host_dialog_choices()
            .is_some_and(|choices| choices.repository.is_some())
    });
    assert!(cx.debug_bounds("host-item").is_some());
    open(&view, cx, |this, window, cx| {
        this.focus_host_form(window, cx);
    });
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    wait_until(&view, cx, |this| this.hosts.form.is_none());
    let made = fixture
        .repository
        .with_file_name("tool-issue-7-Make-it-quicker");
    wait_until(&view, cx, |this| this.host_link("box", &made).is_some());
    // It is kept beside the settings, and read again.
    open(&view, cx, |this, _, _| {
        this.hosts.kept_links.clear();
        this.read_kept_host_links();
        assert_eq!(this.host_link("box", &made), Some(issue.clone()));
    });
}

#[gpui_kit::test]
fn every_new_host_of_the_ssh_config_is_added_at_once(cx: &mut TestAppContext) {
    let fixture = Fixture::new("add-all");
    let (view, cx) = fixture.window(cx);
    let home = fixture.root.join("home");
    fs::create_dir_all(home.join(".ssh")).expect("directory");
    fs::write(home.join(".ssh/config"), "Host web db\n").expect("write");
    open(&view, cx, |this, window, cx| {
        this.ssh_home = Some(home.clone());
        this.ask_host(None, window, cx);
    });
    click(cx, "add-all-configured");
    assert!(view.read_with(cx, |this, _| this.hosts.form.is_none()));
    let hosts = fixture.config().ssh_hosts;
    let labels: Vec<&str> = hosts.iter().map(|host| host.label.as_str()).collect();
    assert_eq!(labels, ["web", "db"]);
    // What is added already is not offered again.
    open(&view, cx, |this, window, cx| {
        this.ask_host(None, window, cx);
    });
    assert!(cx.debug_bounds("add-all-configured").is_none());
}

#[gpui_kit::test]
fn a_removed_host_is_left_out_of_add_all_until_it_is_restored(cx: &mut TestAppContext) {
    let fixture = Fixture::new("restore-removed");
    let (view, cx) = fixture.window(cx);
    let home = fixture.root.join("home");
    fs::create_dir_all(home.join(".ssh")).expect("directory");
    fs::write(home.join(".ssh/config"), "Host web db\n").expect("write");
    open(&view, cx, |this, window, cx| {
        this.ssh_home = Some(home.clone());
        this.ask_host(None, window, cx);
    });
    click(cx, "add-all-configured");
    let labels = || {
        let hosts = fixture.config().ssh_hosts;
        hosts.into_iter().map(|host| host.label).collect::<Vec<_>>()
    };
    open(&view, cx, |this, window, cx| {
        this.ask_host_removal("db", window, cx);
    });
    cx.simulate_keystrokes("tab enter");
    cx.run_until_parked();
    assert_eq!(labels(), ["web"]);
    assert_eq!(fixture.config().removed_ssh_hosts, ["db"]);
    open(&view, cx, |this, window, cx| {
        this.ask_host(None, window, cx);
    });
    assert!(cx.debug_bounds("add-all-configured").is_none());
    // The names are asked about before they come back.
    click(cx, "restore-removed-hosts");
    assert_eq!(labels(), ["web"]);
    cx.simulate_keystrokes("tab enter");
    cx.run_until_parked();
    assert_eq!(labels(), ["web", "db"]);
    assert_eq!(fixture.config().removed_ssh_hosts, Vec::<String>::new());
}

#[gpui_kit::test]
fn picked_hosts_are_removed_at_once_after_they_were_named(cx: &mut TestAppContext) {
    let fixture = Fixture::new("remove-many");
    let (view, cx) = fixture.window(cx);
    let home = fixture.root.join("home");
    fs::create_dir_all(home.join(".ssh")).expect("directory");
    fs::write(home.join(".ssh/config"), "Host web db cache\n").expect("write");
    open(&view, cx, |this, window, cx| {
        this.ssh_home = Some(home.clone());
        this.ask_host(None, window, cx);
    });
    click(cx, "add-all-configured");
    let labels = || {
        let hosts = fixture.config().ssh_hosts;
        hosts.into_iter().map(|host| host.label).collect::<Vec<_>>()
    };
    open(&view, cx, |this, window, cx| {
        this.show_connections(window, cx);
    });
    assert!(cx.debug_bounds("remove-hosts").is_none());
    click(cx, "pick-host-0");
    click(cx, "pick-host-1");
    click(cx, "remove-hosts");
    let asked = view.read_with(cx, |this, _| {
        format!("{:?}", this.confirmation.as_ref().expect("asked").lines)
    });
    assert!(asked.contains("web") && asked.contains("db"), "{asked}");
    assert!(!asked.contains("cache"), "{asked}");
    // Nothing is lost by the key that is pressed out of habit.
    cx.simulate_keystrokes("enter");
    cx.run_until_parked();
    assert_eq!(labels(), ["web", "db", "cache"]);
    open(&view, cx, |this, window, cx| {
        this.show_connections(window, cx);
    });
    click(cx, "pick-host-0");
    click(cx, "select-all-hosts");
    click(cx, "clear-hosts");
    assert!(cx.debug_bounds("remove-hosts").is_none());
    click(cx, "pick-host-0");
    click(cx, "pick-host-1");
    click(cx, "remove-hosts");
    cx.simulate_keystrokes("tab enter");
    cx.run_until_parked();
    assert_eq!(labels(), ["cache"]);
    assert_eq!(fixture.config().removed_ssh_hosts, ["web", "db"]);
}
