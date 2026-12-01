//! Noticing changes to git's data, so watch mode can sync straight away.

use std::path::{Path, PathBuf};
use std::{fs, io};

use miette::{Diagnostic, Result};
use notify::event::ModifyKind;
use notify::{ErrorKind, Event, EventKind, RecommendedWatcher, RecursiveMode, Watcher};
use smol::channel::Sender;
use thiserror::Error;
use tracing::{debug, trace};

use crate::system::paths::is_missing;
use crate::system::repo::common_dir;
use crate::ui::output;

#[derive(Debug, Error, Diagnostic)]
enum WatchError {
    #[error("couldn't watch {} for changes", .path.display())]
    #[diagnostic(
        code(vscode_worktrees::watch::unavailable),
        help("note: vscode-worktrees still syncs every 30 seconds")
    )]
    Unavailable {
        path: PathBuf,
        source: notify::Error,
    },
}

/// Sends to `changed` when a worktree is added, moved or removed in git's data for the repo at
/// `root`, or its `config` changes. Stops when the watcher is dropped.
///
/// Git deletes the `worktrees` folder with its last worktree, and watching the folder stops then.
/// Start a new watcher before each sync, so it always watches the current one. The sync sees
/// everything that happened before that.
pub fn start(root: &Path, changed: Sender<()>) -> Result<RecommendedWatcher> {
    let path = common_dir(root)?;
    let failed = {
        let path = path.clone();
        move |error: notify::Error| WatchError::Unavailable {
            path: path.clone(),
            // The message already has the path.
            source: error.set_paths(Vec::new()),
        }
    };
    // macOS gives events real paths. This one is only watched and compared, never written.
    let git = fs::canonicalize(&path).map_err(|e| failed(e.into()))?;

    let worktrees = git.join("worktrees");

    let on_event = {
        let (git, worktrees, failed) = (git.clone(), worktrees.clone(), failed.clone());
        move |event: notify::Result<Event>| match event {
            Ok(event) if matters(&event, &git) => {
                trace!(?event, "git data changed");
                // If this is full, there's already going to be a sync.
                let _ = changed.try_send(());
            }
            Ok(_) => {}
            Err(error) if was_deleted(&error, &worktrees) => {
                trace!(%error, "git deleted the worktrees folder");
            }
            Err(error) => output::warn(failed(error).into()),
        }
    };
    let mut watcher = notify::recommended_watcher(on_event).map_err(&failed)?;
    // Watch the folder instead of `config`, because git replaces `config` to change it. This also
    // notices when `worktrees` is created.
    watcher
        .watch(&git, RecursiveMode::NonRecursive)
        .map_err(&failed)?;
    match watcher.watch(&worktrees, RecursiveMode::Recursive) {
        Err(e) if not_found(&e) => debug!("there's no worktrees folder to watch yet"),
        result => result.map_err(&failed)?,
    }
    Ok(watcher)
}

/// Whether `error` only means that git deleted `worktrees`. On Windows, that can end its watch with
/// "access is denied". Every other error is real, including that one if the folder is still there
/// or can't be checked.
fn was_deleted(error: &notify::Error, worktrees: &Path) -> bool {
    let denied =
        matches!(&error.kind, ErrorKind::Io(e) if e.kind() == io::ErrorKind::PermissionDenied);
    denied && error.paths == [worktrees] && fs::metadata(worktrees).is_err_and(|e| is_missing(&e))
}

fn not_found(error: &notify::Error) -> bool {
    match &error.kind {
        ErrorKind::PathNotFound => true,
        ErrorKind::Io(error) => is_missing(error),
        _ => false,
    }
}

/// Whether to sync after `event`. Ordinary git commands, such as commits, also change files in
/// `git`, so this ignores most of them. It only decides when to sync. It isn't a way to find
/// worktrees.
fn matters(event: &Event, git: &Path) -> bool {
    if event.need_rescan() {
        return true; // Some events were lost.
    }
    let added_or_removed = matches!(
        event.kind,
        EventKind::Create(_) | EventKind::Remove(_) | EventKind::Modify(ModifyKind::Name(_))
    );
    event.paths.iter().any(|path| {
        let Ok(path) = path.strip_prefix(git) else {
            return false;
        };
        let parts: Vec<_> = path.iter().map(|part| part.to_string_lossy()).collect();
        let parts: Vec<_> = parts.iter().map(AsRef::as_ref).collect();
        match parts[..] {
            ["config"] | ["worktrees", _, "gitdir"] => !event.kind.is_access(),
            // Windows also says that a folder was modified when something in it changes.
            ["worktrees"] | ["worktrees", _] => added_or_removed,
            _ => false,
        }
    })
}

