//! The repositories on this computer that gm works with. The command and the window share the list.
//!
//! The list holds only paths. The settings of a repository stay inside of it, and removing an entry
//! changes nothing there.

use crate::ctx::Ctx;
use crate::error::{ErrorCode, GmError, Result};
use crate::fsutil::{Lock, read_json, write_json};
use crate::git::Repo;
use crate::journal::now;
use crate::paths::Paths;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Known {
    /// The top directory of the working copy, or a bare repository.
    pub path: PathBuf,
    /// When gm last used it.
    pub used_at: String,
}

#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(default)]
struct Store {
    /// When somebody last searched for repositories that gm already used.
    searched_at: Option<String>,
    repositories: Vec<Known>,
}

fn file(paths: &Paths) -> PathBuf {
    paths.state.join("repositories.json")
}

fn change<R>(paths: &Paths, edit: impl FnOnce(&mut Store) -> R) -> Result<R> {
    let _lock = Lock::wait(&paths.state.join("repositories.lock"), "the list of repositories")?;
    let mut store: Store = read_json(&file(paths))?.unwrap_or_default();
    let result = edit(&mut store);
    store.repositories.sort_by(|a, b| a.path.cmp(&b.path));
    write_json(&file(paths), &store)?;
    Ok(result)
}

/// Every known repository, by path. One that is gone is still listed, so that a person can decide.
pub fn list(paths: &Paths) -> Result<Vec<Known>> {
    Ok(read_json::<Store>(&file(paths))?.unwrap_or_default().repositories)
}

/// Whether [`searched`] was ever called.
pub fn was_searched(paths: &Paths) -> bool {
    read_json::<Store>(&file(paths))
        .ok()
        .flatten()
        .is_some_and(|s| s.searched_at.is_some())
}

pub fn searched(paths: &Paths) -> Result<()> {
    change(paths, |s| s.searched_at = Some(now()))
}

/// Adds repositories. Returns how many were new.
pub fn add(paths: &Paths, new: &[PathBuf]) -> Result<usize> {
    change(paths, |s| {
        let before = s.repositories.len();
        for path in new {
            match s.repositories.iter_mut().find(|k| k.path == *path) {
                Some(k) => k.used_at = now(),
                None => s.repositories.push(Known {
                    path: path.clone(),
                    used_at: now(),
                }),
            }
        }
        s.repositories.len() - before
    })
}

/// Takes a repository off the list. Returns whether it was there.
pub fn forget(paths: &Paths, path: &Path) -> Result<bool> {
    change(paths, |s| {
        let before = s.repositories.len();
        s.repositories.retain(|k| k.path != path);
        s.repositories.len() < before
    })
}

/// The directory under which a repository is listed.
pub async fn top(repo: &Repo) -> Result<PathBuf> {
    let out = repo.git.output(["rev-parse", "--show-toplevel"]).await?;
    let path = if out.ok() {
        PathBuf::from(out.text().trim_end_matches('\n'))
    } else {
        repo.common_dir.clone()
    };
    Ok(path.canonicalize().unwrap_or(path))
}

/// Records the use of a repository. The ones that gm makes for a moment are not listed.
pub async fn note(paths: &Paths, repo: &Repo) -> Result<()> {
    let path = top(repo).await?;
    let cache = paths.cache.canonicalize().unwrap_or_else(|_| paths.cache.clone());
    if !path.starts_with(cache) {
        add(paths, &[path])?;
    }
    Ok(())
}

/// Finds the repository that contains `dir` and adds it.
pub async fn register(ctx: &Ctx, dir: &Path) -> Result<PathBuf> {
    if !dir.is_dir() {
        return Err(GmError::new(ErrorCode::NotFound, "there is no such directory").target(dir.display().to_string()));
    }
    let path = top(&Repo::discover(ctx, dir).await?).await?;
    add(&ctx.paths, std::slice::from_ref(&path))?;
    Ok(path)
}

/// A repository that [`search`] found.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct Found {
    pub path: PathBuf,
    /// gm has settings or a history for it.
    pub used: bool,
    /// It is on the list already.
    pub listed: bool,
}

/// Directories that are large and hold no work of the user.
const SKIP: &[&str] = &["node_modules", "target", "vendor", "__pycache__", "venv", "snap", "go"];
const DEPTH: usize = 7;
const LONGEST: Duration = Duration::from_secs(20);

/// Looks for repositories below a directory. Reads only names and the settings of Git, and follows
/// no links. Hidden directories are left out.
pub fn search(paths: &Paths, root: &Path) -> Result<Vec<Found>> {
    if !root.is_dir() {
        return Err(GmError::new(ErrorCode::NotFound, "there is no such directory").target(root.display().to_string()));
    }
    let root = root.canonicalize()?;
    let listed: BTreeSet<PathBuf> = list(paths)?.into_iter().map(|k| k.path).collect();
    let end = Instant::now() + LONGEST;
    let mut found = vec![];
    // By level, so that the time goes to the places where a person puts repositories.
    let mut level = vec![root];
    for _ in 0..=DEPTH {
        let mut next = vec![];
        for dir in level {
            if Instant::now() > end {
                return Ok(sorted(found));
            }
            let git = dir.join(".git");
            if git.exists() {
                found.push(Found {
                    used: is_used(paths, &git),
                    listed: listed.contains(&dir),
                    path: dir,
                });
                // A repository inside of another one is a submodule or a copy.
                continue;
            }
            let Ok(entries) = std::fs::read_dir(&dir) else { continue };
            for e in entries.flatten() {
                let name = e.file_name();
                let name = name.to_string_lossy();
                if e.file_type().is_ok_and(|t| t.is_dir()) && !name.starts_with('.') && !SKIP.contains(&&*name) {
                    next.push(e.path());
                }
            }
        }
        level = next;
    }
    Ok(sorted(found))
}

