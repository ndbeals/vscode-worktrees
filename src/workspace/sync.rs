//! One sync, from disk to disk.

use std::path::PathBuf;
use std::{fs, io};

use miette::{Diagnostic, Report};
use tracing::debug;

use crate::system::files::{replace, retry_edit};
use crate::system::paths::{Place, is_missing};
use crate::system::repo::{State, checkout_state, snapshot};
use crate::workspace::folders::{Synced, sync_folders};

/// What to sync.
#[derive(Clone, Debug)]
pub struct Target {
    /// The top of the checkout `vscode-worktrees` is run in.
    pub root: PathBuf,
    /// The workspace file, which can be anywhere.
    pub file: PathBuf,
}

/// Something that was deleted, so there's nothing left to sync.
#[derive(Debug, thiserror::Error, Diagnostic)]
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

/// It can't be a `Diagnostic`, because `Report` isn't one.
#[derive(Debug)]
pub enum SyncError {
    Gone(Gone),
    Failed(Report),
}

impl From<Gone> for SyncError {
    fn from(gone: Gone) -> SyncError {
        SyncError::Gone(gone)
    }
}

impl From<Report> for SyncError {
    fn from(error: Report) -> SyncError {
        SyncError::Failed(error)
    }
}

impl From<SyncError> for Report {
    fn from(error: SyncError) -> Report {
        match error {
            SyncError::Gone(gone) => gone.into(),
            SyncError::Failed(error) => error,
        }
    }
}

#[derive(Debug, thiserror::Error, Diagnostic)]
enum DiskError {
    #[error("couldn't check the repo folder {}", .root.display())]
    #[diagnostic(code(vscode_worktrees::sync::root_unreadable))]
    Root { root: PathBuf, source: io::Error },
    #[error("couldn't read {}", .file.display())]
    #[diagnostic(code(vscode_worktrees::workspace::unreadable))]
    Read { file: PathBuf, source: io::Error },
    #[error("couldn't write {}", .file.display())]
    #[diagnostic(code(vscode_worktrees::workspace::write))]
    Write { file: PathBuf, source: io::Error },
}

/// Reads git and the workspace file, and writes the file if anything changed. If this fails, the
/// file isn't changed. If another program saves the file in the meantime, this starts over instead of
/// undoing that save.
pub fn sync(target: &Target) -> Result<Synced, SyncError> {
    sync_with(target, &checkout_state)
}

/// `other_repo` is `checkout_state`, except in tests.
fn sync_with(target: &Target, other_repo: &dyn Fn(&Place) -> State) -> Result<Synced, SyncError> {
    let synced = retry_edit(|| try_sync(target, other_repo))?;
    synced.map_err(|source| {
        let file = target.file.clone();
        Report::from(DiskError::Write { file, source }).into()
    })
}

