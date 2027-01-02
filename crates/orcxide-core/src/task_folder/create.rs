// Making a task folder follows Orca (https://github.com/stablyai/orca), commit 7873f6ff7468:
//   src/main/runtime/workspaces/task-folder/project-worktree-companion-members.ts
//   src/main/runtime/workspaces/task-folder/plain-folder-task-folder.ts
//   src/main/runtime/workspaces/task-folder/plain-folder-task-folder-plan.ts
//   src/main/runtime/workspaces/task-folder/task-folder-git.ts
//   src/main/runtime/workspaces/task-folder/task-folder-remote-base.ts
//   src/main/runtime/workspaces/task-folder/task-folder-initial-commits.ts
//   src/main/runtime/workspaces/task-folder/task-folder-include-copy.ts
//   src/main/runtime/workspaces/task-folder/link-nested-companion.ts
// Copyright (c) 2026 Lovecast Inc. MIT License: see licenses/orca-MIT.txt.

//! Making a task folder. What was made before a failure is taken away again.

use std::collections::BTreeSet;
use std::fs;
use std::io;
use std::os::unix::fs::MetadataExt as _;
use std::path::{Component, Path, PathBuf};

use super::{MANIFEST, MemberCheckout, Plan, Planned, TaskFolder, loose};
use crate::branch_prefix::{BranchPrefix, prefixed};
use crate::config::{self, RepositoryConfig};
use crate::creation::{self, Before, Job, Watched};
use crate::git::{Error, Git, Local};
use crate::worktree::{self, NewWorktree, Worktree, slug};

/// How many names are tried for the folder of a project that is a plain folder.
const ATTEMPTS: usize = 100;

const fn invalid(said: String) -> Error {
    Error::Invalid(said)
}

/// A name that `git` cannot take for an option.
fn safe(value: &str, what: &str) -> Result<String, Error> {
    let value = value.trim();
    if value.is_empty() || value.starts_with('-') || value.contains('\0') {
        return Err(invalid(format!("Invalid git {what}: {value}")));
    }
    Ok(value.to_owned())
}

fn has_ref(repository: &Path, name: &str) -> bool {
    Local
        .run(repository, &["show-ref", "--verify", "--quiet", name])
        .is_ok()
}

fn has_commit(repository: &Path, name: &str) -> bool {
    let commit = format!("{name}^{{commit}}");
    let arguments = [
        "rev-parse",
        "--verify",
        "--quiet",
        "--end-of-options",
        &commit,
    ];
    Local.run(repository, &arguments).is_ok()
}

fn has_branch(repository: &Path, branch: &str) -> bool {
    has_ref(repository, &format!("refs/heads/{branch}"))
}

/// The refs a base name can mean, in the order they are tried.
fn candidates(name: &str, remote: &str) -> Vec<String> {
    let name = name.trim();
    if name.is_empty() || name.starts_with('-') || name.contains('\0') {
        return Vec::new();
    }
    let on_remote = format!("{remote}/{name}");
    if name.starts_with("refs/") || name.starts_with(&format!("{remote}/")) {
        vec![name.to_owned()]
    } else if name.contains('/') {
        vec![name.to_owned(), on_remote]
    } else {
        vec![on_remote, name.to_owned()]
    }
}

/// The default branch of `remote`, as it is recorded here or as the remote says it.
fn remote_default(repository: &Path, remote: &str) -> Option<String> {
    let head = format!("refs/remotes/{remote}/HEAD");
    if let Ok(found) = Local.run(repository, &["symbolic-ref", "--quiet", &head]) {
        let found = found.trim().strip_prefix("refs/remotes/")?;
        if has_commit(repository, found) {
            return Some(found.to_owned());
        }
    }
    // Only a configured remote is asked: the name is free text.
    let url = format!("remote.{remote}.url");
    Local.run(repository, &["config", "--get", &url]).ok()?;
    let said = Local
        .run(repository, &["ls-remote", "--symref", remote, "HEAD"])
        .ok()?;
    let branch = said
        .lines()
        .find_map(|line| line.strip_prefix("ref: refs/heads/")?.split('\t').next())?;
    fetch(&Local, repository, remote, branch).ok()?;
    Some(format!("{remote}/{branch}"))
}

