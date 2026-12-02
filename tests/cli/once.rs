//! Tests of one-off runs and existing files.

use std::fs;
use std::path::Path;

use rstest::rstest;
use serde_json::Value;

use crate::common::{TestRepo, git};
use crate::program::{command, json_lines, vscode_worktrees};
use crate::watching::Running;
use crate::workspace::{
    Base, Delete, assert_text, delete_worktree, listed_path, text, workspace_files,
};

/// Runs `vscode-worktrees --json` in the root. Checks that it succeeds, ends with `done` and has
/// nothing on stderr, and returns its events.
fn run_once(repo: &TestRepo, args: &[&str]) -> Vec<Value> {
    let args = [&["--json"][..], args].concat();
    let (code, out, err) = vscode_worktrees(repo, &repo.root, &args);
    let events = json_lines(&out);
    assert!(code == Some(0) && err.is_empty(), "{code:?}\n{out}\n{err}");
    assert_eq!(events.last().unwrap()["event"], "done", "{events:#?}");
    events
}

fn changed(events: &[Value]) -> &Value {
    &events.last().unwrap()["changed"]
}

/// The events with this name.
fn named<'a>(events: &'a [Value], name: &str) -> Vec<&'a Value> {
    events
        .iter()
        .filter(|event| event["event"] == name)
        .collect()
}

#[rstest]
fn follows_worktrees_between_runs(#[values(Delete::Git, Delete::ByHand)] how: Delete) {
    let repo = TestRepo::new();
    let file = repo.root.join("main.code-workspace");

    let events = run_once(&repo, &[]);
    assert_eq!(changed(&events), false, "{events:#?}");
    assert_text(&file, Base::New, &[]);

    let worktree = repo.add_worktree("wt", "wt");
    let path = listed_path(&repo, &worktree);
    let events = run_once(&repo, &[]);
    assert_eq!(changed(&events), true, "{events:#?}");
    let [added] = &named(&events, "added")[..] else {
        panic!("{events:#?}");
    };
    assert_eq!(added["path"], path.as_str(), "{events:#?}");
    assert_text(&file, Base::New, std::slice::from_ref(&path));

    delete_worktree(&repo, &worktree, how);
    let events = run_once(&repo, &[]);
    assert_eq!(changed(&events), true, "{events:#?}");
    let [removed] = &named(&events, "removed")[..] else {
        panic!("{events:#?}");
    };
    assert_eq!(removed["path"], path.as_str(), "{events:#?}");
    assert_text(&file, Base::New, &[]);
}

#[rstest]
fn running_again_changes_nothing(#[values(false, true)] worktree: bool) {
    let repo = TestRepo::new();
    if worktree {
        repo.add_worktree("wt", "wt");
    }
    run_once(&repo, &[]);
    let file = repo.root.join("main.code-workspace");
    let before = fs::read(&file).unwrap();

    let events = run_once(&repo, &[]);
    assert_eq!(fs::read(&file).unwrap(), before);
    assert_eq!(named(&events, "up_to_date").len(), 1, "{events:#?}");
    assert_eq!(changed(&events), false, "{events:#?}");
}

#[rstest]
fn marks_live_worktrees_and_removes_old_claude_ones() {
    let repo = TestRepo::new();
    let live = ".claude/worktrees/live";
    let old = ".claude/worktrees/old";
    repo.add_worktree("live", &format!("main/{live}"));
    // The same format as a marked entry, without the marker.
    let entry = |path: &str| format!(",\n\t\t{{\n\t\t\t\"path\": \"{path}\"\n\t\t}}");
    let before = text(Base::Existing, &[]);
    let before = before.replace("\n\t],", &format!("{}{}\n\t],", entry(live), entry(old)));
    let file = repo.root.join("mine.code-workspace");
    fs::write(&file, before).unwrap();

    let events = run_once(&repo, &[]);
    for (name, path) in [("marked", live), ("removed", old)] {
        let [event] = &named(&events, name)[..] else {
            panic!("{events:#?}");
        };
        assert_eq!(event["path"], path, "{events:#?}");
    }
    assert_text(&file, Base::Existing, &[live.to_owned()]);
}

#[rstest]
fn writes_relative_paths_inside_the_repo_and_full_paths_outside() {
    let repo = TestRepo::new();
    let inside = ".claude/worktrees/inside";
    repo.add_worktree("inside", &format!("main/{inside}"));
    let outside = listed_path(&repo, &repo.add_worktree("outside", "outside"));
    assert!(Path::new(&outside).is_absolute(), "{outside}");

    run_once(&repo, &[]);
    let file = repo.root.join("main.code-workspace");
    assert_text(&file, Base::New, &[inside.to_owned(), outside]);
}

