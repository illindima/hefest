//! Git for Hefest.
//!
//! Reads that run often and must be fast (status, file contents at `HEAD` and in the index)
//! use gitoxide (`gix`) in-process. Everything that writes, talks to remotes or must honour
//! the user's full git setup (hooks, credential helpers, signing, `pull.rebase`, aliases of
//! the CLI's behaviour) runs the `git` executable. All functions are blocking: the app calls
//! them from its blocking pool, never from the UI thread.

pub mod cli;
mod counts;
mod describe;
mod log;
mod looks;
mod merge;
mod ops;
mod refs;
mod status;
mod trees;

pub use cli::Cli;
pub use counts::Counts;
pub use describe::Writer;
pub use log::parse_log;
pub use looks::{Due, Looks, Next, rest};
pub use merge::Went;
pub use refs::{clone, clone_dir_name, parse_blame, parse_branches, parse_worktrees};
pub use status::parse_porcelain_v2;
pub use trees::{Elsewhere, TreeDiff, TreeFor, Trees, is_linked};

use std::path::{Path, PathBuf};

use hefest_sys::files::LARGE;

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum GitError {
    #[error("git is not installed or not on PATH")]
    NotInstalled,
    #[error("{0}")]
    Failed(String),
    #[error("{0}")]
    Io(String),
    #[error("cancelled")]
    Cancelled,
    #[error("git could run programs this folder's own settings name: trust the folder first")]
    Untrusted,
    #[error("{0}")]
    Gix(String),
}

impl GitError {
    fn gix(e: impl std::fmt::Display) -> Self {
        GitError::Gix(e.to_string())
    }
}

pub type Result<T> = std::result::Result<T, GitError>;

/// Which version of a file to read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Version {
    Head,
    Index,
    Worktree,
}

/// An open repository with a work tree.
pub struct Repo {
    inner: gix::ThreadSafeRepository,
    workdir: PathBuf,
    git_dir: PathBuf,
    cli: Cli,
    seen: std::sync::Mutex<Option<status::Seen>>,
}

impl std::fmt::Debug for Repo {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Repo")
            .field("workdir", &self.workdir)
            .field("git_dir", &self.git_dir)
            .finish()
    }
}

impl Repo {
    /// Finds the repository containing `path`. `Ok(None)` when there is none, or it is
    /// bare (Hefest needs a work tree).
    pub fn discover(path: &Path) -> Result<Option<Repo>> {
        Self::discover_as(path, true)
    }

    /// With `trusted` false, nothing that the repository's own settings name is run: filters,
    /// hooks, a file monitor, helpers. It can be looked at; the rest is [`GitError::Untrusted`].
    pub fn discover_as(path: &Path, trusted: bool) -> Result<Option<Repo>> {
        // "No repository here" is an answer, not an error; anything failing after a
        // repository was found is.
        if gix::discover::upwards(path).is_err() {
            return Ok(None);
        }
        let repo = if trusted {
            gix::discover(path).map_err(GitError::gix)?
        } else {
            let users = |m: &gix::config::file::Metadata| {
                m.source.kind() != gix::config::source::Kind::Repository
            };
            let look = Default::default();
            // Without an answer it is tried out, with a link that is made in the work tree and
            // removed each time the status is read: whoever watches the folder reads it again.
            let links = hefest_sys::files::LINKS;
            gix::ThreadSafeRepository::discover_opts(path, look, |o, _| {
                o.filter_config_section(users)
                    .config_overrides([format!("core.symlinks={links}")])
            })
            .map_err(GitError::gix)?
            .to_thread_local()
        };
        let Some(workdir) = repo.workdir() else {
            return Ok(None);
        };
        let workdir = dunce_canonical(workdir);
        let git_dir = dunce_canonical(repo.git_dir());
        Ok(Some(Repo {
            cli: if trusted {
                Cli::new(&workdir)
            } else {
                Cli::new(&workdir).untrusted()
            },
            workdir,
            git_dir,
            inner: repo.into_sync(),
            seen: Default::default(),
        }))
    }

    pub fn workdir(&self) -> &Path {
        &self.workdir
    }

    pub fn git_dir(&self) -> &Path {
        &self.git_dir
    }

    pub fn cli(&self) -> &Cli {
        &self.cli
    }

    /// The absolute path of a repo-relative (`/`-separated) path.
    pub fn abs(&self, rel: &str) -> PathBuf {
        let mut p = self.workdir.clone();
        p.extend(rel.split('/'));
        p
    }