fn fetch(git: &dyn Git, repository: &Path, remote: &str, branch: &str) -> Result<(), Error> {
    let into = format!("+refs/heads/{branch}:refs/remotes/{remote}/{branch}");
    let arguments = ["fetch", "--quiet", "--no-tags", "--", remote, &into];
    git.run(repository, &arguments).map(drop)
}

/// Where the new branch of a member starts, and what could not be refreshed for it.
struct Start {
    /// `None` is the `HEAD` of the repository.
    point: Option<String>,
    /// The base that was named, which is kept with the checkout.
    base: Option<String>,
}

fn stale(member: &str, base: &str) -> String {
    format!(
        "Could not refresh {base} in \"{member}\". Using the cached base, which may be out of date."
    )
}

/// The base of a member: what the user says for this workspace, else what was asked for all of it, else what the
/// project says.
fn start_of(
    git: &dyn Git,
    member: &Planned,
    chosen: Option<&str>,
    requested: Option<&str>,
    refresh: bool,
    warnings: &mut Vec<String>,
) -> Result<Start, Error> {
    let repository = &member.source;
    let remote = safe(member.remote.as_deref().unwrap_or("origin"), "remote")?;
    let chosen = chosen.map(str::trim).filter(|c| !c.is_empty());
    let by_default = member.remote.as_ref().map(|_| format!("{remote}/HEAD"));
    let configured = member
        .base
        .clone()
        .or_else(|| worktree::chosen_base_ref(repository))
        .or_else(|| by_default.clone());
    // A base that was chosen for this member stands alone.
    let tried: Vec<String> = chosen
        .map_or([requested, configured.as_deref()], |c| [Some(c), None])
        .into_iter()
        .flatten()
        .flat_map(|name| candidates(name, &remote))
        .collect();
    for name in tried {
        let name = if Some(&name) == by_default.as_ref() {
            remote_default(repository, &remote).unwrap_or(name)
        } else {
            name
        };
        let branch = name.strip_prefix("refs/remotes/").unwrap_or(&name);
        let on_remote = branch
            .strip_prefix(&format!("{remote}/"))
            .filter(|_| has_ref(repository, &format!("refs/remotes/{branch}")));
        if !has_commit(repository, &name) {
            continue;
        }
        if refresh
            && let Some(on_remote) = on_remote
            && on_remote != "HEAD"
            && fetch(git, repository, &remote, on_remote).is_err()
        {
            warnings.push(stale(&member.name, &name));
        }
        return Ok(Start {
            point: Some(name.clone()),
            base: Some(name),
        });
    }
    if let Some(required) = chosen.or(configured.as_deref()) {
        return Err(invalid(format!(
            "Base branch \"{required}\" was not found in project member \"{}\"",
            member.name
        )));
    }
    let point = refresh
        .then(|| refreshed_upstream(member, warnings))
        .flatten();
    Ok(Start { point, base: None })
}

/// The refreshed upstream of a member with no named base, unless its `HEAD` has commits of its own.
fn refreshed_upstream(member: &Planned, warnings: &mut Vec<String>) -> Option<String> {
    #[allow(
        clippy::literal_string_with_formatting_args,
        reason = "a revision of git"
    )]
    let arguments = ["rev-parse", "--symbolic-full-name", "@{upstream}"];
    let upstream = Local.run(&member.source, &arguments).ok()?;
    let upstream = upstream.trim().to_owned();
    let (remote, branch) = upstream.strip_prefix("refs/remotes/")?.split_once('/')?;
    let refreshed = fetch(&Local, &member.source, remote, branch).is_ok();
    let ancestor = ["merge-base", "--is-ancestor", "HEAD", &upstream];
    Local.run(&member.source, &ancestor).ok()?;
    if !refreshed {
        warnings.push(stale(&member.name, &upstream));
    }
    Some(upstream)
}

/// Refuse a member without a commit: no branch can be made there.
fn check_commits(member: &Planned) -> Result<(), Error> {
    if has_commit(&member.source, "HEAD") {
        return Ok(());
    }
    let arguments = ["rev-list", "-1", "--branches", "--remotes", "--tags"];
    if !Local.run(&member.source, &arguments)?.trim().is_empty() {
        return Ok(());
    }
    Err(invalid(format!(
        "No local commits in \"{}\". Fetch existing history, make an initial commit, or leave these repositories out of the workspace and retry.",
        member.name
    )))
}

