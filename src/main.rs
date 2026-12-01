//! Keeps a VS Code workspace file in step with the repo's git worktrees.

mod app;
mod cli;
mod commands;
mod system;
#[cfg(test)]
#[path = "../tests/common/mod.rs"]
mod test_support;
mod ui;
mod watch;
mod workspace;

use std::process::ExitCode;

use miette::Result;
use usage_rs::RunAsyncWith;

use crate::app::Context;
use crate::cli::{Commands, Cli};
use crate::commands::sync::SyncOnce;
use crate::system::vscode::VsCode;
use crate::ui::{logging, output, panics};

fn main() -> ExitCode {
    panics::install();
    let args = Cli::parse();
    output::configure(args.output.settings());
    if let Some(warning) = logging::init(&args.output) {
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
    let command = args.command.unwrap_or(Commands::Sync(SyncOnce {}));
    let context = Context {
        workspace: args.workspace,
        vscode: VsCode::detect(),
    };
    smol::block_on(command.run_async_with(context))
}
