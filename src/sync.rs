//! One sync, from disk to disk.

use std::path::{Path, PathBuf};
use std::{fmt, fs};

use crate::files::replace;
use crate::folders::{Synced, sync_folders};
use crate::paths::{Place, is_missing};
use crate::repo::{checkout_state, snapshot};

/// What to sync.
#[derive(Clone, Debug)]
pub struct Target {
    /// The top of the checkout `vscode-worktrees` is run in.
    pub root: PathBuf,
    /// The workspace file, which can be anywhere.
    pub file: PathBuf,
}

#[derive(Clone, Debug, PartialEq)]
pub enum SyncError {
    FileMissing(PathBuf),
    RootMissing(PathBuf),
    Failed(String),
}

impl fmt::Display for SyncError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            SyncError::FileMissing(path) => {
                write!(f, "the workspace file was deleted: {}", path.display())
            }
            SyncError::RootMissing(path) => {
                write!(f, "the repo folder was deleted: {}", path.display())
            }
            SyncError::Failed(error) => f.write_str(error),
        }
    }
}

/// Reads git and the workspace file, and writes the file if anything changed. If this fails, the
/// file isn't changed.
pub fn sync(target: &Target) -> Result<Synced, SyncError> {
    let Target { root, file } = target;
    if let Err(e) = fs::metadata(root) {
        return Err(if is_missing(&e) {
            SyncError::RootMissing(root.clone())
        } else {
            failed(root, e)
        });
    }
    let repo = snapshot(root).map_err(SyncError::Failed)?;
    let folder = Place::new(root, file.parent().unwrap_or(root));

    // Other programs can save this file too, so read it as late as possible.
    let text = fs::read_to_string(file).map_err(|e| {
        if is_missing(&e) {
            SyncError::FileMissing(file.clone())
        } else {
            failed(file, e)
        }
    })?;
    let synced =
        sync_folders(&text, &folder, &repo, &checkout_state).map_err(|e| failed(file, e))?;
    if synced.changed() {
        replace(file, synced.text.as_bytes()).map_err(|e| failed(file, e))?;
    }
    Ok(synced)
}

fn failed(path: &Path, error: impl fmt::Display) -> SyncError {
    SyncError::Failed(format!("{}: {error}", path.display()))
}

#[cfg(test)]
mod tests {
    use std::fs::File;
    use std::time::{Duration, SystemTime};

    use super::*;
    use crate::test_support::{TestRepo, git};

    const EMPTY: &str = "{\n\t\"folders\": [],\n\t\"settings\": {}\n}\n";

    fn target(repo: &TestRepo, file: PathBuf) -> Target {
        if !file.exists() {
            fs::write(&file, EMPTY).unwrap();
        }
        Target {
            root: repo.root.clone(),
            file,
        }
    }

    #[test]
    fn adds_then_leaves_the_file_alone_then_removes() {
        let repo = TestRepo::new();
        let wt = repo.add_worktree("wt", "wt");
        let target = target(&repo, repo.root.join("a.code-workspace"));
        assert_eq!(sync(&target).unwrap().added.len(), 1);

        let old = SystemTime::UNIX_EPOCH + Duration::from_secs(1_000_000_000);
        File::options()
            .write(true)
            .open(&target.file)
            .unwrap()
            .set_modified(old)
            .unwrap();
        assert!(!sync(&target).unwrap().changed());
        assert_eq!(fs::metadata(&target.file).unwrap().modified().unwrap(), old);

        git(&repo.root, &["worktree", "remove", wt.to_str().unwrap()]);
        assert_eq!(sync(&target).unwrap().removed.len(), 1);
        assert_eq!(
            fs::read_to_string(&target.file).unwrap(),
            sync(&target).unwrap().text
        );
    }

    #[test]
    fn repos_sharing_a_file_keep_each_others_live_worktrees() {
        let (a, b) = (TestRepo::new(), TestRepo::new());
        a.add_worktree("wa", "wa");
        let wb = b.add_worktree("wb", "wb");
        let in_a = target(&a, a.base.join("shared.code-workspace"));
        let in_b = Target {
            root: b.root.clone(),
            file: in_a.file.clone(),
        };
        assert_eq!(sync(&in_a).unwrap().added.len(), 1);
        assert_eq!(sync(&in_b).unwrap().added.len(), 1);
        assert!(!sync(&in_a).unwrap().changed());
        git(&b.root, &["worktree", "remove", wb.to_str().unwrap()]);
        assert_eq!(sync(&in_a).unwrap().removed.len(), 1);
    }

    #[test]
    fn removes_a_marked_leftover_inside_the_repo() {
        let repo = TestRepo::new();
        repo.add_worktree("left", "main/left");
        let target = target(&repo, repo.root.join("a.code-workspace"));
        sync(&target).unwrap();
        fs::remove_file(repo.root.join("left/.git")).unwrap();
        git(&repo.root, &["worktree", "prune", "--expire=now"]);
        assert_eq!(sync(&target).unwrap().removed, ["left"]);
        assert!(repo.root.join("left").is_dir());
    }

    #[test]
    fn failures_change_nothing_and_say_what_is_missing() {
        let repo = TestRepo::new();
        repo.add_worktree("wt", "wt");
        let target = target(&repo, repo.root.join("a.code-workspace"));
        fs::write(&target.file, "{").unwrap();
        assert!(matches!(sync(&target), Err(SyncError::Failed(_))));
        assert_eq!(fs::read_to_string(&target.file).unwrap(), "{");

        fs::write(&target.file, EMPTY).unwrap();
        let gitdir = repo.root.join(".git/worktrees/wt/gitdir");
        let saved = fs::read(&gitdir).unwrap();
        fs::write(&gitdir, "").unwrap();
        assert!(matches!(sync(&target), Err(SyncError::Failed(_))));
        assert_eq!(fs::read_to_string(&target.file).unwrap(), EMPTY);
        fs::write(&gitdir, saved).unwrap();

        fs::remove_file(&target.file).unwrap();
        assert_eq!(
            sync(&target),
            Err(SyncError::FileMissing(target.file.clone()))
        );
        let no_root = Target {
            root: repo.base.join("missing"),
            ..target
        };
        assert_eq!(
            sync(&no_root),
            Err(SyncError::RootMissing(no_root.root.clone()))
        );
    }
}
