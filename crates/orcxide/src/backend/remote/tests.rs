use std::collections::BTreeMap;
use std::os::unix::net::UnixListener;
use std::path::PathBuf;
use std::thread;

use orcxide_core::{Details, Project, ProjectGroup, ProjectMember, Repository, RepositorySettings};
use orcxide_protocol::{
    ClientMessage, Frame, RuntimeDirectory, ServerMessage, VERSION, read_frame, write_frame,
};

use super::{Client, FORGOTTEN, Made};
use crate::i18n::tr;

/// A daemon that says every change is made, and lists what `keeps` says.
fn daemon(name: &str, keeps: Vec<Project>) -> (Client, PathBuf) {
    let root = std::env::temp_dir().join(format!("orcxide-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).expect("directory");
    let directory = RuntimeDirectory::new(root.clone());
    let listener = UnixListener::bind(directory.socket()).expect("socket");
    thread::spawn(move || {
        let (mut stream, _) = listener.accept().expect("a client");
        while let Ok(Some(Frame::Message(payload))) = read_frame(&mut stream) {
            let answer = match Frame::parse(&payload).expect("a message") {
                ClientMessage::Hello { .. } => ServerMessage::Hello { version: VERSION },
                ClientMessage::Projects { request } => ServerMessage::Projects {
                    request,
                    projects: keeps.clone(),
                },
                ClientMessage::SetDetails { request, path, .. } => ServerMessage::Changed {
                    request,
                    path,
                    notice: None,
                },
                ClientMessage::ConfigureRepository {
                    request,
                    repository,
                    ..
                } => ServerMessage::Changed {
                    request,
                    path: repository,
                    notice: None,
                },
                other => panic!("not asked: {other:?}"),
            };
            write_frame(&mut stream, &Frame::message(&answer)).expect("answered");
        }
    });
    (Client::connect(&directory).expect("connected"), root)
}

fn project(details: Details, settings: RepositorySettings) -> Project {
    Project {
        repository: Repository {
            path: PathBuf::from("/repo"),
            name: "repo".to_owned(),
            folder: false,
            settings,
        },
        worktrees: Vec::new(),
        details: BTreeMap::from([(PathBuf::from("/child"), details)]),
        problem: None,
        task_folders: BTreeMap::new(),
    }
}

fn nested() -> Details {
    Details {
        parent: Some(PathBuf::from("/repo")),
        ..Details::default()
    }
}

fn grouped() -> RepositorySettings {
    RepositorySettings {
        group: Some(ProjectGroup {
            folder: None,
            id: "g".to_owned(),
            name: "web".to_owned(),
        }),
        ..RepositorySettings::default()
    }
}

fn set_parent(client: &Client) -> Result<Made, String> {
    client.change(|request| ClientMessage::SetDetails {
        request,
        path: PathBuf::from("/child"),
        details: nested(),
    })
}

fn set_group(client: &Client) -> Result<Made, String> {
    client.change(|request| ClientMessage::ConfigureRepository {
        request,
        repository: PathBuf::from("/repo"),
        name: "repo".to_owned(),
        settings: Box::new(grouped()),
    })
}

#[test]
fn an_older_daemon_that_drops_the_parent_and_the_group_is_told_of() {
    let forgetting = project(Details::default(), RepositorySettings::default());
    let (client, root) = daemon("older", vec![forgetting]);
    assert_eq!(set_parent(&client), Err(tr(FORGOTTEN).to_owned()));
    assert_eq!(set_group(&client), Err(tr(FORGOTTEN).to_owned()));
    let _ = std::fs::remove_dir_all(root);
}

fn set_members(client: &Client) -> Result<Made, String> {
    client.change(|request| ClientMessage::ConfigureRepository {
        request,
        repository: PathBuf::from("/repo"),
        name: "repo".to_owned(),
        settings: Box::new(with_members()),
    })
}

fn with_members() -> RepositorySettings {
    RepositorySettings {
        members: vec![ProjectMember {
            path: PathBuf::from("/other"),
            ..ProjectMember::default()
        }],
        ..RepositorySettings::default()
    }
}

#[test]
fn an_older_daemon_that_drops_the_members_is_told_of() {
    let forgetting = project(Details::default(), RepositorySettings::default());
    let (client, root) = daemon("members-older", vec![forgetting]);
    assert_eq!(set_members(&client), Err(tr(FORGOTTEN).to_owned()));
    let _ = std::fs::remove_dir_all(root);
    let (client, root) = daemon("members", vec![project(Details::default(), with_members())]);
    assert_eq!(set_members(&client), Ok((PathBuf::from("/repo"), None)));
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn a_daemon_that_keeps_them_is_not() {
    let (client, root) = daemon("keeping", vec![project(nested(), grouped())]);
    assert_eq!(set_parent(&client), Ok((PathBuf::from("/child"), None)));
    assert_eq!(set_group(&client), Ok((PathBuf::from("/repo"), None)));
    let _ = std::fs::remove_dir_all(root);
}