/// One try. Gives `None`, and writes nothing, if the file changed after this read it.
fn try_sync(
    target: &Target,
    other_repo: &dyn Fn(&Place) -> State,
) -> Result<Option<Synced>, SyncError> {
    let Target { root, file } = target;
    match fs::metadata(root) {
        Err(e) if is_missing(&e) => return Err(Gone::Root(root.clone()).into()),
        metadata => metadata.map_err(|source| {
            let root = root.clone();
            Report::from(DiskError::Root { root, source })
        })?,
    };
    let repo = snapshot(root)?;
    let folder = Place::new(root, file.parent().unwrap_or(root));

    // Other programs can save this file too, so read it as late as possible.
    let text = match fs::read_to_string(file) {
        Err(e) if is_missing(&e) => return Err(Gone::File(file.clone()).into()),
        text => text.map_err(|source| {
            let file = file.clone();
            Report::from(DiskError::Read { file, source })
        })?,
    };
    let synced = sync_folders(&text, file, &folder, repo, other_repo)?;
    if synced.changed() {
        let replaced = replace(file, text.as_bytes(), synced.text.as_bytes());
        let replaced = replaced.map_err(|source| {
            let file = file.clone();
            Report::from(DiskError::Write { file, source })
        })?;
        if !replaced {
            return Ok(None);
        }
        debug!(file = %file.display(), "wrote workspace file");
    } else {
        debug!(file = %file.display(), "workspace file unchanged");
    }
    Ok(Some(synced))
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;
    use std::fs::File;
    use std::time::{Duration, SystemTime};

    use miette::diagnostic;

    use super::*;
    use crate::test_support::{TestRepo, git};
    use crate::ui::event::{Entry, Removal};
    use crate::ui::report::value;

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
    fn keeps_what_another_program_saves_during_a_sync() {
        let repo = TestRepo::new();
        repo.add_worktree("wt", "wt");
        let target = target(&repo, repo.root.join("a.code-workspace"));
        let old = r#"{"folders": [{"path": "../old", "vscode-worktrees-managed": true}], "n": 0}"#;
        fs::write(&target.file, old).unwrap();
        // This is called after the file is read, and before it's written.
        let saves = Cell::new(0);
        let save_twice = |_: &Place| {
            if saves.get() < 2 {
                saves.set(saves.get() + 1);
                let saved = old.replace("0", &saves.get().to_string());
                fs::write(&target.file, saved).unwrap();
            }
            State::Gone
        };
        let synced = sync_with(&target, &save_twice).unwrap();
        assert_eq!((synced.added.len(), synced.removed.len()), (1, 1));
        let text = fs::read_to_string(&target.file).unwrap();
        assert_eq!(text, synced.text);
        assert!(text.contains(r#""n": 2"#), "{text}");
    }

    #[test]
    fn gives_up_if_another_program_keeps_saving() {
        let repo = TestRepo::new();
        let target = target(&repo, repo.root.join("a.code-workspace"));
        let old = r#"{"folders": [{"path": "../old", "vscode-worktrees-managed": true}]}"#;
        fs::write(&target.file, old).unwrap();
        let keep_saving = |_: &Place| {
            let text = fs::read_to_string(&target.file).unwrap();
            fs::write(&target.file, text + "\n").unwrap();
            State::Gone
        };
        let error = value(&*Report::from(
            sync_with(&target, &keep_saving).unwrap_err(),
        ));
        assert_eq!(error["code"], "vscode_worktrees::workspace::write");
        let text = fs::read_to_string(&target.file).unwrap();
        assert_eq!(text.trim_end(), old);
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
        let left = Entry {
            path: "left".to_owned(),
            branch: None,
        };
        assert_eq!(
            sync(&target).unwrap().removed,
            [(left, Removal::WorktreeGone)]
        );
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
        assert!(matches!(
            sync(&target),
            Err(SyncError::Gone(Gone::File(file))) if file == target.file
        ));
        let no_root = Target {
            root: repo.base.join("missing"),
            ..target
        };
        assert!(matches!(
            sync(&no_root),
            Err(SyncError::Gone(Gone::Root(root))) if root == no_root.root
        ));
    }

    #[test]
    fn converting_a_sync_error_keeps_its_details() {
        let details = |error: SyncError| value(&*Report::from(error));
        let file = details(SyncError::Gone(Gone::File("f".into())));
        assert_eq!(file["code"], "vscode_worktrees::workspace::deleted");
        assert!(file["help"].is_string(), "{file}");
        let root = details(SyncError::Gone(Gone::Root("r".into())));
        assert_eq!(root["code"], "vscode_worktrees::sync::root_deleted");

        let error = diagnostic!(code = "a::b", help = "h", "inner");
        let error = Report::from(error).wrap_err("m");
        let expected = value(&*error);
        assert_eq!(details(SyncError::Failed(error)), expected);
    }

    #[test]
    fn a_file_that_is_not_utf8_is_left_alone() {
        let repo = TestRepo::new();
        let target = target(&repo, repo.root.join("a.code-workspace"));
        fs::write(&target.file, b"\xff").unwrap();
        let error = value(&*Report::from(sync(&target).unwrap_err()));
        assert_eq!(error["code"], "vscode_worktrees::workspace::unreadable");
        assert!(!error["causes"].as_array().unwrap().is_empty(), "{error}");
        assert_eq!(fs::read(&target.file).unwrap(), b"\xff");
    }
}
