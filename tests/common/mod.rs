//! Helpers shared by the unit tests and the tests in `tests/`.

#![allow(dead_code)]

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use tempfile::TempDir;

/// Runs git in `dir` without the user's or the system's git settings, and returns its stdout.
pub fn git(dir: &Path, args: &[&str]) -> String {
    let output = Command::new("git")
        .current_dir(dir)
        .args(["-c", "user.name=t", "-c", "user.email=t@example.com"])
        .args(args)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", dir.join("no-such-gitconfig"))
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "git {args:?} failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap()
}

/// A repo in a temporary folder, which is deleted when this is dropped.
pub struct TestRepo {
    /// Holds the repo, with space for worktrees beside it.
    pub base: PathBuf,
    /// The main checkout, at `base/main`.
    pub root: PathBuf,
    _tmp: TempDir,
}

impl TestRepo {
    /// The repo has one empty commit on `main`.
    pub fn new() -> TestRepo {
        let tmp = tempfile::tempdir().unwrap();
        let base = tmp.path().to_owned();
        let root = base.join("main");
        fs::create_dir(&root).unwrap();
        git(&root, &["init", "-q", "-b", "main"]);
        git(&root, &["commit", "-q", "--allow-empty", "-m", "first"]);
        TestRepo {
            base,
            root,
            _tmp: tmp,
        }
    }

    /// Adds a worktree on the new branch `name`, at `path` in `base`. End `path` with `name`,
    /// because git names the worktree's data folder after the last part of its path.
    pub fn add_worktree(&self, name: &str, path: &str) -> PathBuf {
        let full = self.base.join(path);
        let text = full.to_str().unwrap();
        git(&self.root, &["worktree", "add", "-q", "-b", name, text]);
        full
    }
}

/// Makes `link` a link to the folder `target`. Windows uses a junction, because symlinks there
/// need extra rights.
#[cfg(unix)]
pub fn link_dir(target: &Path, link: &Path) {
    std::os::unix::fs::symlink(target, link).unwrap();
}

/// Makes `link` a link to the folder `target`. Windows uses a junction, because symlinks there
/// need extra rights.
#[cfg(windows)]
pub fn link_dir(target: &Path, link: &Path) {
    // `mklink` reads `/` as the start of a switch; rebuilding the paths changes it to `\`.
    let [link, target] = [link, target].map(|path| path.components().collect::<PathBuf>());
    let output = Command::new("cmd")
        .args(["/C", "mklink", "/J"])
        .args([link, target])
        .output()
        .unwrap();
    assert!(output.status.success(), "mklink failed: {output:?}");
}