/// The `.git` file of a checkout, to know it again.
fn marker(checkout: &Path) -> (Option<PathBuf>, Option<u64>) {
    let arguments = ["rev-parse", "--absolute-git-dir"];
    let directory = Local.run(checkout, &arguments).ok();
    let directory = directory.map(|d| PathBuf::from(d.trim_end_matches('\n')));
    let inode = fs::symlink_metadata(checkout.join(".git"))
        .ok()
        .map(|found| found.ino());
    (directory, inode)
}

/// What the repository names to be in its new worktrees; its links and copies are never written over what is there.
fn carry(source: &Path, checkout: &Path) {
    for problem in config::carry_over(source, checkout, &[]) {
        eprintln!("orcxide: {problem}");
    }
    let Ok(said) = RepositoryConfig::load(source) else {
        return;
    };
    for entry in &said.include {
        if let Err(error) = include(source, checkout, entry) {
            eprintln!("orcxide: {entry}: {error}");
        }
    }
}

/// Copy one file of `worktree.include`: only a regular file that stays inside both, and never over another.
fn include(source: &Path, checkout: &Path, entry: &str) -> io::Result<()> {
    let relative = Path::new(entry.strip_prefix("./").unwrap_or(entry));
    let plain = relative
        .components()
        .all(|part| matches!(part, Component::Normal(name) if name != ".git"));
    if !plain {
        return Ok(());
    }
    let (source, checkout) = (source.canonicalize()?, checkout.canonicalize()?);
    let from = source.join(relative);
    let into = checkout.join(relative);
    if !fs::symlink_metadata(&from).is_ok_and(|f| f.is_file())
        || !from.canonicalize()?.starts_with(&source)
        || fs::symlink_metadata(&into).is_ok()
    {
        return Ok(());
    }
    let Some(parent) = into.parent() else {
        return Ok(());
    };
    fs::create_dir_all(parent)?;
    if !parent.canonicalize()?.starts_with(&checkout) {
        return Ok(());
    }
    fs::copy(from, into).map(drop)
}

/// The way from the directory `from` to `to`.
fn relative(from: &Path, to: &Path) -> PathBuf {
    let shared = from
        .components()
        .zip(to.components())
        .take_while(|(a, b)| a == b)
        .count();
    let up = from.components().skip(shared).map(|_| Component::ParentDir);
    up.chain(to.components().skip(shared)).collect()
}

/// Where a repository is inside the project's own, and left out of it, lead there to the new checkout of it. The
/// checkout itself stays outside, so that removing the project's cannot delete it.
fn link_nested(anchor_source: &Path, anchor: &Path, source: &Path, checkout: &Path) {
    let Ok(inside) = source.strip_prefix(anchor_source) else {
        return;
    };
    let plain = inside
        .components()
        .all(|part| matches!(part, Component::Normal(name) if !name.eq_ignore_ascii_case(".git")));
    let Some(path) = inside.to_str().filter(|p| plain && !p.is_empty()) else {
        return;
    };
    let ignored = ["check-ignore", "-q", "--", path];
    let literal = format!(":(literal){path}");
    let tracked = ["ls-files", "-z", "--", &literal];
    if Local.run(anchor, &ignored).is_err()
        || Local
            .run(anchor, &tracked)
            .map_or(true, |found| !found.is_empty())
    {
        return;
    }
    let mut parent = anchor.to_owned();
    for part in inside.parent().into_iter().flat_map(Path::components) {
        parent.push(part);
        let made = fs::create_dir(&parent);
        let real = fs::symlink_metadata(&parent).is_ok_and(|f| f.is_dir());
        if !real {
            eprintln!(
                "orcxide: {} could not be linked: {made:?}",
                inside.display()
            );
            return;
        }
    }
    let link = anchor.join(inside);
    // What is there already stays.
    let _ = std::os::unix::fs::symlink(relative(&parent, checkout), link);
}

/// What was made, to be taken away when what follows fails.
#[derive(Default)]
struct Made {
    /// Checkouts with their repository and the branch that was made for them.
    checkouts: Vec<(PathBuf, PathBuf, String)>,
    links: Vec<PathBuf>,
}

impl Made {
    fn undo(&self, root: &Path) {
        for link in &self.links {
            let _ = fs::remove_file(link);
        }
        for (repository, checkout, branch) in self.checkouts.iter().rev() {
            let Some(checkout) = checkout.to_str() else {
                continue;
            };
            let remove = ["worktree", "remove", "--force", "--", checkout];
            if Local.run(repository, &remove).is_ok() && !branch.is_empty() {
                let _ = Local.run(repository, &["branch", "-D", "--", branch]);
            }
        }
        // The root is new, made for this and holding nothing but what is named above.
        let _ = fs::remove_dir_all(root);
    }
}

