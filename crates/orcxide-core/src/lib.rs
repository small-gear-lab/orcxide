//! What orcxide knows besides its terminals: the repositories of the user and their worktrees.

mod git;
mod projects;
mod registry;
mod worktree;

pub use git::Error;
pub use projects::{Places, Project, Projects};
pub use registry::{Registry, Repository};
pub use worktree::{NewWorktree, Removal, Removed, Worktree, base_ref, create, list, remove};
