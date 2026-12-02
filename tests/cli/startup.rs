//! Tests of starting up: choosing or creating the workspace file, then the first sync.

use std::fs;
use std::path::Path;

use rstest::rstest;

use crate::common::TestRepo;
use crate::program::{command, json_lines, vscode_worktrees};
use crate::watching::{Ended, Running, Watching};
use crate::workspace::{Base, assert_text, listed_path, text, workspace_files, write_existing};

#[derive(Clone, Copy, PartialEq)]
enum Mode {
    Once,
    Watch,
}

enum Expected {
    /// `None` is the package's name, or the folder's if there's no `Cargo.toml`.
    Created(Option<&'static str>),
    /// The file's name, and the `using` reason.
    Used(&'static str, &'static str),
    SeveralFound,
}
use Expected::*;

fn name_args(flag: Option<&str>) -> Vec<&str> {
    flag.map_or(vec![], |name| vec!["-w", name])
}

/// Only for runs without `-v`, because it counts everything on stderr as a report.
fn ended((code, out, err): (Option<i32>, String, String)) -> Ended {
    Ended {
        code,
        events: json_lines(&out),
        reports: json_lines(&err),
        syncs: 0,
    }
}

fn assert_only_report(ended: &Ended, severity: &str, code: &str) {
    let [report] = &ended.reports[..] else {
        panic!("{ended:#?}");
    };
    assert_eq!(report["severity"], severity, "{report}");
    assert_eq!(report["code"], code, "{report}");
}

/// Runs `vscode-worktrees` in the root, and stops watch mode after its first sync. Checks that it
/// uses `<name>.code-workspace` for this reason, or creates it if there's no reason. Also checks
/// the whole file, that `added` are the only entries it added, and that no other workspace files
/// were changed or created. The caller checks the reports.
fn assert_starts(
    repo: &TestRepo,
    flag: Option<&str>,
    mode: Mode,
    (name, reason): (&str, Option<&str>),
    added: &[String],
) -> Ended {
    let mut before = workspace_files(&repo.root);
    let args = name_args(flag);
    let ended = match mode {
        Mode::Once => {
            let args = [&["--json"], &args[..]].concat();
            let ended = ended(vscode_worktrees(repo, &repo.root, &args));
            assert_eq!(ended.code, Some(0), "{ended:#?}");
            let last = ended.events.last().unwrap();
            assert_eq!(last["event"], "done", "{ended:#?}");
            assert_eq!(last["changed"], !added.is_empty(), "{ended:#?}");
            ended
        }
        Mode::Watch => Watching::start(repo, &args, 3600).stop(),
    };

    let [first, second, ..] = &ended.events[..] else {
        panic!("{ended:#?}");
    };
    let file_name = format!("{name}.code-workspace");
    let event = if reason.is_some() { "using" } else { "created" };
    assert_eq!(first["event"], event, "{ended:#?}");
    assert_eq!(first["reason"].as_str(), reason, "{ended:#?}");
    let file = Path::new(first["file"].as_str().unwrap());
    assert_eq!(file.file_name().unwrap(), file_name.as_str());
    assert_eq!(second["event"], "open", "{ended:#?}");
    assert_eq!(second["folder_open"], false, "{ended:#?}");
    assert_eq!(second["file"], first["file"], "{ended:#?}");
    let events = ended.events.iter();
    let paths: Vec<_> = events
        .filter(|event| event["event"] == "added")
        .map(|event| event["path"].as_str().unwrap())
        .collect();
    assert_eq!(paths, added);

    let base = match reason {
        Some(_) => Base::Existing,
        None => Base::New,
    };
    assert_text(&repo.root.join(&file_name), base, added);
    let mut after = workspace_files(&repo.root);
    assert!(after.remove(&file_name).is_some(), "no {file_name}");
    assert_eq!(before.remove(&file_name).is_some(), reason.is_some());
    assert_eq!(after, before);
    ended
}

/// Runs `vscode-worktrees` in `dir` until it exits by itself. Checks that it fails with only this
/// error, sends no events, and doesn't change or create any workspace files there.
fn assert_fails(repo: &TestRepo, dir: &Path, flag: Option<&str>, mode: Mode, error: &str) {
    let before = workspace_files(dir);
    let args = name_args(flag);
    let ended = ended(match mode {
        Mode::Once => vscode_worktrees(repo, dir, &[&["--json"], &args[..]].concat()),
        Mode::Watch => {
            let args = [&["watch", "--json"], &args[..]].concat();
            Running::spawn(command(repo, dir, &args)).finish()
        }
    });
    assert_eq!(ended.code, Some(1), "{ended:#?}");
    assert!(ended.events.is_empty(), "{ended:#?}");
    assert_only_report(&ended, "error", error);
    assert_eq!(workspace_files(dir), before);
}

#[rstest]
#[case::none(&[], None, Created(None))]
#[case::none_named(&[], Some("chosen"), Created(Some("chosen")))]
#[case::one(&["first"], None, Used("first", "only"))]
#[case::one_match(&["first"], Some("first"), Used("first", "named"))]
#[case::one_no_match(&["first"], Some("chosen"), Created(Some("chosen")))]
#[case::several(&["first", "second"], None, SeveralFound)]
#[case::several_match(&["first", "second"], Some("second"), Used("second", "named"))]
#[case::several_no_match(&["first", "second"], Some("chosen"), Created(Some("chosen")))]
fn starts(
    #[case] files: &[&str],
    #[case] flag: Option<&str>,
    #[case] expected: Expected,
    #[values(false, true)] cargo: bool,
    #[values(false, true)] worktree: bool,
    #[values(Mode::Once, Mode::Watch)] mode: Mode,
) {
    let repo = TestRepo::new();
    for name in files {
        write_existing(&repo, name);
    }
    if cargo {
        let manifest = "[package]\nname = \"from-cargo\"";
        fs::write(repo.root.join("Cargo.toml"), manifest).unwrap();
    }
    let mut added = vec![];
    if worktree {
        added.push(listed_path(&repo, &repo.add_worktree("wt", "wt")));
    }

    let chosen = match expected {
        Created(Some(name)) => (name, None),
        Created(None) if cargo => ("from-cargo", None),
        Created(None) => ("main", None),
        Used(name, reason) => (name, Some(reason)),
        SeveralFound => {
            let error = "vscode_worktrees::choose::several_found";
            return assert_fails(&repo, &repo.root, flag, mode, error);
        }
    };
    assert_starts(&repo, flag, mode, chosen, &added).assert_no_reports();
}

#[rstest]
fn outside_a_repo_changes_nothing(
    #[values(None, Some("chosen"))] flag: Option<&str>,
    #[values(Mode::Once, Mode::Watch)] mode: Mode,
) {
    let repo = TestRepo::new();
    let file = repo.base.join("first.code-workspace");
    fs::write(file, text(Base::Existing, &[])).unwrap();
    assert_fails(
        &repo,
        &repo.base,
        flag,
        mode,
        "vscode_worktrees::repo::not_found",
    );
}

#[rstest]
fn a_broken_manifest_warns_and_uses_the_folder(#[values(Mode::Once, Mode::Watch)] mode: Mode) {
    let repo = TestRepo::new();
    fs::write(repo.root.join("Cargo.toml"), "[package").unwrap();
    let ended = assert_starts(&repo, None, mode, ("main", None), &[]);
    assert_only_report(&ended, "warning", "vscode_worktrees::name::cargo");
}

#[rstest]
#[case::name(&[], Some("chosen"), ("chosen", None))]
#[case::file(&["first"], None, ("first", Some("only")))]
fn a_broken_manifest_is_not_read_if_there_is_a_name_or_file(
    #[case] files: &[&str],
    #[case] flag: Option<&str>,
    #[case] chosen: (&str, Option<&str>),
    #[values(Mode::Once, Mode::Watch)] mode: Mode,
) {
    let repo = TestRepo::new();
    for name in files {
        write_existing(&repo, name);
    }
    fs::write(repo.root.join("Cargo.toml"), "[package").unwrap();
    assert_starts(&repo, flag, mode, chosen, &[]).assert_no_reports();
}

#[rstest]
fn a_name_can_have_its_extension(#[values(Mode::Once, Mode::Watch)] mode: Mode) {
    let repo = TestRepo::new();
    write_existing(&repo, "first");
    let flag = Some("first.code-workspace");
    let chosen = ("first", Some("named"));
    assert_starts(&repo, flag, mode, chosen, &[]).assert_no_reports();
}

/// Tab completion adds `./`, or `.\` on Windows.
#[rstest]
fn a_name_can_start_with_the_current_folder(#[values(Mode::Once, Mode::Watch)] mode: Mode) {
    let mut flags = vec!["./first.code-workspace", "./first"];
    if cfg!(windows) {
        flags.push(r".\first.code-workspace");
    }
    for flag in flags {
        let repo = TestRepo::new();
        write_existing(&repo, "first");
        let chosen = ("first", Some("named"));
        assert_starts(&repo, Some(flag), mode, chosen, &[]).assert_no_reports();
    }
}

#[rstest]
fn a_name_follows_the_disks_case_rules(#[values(Mode::Once, Mode::Watch)] mode: Mode) {
    let repo = TestRepo::new();
    write_existing(&repo, "mine");
    let chosen = if repo.root.join("MINE.code-workspace").exists() {
        ("mine", Some("named"))
    } else {
        ("MINE", None)
    };
    assert_starts(&repo, Some("MINE"), mode, chosen, &[]).assert_no_reports();
}

#[rstest]
fn an_invalid_name_changes_nothing(
    #[values(0, 1, 2)] files: usize,
    #[values(
        ("", "vscode_worktrees::name::invalid"),
        ("a/", "vscode_worktrees::name::invalid"),
        ("a/b", "vscode_worktrees::choose::no_file")
    )]
    bad: (&str, &str),
    #[values(Mode::Once, Mode::Watch)] mode: Mode,
) {
    let (name, code) = bad;
    let repo = TestRepo::new();
    for name in &["first", "second"][..files] {
        write_existing(&repo, name);
    }
    // Git's template might not have this file.
    let exclude = || fs::read(repo.root.join(".git/info/exclude")).ok();
    let before = exclude();
    assert_fails(&repo, &repo.root, Some(name), mode, code);
    assert_eq!(exclude(), before);
}

#[rstest]
fn a_name_never_reads_vscode_data(#[values(Mode::Once, Mode::Watch)] mode: Mode) {
    let repo = TestRepo::new();
    write_existing(&repo, "first");
    // Windows and Linux use the first one, and macOS uses the second.
    for data in ["Code", "Library/Application Support/Code"] {
        let data = repo.base.join("no-vscode").join(data);
        fs::create_dir_all(&data).unwrap();
        fs::write(data.join("code.lock"), "?").unwrap();
    }
    // This shows that reading the data would give a warning.
    let ended = assert_starts(&repo, None, mode, ("first", Some("only")), &[]);
    assert_only_report(
        &ended,
        "warning",
        "vscode_worktrees::choose::windows_unknown",
    );

    let chosen = ("first", Some("named"));
    assert_starts(&repo, Some("first"), mode, chosen, &[]).assert_no_reports();
}
