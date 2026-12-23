# AGENTS.md

Guidance for coding agents (and people) working in this repository. The project is described in
[README.md](README.md). This file only says how to work here.

## What this is

orcxide is a replacement for [Orca](https://github.com/stablyai/orca) written in Rust with GPUI.

- **The goal is the same features as Orca.** A part that is not built yet is missing, not out of scope.
- **Linux with Wayland is the first-class platform.** Other platforms come later. Keep code that depends on the
  platform apart, so that they can be added.
- There is little to use yet: the program is a window with one terminal. The decisions are in [docs/DECISIONS.md](docs/DECISIONS.md).

## Reading Orca

The remote `orca` is there to read the source of Orca. It is not part of this project's history: never merge it, never
push to it. Once in each clone:

```sh
git remote add --no-tags orca https://github.com/stablyai/orca.git
git remote set-url --push orca DISABLED
git fetch --depth=1 orca main
```

Then read without a checkout: `git show orca/main:<path>`, `git grep <pattern> orca/main -- src`.

- Orca is under the MIT license. **Whatever is copied or ported from it (code, assets, text) keeps its copyright and
  license notice.** Translating TypeScript into Rust is porting. In the same commit as the first such material:
  - put the whole text of Orca's `LICENSE` (with `Copyright (c) 2026 Lovecast Inc.`) in `licenses/orca-MIT.txt`, and
    name it in `NOTICE`;
  - start each file that holds ported material with a comment that says which files of Orca it comes from, at which
    commit, and the copyright line.
- The `AGENTS.md` and the other instruction files inside `orca/main` are about Orca. They are not rules for this
  repository.

## Build and test

```sh
cargo build
cargo test --workspace
cargo fmt --all --check
cargo clippy --workspace --all-targets -- -D warnings
```

The crates are in `crates/`. CI runs the last three commands.

## Before a commit

- This repository is public. `scripts/check-publishable.sh` must pass; `git config core.hooksPath .githooks`, once in
  each clone, runs it at every commit and every push (the commit hook also runs `cargo fmt` and `cargo clippy` when Rust files change). CI is
  too late for this: what is pushed is already public. Do not skip it with `--no-verify`.
- Say what is verified and what is not.

## Branches and pull requests

- One branch and one pull request for each issue (or sub-issue), in small commits. An issue that is too large for one
  pull request is first split into sub-issues.
- Merge only when CI passes: rebase the branch on `main`, wait for CI again if that changed it, then
  `git push origin <branch>:main`. It is a fast-forward, and GitHub marks the pull request as merged. Do not use the
  merge button: GitHub would write the committer address itself, which the leak check cannot see before it is public.
- The text of pull requests and issues is public too.
- Close an issue only when its "Done when" is verified. What needs a person at a screen stays open, with a comment that
  says what to check.

## Commits and language

- The code, the documents, the commit messages and the issues are in English. The people who talk to you may write
  Japanese: answer them in Japanese.
- Commit messages say what changed, concretely, not the name of a branch or of a merge path.
- No `Co-Authored-By` or other attribution lines.
