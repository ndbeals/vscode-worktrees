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
    /// Workspace file to use, or to create if there's no match
    #[usage(
        short = 'w',
        long,
        global,
        value_hint = usage_rs::ValueHint::FilePath,
        extensions("code-workspace")
    )]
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
    /// Sync when worktrees change, and on a timer, until Ctrl+C
    Watch(Watch),
    /// Generate shell completions
    #[usage(run)]
    Completion(Completion),
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_timer_is_30_seconds_by_default() {
        for (args, expected) in [(&["watch"][..], 30), (&["watch", "--interval", "5"], 5)] {
            let args: Vec<_> = args.iter().map(std::ffi::OsStr::new).collect();
            let Some(Commands::Watch(watch)) = Cli::parse_from(&args).unwrap().command else {
                panic!("{args:?} isn't watch");
            };
            assert_eq!(watch.interval.get(), expected);
        }
    }
}
