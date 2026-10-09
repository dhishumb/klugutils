//! Git tab backend. Pure data + async shell-outs to the system `git`
//! binary. The UI lives in `tabs/git`.
//!
//! v0 is read-only: status / branches / log / diff / show. Staging,
//! commits, pushes, and `gh` integration land in v1.

pub mod cmd;
pub mod repo;

pub use cmd::{Branch, Commit, FileStatus, GitOp, GitOutcome, Pr, PrDetail, StatusKind};
pub use repo::{Repo, discover_repos, place_cwd_repo, repo_at, repo_root_for, same_dir};