    /// The repo-relative path of an absolute path inside the work tree.
    pub fn rel(&self, abs: &Path) -> Option<String> {
        let abs = dunce_canonical(abs.parent().unwrap_or(abs)).join(abs.file_name()?);
        let rel = abs.strip_prefix(&self.workdir).ok()?;
        let parts: Vec<String> = rel
            .components()
            .map(|c| c.as_os_str().to_string_lossy().into_owned())
            .collect();
        Some(parts.join("/"))
    }

    fn local(&self) -> gix::Repository {
        self.inner.to_thread_local()
    }

    /// A folder above `rel` is a link. For git the file is not there then, and what is there
    /// may be outside the repository: it is neither read nor written.
    fn beyond_link(&self, rel: &str) -> bool {
        let mut at = self.workdir.clone();
        let mut parts = rel.split('/').peekable();
        while let Some(part) = parts.next() {
            at.push(part);
            let folder = parts.peek().is_some();
            if folder && std::fs::symlink_metadata(&at).is_ok_and(|m| m.is_symlink()) {
                return true;
            }
        }
        false
    }

    /// Where a link in the work tree points, the way git keeps it.
    fn link(&self, rel: &str) -> Option<String> {
        let to = std::fs::read_link(self.abs(rel)).ok()?;
        Some(to.to_string_lossy().replace(std::path::MAIN_SEPARATOR, "/"))
    }

    /// The bytes of `rel` in the given version; `None` when it does not exist there. Of a link,
    /// where it points: never the file there, which may be outside the repository.
    pub fn read(&self, rel: &str, version: Version) -> Result<Option<Vec<u8>>> {
        if version == Version::Worktree {
            if self.beyond_link(rel) {
                return Ok(None);
            }
            if let Some(to) = self.link(rel) {
                return Ok(Some(to.into_bytes()));
            }
        }
        let repo = self.local();
        match version {
            Version::Worktree => match hefest_sys::files::read(&self.abs(rel), LARGE) {
                Ok(b) => Ok(Some(b)),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
                Err(e) => Err(GitError::Io(e.to_string())),
            },
            Version::Head => {
                let tree = match repo.head_tree() {
                    Ok(t) => t,
                    // Unborn branch: nothing committed yet.
                    Err(_) if repo.head_id().is_err() => return Ok(None),
                    Err(e) => return Err(GitError::gix(e)),
                };
                let Some(entry) = tree.lookup_entry_by_path(rel).map_err(GitError::gix)? else {
                    return Ok(None);
                };
                if !entry.mode().is_blob() {
                    return Ok(None);
                }
                let obj = entry.object().map_err(GitError::gix)?;
                Ok(Some(obj.data.clone()))
            }
            Version::Index => {
                let index = repo.index_or_empty().map_err(GitError::gix)?;
                let Some(entry) = index.entry_by_path(rel.into()) else {
                    return Ok(None);
                };
                let obj = repo.find_object(entry.id).map_err(GitError::gix)?;
                Ok(Some(obj.data.clone()))
            }
        }
    }

    /// How large `rel` is in the given version, without reading it.
    pub(crate) fn size(&self, rel: &str, version: Version) -> Result<u64> {
        let repo = self.local();
        let id = match version {
            Version::Worktree => {
                let there = self.abs(rel).symlink_metadata();
                return Ok(there.map_or(0, |m| m.len()));
            }
            Version::Head => {
                let Ok(tree) = repo.head_tree() else {
                    return Ok(0);
                };
                let entry = tree.lookup_entry_by_path(rel).map_err(GitError::gix)?;
                entry.filter(|e| e.mode().is_blob()).map(|e| e.object_id())
            }
            Version::Index => {
                let index = repo.index_or_empty().map_err(GitError::gix)?;
                index.entry_by_path(rel.into()).map(|e| e.id)
            }
        };
        let Some(id) = id else {
            return Ok(0);
        };
        Ok(repo.find_header(id).map_err(GitError::gix)?.size())
    }

    /// The index mode of `rel` (`100644`, `100755`, `120000`), if it is in the index.
    pub fn index_mode(&self, rel: &str) -> Result<Option<u32>> {
        let index = self.local().index_or_empty().map_err(GitError::gix)?;
        Ok(index.entry_by_path(rel.into()).map(|e| e.mode.bits()))
    }

    /// The full message of the `HEAD` commit, for amending.
    pub fn head_message(&self) -> Result<Option<String>> {
        let repo = self.local();
        let Ok(commit) = repo.head_commit() else {
            return Ok(None);
        };
        let msg = commit.message_raw().map_err(GitError::gix)?;
        Ok(Some(String::from_utf8_lossy(msg).trim_end().to_string()))
    }
}

/// Canonical path without `\\?\` on Windows; the input when it cannot be resolved.
fn dunce_canonical(p: &Path) -> PathBuf {
    dunce::canonicalize(p).unwrap_or_else(|_| p.to_path_buf())
}
