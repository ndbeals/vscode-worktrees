//! The command line.

use std::ffi::OsString;
use std::io;
use std::process::ExitCode;

use anstream::adapter::strip_str;
use miette::Diagnostic;
use thiserror::Error;
use usage_rs::completion::Completion;
use usage_rs::embedded::Outcome;
use usage_rs::{Args, Cli, Subcommands, ValueEnum};

use crate::output::{self, Settings};

/// Only for JSON. Otherwise, `usage-rs`'s own text is shown as it is.
#[derive(Debug, Error, Diagnostic)]
#[error("{0}")]
#[diagnostic(code(vscode_worktrees::cli::usage))]
struct UsageError(String);

/// Keeps a VS Code workspace file in step with the repo's git worktrees.
#[derive(Cli)]
#[usage(bin = "vscode-worktrees", version, completion)]
pub struct Cli {
    /// Name for a new workspace file
    #[usage(short = 'w', long, global)]
    pub workspace: Option<String>,
    /// Write all output as JSON, one object per line
    #[usage(long, global)]
    pub json: bool,
    /// Log why vscode-worktrees does things; use -vv for more
    #[usage(short = 'v', long, global, count, conflicts = "--quiet")]
    pub verbose: u8,
    /// Hide normal output, but not errors and warnings
    #[usage(short = 'q', long, global)]
    pub quiet: bool,
    /// Always use colour, except in JSON
    #[usage(long, global, conflicts = "--no-color")]
    pub color: bool,
    /// Never use colour
    #[usage(long, global)]
    pub no_color: bool,
    /// Format for logs only [default: json with --json, otherwise pretty]
    #[usage(long, global, value_enum)]
    pub log_format: Option<LogFormat>,
    #[usage(subcommand)]
    pub command: Option<Commands>,
}

#[derive(ValueEnum, Clone, Copy, Debug, PartialEq)]
pub enum LogFormat {
    Pretty,
    Json,
}

#[derive(Subcommands)]
pub enum Commands {
    /// Sync now, then every 30 seconds until Ctrl+C
    Watch(Watch),
    /// Generate shell completions
    Completion(Completion),
}

#[derive(Args)]
pub struct Watch {}

impl Cli {
    pub fn settings(&self) -> Settings {
        Settings {
            json: self.json,
            quiet: self.quiet,
            color: color(self.color, self.no_color),
        }
    }
}

fn color(color: bool, no_color: bool) -> Option<bool> {
    (color || no_color).then_some(!no_color)
}

/// The settings to use until the arguments are parsed, or if they can't be. This only looks for
/// exact flags before any `--`. It's never quiet, because `-q` doesn't hide anything that's
/// printed before then.
pub fn raw_settings(args: &[OsString]) -> Settings {
    let has = |flag: &str| {
        let mut flags = args.iter().take_while(|arg| *arg != "--");
        flags.any(|arg| arg == flag)
    };
    Settings {
        json: has("--json"),
        quiet: false,
        color: color(has("--color"), has("--no-color")),
    }
}

/// Parses the arguments, without the program's name. If there's nothing to run, this prints the
/// help, the version, the reply to a shell's completion request or what's wrong, and returns the
/// exit code.
pub fn parse(args: &[OsString]) -> Result<Cli, ExitCode> {
    if let Some(reply) = Cli::completion_request(args) {
        // Replies can have control characters that the shell needs, but `anstream` removes.
        output::write(io::stdout(), &reply);
        return Err(ExitCode::SUCCESS);
    }
    let exit = match Cli::embedded_outcome(args) {
        Outcome::Parsed(args) => return Ok(args),
        Outcome::Exit(exit) => exit,
    };
    if exit.code == 2 && raw_settings(args).json {
        let text = strip_str(&exit.text).to_string();
        output::print_error(&UsageError(text.trim_end().to_owned()));
    } else if exit.stderr {
        output::write(anstream::stderr(), &exit.text);
    } else {
        output::write(anstream::stdout(), &exit.text);
    }
    Err(u8::try_from(exit.code).map_or(ExitCode::FAILURE, ExitCode::from))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn raw_settings_only_uses_exact_flags_before_a_double_dash() {
        for (args, json, color) in [
            (&["--json", "watch"][..], true, None),
            (&["--", "--json"], false, None),
            (&["--json=x"], false, None),
            (&["--color"], false, Some(true)),
            (&["--no-color"], false, Some(false)),
            (&["--color", "--no-color"], false, Some(false)),
            (&["--no-color", "--color"], false, Some(false)),
            (&["-q"], false, None),
        ] {
            let raw: Vec<OsString> = args.iter().map(OsString::from).collect();
            let expected = Settings {
                json,
                quiet: false,
                color,
            };
            assert_eq!(raw_settings(&raw), expected, "{args:?}");
        }
    }
}
