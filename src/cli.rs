//! The command line.

use usage_rs::completion::Completion;
use usage_rs::{Cli, Subcommands};

use crate::commands::sync::SyncOnce;
use crate::commands::watch::Watch;
use crate::ui::flags::OutputFlags;

/// Keeps a VS Code workspace file in step with the repo's git worktrees.
#[derive(Cli)]
#[usage(bin = "vscode-worktrees", version, completion, unknown_flags = "error")]
pub struct Cli {
    /// Name for a new workspace file
    #[usage(short = 'w', long, global)]
    pub workspace: Option<String>,
    #[usage(flatten)]
    pub output: OutputFlags,
    /// Print help: -h for short help, --help for full help
    #[usage(short = 'h', long, global, action = usage_rs::ArgAction::Help)]
    pub help: bool,
    #[usage(subcommand)]
    pub command: Option<Commands>,
}

#[derive(Subcommands)]
#[usage(run_async_with)]
pub enum Commands {
    /// Sync once (default)
    #[usage(run)]
    Sync(SyncOnce),
    /// Sync when worktrees change, and every 30 seconds, until Ctrl+C
    Watch(Watch),
    /// Generate shell completions
    #[usage(run)]
    Completion(Completion),
}