/// Check out a new branch of `member` at `checkout`, from `start`.
fn check_out(
    git: &dyn Git,
    member: &Planned,
    checkout: &Path,
    branch: &str,
    start: &Start,
    made: &mut Made,
) -> Result<MemberCheckout, Error> {
    let Some(path) = checkout.to_str() else {
        return Err(invalid("the path is not UTF-8".to_owned()));
    };
    if let Some(parent) = checkout.parent() {
        fs::create_dir_all(parent)?;
    }
    let mut add = vec!["worktree", "add", "--no-track", "-b", branch, "--", path];
    add.extend(start.point.as_deref());
    let from = start.point.as_deref().unwrap_or("HEAD");
    let before = Before::see(&member.source, checkout, branch, Some(from));
    let added = git.run(&member.source, &add);
    if git.cancelled() {
        before.take_back();
        return Err(creation::stopped());
    }
    added?;
    made.checkouts.push((
        member.source.clone(),
        checkout.to_owned(),
        branch.to_owned(),
    ));
    if let Some(base) = &start.base {
        let remote = base.strip_prefix("refs/remotes/").unwrap_or(base);
        if remote.ends_with(&format!("/{branch}"))
            && has_ref(&member.source, &format!("refs/remotes/{remote}"))
        {
            let to = format!("--set-upstream-to={remote}");
            let _ = Local.run(checkout, &["branch", &to]);
        }
    }
    carry(&member.source, checkout);
    let (git_directory, marker_inode) = marker(checkout);
    Ok(MemberCheckout {
        name: member.name.clone(),
        folder: false,
        source: member.source.clone(),
        checkout: checkout.to_owned(),
        relative: PathBuf::new(),
        branch: Some(branch.to_owned()),
        base: start.base.clone(),
        git_directory,
        marker_inode,
        branch_created: true,
    })
}

/// Link a member that is a plain folder. Where no link can be made, the folder itself is named.
fn link_folder(member: &Planned, at: &Path, made: &mut Made) -> MemberCheckout {
    let linked = at
        .parent()
        .is_some_and(|parent| fs::create_dir_all(parent).is_ok())
        && std::os::unix::fs::symlink(&member.source, at).is_ok();
    if linked {
        made.links.push(at.to_owned());
    }
    MemberCheckout {
        name: member.name.clone(),
        folder: true,
        source: member.source.clone(),
        checkout: if linked {
            at.to_owned()
        } else {
            member.source.clone()
        },
        ..MemberCheckout::default()
    }
}

/// The companions, each at its relative path below `root`, and what is to be warned of.
fn companions(
    git: &dyn Git,
    plan: &Plan,
    places: &[PathBuf],
    root: &Path,
    request: &NewWorktree,
    branches: &[String],
    made: &mut Made,
) -> Result<(Vec<MemberCheckout>, Vec<String>), Error> {
    let mut members = Vec::new();
    let mut warnings = Vec::new();
    for ((member, place), branch) in plan.companions.iter().zip(places).zip(branches) {
        let at = root.join(place);
        let mut checkout = if member.folder {
            link_folder(member, &at, made)
        } else {
            let chosen = request.member_bases.get(&member.source).map(String::as_str);
            // What was asked for the workspace is the base of the project's own; a plain folder has none.
            let requested = request.start.as_deref().filter(|_| plan.anchor.folder);
            let refresh = request.update_base;
            let start = start_of(git, member, chosen, requested, refresh, &mut warnings)?;
            check_out(git, member, &at, branch, &start, made)?
        };
        checkout.relative.clone_from(place);
        members.push(checkout);
    }
    Ok((members, warnings))
}

fn write_manifest(folder: &TaskFolder) -> Result<(), Error> {
    let bytes =
        serde_json::to_vec_pretty(folder).map_err(|error| Error::Invalid(error.to_string()))?;
    let mut file = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(folder.root.join(MANIFEST))?;
    io::Write::write_all(&mut file, &bytes)?;
    Ok(())
}

