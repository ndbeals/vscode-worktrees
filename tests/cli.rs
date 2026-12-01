//! Tests that run the built program.

mod common;

use std::fs;
use std::io::{BufRead, BufReader};
use std::path::Path;
#[cfg(unix)]
use std::process::Child;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use common::{TestRepo, git};
use serde_json::{Value, json};

/// `vscode-worktrees`, with VS Code's data folder pointed at an empty place, and without any variables that
/// change its output.
fn command(repo: &TestRepo, dir: &Path, args: &[&str]) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_vscode-worktrees"));
    command.args(args);
    isolated(command, repo, dir)
}

fn isolated(mut command: Command, repo: &TestRepo, dir: &Path) -> Command {
    command.current_dir(dir);
    for name in ["APPDATA", "HOME", "XDG_CONFIG_HOME"] {
        command.env(name, repo.base.join("no-vscode"));
    }
    for name in [
        "RUST_LOG",
        "RUST_BACKTRACE",
        "RUST_LIB_BACKTRACE",
        "NO_COLOR",
        "CLICOLOR",
        "CLICOLOR_FORCE",
        "FORCE_COLOR",
        "NO_GRAPHICS",
    ] {
        command.env_remove(name);
    }
    command
}

fn vscode_worktrees(repo: &TestRepo, dir: &Path, args: &[&str]) -> (Option<i32>, String, String) {
    run(&mut command(repo, dir, args))
}

fn run(command: &mut Command) -> (Option<i32>, String, String) {
    let output = command.output().unwrap();
    let text = |bytes| String::from_utf8(bytes).unwrap();
    (
        output.status.code(),
        text(output.stdout),
        text(output.stderr),
    )
}

/// Removes each text event's timestamp. Fails if one doesn't have it.
fn without_times(out: &str) -> String {
    let event = |line: &str| {
        let (time, event) = line.split_once(' ').unwrap();
        assert!(time.len() == 27 && time.ends_with('Z'), "{line}");
        format!("{event}\n")
    };
    out.lines().map(event).collect()
}

/// Whether any text in `value` has an ESC. This has to check the parsed JSON, because an ESC is
/// escaped in the raw JSON.
fn has_escape(value: &Value) -> bool {
    match value {
        Value::String(text) => text.contains('\x1b'),
        Value::Array(values) => values.iter().any(has_escape),
        Value::Object(values) => values.values().any(has_escape),
        _ => false,
    }
}

/// Fails if any line isn't a JSON object, or has colour.
fn json_lines(text: &str) -> Vec<Value> {
    let parse = |line| {
        let value: Value = serde_json::from_str(line).unwrap_or_else(|e| panic!("{e}: {line}"));
        assert!(value.is_object(), "{line}");
        assert!(!line.contains('\x1b') && !has_escape(&value), "{line:?}");
        value
    };
    text.lines().map(parse).collect()
}

/// A repo with a worktree to add, and a workspace file that gives a warning, because one of its
/// entries has a NUL. The file has it as a JSON escape.
fn repo_with_warning() -> TestRepo {
    let repo = TestRepo::new();
    repo.add_worktree("wt", "wt");
    let text = json!({ "folders": [{ "path": "bad\0path" }] }).to_string();
    fs::write(repo.root.join("a.code-workspace"), text).unwrap();
    repo
}

/// A repo with two workspace files, so `vscode-worktrees` can't choose one.
fn repo_with_two_files() -> TestRepo {
    let repo = TestRepo::new();
    for name in ["a", "b"] {
        fs::write(repo.root.join(format!("{name}.code-workspace")), "{}").unwrap();
    }
    repo
}

#[cfg(unix)]
fn press_ctrl_c(child: &Child) {
    Command::new("kill")
        .args(["-INT", &child.id().to_string()])
        .status()
        .unwrap();
}

