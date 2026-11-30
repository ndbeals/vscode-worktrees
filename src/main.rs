//! Keeps a VS Code workspace file in step with the repo's git worktrees.

mod app;
mod choose;
mod create;
mod files;
mod folders;
mod name;
mod output;
mod paths;
mod repo;
mod sync;
#[cfg(test)]
#[path = "../tests/common/mod.rs"]
mod test_support;
mod vscode;
mod watch;

use std::env;
use std::process::ExitCode;

use usage_rs::{Args, Cli, Subcommands};

use crate::output::Stop;
use crate::vscode::VsCode;

/// Keeps a VS Code workspace file in step with the repo's git worktrees.
#[derive(Cli)]
#[usage(bin = "vscode-worktrees", version = "0.0.1")]
struct Cli {
    /// Name for a new workspace file
    #[usage(short = 'w', long, global)]
    workspace: Option<String>,
    #[usage(subcommand)]
    command: Option<Commands>,
}

#[derive(Subcommands)]
enum Commands {
    /// Sync now, then every 30 seconds until Ctrl+C
    Watch(Watch),
}

#[derive(Args)]
struct Watch {}

fn main() -> ExitCode {
    let args = Cli::parse();
    match run(args) {
        Ok(()) => ExitCode::SUCCESS,
        Err(stop) => {
            output::print_stop(&stop);
            ExitCode::FAILURE
        }
    }
}

fn run(args: Cli) -> Result<(), Stop> {
    let root = env::current_dir().map_err(|e| format!("can't read the current folder: {e}"))?;
    let vscode = VsCode::detect();
    match args.command {
        None => smol::block_on(app::run_once(root, args.workspace, vscode)),
        Some(Commands::Watch(Watch {})) => {
            smol::block_on(app::run_watch(root, args.workspace, vscode))
        }
    }
}