/// Make the task folder of a project that is a repository, at `root`. Its own checkout is the workspace.
///
/// # Errors
///
/// When a name is taken, a base is not found, or `git` refuses; nothing is left then.
pub fn beside_project(
    repository: &Path,
    plan: &Plan,
    request: &NewWorktree,
    root: &Path,
    job: &Job,
) -> Result<(Worktree, TaskFolder), Error> {
    let git = Watched(job);
    let name = slug(&request.name);
    if name.is_empty() {
        return Err(invalid("the name has no letter or digit".to_owned()));
    }
    if fs::symlink_metadata(root).is_ok() {
        return Err(invalid(format!("{} exists already", root.display())));
    }
    let branch = match &request.branch {
        Some(branch) => safe(branch, "branch")?,
        None => prefixed(&Local, repository, &request.prefix, true, &name)?,
    };
    // Everything that can be refused is refused before anything is made.
    for member in plan.companions.iter().filter(|m| !m.folder) {
        check_commits(member)?;
        if has_branch(&member.source, &branch) {
            return Err(invalid(format!(
                "Branch \"{branch}\" already exists in \"{}\". Choose a different branch name.",
                member.name
            )));
        }
    }
    let mut wanted = request.clone();
    wanted.branch = Some(branch.clone());
    let mut warnings = Vec::new();
    if wanted.start.is_none() {
        let chosen = request.member_bases.get(&plan.anchor.source);
        wanted.start = match chosen.map(|c| c.trim()).filter(|c| !c.is_empty()) {
            Some(chosen) => {
                let start = start_of(&git, &plan.anchor, Some(chosen), None, false, &mut warnings)?;
                start.point
            }
            None => plan.anchor.base.clone(),
        };
    }
    let created = !has_branch(repository, &branch);
    let at = root.join(&plan.anchor.segment);
    fs::create_dir_all(root)?;
    let mut made = Made::default();
    let result = (|| {
        let worktree = worktree::create_at(&git, repository, &wanted, &at)?;
        let kept = if created {
            branch.clone()
        } else {
            String::new()
        };
        made.checkouts
            .push((repository.to_owned(), worktree.path.clone(), kept));
        carry_included(repository, &worktree.path);
        let (git_directory, marker_inode) = marker(&worktree.path);
        let mut members = vec![MemberCheckout {
            name: plan.anchor.name.clone(),
            folder: false,
            source: repository.to_owned(),
            checkout: worktree.path.clone(),
            relative: PathBuf::from(&plan.anchor.segment),
            branch: Some(branch.clone()),
            base: wanted.start.clone(),
            git_directory,
            marker_inode,
            branch_created: created,
        }];
        let places: Vec<PathBuf> = plan
            .companions
            .iter()
            .map(|member| PathBuf::from(&member.segment))
            .collect();
        let branches = vec![branch.clone(); places.len()];
        let (others, warned) =
            companions(&git, plan, &places, root, request, &branches, &mut made)?;
        members.extend(others);
        warnings.extend(warned);
        for member in members.iter().skip(1).filter(|m| !m.folder) {
            link_nested(repository, &worktree.path, &member.source, &member.checkout);
        }
        let folder = TaskFolder {
            root: root.to_owned(),
            project: repository.to_owned(),
            branch: branch.clone(),
            members,
            linked: Vec::new(),
            warning: (!warnings.is_empty()).then(|| warnings.join(" ")),
        };
        if job.cancelled() {
            return Err(creation::stopped());
        }
        write_manifest(&folder)?;
        Ok((worktree, folder))
    })();
    if result.is_err() {
        made.undo(root);
    }
    result
}

/// Only `worktree.include`: [`worktree::create_at`] has carried the rest.
fn carry_included(source: &Path, checkout: &Path) {
    let Ok(said) = RepositoryConfig::load(source) else {
        return;
    };
    for entry in &said.include {
        if let Err(error) = include(source, checkout, entry) {
            eprintln!("orcxide: {entry}: {error}");
        }
    }
}

/// Where each companion goes below the root of a plain folder's task folder: where it is in the folder, or else
/// beside the others.
fn places_in(anchor: &Path, members: &[Planned]) -> Vec<PathBuf> {
    let mut used: Vec<PathBuf> = Vec::new();
    for member in members {
        let overlaps = |candidate: &Path| {
            used.iter()
                .any(|taken| taken.starts_with(candidate) || candidate.starts_with(taken))
        };
        let inside = member.source.strip_prefix(anchor).ok();
        let preferred = inside
            .filter(|path| !path.as_os_str().is_empty())
            .map_or_else(|| PathBuf::from(&member.segment), Path::to_owned);
        let base = if overlaps(&preferred) {
            PathBuf::from(&member.segment)
        } else {
            preferred
        };
        let mut candidate = base.clone();
        let mut suffix = 2;
        while overlaps(&candidate) {
            let mut name = base.clone().into_os_string();
            name.push(format!("-{suffix}"));
            candidate = PathBuf::from(name);
            suffix += 1;
        }
        used.push(candidate);
    }
    used
}

