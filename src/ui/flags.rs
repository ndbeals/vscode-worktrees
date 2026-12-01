//! The output and log flags, which every command has.

use usage_rs::{Args, ValueEnum};

use crate::ui::output::Settings;

#[derive(Args)]
pub struct OutputFlags {
    /// Write events, warnings, errors and logs as JSON lines, except argument errors
    ///
    /// Check the exit code before reading stderr as JSON. Exit code 2 means the arguments were
    /// wrong, and stderr is plain text. Other errors are JSON and have an error code, but a crash
    /// while vscode-worktrees is starting up, such as while it reads its arguments, is plain text.
    #[usage(long, global)]
    pub json: bool,
    /// Log why vscode-worktrees does things; use -vv for more
    #[usage(short = 'v', long, global, count, conflicts = "--quiet")]
    pub verbose: u8,
    /// Hide normal output, but not errors and warnings
    #[usage(short = 'q', long, global)]
    pub quiet: bool,
    /// Always use colour, except in JSON; doesn't affect help or argument errors
    #[usage(long, global, conflicts = "--no-color")]
    pub color: bool,
    /// Never use colour; doesn't affect help or argument errors
    #[usage(long, global)]
    pub no_color: bool,
    /// Format for logs only [default: json with --json, otherwise pretty]
    #[usage(
        long,
        global,
        value_enum,
        default = "pretty",
        default_if("--json", "json"),
        hide_default_value
    )]
    pub log_format: LogFormat,
}

#[derive(ValueEnum, Clone, Copy, Debug, PartialEq)]
pub enum LogFormat {
    Pretty,
    Json,
}

impl OutputFlags {
    pub fn settings(&self) -> Settings {
        Settings {
            json: self.json,
            quiet: self.quiet,
            color: (self.color || self.no_color).then_some(self.color),
        }
    }
}
