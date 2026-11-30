//! Tests that run the built program.

mod common;

use std::fs;
#[cfg(unix)]
use std::io::{BufRead, BufReader};
use std::path::Path;
use std::process::Command;
#[cfg(unix)]
use std::process::Stdio;

use common::TestRepo;

/// `vscode-worktrees`, with VS Code's data folder pointed at an empty place.
fn command(repo: &TestRepo, dir: &Path, args: &[&str]) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_vscode-worktrees"));
    command.current_dir(dir).args(args);
    for name in ["APPDATA", "HOME", "XDG_CONFIG_HOME"] {
        command.env(name, repo.base.join("no-vscode"));
    }
    command
}

fn vscode_worktrees(repo: &TestRepo, dir: &Path, args: &[&str]) -> (Option<i32>, String, String) {
    let output = command(repo, dir, args).output().unwrap();
    let text = |bytes| String::from_utf8(bytes).unwrap();
    (
        output.status.code(),
        text(output.stdout),
        text(output.stderr),
    )
}

#[test]
fn creates_then_reuses_a_workspace_file() {
    let repo = TestRepo::new();
    repo.add_worktree("wt", "main/.claude/worktrees/wt");
    let (code, out, err) = vscode_worktrees(&repo, &repo.root, &["-w", "mine"]);
    assert_eq!((code, err.as_str()), (Some(0), ""));
    assert!(
        out.starts_with("created mine.code-workspace") && out.contains("\nopen    "),
        "{out}"
    );
    assert!(out.ends_with("added   .claude/worktrees/wt\n"), "{out}");
    let text = fs::read_to_string(repo.root.join("mine.code-workspace")).unwrap();
    assert_eq!(text.matches("\"vscode-worktrees-managed\": true").count(), 1);

    let (code, out, _) = vscode_worktrees(&repo, &repo.root, &[]);
    assert_eq!(code, Some(0));
    assert!(
        out.ends_with("mine.code-workspace is already up to date\n"),
        "{out}"
    );
}

#[test]
fn explains_where_to_run_it() {
    let repo = TestRepo::new();
    let sub = repo.root.join("sub");
    fs::create_dir(&sub).unwrap();
    for args in [&[][..], &["watch"]] {
        let (code, _, err) = vscode_worktrees(&repo, &sub, args);
        assert_eq!(code, Some(1));
        assert!(
            err.starts_with("warning: ") && err.contains(&repo.root.display().to_string()),
            "{err}"
        );
        let (code, _, err) = vscode_worktrees(&repo, &repo.base, args);
        assert_eq!(code, Some(1));
        assert!(err.starts_with("error: "), "{err}");
    }
}

#[test]
fn cannot_choose_between_files_in_either_mode() {
    let repo = TestRepo::new();
    for name in ["a", "b"] {
        fs::write(repo.root.join(format!("{name}.code-workspace")), "{}").unwrap();
    }
    for args in [&[][..], &["watch"]] {
        let (code, _, err) = vscode_worktrees(&repo, &repo.root, args);
        assert_eq!(code, Some(1));
        assert!(err.starts_with("error: can't tell which workspace file to use\n  found: a.code-workspace, b.code-workspace\n"), "{err}");
    }
}

#[test]
fn has_a_version_and_no_worktrees_command() {
    let repo = TestRepo::new();
    let (code, out, _) = vscode_worktrees(&repo, &repo.root, &["--version"]);
    assert_eq!(
        (code, out.trim()),
        (Some(0), concat!("vscode-worktrees ", env!("CARGO_PKG_VERSION")))
    );
    assert_eq!(vscode_worktrees(&repo, &repo.root, &["worktrees"]).0, Some(2));
}

#[cfg(unix)]
#[test]
fn ctrl_c_stops_watch_mode_successfully() {
    let repo = TestRepo::new();
    repo.add_worktree("wt", "wt");
    let mut child = command(&repo, &repo.root, &["watch"])
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut lines = BufReader::new(child.stdout.take().unwrap()).lines();
    assert!(lines.any(|line| line.unwrap().starts_with("added ")));
    Command::new("kill")
        .args(["-INT", &child.id().to_string()])
        .status()
        .unwrap();
    assert!(child.wait().unwrap().success());
}