fn sorted(mut found: Vec<Found>) -> Vec<Found> {
    found.sort_by(|a, b| a.path.cmp(&b.path));
    found
}

/// Whether gm wrote something into a repository, or keeps a state for it.
fn is_used(paths: &Paths, git: &Path) -> bool {
    // In a linked working copy `.git` is a file that names the real place.
    let dir = match std::fs::read_to_string(git) {
        Ok(text) => {
            let Some(at) = text.trim().strip_prefix("gitdir: ") else {
                return false;
            };
            let at = git.parent().unwrap_or(git).join(at);
            match std::fs::read_to_string(at.join("commondir")) {
                Ok(common) => at.join(common.trim()),
                Err(_) => at,
            }
        }
        Err(_) => git.to_owned(),
    };
    if dir.join("gm").join("config.toml").exists() {
        return true;
    }
    let settings = std::fs::read_to_string(dir.join("config")).unwrap_or_default();
    settings
        .lines()
        .filter_map(|l| l.split_once('='))
        .filter(|(k, _)| k.trim().eq_ignore_ascii_case("repositoryid"))
        .filter_map(|(_, v)| crate::paths::RepoId::parse(v.trim()))
        .any(|id| paths.repo_state(&id).exists())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn paths() -> (tempfile::TempDir, Paths) {
        let dir = tempfile::tempdir().unwrap();
        let paths = Paths::under(&dir.path().join("gm"));
        (dir, paths)
    }

    #[test]
    fn the_list_has_each_repository_once() {
        let (_dir, paths) = paths();
        assert_eq!(list(&paths).unwrap(), []);
        assert_eq!(add(&paths, &["/b".into(), "/a".into()]).unwrap(), 2);
        assert_eq!(add(&paths, &["/a".into()]).unwrap(), 0);
        let names: Vec<_> = list(&paths).unwrap().into_iter().map(|k| k.path).collect();
        assert_eq!(names, [PathBuf::from("/a"), PathBuf::from("/b")]);
        assert!(forget(&paths, Path::new("/a")).unwrap());
        assert!(!forget(&paths, Path::new("/a")).unwrap());
        assert!(!was_searched(&paths));
        searched(&paths).unwrap();
        assert!(was_searched(&paths));
        assert_eq!(list(&paths).unwrap().len(), 1);
    }

    #[test]
    fn a_search_tells_used_repositories_from_others() {
        let (dir, paths) = paths();
        let root = dir.path().join("home");
        let id = crate::paths::RepoId::generate().unwrap();
        std::fs::create_dir_all(paths.repo_state(&id)).unwrap();
        let make = |at: &str, config: &str| {
            let git = root.join(at).join(".git");
            std::fs::create_dir_all(&git).unwrap();
            std::fs::write(git.join("config"), config).unwrap();
            git
        };
        make("work/a", &format!("[gm]\n\trepositoryid = {}\n", id.as_str()));
        make("work/b", "[gm]\n\trepositoryid = 0123456789abcdef\n");
        let c = make("work/deep/er/c", "");
        std::fs::create_dir_all(c.join("gm")).unwrap();
        std::fs::write(c.join("gm/config.toml"), "").unwrap();
        for hidden in [".cache/x", "work/node_modules/y", "work/a/inside"] {
            make(hidden, "");
        }
        // A linked working copy of `a`.
        std::fs::create_dir_all(root.join("work/a/.git/worktrees/w")).unwrap();
        std::fs::write(root.join("work/a/.git/worktrees/w/commondir"), "../..\n").unwrap();
        std::fs::create_dir_all(root.join("work/w")).unwrap();
        let at = root.join("work/a/.git/worktrees/w");
        std::fs::write(root.join("work/w/.git"), format!("gitdir: {}\n", at.display())).unwrap();

        let root = root.canonicalize().unwrap();
        add(&paths, &[root.join("work/b")]).unwrap();
        let found: Vec<_> = search(&paths, &root)
            .unwrap()
            .into_iter()
            .map(|f| {
                let name = f.path.strip_prefix(&root).unwrap().to_string_lossy().into_owned();
                (name, f.used, f.listed)
            })
            .collect();
        let expected = [
            ("work/a", true, false),
            ("work/b", false, true),
            ("work/deep/er/c", true, false),
            ("work/w", true, false),
        ];
        assert_eq!(found, expected.map(|(n, u, l)| (n.to_owned(), u, l)));
        assert!(search(&paths, &root.join("missing")).is_err());
    }
}
