//! One sync, from disk to disk.

use std::fs;
use std::path::PathBuf;

use miette::Diagnostic;
use tracing::debug;

use crate::error::{AppError, AppResultExt, ContextExt};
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

/// Something that was deleted, so there's nothing left to sync.
#[derive(Clone, Debug, PartialEq, thiserror::Error, Diagnostic)]
pub enum Gone {
    #[error("the workspace file was deleted: {}", .0.display())]
    #[diagnostic(
        code(vscode_worktrees::workspace::deleted),
        help("run vscode-worktrees again to choose or create one")
    )]
    File(PathBuf),
    #[error("the repo folder was deleted: {}", .0.display())]
    #[diagnostic(code(vscode_worktrees::sync::root_deleted))]
    Root(PathBuf),
}

/// It can't be a `Diagnostic`, because `AppError` isn't one.
#[derive(Clone, Debug, PartialEq)]
pub enum SyncError {
    Gone(Gone),
    Failed(AppError),
}

impl From<Gone> for SyncError {
    fn from(gone: Gone) -> SyncError {
        SyncError::Gone(gone)
    }
}

impl From<AppError> for SyncError {
    fn from(error: AppError) -> SyncError {
        SyncError::Failed(error)
    }
}

impl From<SyncError> for AppError {
    fn from(error: SyncError) -> AppError {
        match error {
            SyncError::Gone(gone) => gone.into(),
            SyncError::Failed(error) => error,
        }
    }
}

/// Reads git and the workspace file, and writes the file if anything changed. If this fails, the
/// file isn't changed.
pub fn sync(target: &Target) -> Result<Synced, SyncError> {
    let Target { root, file } = target;
    match fs::metadata(root) {
        Err(e) if is_missing(&e) => return Err(Gone::Root(root.clone()).into()),
        metadata => metadata
            .with_context(|| format!("couldn't check the repo folder {}", root.display()))
            .code("vscode_worktrees::sync::root_unreadable")?,
    };
    let repo = snapshot(root)?;
    let folder = Place::new(root, file.parent().unwrap_or(root));

    // Other programs can save this file too, so read it as late as possible.
    let text = match fs::read_to_string(file) {
        Err(e) if is_missing(&e) => return Err(Gone::File(file.clone()).into()),
        text => text
            .with_context(|| format!("couldn't read {}", file.display()))
            .code("vscode_worktrees::workspace::unreadable")?,
    };
    let synced = sync_folders(&text, file, &folder, &repo, &checkout_state)?;
    if synced.changed() {
        replace(file, synced.text.as_bytes())
            .with_context(|| format!("couldn't write {}", file.display()))
            .code("vscode_worktrees::workspace::write")?;
        debug!(file = %file.display(), "wrote workspace file");
    } else {
        debug!(file = %file.display(), "workspace file unchanged");
    }
    Ok(synced)
}

#[cfg(test)]
mod tests {
    use std::fs::File;
    use std::time::{Duration, SystemTime};

    use super::*;
    use crate::error::value;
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
            Err(SyncError::Gone(Gone::File(target.file.clone())))
        );
        let no_root = Target {
            root: repo.base.join("missing"),
            ..target
        };
        assert_eq!(
            sync(&no_root),
            Err(SyncError::Gone(Gone::Root(no_root.root.clone())))
        );
    }

    #[test]
    fn converting_a_sync_error_keeps_its_details() {
        let file = value(&SyncError::Gone(Gone::File("f".into())).into());
        assert_eq!(file["code"], "vscode_worktrees::workspace::deleted");
        assert!(file["help"].is_string(), "{file}");
        let root = value(&SyncError::Gone(Gone::Root("r".into())).into());
        assert_eq!(root["code"], "vscode_worktrees::sync::root_deleted");

        let error = AppError::new("inner").context("m").code("a::b").note("n");
        assert_eq!(AppError::from(SyncError::Failed(error.clone())), error);
    }

    #[test]
    fn a_file_that_is_not_utf8_is_left_alone() {
        let repo = TestRepo::new();
        let target = target(&repo, repo.root.join("a.code-workspace"));
        fs::write(&target.file, b"\xff").unwrap();
        let error = value(&sync(&target).unwrap_err().into());
        assert_eq!(error["code"], "vscode_worktrees::workspace::unreadable");
        assert!(!error["causes"].as_array().unwrap().is_empty(), "{error}");
        assert_eq!(fs::read(&target.file).unwrap(), b"\xff");
    }
}
