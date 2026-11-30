//! Keeps a VS Code workspace file in step with the repo's git worktrees.

mod worktrees;

use std::process::ExitCode;

fn main() -> ExitCode {
    let result = match std::env::args().nth(1).as_deref() {
        Some("worktrees") => worktrees::run(),
        _ => Err("usage: vscode-worktrees worktrees".into()),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("error: {e}");
            ExitCode::FAILURE
        }
    }
}
