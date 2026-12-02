//! Tests of watch mode.

use std::fs;
use std::path::Path;
use std::thread;
use std::time::{Duration, Instant};

use rstest::rstest;

use crate::common::{TestRepo, git};
use crate::watching::{Ended, LIMIT, Watching};
use crate::workspace::{
    Base, Delete, assert_text, delete_worktree, listed_path, text, workspace_files, write_existing,
};

#[derive(Clone, Copy, PartialEq)]
enum Scenario {
    AddWhileRunning,
    AddBefore,
    DeleteWhileStopped,
}

/// Waits for this worktree's `added` or `removed` event, skipping other worktrees' events.
fn wait_for_path(watching: &mut Watching, event: &str, path: &str) {
    watching.wait_until(|line| line["event"] == event && line["path"] == path);
}

/// The path in each event with this name, in order.
fn paths<'a>(ended: &'a Ended, name: &str) -> Vec<&'a str> {
    let events = ended.events.iter();
    events
        .filter(|event| event["event"] == name)
        .map(|event| event["path"].as_str().unwrap())
        .collect()
}

/// Replaces the file in one step, so that `vscode-worktrees` never reads a partly written one.
/// Keeps trying until `LIMIT`, because this can briefly fail on Windows.
fn replace(file: &Path, text: &str) {
    let temp = file.with_extension("tmp");
    fs::write(&temp, text).unwrap();
    let deadline = Instant::now() + LIMIT;
    while let Err(error) = fs::rename(&temp, file) {
        assert!(Instant::now() < deadline, "{error}");
        thread::sleep(Duration::from_millis(100));
    }
}

#[rstest]
#[case::none(&[], &[], "main", Base::New)]
#[case::one(&["first"], &[], "first", Base::Existing)]
#[case::several(&["first", "second"], &["-w", "second"], "second", Base::Existing)]
fn follows_worktrees(
    #[case] files: &[&str],
    #[case] args: &[&str],
    #[case] chosen: &str,
    #[case] base: Base,
    #[values(
        Scenario::AddWhileRunning,
        Scenario::AddBefore,
        Scenario::DeleteWhileStopped
    )]
    scenario: Scenario,
    #[values(false, true)] another: bool,
    #[values(Delete::Git, Delete::ByHand)] how: Delete,
) {
    let repo = TestRepo::new();
    for name in files {
        write_existing(&repo, name);
    }
    let mut kept = vec![];
    if another {
        let another = repo.add_worktree("another", "another");
        kept.push(listed_path(&repo, &another));
    }
    let interval = match (how, scenario) {
        (Delete::Git, _) | (_, Scenario::DeleteWhileStopped) => 3600,
        (Delete::ByHand, _) => 1,
    };

    let chosen = format!("{chosen}.code-workspace");
    let others = || {
        let mut files = workspace_files(&repo.root);
        files.remove(&chosen);
        files
    };
    let others_before = others();
    let check = |entries: &[String]| {
        assert_text(&repo.root.join(&chosen), base, entries);
        assert_eq!(others(), others_before);
    };
    let stop = |watching: Watching| {
        let ended = watching.stop();
        if interval == 1 {
            ended.assert_only_brief_failures();
        } else {
            ended.assert_no_reports();
        }
        ended
    };
    let add = || repo.add_worktree("wt", "wt");

    let (mut watching, wt) = if scenario == Scenario::AddWhileRunning {
        let mut watching = Watching::start(&repo, args, interval);
        for path in &kept {
            wait_for_path(&mut watching, "added", path);
        }
        if another || !files.is_empty() {
            check(&kept);
        }
        (watching, add())
    } else {
        let wt = add();
        (Watching::start(&repo, args, interval), wt)
    };
    let path = listed_path(&repo, &wt);
    wait_for_path(&mut watching, "added", &path);
    check(&[&kept[..], std::slice::from_ref(&path)].concat());

    if scenario == Scenario::DeleteWhileStopped {
        stop(watching);
        let before = workspace_files(&repo.root);
        delete_worktree(&repo, &wt, how);
        assert_eq!(workspace_files(&repo.root), before);
        watching = Watching::start(&repo, args, interval);
    } else {
        delete_worktree(&repo, &wt, how);
    }
    wait_for_path(&mut watching, "removed", &path);
    check(&kept);
    let ended = stop(watching);

    if scenario == Scenario::DeleteWhileStopped {
        // Only the first sync can have removed the entry.
        assert_eq!(ended.syncs, 1, "{ended:#?}");
    }
    if how == Delete::Git {
        // Git deletes this folder with the last worktree.
        let listed = repo.root.join(".git/worktrees").exists();
        assert_eq!(listed, another, "{ended:#?}");
    }
}

