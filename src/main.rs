//! Keeps a VS Code workspace file in step with the repo's git worktrees.

mod app;
mod choose;
mod cli;
mod create;
mod files;
mod folders;
mod logging;
mod name;
mod output;
mod panics;
mod paths;
mod repo;
mod report;
mod sync;
#[cfg(test)]
#[path = "../tests/common/mod.rs"]
mod test_support;
mod vscode;
mod watch;

use std::error::Error;
use std::process::ExitCode;
use std::{env, io};

use miette::{Diagnostic, Result};

use crate::cli::{Commands, Watch, Cli};
use crate::vscode::VsCode;

#[derive(Debug, thiserror::Error, Diagnostic)]
enum MainError {
    #[error("can't read the current folder")]
    #[diagnostic(code(vscode_worktrees::cli::folder))]
    Folder { source: io::Error },
    /// Its source is only the original error's text, which already includes that error's sources.
    #[error("can't set up completions")]
    #[diagnostic(code(vscode_worktrees::cli::completion))]
    Completion {
        source: Box<dyn Error + Send + Sync>,
    },
}

fn main() -> ExitCode {
    let args: Vec<_> = env::args_os().skip(1).collect();
    output::configure(cli::raw_settings(&args));
    panics::install();
    let args = match cli::parse(&args) {
        Ok(args) => args,
        Err(code) => return code,
    };
    output::configure(args.settings());
    if let Some(warning) = logging::init(&args) {
        output::warn(warning);
    }
    match run(args) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            output::print_error(&*error);
            ExitCode::FAILURE
        }
    }
}

fn run(args: Cli) -> Result<()> {
    let root = env::current_dir().map_err(|source| MainError::Folder { source })?;
    let vscode = VsCode::detect();
    match args.command {
        None => smol::block_on(app::run_once(root, args.workspace, vscode)),
        Some(Commands::Watch(Watch {})) => {
            smol::block_on(app::run_watch(root, args.workspace, vscode))
        }
        Some(Commands::Completion(completion)) => completion
            .run_split("vscode-worktrees", &mut io::stdout(), &mut io::stderr())
            .map_err(|e| {
                let source = e.to_string().into();
                MainError::Completion { source }.into()
            }),
    }
}