#[rstest]
fn git_ignores_a_new_file_without_changing_gitignore(
    #[values(None, Some("chosen"))] flag: Option<&str>,
) {
    let repo = TestRepo::new();
    let gitignore = repo.root.join(".gitignore");
    fs::write(&gitignore, "target\n").unwrap();
    let args = flag.map_or(vec![], |name| vec!["-w", name]);
    run_once(&repo, &args);

    let file_name = format!("{}.code-workspace", flag.unwrap_or("main"));
    assert!(repo.root.join(&file_name).exists(), "no {file_name}");
    assert_eq!(fs::read(&gitignore).unwrap(), b"target\n");
    git(&repo.root, &["check-ignore", &file_name]);
    let exclude = fs::read_to_string(repo.root.join(".git/info/exclude")).unwrap();
    let rule = format!("/{file_name}");
    assert_eq!(
        exclude.lines().filter(|line| *line == rule).count(),
        1,
        "{exclude}"
    );
}

#[rstest]
fn a_path_flag_uses_that_existing_file(#[values("sub/x.code-workspace", "sub/x")] flag: &str) {
    let repo = TestRepo::new();
    let file = repo.root.join("sub/x.code-workspace");
    fs::create_dir(repo.root.join("sub")).unwrap();
    fs::write(&file, r#"{"folders": [{"path": ".."}]}"#).unwrap();
    let path = listed_path(&repo, &repo.add_worktree("wt", "wt"));

    let events = run_once(&repo, &["-w", flag]);
    let [using] = &named(&events, "using")[..] else {
        panic!("{events:#?}");
    };
    assert_eq!(using["reason"], "named", "{events:#?}");
    let chosen = using["file"].as_str().unwrap();
    assert!(chosen.ends_with("x.code-workspace"), "{events:#?}");
    let [added] = &named(&events, "added")[..] else {
        panic!("{events:#?}");
    };
    assert_eq!(added["path"], path.as_str(), "{events:#?}");
    assert!(workspace_files(&repo.root).is_empty());
}

#[rstest]
fn a_path_flag_can_name_a_file_outside_the_repo(#[values(false, true)] absolute: bool) {
    let repo = TestRepo::new();
    let file = repo.base.join("elsewhere/x.code-workspace");
    fs::create_dir(repo.base.join("elsewhere")).unwrap();
    fs::write(&file, r#"{"folders": [{"path": "../main"}]}"#).unwrap();
    let path = listed_path(&repo, &repo.add_worktree("wt", "wt"));
    let flag = match absolute {
        true => file.to_str().unwrap().to_owned(),
        false => "../elsewhere/x".to_owned(),
    };

    let events = run_once(&repo, &["-w", &flag]);
    let [using] = &named(&events, "using")[..] else {
        panic!("{events:#?}");
    };
    assert_eq!(using["reason"], "named", "{events:#?}");
    let [added] = &named(&events, "added")[..] else {
        panic!("{events:#?}");
    };
    assert_eq!(added["path"], path.as_str(), "{events:#?}");
    let text = fs::read_to_string(&file).unwrap();
    assert!(
        text.contains(&Value::from(path.as_str()).to_string()),
        "{text}"
    );
    assert!(workspace_files(&repo.root).is_empty());
}

#[derive(Clone, Copy, PartialEq)]
enum Mode {
    Once,
    Watch,
}

#[rstest]
fn a_broken_file_is_an_error_and_is_not_changed(
    #[values(
        ("{", "vscode_worktrees::workspace::invalid"),
        ("{}", "vscode_worktrees::workspace::no_folders")
    )]
    broken: (&str, &str),
    #[values(Mode::Once, Mode::Watch)] mode: Mode,
    #[values(None, Some("first"))] flag: Option<&str>,
) {
    let (contents, code) = broken;
    let repo = TestRepo::new();
    fs::write(repo.root.join("first.code-workspace"), contents).unwrap();
    let before = workspace_files(&repo.root);

    let flag = flag.map_or(vec![], |name| vec!["-w", name]);
    let (exit, out, err) = match mode {
        Mode::Once => vscode_worktrees(&repo, &repo.root, &[&["--json"][..], &flag].concat()),
        Mode::Watch => {
            let args = [&["watch", "--json"][..], &flag].concat();
            Running::spawn(command(&repo, &repo.root, &args)).finish()
        }
    };
    let (events, reports) = (json_lines(&out), json_lines(&err));
    let both = format!("{events:#?}\n{reports:#?}");
    assert_eq!(exit, Some(1), "{both}");
    assert!(
        events
            .iter()
            .all(|event| event["event"] != "done" && event["event"] != "stopped"),
        "{both}"
    );
    let [report] = &reports[..] else {
        panic!("{both}");
    };
    assert_eq!(report["code"], code, "{both}");
    assert_eq!(workspace_files(&repo.root), before);
}