#[test]
fn creates_then_reuses_a_workspace_file() {
    let repo = TestRepo::new();
    repo.add_worktree("wt", "main/.claude/worktrees/wt");
    let (code, out, err) = vscode_worktrees(&repo, &repo.root, &["-w", "mine"]);
    assert_eq!((code, err.as_str()), (Some(0), ""));
    let out = without_times(&out);
    assert!(
        out.starts_with("created mine.code-workspace (none found here or open)\nopen    "),
        "{out}"
    );
    assert!(
        out.ends_with(
            "mine.code-workspace in VS Code to see worktrees\n\
             added   .claude/worktrees/wt [wt] (wasn't listed)\n\
             success 1 added, exiting\n"
        ),
        "{out}"
    );
    let text = fs::read_to_string(repo.root.join("mine.code-workspace")).unwrap();
    assert_eq!(text.matches("\"vscode-worktrees-managed\": true").count(), 1);

    let (code, out, _) = vscode_worktrees(&repo, &repo.root, &[]);
    assert_eq!(code, Some(0));
    assert!(
        without_times(&out).ends_with(
            "checked mine.code-workspace (no changes, 1 worktree listed)\n\
             success no changes, exiting\n"
        ),
        "{out}"
    );
}

#[test]
fn says_what_it_removed_and_which_name_it_ignored() {
    let repo = TestRepo::new();
    let removed = repo.add_worktree("removed", "main/removed");
    let deleted = repo.add_worktree("fix/deleted", "main/fix/deleted");
    assert_eq!(vscode_worktrees(&repo, &repo.root, &[]).0, Some(0));

    let remove = ["worktree", "remove", removed.to_str().unwrap()];
    git(&repo.root, &remove);
    fs::remove_dir_all(&deleted).unwrap(); // git still lists this one
    let left = repo.root.join(".claude/worktrees/left");
    fs::create_dir_all(&left).unwrap();
    let file = repo.root.join("main.code-workspace");
    let mut workspace: Value = serde_json::from_slice(&fs::read(&file).unwrap()).unwrap();
    let folders = workspace["folders"].as_array_mut().unwrap();
    folders.sort_by_key(|folder| folder["path"].to_string());
    folders.push(json!({ "path": ".claude/worktrees/left" }));
    fs::write(&file, workspace.to_string()).unwrap();

    let (code, out, err) = vscode_worktrees(&repo, &repo.root, &["-w", "mine"]);
    assert_eq!((code, err.as_str()), (Some(0), ""));
    let out = without_times(&out);
    assert!(
        out.starts_with(
            "using   main.code-workspace (only one here, none found open)\n\
             ignored -w mine (new files only, using main.code-workspace)\n"
        ),
        "{out}"
    );
    assert!(
        out.ends_with(
            "removed fix/deleted [fix/deleted] from workspace (worktree gone)\n\
             removed removed from workspace (worktree gone)\n\
             removed .claude/worktrees/left from workspace (not a live worktree)\n\
             success 3 removed, exiting\n"
        ),
        "{out}"
    );
}

#[test]
fn json_messages_have_the_same_details() {
    let repo = TestRepo::new();
    repo.add_worktree("fix/wt", "main/fix/wt");
    let (code, out, err) = vscode_worktrees(&repo, &repo.root, &["--json"]);
    assert_eq!((code, err.as_str()), (Some(0), ""));
    let mut events = json_lines(&out);
    for event in &mut events {
        event.as_object_mut().unwrap().remove("timestamp");
    }
    assert_eq!(
        events[events.len() - 2..],
        [
            json!({
                "event": "added",
                "message": "fix/wt [fix/wt] (wasn't listed)",
                "path": "fix/wt"
            }),
            json!({ "event": "done", "message": "1 added, exiting", "changed": true }),
        ]
    );
}

#[test]
fn explains_where_to_run_it() {
    let repo = TestRepo::new();
    let sub = repo.root.join("sub");
    fs::create_dir(&sub).unwrap();
    for args in [&[][..], &["sync"], &["watch"]] {
        let (code, out, err) = vscode_worktrees(&repo, &sub, args);
        assert_eq!((code, out.as_str()), (Some(1), ""));
        assert!(
            err.contains("vscode_worktrees::repo::not_top") && err.contains(&repo.root.display().to_string()),
            "{err}"
        );
        let (code, out, err) = vscode_worktrees(&repo, &repo.base, args);
        assert_eq!((code, out.as_str()), (Some(1), ""));
        assert!(err.contains("vscode_worktrees::repo::not_found"), "{err}");
    }
}

