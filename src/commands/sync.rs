//! `vscode-worktrees sync`, the default command.

use miette::Result;
use usage_rs::{Args, RunWith};

use crate::app::{self, Context, file_name, report_sync};
use crate::ui::event::Event;
use crate::ui::output;
use crate::workspace::sync::sync;

/// Not called `Sync`, because that would hide Rust's own `Sync`.
#[derive(Args)]
pub struct SyncOnce {}

impl RunWith<Context> for SyncOnce {
    type Output = Result<()>;

    fn run_with(self, context: Context) -> Result<()> {
        let target = app::start(context, "once")?;
        let synced = sync(&target)?;

        let changed = synced.changed();
        let listed = synced.listed;
        let added = synced.added.len();
        let marked = synced.marked.len();
        let removed = synced.removed.len();
        report_sync(synced);
        if !changed {
            let name = file_name(&target.file);
            let file = target.file;
            output::event(&Event::UpToDate { name, file, listed });
        }
        output::event(&Event::Done {
            added,
            marked,
            removed,
        });
        Ok(())
    }
}