#[cfg(test)]
mod tests {
    use std::thread::sleep;
    use std::time::Duration;

    use smol::channel::{Receiver, bounded};

    use super::*;
    use crate::test_support::{TestRepo, git};

    /// A watcher that can be restarted, as it is before each sync.
    struct Watching {
        root: PathBuf,
        send: Sender<()>,
        changes: Receiver<()>,
        watcher: RecommendedWatcher,
    }

    impl Watching {
        fn new(root: &Path) -> Watching {
            let (send, changes) = bounded(1);
            let watcher = start(root, send.clone()).unwrap();
            Watching {
                root: root.to_owned(),
                send,
                changes,
                watcher,
            }
        }

        /// Whether there was a change in the last `time`, or is one before it runs out.
        fn changed_within(&self, time: Duration) -> bool {
            let timed_out = async {
                smol::Timer::after(time).await;
                false
            };
            let changed = async { self.changes.recv().await.is_ok() };
            smol::block_on(smol::future::or(changed, timed_out))
        }

        /// Waits for a change and the events that follow it, then restarts.
        fn assert_changed(&mut self, what: &str) {
            assert!(self.changed_within(Duration::from_secs(10)), "{what}");
            sleep(Duration::from_millis(500));
            let _ = self.changes.try_recv();
            self.watcher = start(&self.root, self.send.clone()).unwrap();
        }
    }

    #[test]
    fn only_hides_access_denied_for_a_deleted_worktrees_folder() {
        let tmp = tempfile::tempdir().unwrap();
        let (gone, exists) = (tmp.path().join("worktrees"), tmp.path());
        let unknown = tmp.path().join("bad\0path");
        let hides = |kind: io::ErrorKind, path: &Path, worktrees: &Path| {
            let error = notify::Error::io(kind.into()).add_path(path.to_owned());
            was_deleted(&error, worktrees)
        };
        let denied = io::ErrorKind::PermissionDenied;
        assert!(hides(denied, &gone, &gone));
        assert!(!hides(denied, exists, exists));
        assert!(!hides(denied, &unknown, &unknown));
        assert!(!hides(denied, exists, &gone));
        assert!(!hides(denied, &gone.join("wt"), &gone));
        assert!(!hides(io::ErrorKind::Other, &gone, &gone));
    }

    #[test]
    fn notices_worktrees_even_when_the_worktrees_folder_comes_and_goes() {
        let repo = TestRepo::new();
        let folder = repo.root.join(".git/worktrees");
        let mut watching = Watching::new(&repo.root);
        for round in ["first", "second"] {
            assert!(!folder.exists());
            let (old, new) = (format!("{round}-old"), format!("{round}-new"));
            let old = repo.add_worktree(&old, &old);
            watching.assert_changed("added");
            let new = repo.base.join(new);
            let (old, new) = (old.to_str().unwrap(), new.to_str().unwrap());
            git(&repo.root, &["worktree", "move", old, new]);
            watching.assert_changed("moved");
            git(&repo.root, &["worktree", "remove", new]);
            watching.assert_changed("removed");
        }
    }

    #[test]
    fn notices_config_changes_but_not_commits_from_a_linked_worktree() {
        let repo = TestRepo::new();
        let wt = repo.add_worktree("wt", "wt");
        let mut watching = Watching::new(&wt);
        for dir in [&repo.root, &wt] {
            git(dir, &["commit", "-q", "--allow-empty", "-m", "more"]);
        }
        assert!(!watching.changed_within(Duration::from_secs(1)));
        for value in ["one", "two"] {
            git(&repo.root, &["config", "test.key", value]);
            watching.assert_changed(value);
        }
        let other = repo.base.join("other");
        let other = other.to_str().unwrap();
        git(&repo.root, &["worktree", "add", "-q", "--detach", other]);
        watching.assert_changed("added");
    }
}