/// Make the task folder of a project that is a plain folder, in `directory`. The task folder is the workspace.
///
/// # Errors
///
/// As [`beside_project`].
pub fn of_folder(
    project: &Path,
    plan: &Plan,
    request: &NewWorktree,
    directory: &Path,
    job: &Job,
) -> Result<(PathBuf, TaskFolder), Error> {
    let name = slug(&request.name);
    if name.is_empty() {
        return Err(invalid("the name has no letter or digit".to_owned()));
    }
    let repositories: Vec<&Planned> = plan.companions.iter().filter(|m| !m.folder).collect();
    for member in &repositories {
        check_commits(member)?;
    }
    fs::create_dir_all(directory)?;
    let asked = request
        .branch
        .as_deref()
        .map(|b| safe(b, "branch"))
        .transpose()?;
    let mut taken = 0;
    let mut suffix = 1;
    let (root, branches) = loop {
        let candidate = if suffix == 1 {
            name.clone()
        } else {
            format!("{name}-{suffix}")
        };
        suffix += 1;
        let root = directory.join(candidate.to_lowercase());
        // Making it claims it, so that two never share a root.
        match fs::create_dir(&root) {
            Ok(()) => {}
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists && suffix < 10_000 => {
                continue;
            }
            Err(error) => return Err(error.into()),
        }
        let branches = branches_of(&plan.companions, asked.as_deref(), request, &candidate);
        let branches = match branches {
            Ok(branches) => branches,
            Err(error) => {
                let _ = fs::remove_dir(&root);
                return Err(error);
            }
        };
        let busy = plan
            .companions
            .iter()
            .zip(&branches)
            .find(|(member, branch)| !member.folder && has_branch(&member.source, branch));
        let Some((_, busy)) = busy else {
            break (root, branches);
        };
        let _ = fs::remove_dir(&root);
        taken += 1;
        if taken == ATTEMPTS || asked.is_some() {
            return Err(invalid(format!(
                "Branch \"{busy}\" already exists locally."
            )));
        }
    };
    let mut made = Made::default();
    let result = (|| {
        let git = Watched(job);
        let places = places_in(project, &plan.companions);
        let (members, mut warnings) =
            companions(&git, plan, &places, &root, request, &branches, &mut made)?;
        let used: BTreeSet<PathBuf> = places.iter().cloned().collect();
        let (linked, failed) = loose::link(project, &root, &used);
        made.links.extend(linked.iter().map(|path| root.join(path)));
        if failed {
            warnings.push(
                "Orca couldn’t link some files outside Git to this workspace. Open them in the project folder."
                    .to_owned(),
            );
        }
        let branch = members.iter().find_map(|member| member.branch.clone());
        let folder = TaskFolder {
            root: root.clone(),
            project: project.to_owned(),
            branch: branch.unwrap_or_default(),
            members,
            linked,
            warning: (!warnings.is_empty()).then(|| warnings.join(" ")),
        };
        if job.cancelled() {
            return Err(creation::stopped());
        }
        write_manifest(&folder)?;
        Ok(folder)
    })();
    match result {
        Ok(folder) => Ok((root, folder)),
        Err(error) => {
            made.undo(&root);
            Err(error)
        }
    }
}

/// The branch each member gets: the prefix can differ with the repository.
fn branches_of(
    members: &[Planned],
    asked: Option<&str>,
    request: &NewWorktree,
    name: &str,
) -> Result<Vec<String>, Error> {
    let first = members.iter().find(|m| !m.folder);
    members
        .iter()
        .map(|member| {
            if let Some(asked) = asked {
                return Ok(asked.to_owned());
            }
            // A plain folder has no name of a user: that of the first repository is taken.
            let of = match request.prefix {
                BranchPrefix::GitUsername => first,
                _ => Some(member),
            };
            let of = of.map_or(member.source.as_path(), |m| m.source.as_path());
            prefixed(&Local, of, &request.prefix, true, name)
        })
        .collect()
}