#[test]
fn cannot_choose_between_files_in_either_mode() {
    let repo = repo_with_two_files();
    for args in [&[][..], &["sync"], &["watch"]] {
        let (code, out, err) = vscode_worktrees(&repo, &repo.root, args);
        assert_eq!((code, out.as_str()), (Some(1), ""));
        for part in [
            "vscode_worktrees::choose::several_found",
            "a.code-workspace",
            "b.code-workspace",
        ] {
            assert!(err.contains(part), "no {part}: {err}");
        }
    }
}

#[test]
fn a_failed_sync_does_not_print_success() {
    let repo = TestRepo::new();
    fs::write(repo.root.join("a.code-workspace"), "{").unwrap();
    let (code, out, err) = vscode_worktrees(&repo, &repo.root, &[]);
    assert_eq!(code, Some(1));
    assert!(
        without_times(&out).starts_with("using ") && !out.contains("success"),
        "{out}"
    );
    assert!(err.contains("vscode_worktrees::workspace::invalid"), "{err}");
}

#[test]
fn prints_a_completion_script_outside_a_repo() {
    let repo = TestRepo::new();
    for args in [
        &["completion", "powershell"][..],
        &["completion", "powershell", "--json", "-q"],
    ] {
        let (code, out, err) = vscode_worktrees(&repo, &repo.base, args);
        assert_eq!((code, err.as_str()), (Some(0), ""), "{args:?}");
        assert!(
            out.contains("Register-ArgumentCompleter") && out.contains("'vscode-worktrees' __complete_word__"),
            "{out}"
        );
    }
}

