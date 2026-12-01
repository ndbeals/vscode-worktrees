//! `vscode-worktrees completion`.

use std::error::Error;
use std::io;

use miette::{Diagnostic, Result};
use usage_rs::RunWith;
use usage_rs::completion::Completion;

use crate::app::Context;

/// Its source is only the original error's text, which already includes that error's sources.
#[derive(Debug, thiserror::Error, Diagnostic)]
#[error("can't set up completions")]
#[diagnostic(code(vscode_worktrees::cli::completion))]
struct CompletionError {
    source: Box<dyn Error + Send + Sync>,
}

impl RunWith<Context> for Completion {
    type Output = Result<()>;

    fn run_with(self, _: Context) -> Result<()> {
        self.run_split("vscode-worktrees", &mut io::stdout(), &mut io::stderr())
            .map_err(|e| {
                let source = e.to_string().into();
                CompletionError { source }.into()
            })
    }
}
