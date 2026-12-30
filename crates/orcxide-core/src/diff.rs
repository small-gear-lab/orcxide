//! What was changed in a workspace.

use crate::large_diff::{MAX_DIFF_LINES, large_diff};
use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use crate::git::{Error, Git, Local};
use crate::history::CommitId;
use crate::submodule::{self, Place};
use crate::text_encoding::{self, Reading};

/// The tree without files, to compare with where there is no commit yet.
pub const EMPTY_TREE: &str = "4b825dc642cb6eb9a060e54bf8d69288fbee4904";
/// How many lines a patch may have and still have all of its file around the changes.
const LINES: usize = 5000;
/// How many lines of patches are read for all files at once.
const ALL_LINES: usize = 40_000;
/// More lines around the changes than a file may have to be drawn.
const ALL_CONTEXT: &str = "--unified=200000";

/// What the files are compared with.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Scope {
    /// The last commit.
    #[default]
    Uncommitted,
    /// Where the branch left the one it was made from.
    Branch,
    /// Where the branch left its upstream; as [`Scope::Branch`] when it has none.
    Upstream,
    /// What one commit changed, without what is in the files now.
    Commit(CommitId),
    /// A file inside a submodule, of what is staged in the workspace or of what is not; see [`crate::submodule`].
    /// Only for one file, not for a list.
    Inside { staged: bool },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChangedFile {
    /// From the top of the workspace.
    pub path: String,
    /// `A`, `M`, `D` or `?` for a file git does not know yet.
    pub status: char,
    /// Absent for a file that is not text.
    pub lines: Option<(usize, usize)>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LineKind {
    /// Where a changed part starts.
    Part,
    Same,
    Added,
    Removed,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiffLine {
    pub kind: LineKind,
    pub old: Option<u32>,
    pub new: Option<u32>,
    pub text: String,
}

/// The top of the checkout of `directory`.
///
/// # Errors
///
/// When `git` fails, or `directory` is in no checkout.
pub fn top_of(directory: &Path) -> Result<PathBuf, Error> {
    top(&Local, directory)
}

fn top(git: &dyn Git, directory: &Path) -> Result<PathBuf, Error> {
    let top = git.run(directory, &["rev-parse", "--show-toplevel"])?;
    Ok(PathBuf::from(top.trim_end_matches('\n')))
}

/// The branch of the remote's default, or else that of the main worktree. When that is the branch of `top` itself,
/// a comparison with it shows nothing: then the usual names of a default branch are tried.
fn base_branch(git: &dyn Git, top: &Path) -> Result<String, Error> {
    if let Some(chosen) = crate::compare_base::chosen(git, top) {
        return Ok(chosen);
    }
    let remote = [
        "symbolic-ref",
        "--quiet",
        "--short",
        "refs/remotes/origin/HEAD",
    ];
    if let Ok(found) = git.run(top, &remote) {
        return Ok(found.trim().to_owned());
    }
    let worktrees = git.run(top, &["worktree", "list", "--porcelain"])?;
    let main = worktrees
        .split("\n\n")
        .next()
        .and_then(|main| main.lines().find_map(|l| l.strip_prefix("branch ")))
        .unwrap_or("HEAD");
    let current = git
        .run(top, &["symbolic-ref", "--quiet", "HEAD"])
        .unwrap_or_default();
    if main == current.trim() {
        let usual = [
            "refs/remotes/origin/main",
            "refs/remotes/origin/master",
            "refs/heads/main",
            "refs/heads/master",
        ];
        let exists = |name: &&str| {
            *name != main
                && git
                    .run(top, &["rev-parse", "--verify", "--quiet", name])
                    .is_ok()
        };
        if let Some(name) = usual.into_iter().find(exists) {
            return Ok(name.to_owned());
        }
    }
    Ok(main.to_owned())
}

/// The branch the work of `directory` is compared with.
///
/// # Errors
///
/// When `git` fails, or `directory` is in no repository.
pub fn comparison_base(directory: &Path) -> Result<String, Error> {
    compared_with(&Local, &top(&Local, directory)?)
}

/// What the branch is compared with: the chosen base, else the one of its pull request, else the one worked out.
fn compared_with(git: &dyn Git, top: &Path) -> Result<String, Error> {
    if crate::compare_base::chosen(git, top).is_none()
        && let Some(base) = crate::compare_base::reviewed(git, top)
    {
        return Ok(base);
    }
    base_branch(git, top)
}

/// The revisions `git diff` is given: one to compare the files with, or the two ends of a commit.
fn against(git: &dyn Git, top: &Path, scope: Scope) -> Result<Vec<String>, Error> {
    if let Scope::Commit(commit) = scope {
        let commit = commit.as_str();
        let parent = format!("{commit}^");
        let parent = git.run(top, &["rev-parse", "--verify", "--quiet", &parent]);
        // The first commit has none.
        let parent = parent.map_or_else(|_| EMPTY_TREE.to_owned(), |p| p.trim().to_owned());
        return Ok(vec![parent, commit.to_owned()]);
    }
    if git
        .run(top, &["rev-parse", "--verify", "--quiet", "HEAD"])
        .is_err()
    {
        return Ok(vec![EMPTY_TREE.to_owned()]);
    }
    match scope {
        Scope::Uncommitted | Scope::Commit(_) | Scope::Inside { .. } => Ok(vec!["HEAD".to_owned()]),
        Scope::Branch | Scope::Upstream => {
            let followed_ref = [
                "rev-parse",
                "--verify",
                "--quiet",
                "--abbrev-ref",
                "@{upstream}",
            ];
            // A base that was chosen for the workspace stands before the upstream, as in Orca.
            let followed = (scope == Scope::Upstream
                && crate::compare_base::chosen(git, top).is_none())
            .then(|| git.run(top, &followed_ref).ok())
            .flatten();
            let base = match followed {
                Some(followed) => followed.trim().to_owned(),
                None => compared_with(git, top)?,
            };
            let left = git.run(top, &["merge-base", &base, "HEAD"])?;
            Ok(vec![left.trim().to_owned()])
        }
    }
}

/// Where `path` of the workspace at `top` is compared, in what `scope` compares.
fn located(git: &dyn Git, top: &Path, scope: Scope, path: &str) -> Result<Place, Error> {
    if let Scope::Inside { staged } = scope {
        return submodule::place(git, top, path, staged);
    }
    Ok(Place {
        top: top.to_path_buf(),
        ends: against(git, top, scope)?,
        path: path.to_owned(),
        prefix: String::new(),
    })
}

/// The old side of a file as `scope` compares it, with `\n` for every line end. Empty for a file that is new.
///
/// # Errors
///
/// When the directory is no checkout or git cannot be run.
pub fn old_text(
    directory: &Path,
    scope: Scope,
    path: &str,
    reading: Reading,
) -> Result<String, Error> {
    let top = top(&Local, directory)?;
    let at = located(&Local, &top, scope, path)?;
    let Some(base) = at.ends.first() else {
        return Ok(String::new());
    };
    let name = format!("{base}:{}", at.path);
    if Local.run(&at.top, &["cat-file", "-e", &name]).is_err() {
        return Ok(String::new());
    }
    let bytes = Local.output(&at.top, &["cat-file", "blob", &name])?;
    Ok(text_encoding::decode(&bytes, reading).map_or_else(
        || String::from_utf8_lossy(&bytes).replace("\r\n", "\n"),
        |(text, _)| text,
    ))
}

/// `git diff` of `paths` between `ends`.
fn between(
    git: &dyn Git,
    top: &Path,
    options: &[&str],
    ends: &[String],
    paths: &[&str],
    reading: Reading,
) -> Result<String, Error> {
    let ends: Vec<&str> = ends.iter().map(String::as_str).collect();
    diff(
        git,
        top,
        &[options, &ends, &["--"], paths].concat(),
        reading,
    )
}

/// Run `git diff` without the programs a repository may set up to show differences.
fn diff(git: &dyn Git, top: &Path, arguments: &[&str], reading: Reading) -> Result<String, Error> {
    let fixed = [
        "--no-optional-locks",
        "diff",
        "--no-color",
        "--no-ext-diff",
        "--no-textconv",
        "--no-renames",
        "--src-prefix=a/",
        "--dst-prefix=b/",
    ];
    let patch = git.output(top, &[&fixed, arguments].concat())?;
    Ok(patch_text(patch, reading))
}

/// The text of a patch of one file, whose lines are in the encoding of the file. As in Orca, what a side of it is in
/// is told from that side alone: a change can be one of the encoding.
fn patch_text(patch: Vec<u8>, reading: Reading) -> String {
    let patch = match String::from_utf8(patch) {
        Ok(patch) => return patch,
        Err(error) => error.into_bytes(),
    };
    let lines = || patch.split_inclusive(|&byte| byte == b'\n');
    // The lines of the parts follow the first `@@`.
    let body = || lines().skip_while(|line| !line.starts_with(b"@@"));
    let side = |mark: u8| {
        let held: Vec<u8> = body()
            .filter(|line| matches!(line.first(), Some(&first) if first == mark || first == b' '))
            .flat_map(|line| &line[1..])
            .copied()
            .collect();
        text_encoding::decode(&held, reading).map(|(_, form)| form.encoding)
    };
    let (old, new) = (side(b'-'), side(b'+'));
    let mut in_body = false;
    let mut text = String::new();
    for line in lines() {
        in_body |= line.starts_with(b"@@");
        let encoding = match line.first() {
            Some(b'-') if in_body => old,
            Some(b'+' | b' ') if in_body => new,
            _ => None,
        };
        match encoding.and_then(|encoding| text_encoding::decode_line(&line[1..], encoding)) {
            Some(decoded) => {
                text.push(char::from(line[0]));
                text.push_str(&decoded);
            }
            None => text.push_str(&String::from_utf8_lossy(line)),
        }
    }
    text
}

/// The files that differ, by path.
///
/// # Errors
///
/// When `git` fails, as it does outside of a repository.
pub fn changed_files(directory: &Path, scope: Scope) -> Result<Vec<ChangedFile>, Error> {
    changed_files_with(&Local, directory, scope)
}

/// [`changed_files`], asked of `git`.
///
/// # Errors
///
/// As [`changed_files`].
pub fn changed_files_with(
    git: &dyn Git,
    directory: &Path,
    scope: Scope,
) -> Result<Vec<ChangedFile>, Error> {
    let top = top(git, directory)?;
    let base = against(git, &top, scope)?;
    let mut files = differing(git, &top, &base)?;
    if !matches!(scope, Scope::Commit(_)) {
        files.extend(unknown(git, &top)?);
    }
    files.sort_by(|a, b| a.path.cmp(&b.path));
    Ok(files)
}

/// The files that git knows and that differ between `ends`.
pub fn differing(git: &dyn Git, top: &Path, ends: &[String]) -> Result<Vec<ChangedFile>, Error> {
    let statuses = between(
        git,
        top,
        &["--name-status", "-z"],
        ends,
        &[],
        Reading::default(),
    )?;
    let counts = between(
        git,
        top,
        &["--numstat", "-z"],
        ends,
        &[],
        Reading::default(),
    )?;
    let lines_of = |path: &str| {
        counts.split('\0').find_map(|record| {
            let mut fields = record.splitn(3, '\t');
            let (added, removed) = (fields.next()?, fields.next()?);
            (fields.next()? == path).then(|| added.parse().ok().zip(removed.parse().ok()))?
        })
    };
    let mut files = Vec::new();
    let mut fields = statuses.split('\0');
    while let (Some(status), Some(path)) = (fields.next(), fields.next()) {
        files.push(ChangedFile {
            path: path.to_owned(),
            status: status.chars().next().unwrap_or('M'),
            lines: lines_of(path),
        });
    }
    Ok(files)
}

/// The files that git does not know yet.
pub fn unknown(git: &dyn Git, top: &Path) -> Result<Vec<ChangedFile>, Error> {
    let new = git.run_lossy(top, &["ls-files", "--others", "--exclude-standard", "-z"])?;
    let mut files = Vec::new();
    for path in new.split('\0').filter(|p| !p.is_empty()) {
        // A text in any encoding has lines; what holds a NUL is binary.
        // Among more new files than are listed, the rest is not read.
        let text = if git.counts_new_files() && files.len() < crate::CHANGES_LIMIT {
            git.content(&top.join(path))?
                .filter(|bytes| !bytes.contains(&0))
        } else {
            None
        };
        files.push(ChangedFile {
            path: path.to_owned(),
            status: '?',
            lines: text.map(|text| (text.split_inclusive(|&byte| byte == b'\n').count(), 0)),
        });
    }
    Ok(files)
}

/// The changed parts of one file; nothing for a file that is not text.
///
/// # Errors
///
/// When `git` fails.
pub fn file_diff(
    directory: &Path,
    scope: Scope,
    file: &ChangedFile,
) -> Result<Vec<DiffLine>, Error> {
    let git = &Local;
    let top = top(git, directory)?;
    if file.status == '?' {
        let text = git.text(&top.join(&file.path))?.unwrap_or_default();
        return Ok((1..)
            .zip(text.lines().take(LINES))
            .map(|(number, line)| DiffLine {
                kind: LineKind::Added,
                old: None,
                new: Some(number),
                text: line.to_owned(),
            })
            .collect());
    }
    let base = against(git, &top, scope)?;
    let path = format!(":(literal){}", file.path);
    let options = ["--unified=3"];
    let reading = Reading::default();
    Ok(parse(&between(
        git,
        &top,
        &options,
        &base,
        &[&path],
        reading,
    )?))
}

/// The patches of `files`, in their order.
///
/// Each has all of its file around the changes where that is not too long. Without `whitespace`, changes of the amount
/// of white space are left out, unless a file has no other. There are fewer than asked for when together they are too long: the files left out are those at the end.
///
/// # Errors
///
/// When `git` fails.
pub fn file_patches(
    directory: &Path,
    scope: Scope,
    files: &[ChangedFile],
    whitespace: bool,
    reading: Reading,
) -> Result<Vec<String>, Error> {
    file_patches_with(&Local, directory, scope, files, whitespace, reading)
}

/// [`file_patches`], asked of `git`.
///
/// # Errors
///
/// As [`file_patches`].
pub fn file_patches_with(
    git: &dyn Git,
    directory: &Path,
    scope: Scope,
    files: &[ChangedFile],
    whitespace: bool,
    reading: Reading,
) -> Result<Vec<String>, Error> {
    let top = top(git, directory)?;
    let base = match scope {
        Scope::Inside { .. } => Vec::new(),
        _ => against(git, &top, scope)?,
    };
    let mut patches = Vec::new();
    let mut lines = 0;
    for file in files {
        if lines >= ALL_LINES {
            break;
        }
        let inside = match scope {
            Scope::Inside { staged } => Some(submodule::place(git, &top, &file.path, staged)?),
            _ => None,
        };
        let patch = if file.status == '?' {
            new_patch(git, &top, &file.path, reading)?
        } else {
            let at = inside
                .as_ref()
                .map_or((&top, &base, file.path.as_str(), ""), |at| {
                    (&at.top, &at.ends, at.path.as_str(), at.prefix.as_str())
                });
            let (at_top, ends, inner, prefix) = at;
            let path = format!(":(literal){inner}");
            // The patch names the file as the workspace does.
            let (source, target) = (
                format!("--src-prefix=a/{prefix}"),
                format!("--dst-prefix=b/{prefix}"),
            );
            let around = |context: &str, space: &[&str]| {
                between(
                    git,
                    at_top,
                    &[&[context, source.as_str(), target.as_str()], space].concat(),
                    ends,
                    &[&path],
                    reading,
                )
            };
            let mut space: &[&str] = if whitespace {
                &[]
            } else {
                &["--ignore-space-change"]
            };
            let mut whole = around(ALL_CONTEXT, space)?;
            // A file whose only changes are of white space is shown with them, not as unchanged.
            if !space.is_empty() && !whole.contains("\n@@ ") {
                space = &[];
                whole = around(ALL_CONTEXT, space)?;
            }
            // One beyond the limits is given whole, to say how large it is.
            if whole.lines().count() <= LINES || large_diff(&whole).is_some() {
                whole
            } else {
                around("--unified=3", space)?
            }
        };
        // git calls UTF-16 binary, so the patch of such a file is made here.
        let wide = patch.contains("\nBinary files ").then(|| {
            inside.as_ref().map_or_else(
                || utf16_patch(git, &top, &base, (&file.path, &file.path), reading),
                |at| utf16_patch(git, &at.top, &at.ends, (&at.path, &file.path), reading),
            )
        });
        let patch = match wide {
            Some(made) => made?.map_or(patch, |made| cut(&made)),
            None => patch,
        };
        // None of the lines of one beyond the limits are drawn.
        if large_diff(&patch).is_none() {
            lines += patch.lines().count();
        }
        patches.push(patch);
    }
    Ok(patches)
}

/// The largest picture that is read to be shown, in bytes: the cap of Orca on what a diff reads.
pub const LARGEST_PICTURE: u64 = 10 * 1024 * 1024;

/// What one side of a comparison holds of a file that is shown as it is, like a picture.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum Version {
    /// The file is not there, or is no plain file.
    #[default]
    Absent,
    /// It is larger than [`LARGEST_PICTURE`], and was not read.
    TooLarge,
    Held(Vec<u8>),
}

/// The file as the commit `revision` has it.
fn committed(git: &dyn Git, top: &Path, revision: &str, path: &str) -> Result<Version, Error> {
    let path = format!(":(literal){path}");
    let arguments = ["ls-tree", "-z", "--long", revision, "--", &path];
    let listed = git.run_lossy(top, &arguments)?;
    // `mode type name size`, then a tab and the path.
    let mut fields = listed.split_whitespace();
    let (mode, kind, name, size) = (fields.next(), fields.next(), fields.next(), fields.next());
    let (Some(mode), Some("blob"), Some(name), Some(size)) = (mode, kind, name, size) else {
        return Ok(Version::Absent);
    };
    // What a link holds is the path it points to.
    if !mode.starts_with("100") {
        return Ok(Version::Absent);
    }
    if size
        .parse()
        .map_or(true, |size: u64| size > LARGEST_PICTURE)
    {
        return Ok(Version::TooLarge);
    }
    Ok(Version::Held(git.output(top, &["cat-file", "blob", name])?))
}

/// The file as it is on the disk. A link is not followed, which could lead out of the workspace.
fn on_disk(file: &Path) -> Result<Version, Error> {
    match std::fs::symlink_metadata(file) {
        Ok(found) if !found.is_file() => Ok(Version::Absent),
        Ok(found) if found.len() > LARGEST_PICTURE => Ok(Version::TooLarge),
        Ok(_) => Ok(Version::Held(std::fs::read(file)?)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Version::Absent),
        Err(error) => Err(error.into()),
    }
}

/// The file at `path` before and after, in what `scope` compares.
///
/// # Errors
///
/// When `git` fails, or the file cannot be read.
pub fn file_versions(directory: &Path, scope: Scope, path: &str) -> Result<[Version; 2], Error> {
    let git = &Local;
    let top = top(git, directory)?;
    let Place {
        top, ends, path, ..
    } = located(git, &top, scope, path)?;
    let path = path.as_str();
    let before = match ends.first() {
        // Before the first commit there is nothing.
        Some(base) if base != EMPTY_TREE => committed(git, &top, base, path)?,
        _ => Version::Absent,
    };
    let after = match ends.get(1) {
        Some(commit) => committed(git, &top, commit, path)?,
        None => on_disk(&top.join(path))?,
    };
    Ok([before, after])
}

/// The patch of a file that has a side in UTF-16, with all of the file around the changes where that is not too long;
/// nothing when neither side is UTF-16 or one of them is not text. As Orca does, each side is read by itself.
fn utf16_patch(
    git: &dyn Git,
    top: &Path,
    ends: &[String],
    (path, named): (&str, &str),
    reading: Reading,
) -> Result<Option<String>, Error> {
    let before = match ends.first() {
        Some(base) if base != EMPTY_TREE => committed(git, top, base, path)?,
        _ => Version::Absent,
    };
    let after = match ends.get(1) {
        Some(commit) => committed(git, top, commit, path)?,
        None => git
            .content(&top.join(path))?
            .map_or(Version::Absent, Version::Held),
    };
    let mut wide = false;
    let mut side = |version: Version| match version {
        Version::Absent => Some(None),
        Version::TooLarge => None,
        Version::Held(bytes) => {
            let (text, form) = text_encoding::decode(&bytes, reading)?;
            wide |= form.encoding.starts_with("utf16");
            Some(Some(text))
        }
    };
    let (Some(old), Some(new)) = (side(before), side(after)) else {
        return Ok(None);
    };
    if !wide {
        return Ok(None);
    }
    let name = |held: &Option<String>, prefix: &str| {
        held.as_ref().map_or_else(
            || "/dev/null".to_owned(),
            |_| in_patch(&format!("{prefix}/{named}")),
        )
    };
    let header = [name(&old, "a"), name(&new, "b")];
    let (old, new) = (old.unwrap_or_default(), new.unwrap_or_default());
    let changes = similar::TextDiff::from_lines(&old, &new);
    let around = |context| {
        let mut unified = changes.unified_diff();
        unified
            .context_radius(context)
            .header(&header[0], &header[1]);
        let (a, b) = (
            in_patch(&format!("a/{named}")),
            in_patch(&format!("b/{named}")),
        );
        format!("diff --git {a} {b}\n{unified}")
    };
    let whole = around(100_000);
    Ok(Some(if whole.lines().count() <= LINES {
        whole
    } else {
        around(3)
    }))
}

/// The patch between two texts of a file that is not in a repository here, such as one of a pull request.
///
/// It has all of the file around the changes where that is not too long. `None` is a side on which the file is not.
/// Without `whitespace`, changes of the amount of white space are left out, unless the file has no other, as for the files of
/// a workspace.
#[must_use]
pub fn texts_patch(
    old_path: &str,
    path: &str,
    old: Option<&str>,
    new: Option<&str>,
    whitespace: bool,
) -> String {
    fn lines(text: Option<&str>) -> Vec<&str> {
        text.map_or_else(Vec::new, |text| text.split_inclusive('\n').collect())
    }
    /// What `git diff --ignore-space-change` compares of a line.
    fn spaced(line: &str) -> String {
        let words: Vec<&str> = line.split_whitespace().collect();
        let indented = line.starts_with([' ', '\t']) && !words.is_empty();
        format!("{}{}", if indented { " " } else { "" }, words.join(" "))
    }
    let (before, after) = (lines(old), lines(new));
    let compare = |spaces: bool| {
        let key = |line: &&str| {
            if spaces {
                (*line).to_owned()
            } else {
                spaced(line)
            }
        };
        let old: Vec<String> = before.iter().map(key).collect();
        let new: Vec<String> = after.iter().map(key).collect();
        similar::capture_diff_slices(similar::Algorithm::Myers, &old, &new)
    };
    let changed = |ops: &[similar::DiffOp]| {
        ops.iter()
            .any(|op| !matches!(op, similar::DiffOp::Equal { .. }))
    };
    let mut ops = compare(whitespace);
    if !whitespace && !changed(&ops) {
        ops = compare(true);
    }
    let (a, b) = (
        in_patch(&format!("a/{old_path}")),
        in_patch(&format!("b/{path}")),
    );
    let mut out = format!("diff --git {a} {b}\n");
    if old.is_none() {
        out.push_str("new file mode 100644\n");
    } else if new.is_none() {
        out.push_str("deleted file mode 100644\n");
    } else if old_path != path {
        let _ = writeln!(out, "rename from {old_path}\nrename to {path}");
    }
    if !changed(&ops) {
        return out;
    }
    let side = |held: Option<&str>, named: &str| {
        held.map_or_else(|| "/dev/null".to_owned(), |_| named.to_owned())
    };
    let _ = writeln!(out, "--- {}\n+++ {}", side(old, &a), side(new, &b));
    let around = |radius| {
        let mut hunks = String::new();
        for hunk in similar::group_diff_ops(ops.clone(), radius) {
            write_hunk(&mut hunks, &hunk, &before, &after);
        }
        hunks
    };
    let mut hunks = around(LINES * 2);
    if hunks.lines().count() > LINES {
        hunks = cut(&around(3));
    }
    out.push_str(&hunks);
    out
}

fn write_hunk(out: &mut String, hunk: &[similar::DiffOp], before: &[&str], after: &[&str]) {
    let (Some(first), Some(last)) = (hunk.first(), hunk.last()) else {
        return;
    };
    // A side without lines is named by the line before it.
    let at = |from: usize, to: usize| {
        let length = to - from;
        format!("{},{length}", from + usize::from(length > 0))
    };
    let _ = writeln!(
        out,
        "@@ -{} +{} @@",
        at(first.old_range().start, last.old_range().end),
        at(first.new_range().start, last.new_range().end)
    );
    let mut write = |mark: char, line: &str| {
        out.push(mark);
        out.push_str(line);
        if !line.ends_with('\n') {
            out.push_str("\n\\ No newline at end of file\n");
        }
    };
    for op in hunk {
        if let similar::DiffOp::Equal { .. } = op {
            // As `git`, the line of the new side stands for both.
            after[op.new_range()]
                .iter()
                .for_each(|line| write(' ', line));
        } else {
            before[op.old_range()]
                .iter()
                .for_each(|line| write('-', line));
            after[op.new_range()]
                .iter()
                .for_each(|line| write('+', line));
        }
    }
}

/// The first lines of a patch that is too long.
fn cut(patch: &str) -> String {
    patch.split_inclusive('\n').take(LINES).collect()
}

/// A path as git writes one in a patch.
fn in_patch(path: &str) -> String {
    if !path.contains(|c: char| c == '"' || c == '\\' || c.is_control()) {
        return path.to_owned();
    }
    let mut quoted = String::from('"');
    for c in path.chars() {
        match c {
            '"' | '\\' => quoted.extend(['\\', c]),
            '\n' => quoted.push_str("\\n"),
            '\t' => quoted.push_str("\\t"),
            '\r' => quoted.push_str("\\r"),
            c if c.is_ascii_control() => {
                let _ = write!(quoted, "\\{:03o}", u32::from(c));
            }
            c => quoted.push(c),
        }
    }
    quoted.push('"');
    quoted
}

/// The patch of a file that git does not know yet, as git would write it.
fn new_patch(git: &dyn Git, top: &Path, path: &str, reading: Reading) -> Result<String, Error> {
    let (old, new) = (
        in_patch(&format!("a/{path}")),
        in_patch(&format!("b/{path}")),
    );
    let mut out = format!("diff --git {old} {new}\nnew file mode 100644\n");
    let held = git.content(&top.join(path))?;
    let Some((text, _)) = held.and_then(|bytes| text_encoding::decode(&bytes, reading)) else {
        let _ = writeln!(out, "Binary files /dev/null and {new} differ");
        return Ok(out);
    };
    let count = text.split_inclusive('\n').count();
    if count == 0 {
        return Ok(out);
    }
    // Git ends a name that has spaces with a tab.
    let end = if new.contains(' ') { "\t" } else { "" };
    let _ = write!(
        out,
        "--- /dev/null\n+++ {new}{end}\n@@ -0,0 +1,{count} @@\n"
    );
    for line in text.split_inclusive('\n') {
        out.push('+');
        out.push_str(line);
    }
    if !out.ends_with('\n') {
        out.push_str("\n\\ No newline at end of file\n");
    }
    Ok(out)
}

/// The lines of the parts of a patch.
#[must_use]
pub fn patch_lines(patch: &str) -> Vec<DiffLine> {
    parse(patch)
}

/// The line numbers at which a part starts, from `@@ -old,n +new,n @@`.
fn starts(header: &str) -> Option<(u32, u32)> {
    let mut words = header.split(' ').skip(1);
    let number = |word: &str| word.get(1..)?.split(',').next()?.parse().ok();
    Some((number(words.next()?)?, number(words.next()?)?))
}

fn parse(diff: &str) -> Vec<DiffLine> {
    let mut lines = Vec::new();
    let (mut old, mut new) = (0, 0);
    let mut inside = false;
    for line in diff.lines() {
        // A patch cannot have more than both sides of the largest diff that is drawn.
        if lines.len() > MAX_DIFF_LINES * 2 {
            break;
        }
        if line.starts_with("@@ ") {
            let Some(found) = starts(line) else {
                continue;
            };
            (old, new) = found;
            inside = true;
            lines.push(DiffLine {
                kind: LineKind::Part,
                old: None,
                new: None,
                text: line.to_owned(),
            });
            continue;
        }
        if !inside {
            continue;
        }
        let mut rest = line.chars();
        let kind = match rest.next() {
            Some('+') => LineKind::Added,
            Some('-') => LineKind::Removed,
            Some(' ') => LineKind::Same,
            // `\ No newline at end of file`.
            _ => continue,
        };
        let number = |count: &mut u32| {
            *count += 1;
            *count - 1
        };
        lines.push(DiffLine {
            kind,
            old: (kind != LineKind::Added).then(|| number(&mut old)),
            new: (kind != LineKind::Removed).then(|| number(&mut new)),
            text: rest.as_str().to_owned(),
        });
    }
    lines
}

/// The changed parts of each file of a patch that `git diff` made, such as that of a pull request. A file that is not
/// text has no lines.
#[must_use]
pub fn patch_files(patch: &str) -> Vec<(String, Vec<DiffLine>)> {
    patch_parts(patch)
        .into_iter()
        .map(|part| (name_in(part), parse(part)))
        .collect()
}

/// The part of each file of a patch that holds several.
#[must_use]
pub fn patch_parts(patch: &str) -> Vec<&str> {
    let mut starts: Vec<usize> = patch
        .match_indices("diff --git ")
        .map(|(at, _)| at)
        .filter(|&at| at == 0 || patch.as_bytes()[at - 1] == b'\n')
        .collect();
    starts.push(patch.len());
    starts
        .windows(2)
        .map(|part| &patch[part[0]..part[1]])
        .collect()
}

/// The names of a file of a patch before and after its change; `None` on the side where it is not.
#[must_use]
pub fn patch_ends(part: &str) -> (Option<String>, Option<String>) {
    let name = name_in(part);
    let head = || part.lines().take_while(|line| !line.starts_with("@@ "));
    let old = head()
        .find_map(|line| line.strip_prefix("rename from "))
        .map_or_else(|| name.clone(), unquoted);
    let added = head().any(|line| line.starts_with("new file mode "));
    let removed = head().any(|line| line.starts_with("deleted file mode "));
    ((!added).then_some(old), (!removed).then_some(name))
}

/// Whether the part of a patch of a file is of text whose two sides can be had as they are.
///
/// Not of a binary file, a link or a submodule, which a host answers for with something else than what `git`
/// compares.
#[must_use]
pub fn patch_of_text(part: &str) -> bool {
    !(part.lines())
        .take_while(|line| !line.starts_with("@@ "))
        .any(|line| {
            line.starts_with("Binary files ")
                || (line.starts_with("index ") || line.contains(" mode "))
                    && (line.ends_with("120000") || line.ends_with("160000"))
        })
}

/// A path as it is, from how `git` writes one in a patch.
fn unquoted(path: &str) -> String {
    let path = path.trim_end_matches('\t');
    let Some(inner) = path.strip_prefix('"').and_then(|p| p.strip_suffix('"')) else {
        return path.to_owned();
    };
    let mut bytes = Vec::new();
    let mut rest = inner.bytes();
    while let Some(byte) = rest.next() {
        if byte != b'\\' {
            bytes.push(byte);
            continue;
        }
        match rest.next() {
            Some(b't') => bytes.push(b'\t'),
            Some(b'n') => bytes.push(b'\n'),
            Some(b'r') => bytes.push(b'\r'),
            // Bytes outside of ASCII are written as three digits of eight.
            Some(digit @ b'0'..=b'7') => {
                let digits = [Some(digit), rest.next(), rest.next()];
                let value = digits.into_iter().flatten().fold(0_u32, |value, digit| {
                    value * 8 + u32::from(digit.wrapping_sub(b'0'))
                });
                bytes.extend(u8::try_from(value));
            }
            Some(other) => bytes.push(other),
            None => {}
        }
    }
    String::from_utf8_lossy(&bytes).into_owned()
}

/// The name of the file of one part of a patch.
fn name_in(part: &str) -> String {
    let head = part.lines().take_while(|line| !line.starts_with("@@ "));
    let mut name = None;
    for line in head {
        let found = ["+++ ", "rename to ", "--- "]
            .into_iter()
            .find_map(|mark| Some((mark, line.strip_prefix(mark)?)));
        let Some((mark, path)) = found else {
            continue;
        };
        if path.trim_end_matches('\t') == "/dev/null" {
            continue;
        }
        let path = unquoted(path);
        let path = match mark {
            "rename to " => path,
            _ => path.get(2..).map(str::to_owned).unwrap_or(path),
        };
        name = Some(path);
        if mark != "--- " {
            break;
        }
    }
    let first = part.lines().next().unwrap_or_default();
    // A file that is not text, or whose mode alone changed, is named only on the first line.
    name.unwrap_or_else(|| {
        let named = first.rsplit_once(" b/").map_or(first, |(_, path)| path);
        named.trim_end_matches('"').to_owned()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_patch_is_read_in_the_encoding_of_each_of_its_sides() {
        // "日本語の文章です" in Shift_JIS before, in UTF-8 after.
        let old = b"\x93\xfa\x96\x7b\x8c\xea\x82\xcc\x95\xb6\x8f\xcd\x82\xc5\x82\xb7";
        let patch = [
            b"diff --git a/f b/f\n--- a/f\n+++ b/f\n@@ -1 +1 @@\n-".as_slice(),
            old,
            "\n+日本語の文章です\n".as_bytes(),
        ]
        .concat();
        assert_eq!(
            patch_text(patch, Reading::default()),
            "diff --git a/f b/f\n--- a/f\n+++ b/f\n@@ -1 +1 @@\n-日本語の文章です\n+日本語の文章です\n"
        );
    }

    #[test]
    fn a_file_of_utf16_that_git_calls_binary_is_shown_as_text() {
        let root = std::env::temp_dir().join(format!("orcxide-wide-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).expect("directory");
        let run = |arguments: &[&str]| {
            let fixed = [
                "-c",
                "user.name=t",
                "-c",
                "user.email=t@example.com",
                "-c",
                "commit.gpgsign=false",
                "-c",
                "core.hooksPath=/dev/null",
            ];
            git::run(&root, &[&fixed, arguments].concat()).expect("git")
        };
        let wide = |text: &str| {
            let units = text.encode_utf16().flat_map(u16::to_le_bytes);
            [0xff, 0xfe].into_iter().chain(units).collect::<Vec<u8>>()
        };
        run(&["init", "-q", "-b", "main"]);
        fs::write(root.join("wide"), wide("one\r\ntwo\r\n")).expect("write");
        fs::write(root.join("binary"), b"\0\x01old").expect("write");
        run(&["add", "-A"]);
        run(&["commit", "-qm", "one"]);
        fs::write(root.join("wide"), wide("one\r\nthree\r\n")).expect("write");
        fs::write(root.join("binary"), b"\0\x01new").expect("write");
        let files = changed_files(&root, Scope::Uncommitted).expect("files");
        let patches = file_patches(&root, Scope::Uncommitted, &files, true, Reading::default())
            .expect("patches");
        assert!(patches[0].contains("\nBinary files "), "{}", patches[0]);
        let told: Vec<_> = patch_lines(&patches[1])
            .into_iter()
            .map(|line| (line.kind, line.text))
            .collect();
        assert_eq!(
            told[told.len() - 3..],
            [
                (LineKind::Same, "one".to_owned()),
                (LineKind::Removed, "two".to_owned()),
                (LineKind::Added, "three".to_owned()),
            ]
        );
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn changes_of_white_space_are_left_out_unless_there_are_no_others() {
        let root = std::env::temp_dir().join(format!("orcxide-space-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).expect("directory");
        let run = |arguments: &[&str]| {
            let fixed = [
                "-c",
                "user.name=t",
                "-c",
                "user.email=t@example.com",
                "-c",
                "commit.gpgsign=false",
                "-c",
                "core.hooksPath=/dev/null",
            ];
            git::run(&root, &[&fixed, arguments].concat()).expect("git")
        };
        run(&["init", "-q", "-b", "main"]);
        fs::write(root.join("mixed"), "a b\nc\n").expect("write");
        fs::write(root.join("only"), "a b\n").expect("write");
        run(&["add", "-A"]);
        run(&["commit", "-qm", "one"]);
        fs::write(root.join("mixed"), "a    b\nd\n").expect("write");
        fs::write(root.join("only"), "a    b\n").expect("write");
        let files = changed_files(&root, Scope::Uncommitted).expect("files");
        let changed = |whitespace| {
            let patches = file_patches(
                &root,
                Scope::Uncommitted,
                &files,
                whitespace,
                Reading::default(),
            );
            patches
                .expect("patches")
                .iter()
                .map(|patch| {
                    let lines = patch_lines(patch);
                    lines
                        .iter()
                        .filter(|line| line.kind == LineKind::Added)
                        .count()
                })
                .collect::<Vec<_>>()
        };
        assert_eq!(changed(true), [2, 1]);
        assert_eq!(changed(false), [1, 1]);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn the_two_sides_of_a_file_are_read_as_they_are() {
        let root = std::env::temp_dir().join(format!("orcxide-versions-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).expect("directory");
        let run = |arguments: &[&str]| {
            let fixed = [
                "-c",
                "user.name=t",
                "-c",
                "user.email=t@example.com",
                "-c",
                "commit.gpgsign=false",
                "-c",
                "core.hooksPath=/dev/null",
            ];
            git::run(&root, &[&fixed, arguments].concat()).expect("git")
        };
        let versions = |scope, path| file_versions(&root, scope, path).expect("versions");
        let held = |bytes: &[u8]| Version::Held(bytes.to_vec());
        run(&["init", "-q", "-b", "main"]);
        fs::write(root.join("p.png"), b"\0old").expect("write");
        // Before the first commit.
        let new = [Version::Absent, held(b"\0old")];
        assert_eq!(versions(Scope::Uncommitted, "p.png"), new);
        run(&["add", "-A"]);
        run(&["commit", "-qm", "one"]);
        fs::write(root.join("p.png"), b"\0new").expect("write");
        let changed = [held(b"\0old"), held(b"\0new")];
        assert_eq!(versions(Scope::Uncommitted, "p.png"), changed);
        run(&["commit", "-qam", "two"]);
        let second = CommitId::new(run(&["rev-parse", "HEAD"]).trim()).expect("a name");
        fs::remove_file(root.join("p.png")).expect("removed");
        let removed = [held(b"\0new"), Version::Absent];
        assert_eq!(versions(Scope::Uncommitted, "p.png"), removed);
        assert_eq!(versions(Scope::Commit(second), "p.png"), changed);
        let large = vec![0; usize::try_from(LARGEST_PICTURE).expect("fits") + 1];
        fs::write(root.join("large.png"), large).expect("write");
        assert_eq!(
            versions(Scope::Uncommitted, "large.png")[1],
            Version::TooLarge
        );
        std::os::unix::fs::symlink("/etc/hostname", root.join("link.png")).expect("linked");
        let link = [Version::Absent, Version::Absent];
        assert_eq!(versions(Scope::Uncommitted, "link.png"), link);
        let _ = fs::remove_dir_all(&root);
    }
    use crate::git;
    use std::fs;

    #[test]
    fn a_patch_is_split_into_its_files() {
        let patch = "diff --git a/a b/a\n--- a/a\n+++ b/a\n@@ -1 +1 @@\n-diff --git no\n+++ yes\n\
                     diff --git a/gone b/gone\ndeleted file mode 100644\n--- a/gone\n+++ /dev/null\n\
                     @@ -1 +0,0 @@\n-x\n\
                     diff --git a/pic b/pic\nBinary files a/pic and b/pic differ\n\
                     diff --git a/old b/new\nrename from old\nrename to new\n";
        let files = patch_files(patch);
        let told: Vec<_> = files
            .iter()
            .map(|(path, lines)| (path.as_str(), lines.len()))
            .collect();
        assert_eq!(told, [("a", 3), ("gone", 2), ("pic", 0), ("new", 0)]);
        assert_eq!(files[0].1[2].text, "++ yes");
        assert_eq!(patch_files(""), []);
    }

    #[test]
    fn a_branch_of_the_main_worktree_is_not_compared_with_itself() {
        let root = std::env::temp_dir().join(format!("orcxide-base-{}", std::process::id()));
        fs::create_dir_all(&root).expect("directory");
        let run = |arguments: &[&str]| {
            let fixed = ["-c", "user.name=t", "-c", "user.email=t@example.com"];
            git::run(&root, &[&fixed, arguments].concat()).expect("git")
        };
        run(&["init", "-q", "-b", "main"]);
        run(&["commit", "-qm", "one", "--allow-empty"]);
        run(&["switch", "-qc", "topic"]);
        assert_eq!(base_branch(&Local, &root).expect("base"), "refs/heads/main");
        run(&["update-ref", "refs/remotes/origin/main", "HEAD"]);
        assert_eq!(
            base_branch(&Local, &root).expect("base"),
            "refs/remotes/origin/main"
        );
        fs::remove_dir_all(&root).expect("remove");
    }

    #[test]
    fn changes_are_listed_and_read_with_their_line_numbers() {
        let root = std::env::temp_dir().join(format!("orcxide-diff-{}", std::process::id()));
        fs::create_dir_all(&root).expect("directory");
        let run = |arguments: &[&str]| {
            let fixed = ["-c", "user.name=t", "-c", "user.email=t@example.com"];
            git::run(&root, &[&fixed, arguments].concat()).expect("git")
        };
        run(&["init", "-q", "-b", "main"]);
        fs::write(root.join("a"), "1\n2\n3\n").expect("write");
        fs::write(root.join("gone"), "x\n").expect("write");
        run(&["add", "-A"]);
        run(&["commit", "-qm", "one"]);
        run(&["switch", "-qc", "work"]);
        fs::write(root.join("done"), "d\n").expect("write");
        run(&["add", "-A"]);
        run(&["commit", "-qm", "two"]);
        fs::write(root.join("a"), "1\ntwo\n3\n").expect("write");
        fs::remove_file(root.join("gone")).expect("remove");
        fs::write(root.join("new"), "n\n").expect("write");

        let files = changed_files(&root, Scope::Uncommitted).expect("files");
        let told: Vec<_> = files.iter().map(|f| (f.status, f.path.as_str())).collect();
        assert_eq!(told, [('M', "a"), ('D', "gone"), ('?', "new")]);
        assert_eq!(files[0].lines, Some((1, 1)));
        let lines = file_diff(&root, Scope::Uncommitted, &files[0]).expect("diff");
        let numbers: Vec<_> = lines.iter().map(|l| (l.kind, l.old, l.new)).collect();
        assert_eq!(
            numbers[1..],
            [
                (LineKind::Same, Some(1), Some(1)),
                (LineKind::Removed, Some(2), None),
                (LineKind::Added, None, Some(2)),
                (LineKind::Same, Some(3), Some(3)),
            ]
        );
        assert_eq!(
            file_diff(&root, Scope::Uncommitted, &files[2]).expect("new")[0].text,
            "n"
        );

        // Patches hold the whole file, and a new one is written as git writes it.
        fs::write(root.join("a b"), "x\ny").expect("write");
        let files = changed_files(&root, Scope::Uncommitted).expect("files");
        let patches = file_patches(&root, Scope::Uncommitted, &files, true, Reading::default())
            .expect("patches");
        assert_eq!(patches.len(), 4);
        assert_eq!(patch_lines(&patches[0]).len(), 5);
        assert!(patches[1].contains("+++ b/a b\t\n@@ -0,0 +1,2 @@\n+x\n+y\n\\ No newline"));
        assert_eq!(in_patch("b/q\"\t"), "\"b/q\\\"\\t\"");

        // A worktree made from the branch of the main one: what it committed counts against the branch only.
        let other = root.join(".git/other");
        let path = other.to_str().expect("path");
        run(&["worktree", "add", "-q", "-b", "feature", path]);
        fs::write(other.join("f"), "f\n").expect("write");
        let inside = |arguments: &[&str]| {
            let fixed = ["-c", "user.name=t", "-c", "user.email=t@example.com"];
            git::run(&other, &[&fixed, arguments].concat()).expect("git")
        };
        inside(&["add", "-A"]);
        inside(&["commit", "-qm", "three"]);
        assert_eq!(
            changed_files(&other, Scope::Uncommitted).expect("files"),
            []
        );
        let branch = changed_files(&other, Scope::Branch).expect("files");
        assert_eq!((branch.len(), branch[0].path.as_str()), (1, "f"));
        // Without an upstream the base branch is what counts; with one, the upstream.
        assert_eq!(
            changed_files(&other, Scope::Upstream).expect("files"),
            branch
        );
        inside(&["branch", "-q", "followed"]);
        inside(&["branch", "-q", "--set-upstream-to=followed"]);
        assert_eq!(changed_files(&other, Scope::Upstream).expect("files"), []);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn two_texts_are_compared_into_a_patch_with_all_of_the_file() {
        let old = "a\nb\nc\nd\ne\nf\ng\nh\n";
        let new = "a\nb\nc\nd\ne\nf\nG\nh";
        let patch = texts_patch("x", "x", Some(old), Some(new), true);
        assert_eq!(
            patch,
            "diff --git a/x b/x\n--- a/x\n+++ b/x\n@@ -1,8 +1,8 @@\n a\n b\n c\n d\n e\n f\n-g\n-h\n+G\n+h\n\
             \\ No newline at end of file\n"
        );
        let added = texts_patch("x", "x", None, Some("one\n"), true);
        assert_eq!(
            added,
            "diff --git a/x b/x\nnew file mode 100644\n--- /dev/null\n+++ b/x\n@@ -0,0 +1,1 @@\n+one\n"
        );
        let moved = texts_patch("x", "y", Some("one\n"), Some("one\n"), true);
        assert_eq!(moved, "diff --git a/x b/y\nrename from x\nrename to y\n");
    }

    #[test]
    fn changes_of_white_space_are_left_out_of_two_texts_unless_there_are_no_other() {
        let patch = texts_patch("x", "x", Some("a  b\nc\n"), Some("a b \nd\n"), false);
        assert!(patch.contains("\n a b \n-c\n+d\n"), "{patch}");
        // Indentation that was not there is a change.
        let patch = texts_patch("x", "x", Some("a\n"), Some("  a\n"), false);
        assert!(patch.contains("-a\n+  a\n"), "{patch}");
        let patch = texts_patch("x", "x", Some("a  b\n"), Some("a b\n"), false);
        assert!(patch.contains("-a  b\n+a b\n"), "{patch}");
    }

    #[test]
    fn the_names_of_each_side_of_a_part_are_read() {
        let named = |part: &str| patch_ends(part);
        let some = |name: &str| Some(name.to_owned());
        assert_eq!(
            named("diff --git a/a b/b\nsimilarity index 100%\nrename from a\nrename to b\n"),
            (some("a"), some("b"))
        );
        assert_eq!(
            named("diff --git a/a b/a\nnew file mode 100644\n--- /dev/null\n+++ b/a\n"),
            (None, some("a"))
        );
        assert_eq!(
            named("diff --git a/a b/a\ndeleted file mode 100644\n--- a/a\n+++ /dev/null\n"),
            (some("a"), None)
        );
        assert_eq!(
            named(
                "diff --git \"a/\\303\\251\" \"b/\\303\\251\"\n--- \"a/\\303\\251\"\n+++ \"b/\\303\\251\"\n"
            ),
            (some("é"), some("é"))
        );
    }

    #[test]
    fn links_submodules_and_binary_files_are_not_of_text() {
        assert!(patch_of_text(
            "diff --git a/a b/a\nindex 1..2 100644\n@@ -1 +1 @@\n-160000\n+120000\n"
        ));
        assert!(!patch_of_text("diff --git a/a b/a\nindex 1..2 160000\n"));
        assert!(!patch_of_text("diff --git a/a b/a\nnew file mode 120000\n"));
        assert!(!patch_of_text(
            "diff --git a/a b/a\nBinary files a/a and b/a differ\n"
        ));
    }
}