#[test]
fn follows_a_moved_worktree() {
    let repo = TestRepo::new();
    let old = repo.add_worktree("old", "old");
    let old_path = listed_path(&repo, &old);
    let mut watching = Watching::start(&repo, &[], 3600);
    wait_for_path(&mut watching, "added", &old_path);

    let new = repo.base.join("new");
    let (from, to) = (old.to_str().unwrap(), new.to_str().unwrap());
    git(&repo.root, &["worktree", "move", from, to]);
    let new_path = listed_path(&repo, &new);
    // Don't wait for `removed` too. It comes after `added` if they're from the same sync, but
    // before it if an earlier sync ran partway through the move. Either way, the last write is
    // before `added`.
    wait_for_path(&mut watching, "added", &new_path);
    let file = repo.root.join("main.code-workspace");
    assert_text(&file, Base::New, std::slice::from_ref(&new_path));

    let ended = watching.stop();
    ended.assert_no_reports();
    assert_eq!(paths(&ended, "removed"), [&old_path], "{ended:#?}");
    let added = paths(&ended, "added");
    assert_eq!(added, [&old_path, &new_path], "{ended:#?}");
}

#[test]
fn keeps_edits_made_while_watching() {
    let repo = TestRepo::new();
    let file = write_existing(&repo, "first");
    let edited =
        |entries: &[String]| text(Base::Existing, entries).replace("My notes", "Edited notes");
    let mut watching = Watching::start(&repo, &[], 3600);
    replace(&file, &edited(&[]));

    let path = listed_path(&repo, &repo.add_worktree("wt", "wt"));
    wait_for_path(&mut watching, "added", &path);
    assert_eq!(fs::read_to_string(&file).unwrap(), edited(&[path]));
    watching.stop().assert_no_reports();
}

#[test]
fn recovers_once_a_broken_file_is_fixed() {
    let repo = TestRepo::new();
    let file = write_existing(&repo, "first");
    let mut watching = Watching::start(&repo, &[], 1);
    let code = "vscode_worktrees::workspace::invalid";
    replace(&file, "{");
    watching.wait_for_report(code);
    assert_eq!(fs::read_to_string(&file).unwrap(), "{");

    replace(&file, &text(Base::Existing, &[]));
    watching.wait_for("recovered");
    assert_text(&file, Base::Existing, &[]);
    let ended = watching.stop();
    for report in &ended.reports {
        let expected = report["code"] == code && report["severity"] == "warning";
        assert!(expected, "{ended:#?}");
    }
}

#[test]
fn exits_if_the_file_is_deleted() {
    let repo = TestRepo::new();
    let file = write_existing(&repo, "first");
    let watching = Watching::start(&repo, &[], 1);
    fs::remove_file(&file).unwrap();

    let ended = watching.finish();
    assert_eq!(ended.code, Some(1), "{ended:#?}");
    let stopped = ended.events.iter().any(|event| event["event"] == "stopped");
    assert!(!stopped, "{ended:#?}");
    let [report] = &ended.reports[..] else {
        panic!("{ended:#?}");
    };
    assert_eq!(
        report["code"], "vscode_worktrees::workspace::deleted",
        "{ended:#?}"
    );
    assert_eq!(report["severity"], "error", "{ended:#?}");
    let files = workspace_files(&repo.root);
    assert!(files.is_empty(), "{files:?}\n{ended:#?}");
}

#[test]
fn lists_worktrees_added_quickly_once_each() {
    let repo = TestRepo::new();
    let mut watching = Watching::start(&repo, &[], 3600);
    let worktrees = ["a", "b", "c"].map(|name| repo.add_worktree(name, name));
    let mut expected = worktrees.map(|worktree| listed_path(&repo, &worktree));
    let mut waiting = expected.to_vec();
    watching.wait_until(|line| {
        if line["event"] == "added" {
            waiting.retain(|path| line["path"] != path.as_str());
        }
        waiting.is_empty()
    });
    let file = repo.root.join("main.code-workspace");
    assert_text(&file, Base::New, &expected);

    let ended = watching.stop();
    ended.assert_only_brief_failures();
    let mut added = paths(&ended, "added");
    added.sort();
    expected.sort();
    assert_eq!(added, expected, "{ended:#?}");
}

#[test]
fn a_short_interval_notices_a_folder_deleted_by_hand() {
    let repo = TestRepo::new();
    let wt = repo.add_worktree("wt", "wt");
    let path = listed_path(&repo, &wt);
    let mut watching = Watching::start(&repo, &[], 1);
    // The default timer would also have started by now, so this includes the time to delete it.
    let started = Instant::now();
    delete_worktree(&repo, &wt, Delete::ByHand);
    wait_for_path(&mut watching, "removed", &path);
    let time = started.elapsed();

    let ended = watching.stop();
    assert!(time < Duration::from_secs(25), "{time:?}\n{ended:#?}");
    ended.assert_only_brief_failures();
}