#[cfg(unix)]
#[test]
fn prints_a_completion_script_after_its_folder_is_deleted() {
    let repo = TestRepo::new();
    let dir = repo.base.join("deleted");
    fs::create_dir(&dir).unwrap();
    let mut shell = Command::new("sh");
    shell
        .args(["-c", r#"rmdir "$1" && exec "$0" completion fish"#])
        .arg(env!("CARGO_BIN_EXE_vscode-worktrees"))
        .arg(&dir);
    let (code, out, err) = run(&mut isolated(shell, &repo, &dir));
    assert_eq!((code, err.as_str()), (Some(0), ""));
    assert!(out.contains("__complete_word__"), "{out}");
}

#[test]
fn an_unknown_completion_flag_is_not_a_shell() {
    let repo = TestRepo::new();
    let (code, out, err) = vscode_worktrees(&repo, &repo.base, &["completion", "--bad"]);
    assert_eq!((code, out.as_str()), (Some(2), ""));
    assert!(err.contains("unexpected argument '--bad'"), "{err}");
}

#[test]
fn prints_its_usage_spec_even_with_json() {
    let repo = TestRepo::new();
    for args in [&["__usage_spec__"][..], &["__usage_spec__", "--json"]] {
        let (code, out, err) = vscode_worktrees(&repo, &repo.base, args);
        assert_eq!((code, err.as_str()), (Some(0), ""), "{args:?}");
        assert!(out.starts_with("name vscode-worktrees\n"), "{out}");
        assert!(
            out.contains("\ncmd sync ") && out.contains("\ncmd watch "),
            "{out}"
        );
    }
}

#[test]
fn answers_completion_requests() {
    let repo = TestRepo::new();
    let args = ["__complete_word__", "--shell", "fish", "--line", "vscode-worktrees w"];
    let (code, out, err) = vscode_worktrees(&repo, &repo.base, &args);
    assert_eq!((code, err.as_str()), (Some(0), ""));
    assert!(out.starts_with("watch\t"), "{out}");

    let args = ["__complete_word__", "--shell", "fish", "--line", "vscode-worktrees s"];
    let (code, out, err) = vscode_worktrees(&repo, &repo.base, &args);
    assert_eq!((code, err.as_str()), (Some(0), ""));
    assert!(out.starts_with("sync\tSync once (default)"), "{out}");

    // The marker that asks the shell to complete files has to keep its control character.
    let args = ["__complete_word__", "--shell", "fish", "--line", "vscode-worktrees -w "];
    let (code, out, _) = vscode_worktrees(&repo, &repo.base, &args);
    assert_eq!(code, Some(0));
    assert!(out.contains("\x01files"), "{out:?}");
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
    assert!(lines.any(|line| without_times(&line.unwrap()).starts_with("added ")));
    press_ctrl_c(&child);
    let last = lines.last().unwrap().unwrap();
    assert_eq!(without_times(&last), "stopped watch ended, exiting\n");
    assert!(child.wait().unwrap().success());
}

#[test]
fn watch_mode_syncs_soon_after_worktrees_change() {
    let repo = TestRepo::new();
    let first = repo.add_worktree("first", "first");
    let mut child = command(&repo, &repo.root, &["watch", "--json"])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut lines = BufReader::new(child.stdout.take().unwrap()).lines();
    // The timer gives these events too, so this can't wait forever.
    let mut wait_for = |name| lines.any(|line| json_lines(&line.unwrap())[0]["event"] == name);

    let mut found = vec![wait_for("added")];
    let started = Instant::now();
    git(&repo.root, &["worktree", "remove", first.to_str().unwrap()]);
    found.push(wait_for("removed"));
    // That was the only worktree, so git also deleted the folder that lists them.
    let listed = repo.root.join(".git/worktrees").exists();
    repo.add_worktree("second", "second");
    found.push(wait_for("added"));
    let time = started.elapsed();

    child.kill().unwrap();
    let output = child.wait_with_output().unwrap();
    assert_eq!(String::from_utf8(output.stderr).unwrap(), "");
    assert_eq!((found, listed), (vec![true; 3], false));
    assert!(time < Duration::from_secs(20), "{time:?}");
}

#[test]
fn json_output_has_events_and_reports() {
    let repo = repo_with_warning();
    for changed in [true, false] {
        let (code, out, err) = vscode_worktrees(&repo, &repo.root, &["--json"]);
        assert_eq!(code, Some(0));
        let (events, reports) = (json_lines(&out), json_lines(&err));
        for event in &events {
            assert!(event["event"].is_string(), "{event}");
            let time = event["timestamp"].as_str().unwrap_or_default();
            assert!(time.len() == 27 && time.ends_with('Z'), "{event}");
        }
        assert!(reports.iter().all(|report| report["severity"].is_string()));
        let code = "vscode_worktrees::sync::folder_unknown";
        assert!(reports.iter().any(|report| report["code"] == code));
        let last = events.last().unwrap();
        assert_eq!(last["event"], "done");
        assert_eq!(last["changed"], changed);
    }
}

#[test]
fn json_errors_go_to_stderr() {
    let repo = repo_with_two_files();
    let sub = repo.root.join("sub");
    fs::create_dir(&sub).unwrap();
    for args in [&["--json"][..], &["--json", "watch"], &["watch", "--json"]] {
        for (dir, expected, severity) in [
            (&repo.root, "vscode_worktrees::choose::several_found", "error"),
            (&sub, "vscode_worktrees::repo::not_top", "warning"),
        ] {
            let (code, out, err) = vscode_worktrees(&repo, dir, args);
            assert_eq!((code, out.as_str()), (Some(1), ""), "{args:?}");
            let reports = json_lines(&err);
            assert_eq!(reports.len(), 1, "{err}");
            assert_eq!(reports[0]["code"], expected);
            assert_eq!(reports[0]["severity"], severity);
        }
    }
}

#[test]
fn bad_arguments_are_plain_text_even_with_json() {
    let repo = TestRepo::new();
    for args in [&["--bad"][..], &["--json", "--bad"], &["--bad", "--json"]] {
        let (code, out, err) = vscode_worktrees(&repo, &repo.root, args);
        assert_eq!((code, out.as_str()), (Some(2), ""), "{args:?}");
        assert!(err.contains("--bad"), "{err}");
        assert!(serde_json::from_str::<Value>(&err).is_err(), "{err}");
    }
    for args in [&["--json", "--help"][..], &["--json", "--version"], &["-V"]] {
        let (code, out, err) = vscode_worktrees(&repo, &repo.root, args);
        assert_eq!((code, err.as_str()), (Some(0), ""), "{args:?}");
        assert!(out.contains("vscode-worktrees") && !out.starts_with('{'), "{out}");
    }
}

#[test]
fn quiet_hides_only_stdout() {
    for args in [
        &["-q"][..],
        &["--quiet"],
        &["-q", "--json"],
        &["--quiet", "--json"],
    ] {
        let repo = repo_with_warning();
        let (code, out, err) = vscode_worktrees(&repo, &repo.root, args);
        assert_eq!((code, out.as_str()), (Some(0), ""), "{args:?}");
        assert!(err.contains("vscode_worktrees::sync::folder_unknown"), "{err}");
        let text = fs::read_to_string(repo.root.join("a.code-workspace")).unwrap();
        assert!(text.contains("vscode-worktrees-managed"), "{text}");
    }

    let repo = repo_with_two_files();
    for args in [&["-q"][..], &["-q", "watch"], &["watch", "-q"]] {
        let (code, out, err) = vscode_worktrees(&repo, &repo.root, args);
        assert_eq!((code, out.as_str()), (Some(1), ""), "{args:?}");
        assert!(err.contains("vscode_worktrees::choose::several_found"), "{err}");
    }
    let (code, out, _) = vscode_worktrees(&repo, &repo.root, &["-q", "--help"]);
    assert_eq!(code, Some(0));
    assert!(out.contains("--quiet"), "{out}");
}

#[test]
fn colour_flags_override_the_environment() {
    let (good, bad) = (repo_with_warning(), repo_with_two_files());
    let run_with = |repo: &TestRepo, args: &[&str], variable: &str| {
        let mut command = command(repo, &repo.root, args);
        if !variable.is_empty() {
            command.env(variable, "1");
        }
        run(&mut command)
    };
    let has_color = |text: &str| text.contains('\x1b');

    for (flag, variable, expected) in [
        (None, "", false),
        (Some("--color"), "", true),
        (Some("--color"), "NO_COLOR", true),
        (Some("--no-color"), "", false),
        (Some("--no-color"), "CLICOLOR_FORCE", false),
    ] {
        let (code, out, err) = run_with(&good, flag.as_slice(), variable);
        assert_eq!(code, Some(0));
        let found = (has_color(&out), has_color(&err));
        assert_eq!(found, (expected, expected), "{flag:?} {variable}");
        let Some(flag) = flag else { continue };
        for args in [&[flag][..], &[flag, "watch"], &["watch", flag]] {
            let (code, _, err) = run_with(&bad, args, variable);
            assert_eq!(code, Some(1));
            assert_eq!(has_color(&err), expected, "{args:?} {variable}");
        }
    }

    // `json_lines` fails if there's any colour.
    for repo in [&good, &bad] {
        for args in [&["--json", "--color"][..], &["--json", "--color", "-vv"]] {
            let (_, out, err) = run_with(repo, args, "CLICOLOR_FORCE");
            json_lines(&out);
            assert!(!json_lines(&err).is_empty(), "{args:?}");
        }
    }

    for args in [
        &["--color", "--no-color"][..],
        &["watch", "--color", "--no-color"],
        &["--color", "watch", "--no-color"],
        &["--no-color", "watch", "--color"],
    ] {
        assert_eq!(vscode_worktrees(&bad, &bad.root, args).0, Some(2), "{args:?}");
    }
}

#[test]
fn json_reports_remove_colour_codes_from_paths() {
    let repo = TestRepo::new();
    let path = "bad\0\x1b[31mred\x1b[0m";
    let text = json!({ "folders": [{ "path": path }] }).to_string();
    fs::write(repo.root.join("a.code-workspace"), text).unwrap();
    let (code, _, err) = vscode_worktrees(&repo, &repo.root, &["--json", "--color"]);
    assert_eq!(code, Some(0));
    let reports = json_lines(&err);
    assert_eq!(reports.len(), 1, "{err}");
    let message = reports[0]["message"].as_str().unwrap();
    assert!(message.ends_with("bad\0red"), "{message:?}");
}

#[test]
fn a_closed_stdout_does_not_stop_the_sync() {
    for args in [&[][..], &["--json"]] {
        let repo = TestRepo::new();
        repo.add_worktree("wt", "wt");
        let (reader, writer) = std::io::pipe().unwrap();
        drop(reader);
        let (code, _, err) = run(command(&repo, &repo.root, args)
            .stdout(writer)
            .stderr(Stdio::piped()));
        assert_eq!((code, err.as_str()), (Some(0), ""), "{args:?}");
        let text = fs::read_to_string(repo.root.join("main.code-workspace")).unwrap();
        assert!(text.contains("vscode-worktrees-managed"), "{text}");
    }
}

#[cfg(unix)]
#[test]
fn quiet_watch_prints_nothing_to_stdout() {
    for (args, last) in [
        (&["watch", "-q"][..], None),
        (&["watch", "-q", "--json"], None),
        (&["watch", "--json"], Some("stopped")),
    ] {
        let repo = repo_with_warning();
        let child = command(&repo, &repo.root, args)
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let file = repo.root.join("a.code-workspace");
        let start = Instant::now();
        while !fs::read_to_string(&file).unwrap().contains("vscode-worktrees-managed") {
            assert!(start.elapsed() < Duration::from_secs(10), "{args:?}");
            std::thread::sleep(Duration::from_millis(20));
        }
        press_ctrl_c(&child);
        let output = child.wait_with_output().unwrap();
        assert_eq!(output.status.code(), Some(0), "{args:?}");
        let events = json_lines(std::str::from_utf8(&output.stdout).unwrap());
        let found = events.last().map(|event| event["event"].as_str().unwrap());
        assert_eq!(found, last, "{args:?}");
    }
}

/// A repo whose workspace file is already up to date.
fn synced_repo() -> TestRepo {
    let repo = TestRepo::new();
    repo.add_worktree("wt", "wt");
    assert_eq!(vscode_worktrees(&repo, &repo.root, &[]).0, Some(0));
    repo
}

#[test]
fn sync_is_the_default_command() {
    let repo = synced_repo();
    let sync = |args: &[&str]| {
        let (code, out, err) = vscode_worktrees(&repo, &repo.root, args);
        (code, without_times(&out), err)
    };
    let expected = sync(&[]);
    assert_eq!(expected.0, Some(0));
    for args in [&["sync"][..], &["--"]] {
        assert_eq!(sync(args), expected, "{args:?}");
    }
    let sync_json = |args: &[&str]| {
        let (code, out, err) = vscode_worktrees(&repo, &repo.root, args);
        let mut events = json_lines(&out);
        for event in &mut events {
            event["timestamp"].take();
        }
        (code, events, err)
    };
    let expected = sync_json(&["--json"]);
    for args in [&["sync", "--json"][..], &["--json", "sync"]] {
        assert_eq!(sync_json(args), expected, "{args:?}");
    }

    for args in [&["-w", "mine", "sync"][..], &["sync", "-w", "mine"]] {
        let repo = TestRepo::new();
        assert_eq!(vscode_worktrees(&repo, &repo.root, args).0, Some(0), "{args:?}");
        assert!(repo.root.join("mine.code-workspace").exists(), "{args:?}");
    }

    let (code, out, _) = vscode_worktrees(&repo, &repo.base, &["--help"]);
    assert_eq!(code, Some(0));
    assert!(out.contains("[SUBCOMMAND]"), "{out}");
    let is_sync = |line: &str| {
        let line = line.trim();
        line.starts_with("sync ") && line.ends_with("Sync once (default)")
    };
    assert!(out.lines().any(is_sync), "{out}");
}

#[test]
fn every_help_page_explains_short_and_full_help() {
    let repo = TestRepo::new();
    for command in [&[][..], &["sync"], &["watch"], &["completion"]] {
        for (flag, full) in [("-h", false), ("--help", true)] {
            let args = [command, &[flag]].concat();
            let (code, out, err) = vscode_worktrees(&repo, &repo.base, &args);
            assert_eq!((code, err.as_str()), (Some(0), ""), "{args:?}");
            // Long lines are wrapped.
            let out = out.split_whitespace().collect::<Vec<_>>().join(" ");
            let note = "-h, --help Print help: -h for short help, --help for full help";
            assert_eq!(out.matches(note).count(), 1, "{args:?}: {out}");
            assert_eq!(out.matches("-h, --help").count(), 1, "{args:?}: {out}");
            assert_eq!(out.contains("Exit code 2"), full, "{args:?}: {out}");
        }
    }
}

#[test]
fn mistyped_commands_get_suggestions() {
    let repo = TestRepo::new();
    for (typed, suggested) in [("wach", "watch"), ("syn", "sync")] {
        let tip = format!("a similar subcommand exists: '{suggested}'");
        for args in [&[typed][..], &["--json", typed]] {
            let (code, out, err) = vscode_worktrees(&repo, &repo.root, args);
            assert_eq!((code, out.as_str()), (Some(2), ""), "{args:?}");
            assert!(err.contains(&tip), "{err}");
        }
    }
}

#[test]
fn sync_takes_no_arguments() {
    let repo = TestRepo::new();
    let (code, out, err) = vscode_worktrees(&repo, &repo.root, &["sync", "extra"]);
    assert_eq!((code, out.as_str()), (Some(2), ""));
    assert!(err.contains("unexpected argument 'extra'"), "{err}");
    assert!(!repo.root.join("main.code-workspace").exists());
}

#[test]
fn logs_only_appear_when_asked_for() {
    let repo = synced_repo();
    let (code, expected, err) = vscode_worktrees(&repo, &repo.root, &[]);
    assert_eq!((code, err.as_str()), (Some(0), ""));
    let expected = without_times(&expected);
    for (args, trace) in [
        (&["-v"][..], false),
        (&["--verbose"], false),
        (&["-vv"], true),
        (&["-v", "-v"], true),
    ] {
        let (code, out, err) = vscode_worktrees(&repo, &repo.root, args);
        assert_eq!(
            (code, without_times(&out)),
            (Some(0), expected.clone()),
            "{args:?}"
        );
        assert!(err.contains("chose workspace file"), "{err}");
        assert_eq!(err.contains("kept entry"), trace, "{args:?}: {err}");
    }

    let repo = repo_with_two_files();
    for args in [&["-v", "watch"][..], &["watch", "-v"]] {
        let (code, _, err) = vscode_worktrees(&repo, &repo.root, args);
        assert_eq!(code, Some(1));
        let log = err.find("found workspace files").expect(&err);
        assert!(log < err.find("vscode_worktrees::choose::several_found").unwrap());
    }
    for args in [
        &["-q", "-v"][..],
        &["-q", "watch", "-v"],
        &["-v", "watch", "-q"],
    ] {
        assert_eq!(vscode_worktrees(&repo, &repo.root, args).0, Some(2), "{args:?}");
    }
}

#[test]
fn verbose_logs_explain_a_run() {
    let repo = TestRepo::new();
    repo.add_worktree("kept", "kept");
    let old = repo.add_worktree("old", "old");
    let mut messages = vec![];
    let mut sync = || {
        let (code, _, err) = vscode_worktrees(&repo, &repo.root, &["--json", "-vv"]);
        assert_eq!(code, Some(0), "{err}");
        let logs = json_lines(&err).into_iter();
        messages.extend(logs.map(|log| log["fields"]["message"].as_str().unwrap().to_owned()));
    };
    sync();

    let file = repo.root.join("main.code-workspace");
    let mut workspace: Value = serde_json::from_slice(&fs::read(&file).unwrap()).unwrap();
    let by_hand = repo.add_worktree("by-hand", "by-hand");
    let folders = workspace["folders"].as_array_mut().unwrap();
    folders.push(json!({ "path": by_hand }));
    folders.push(json!({ "path": "users-own" }));
    fs::write(&file, workspace.to_string()).unwrap();
    common::git(&repo.root, &["worktree", "remove", old.to_str().unwrap()]);
    sync();
    sync();

    for message in [
        "starting",
        "checked VS Code",
        "found workspace files",
        "chose workspace file",
        "chose name",
        "skipped name provider",
        "checked ignore rule",
        "found worktree",
        "added entry",
        "marked entry",
        "removed entry",
        "kept entry",
        "wrote workspace file",
        "workspace file unchanged",
    ] {
        assert!(messages.iter().any(|m| m == message), "no {message}");
    }
}

#[test]
fn each_json_line_is_one_kind() {
    let repo = repo_with_warning();
    let (code, out, err) = vscode_worktrees(&repo, &repo.root, &["--json", "-vv"]);
    assert_eq!(code, Some(0));
    assert!(
        json_lines(&out)
            .iter()
            .all(|line| line["event"].is_string())
    );
    let lines = json_lines(&err);
    let count = |key: &str| lines.iter().filter(|line| line.get(key).is_some()).count();
    let (reports, logs) = (count("severity"), count("level"));
    assert!(reports > 0 && logs > 0, "{err}");
    for line in &lines {
        let both = (line.get("severity").is_some(), line.get("level").is_some());
        assert!(both.0 != both.1, "{line}");
    }
}

#[test]
fn log_format_only_changes_logs() {
    let is_json = |line: &str| serde_json::from_str::<Value>(line).is_ok_and(|v| v.is_object());
    let repo = synced_repo();
    for (args, json_out, json_logs) in [
        (&["-v"][..], false, false),
        (&["-v", "--log-format", "pretty"], false, false),
        (&["-v", "--log-format", "json"], false, true),
        (&["-v", "--json"], true, true),
        (&["-v", "--json", "--log-format", "pretty"], true, false),
        (&["-v", "--json", "--log-format", "json"], true, true),
    ] {
        let (code, out, err) = vscode_worktrees(&repo, &repo.root, args);
        assert_eq!(code, Some(0));
        assert!(!out.is_empty() && !err.is_empty(), "{args:?}");
        assert!(out.lines().all(|line| is_json(line) == json_out), "{out}");
        assert!(err.lines().all(|line| is_json(line) == json_logs), "{err}");
    }
    assert_eq!(vscode_worktrees(&repo, &repo.root, &["--log-format", "x"]).0, Some(2));

    let repo = repo_with_two_files();
    for color in [false, true] {
        let mut args = vec!["-v", "--json", "--log-format", "pretty"];
        if color {
            args.push("--color");
        }
        let (_, _, err) = vscode_worktrees(&repo, &repo.root, &args);
        let (reports, logs): (Vec<_>, Vec<_>) = err.lines().partition(|line| is_json(line));
        assert_eq!(reports.len(), 1, "{err}");
        assert!(reports[0].contains("vscode_worktrees::choose::several_found"), "{err}");
        assert!(!reports[0].contains('\x1b'), "{err:?}");
        assert!(!logs.is_empty(), "{err}");
        assert!(
            logs.iter().all(|line| line.contains('\x1b') == color),
            "{err:?}"
        );
    }
    for args in [
        &["--log-format", "json", "watch", "-v"][..],
        &["watch", "-v", "--log-format", "json"],
    ] {
        let (_, _, err) = vscode_worktrees(&repo, &repo.root, args);
        assert!(err.lines().any(is_json), "{args:?}: {err}");
    }
    let (_, _, err) = vscode_worktrees(&repo, &repo.root, &["watch", "-v", "--json"]);
    assert!(err.lines().all(is_json), "{err}");
    let args = ["--log-format", "pretty", "watch", "-v", "--json"];
    let (_, _, err) = vscode_worktrees(&repo, &repo.root, &args);
    assert!(err.lines().any(|line| !is_json(line)), "{err}");
    let (_, out, _) = vscode_worktrees(&repo, &repo.root, &["--help"]);
    assert!(!out.contains("(default: pretty)"), "{out}");
}

#[test]
fn pretty_log_messages_line_up() {
    for color in ["--no-color", "--color"] {
        let repo = TestRepo::new();
        repo.add_worktree("linked", "linked");
        let (code, _, err) = vscode_worktrees(&repo, &repo.root, &["-vv", color]);
        assert_eq!(code, Some(0), "{err}");
        let logs = anstream::adapter::strip_str(&err).to_string();
        assert!(logs.contains("added entry"), "{logs}");
        for line in logs.lines() {
            // If a new module's name is too long, increase `TARGET_WIDTH`.
            let (_, line) = line.split_once(' ').unwrap();
            let (start, message) = line.split_at(26);
            assert!(start.trim_end().ends_with(':'), "{line}");
            assert!(start.ends_with(' ') && !message.starts_with(' '), "{line}");
            assert!(!start.contains("vscode_worktrees::"), "{line}");
        }
    }
}

#[test]
fn rust_log_works_without_verbose() {
    let repo = synced_repo();
    for (value, text) in [
        ("vscode_worktrees=debug", "chose workspace file"),
        ("!!!", "vscode_worktrees::log::filter"),
    ] {
        let (code, _, err) = run(command(&repo, &repo.root, &[]).env("RUST_LOG", value));
        assert_eq!(code, Some(0));
        assert!(err.contains(text), "{err}");
    }
}
