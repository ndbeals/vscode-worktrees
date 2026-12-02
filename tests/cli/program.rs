//! Running `vscode-worktrees`, and reading its output.

use std::path::Path;
use std::process::Command;

use serde_json::Value;

use crate::common::TestRepo;

/// `vscode-worktrees`, with its home and config folders pointed at an empty place, and without
/// any variables that change its output.
pub fn command(repo: &TestRepo, dir: &Path, args: &[&str]) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_vscode-worktrees"));
    command.args(args);
    isolated(command, repo, dir)
}

pub fn isolated(mut command: Command, repo: &TestRepo, dir: &Path) -> Command {
    command.current_dir(dir);
    for name in ["APPDATA", "HOME", "XDG_CONFIG_HOME"] {
        command.env(name, repo.base.join("empty-home"));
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

pub fn vscode_worktrees(
    repo: &TestRepo,
    dir: &Path,
    args: &[&str],
) -> (Option<i32>, String, String) {
    run(&mut command(repo, dir, args))
}

pub fn run(command: &mut Command) -> (Option<i32>, String, String) {
    let output = command.output().unwrap();
    let text = |bytes| String::from_utf8(bytes).unwrap();
    (
        output.status.code(),
        text(output.stdout),
        text(output.stderr),
    )
}

/// Removes each text event's timestamp. Fails if one doesn't have it.
pub fn without_times(out: &str) -> String {
    let event = |line: &str| {
        let (time, event) = line.split_once(' ').unwrap();
        assert!(time.len() == 27 && time.ends_with('Z'), "{line}");
        format!("{event}\n")
    };
    out.lines().map(event).collect()
}

/// Whether any text in `value` has an ESC. This has to check the parsed JSON, because an ESC is
/// escaped in the raw JSON.
pub fn has_escape(value: &Value) -> bool {
    match value {
        Value::String(text) => text.contains('\x1b'),
        Value::Array(values) => values.iter().any(has_escape),
        Value::Object(values) => values.values().any(has_escape),
        _ => false,
    }
}

/// Fails if any line isn't a JSON object, or has colour.
pub fn json_lines(text: &str) -> Vec<Value> {
    let parse = |line| {
        let value: Value = serde_json::from_str(line).unwrap_or_else(|e| panic!("{e}: {line}"));
        assert!(value.is_object(), "{line}");
        assert!(!line.contains('\x1b') && !has_escape(&value), "{line:?}");
        value
    };
    text.lines().map(parse).collect()
}
