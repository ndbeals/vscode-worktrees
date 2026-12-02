//! `vscode-worktrees watch`.

use std::num::NonZeroU32;
use std::time::Duration;

use miette::{Diagnostic, Result};
use thiserror::Error;
use usage_rs::{Args, RunAsyncWith};

use crate::app::{self, Context};
use crate::system::git_watch;
use crate::ui::event::Event;
use crate::ui::output;
use crate::watch::{timing, watch};
use crate::workspace::sync::sync;

#[derive(Debug, Error, Diagnostic)]
#[error("can't set up Ctrl+C")]
#[diagnostic(code(vscode_worktrees::cli::ctrl_c))]
struct CtrlCError {
    source: ctrlc::Error,
}

/// Keeps syncing until Ctrl+C, when git's data changes and on a timer.
#[derive(Args)]
pub struct Watch {
    /// Longest wait between syncs, in seconds
    #[usage(long, value_name = "SECONDS", default = "30")]
    pub interval: NonZeroU32,
}

impl RunAsyncWith<Context> for Watch {
    type Output = Result<()>;

    async fn run_async_with(self, context: Context) -> Result<()> {
        // Set this up first, so that Ctrl+C never interrupts creating the file.
        let (send, stop) = smol::channel::bounded(1);
        ctrlc::set_handler(move || {
            // If this is full, it's already stopping.
            let _ = send.try_send(());
        })
        .map_err(|source| CtrlCError { source })?;

        let target = app::start(context, "watch")?;
        let (changed, changes) = smol::channel::bounded(1);
        // It's never read, but it only watches until it's dropped.
        let mut _watcher = None;
        let sync = move || {
            // Start this before the sync, so that every change is seen by one of them.
            let failed = match git_watch::start(&target.root, changed.clone()) {
                Ok(new) => {
                    _watcher = Some(new);
                    None
                }
                Err(error) => Some(error),
            };
            // If the sync fails too, only that's reported. It's often for the same reason.
            let mut synced = sync(&target)?;
            synced.warnings.extend(failed);
            Ok(synced)
        };
        watch(
            sync,
            changes,
            stop,
            timing(Duration::from_secs(self.interval.get().into())),
        )
        .await?;
        output::event(&Event::Stopped);
        Ok(())
    }
}
