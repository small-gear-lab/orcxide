//! What orcxide knows besides its terminals: the repositories of the user and their worktrees.

mod config;
mod git;
mod hooks;
mod projects;
mod registry;
mod worktree;

pub use config::{DefaultTab, RepositoryConfig};
pub use git::Error;
pub use hooks::{Hooks, environment};
pub use projects::{Places, Project, Projects};
pub use registry::{Registry, Repository};
pub use worktree::{NewWorktree, Removal, Removed, Worktree, base_ref, create, list, remove};
