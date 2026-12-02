//! Logs, which explain why `vscode-worktrees` did something. They always go to stderr.
//!
//! Use events, not spans, because work moves between threads. Put paths and other values in
//! fields. Don't log a problem that's also reported.

use std::env;
use std::error::Error;
use std::ffi::{OsStr, OsString};
use std::fmt;

use miette::{Diagnostic, Report};
use tracing::{Event, Level, Subscriber};
use tracing_subscriber::EnvFilter;
use tracing_subscriber::fmt::FmtContext;
use tracing_subscriber::fmt::format::{self, FormatEvent, FormatFields, Writer};
use tracing_subscriber::fmt::time::{FormatTime, SystemTime};
use tracing_subscriber::registry::LookupSpan;

use crate::ui::flags::{LogFormat, OutputFlags};

const DEFAULT: &str = "vscode_worktrees=warn";

/// Fits our longest target, `workspace::folders:`. Longer ones aren't cut off.
const TARGET_WIDTH: usize = 19;

#[derive(Debug, thiserror::Error, Diagnostic)]
#[error("RUST_LOG isn't valid: {value:?}")]
#[diagnostic(
    code(vscode_worktrees::log::filter),
    help("note: vscode-worktrees uses the default, {}", DEFAULT)
)]
struct InvalidRustLog {
    value: OsString,
    source: Box<dyn Error + Send + Sync>,
}

/// Sets up logging. Returns a warning if `RUST_LOG` isn't valid.
pub fn init(flags: &OutputFlags) -> Option<Report> {
    let (filter, warning) = filter(flags.verbose, env::var_os("RUST_LOG").as_deref());
    let logs = tracing_subscriber::fmt()
        .with_env_filter(EnvFilter::new(filter))
        .with_writer(anstream::stderr)
        // It would panic while reporting that it can't write to a closed stderr.
        .log_internal_errors(false);
    match flags.log_format {
        // The writer removes the colour when it isn't wanted.
        LogFormat::Pretty => logs.with_ansi(true).event_format(Pretty).init(),
        LogFormat::Json => logs.json().with_ansi(false).init(),
    }
    warning
}

/// The current time, as logs and events show it.
pub fn timestamp() -> String {
    let mut time = String::new();
    match SystemTime.format_time(&mut Writer::new(&mut time)) {
        Ok(()) => time,
        Err(_) => "<unknown time>".to_owned(),
    }
}

/// The default format, but messages line up and our targets don't start with `vscode_worktrees::`.
struct Pretty;

impl<S, N> FormatEvent<S, N> for Pretty
where
    S: Subscriber + for<'a> LookupSpan<'a>,
    N: for<'a> FormatFields<'a> + 'static,
{
    fn format_event(
        &self,
        ctx: &FmtContext<'_, S, N>,
        mut writer: Writer<'_>,
        event: &Event<'_>,
    ) -> fmt::Result {
        let level = *event.metadata().level();
        let target = event.metadata().target();
        let target = format!(
            "{}:",
            target.strip_prefix("vscode_worktrees::").unwrap_or(target)
        );
        // The default format's colours.
        let (dim, color, reset) = if writer.has_ansi_escapes() {
            let color = match level {
                Level::TRACE => "\x1b[35m",
                Level::DEBUG => "\x1b[34m",
                Level::INFO => "\x1b[32m",
                Level::WARN => "\x1b[33m",
                Level::ERROR => "\x1b[31m",
            };
            ("\x1b[2m", color, "\x1b[0m")
        } else {
            ("", "", "")
        };

        write!(writer, "{dim}{}{reset} ", timestamp())?;
        write!(writer, "{color}{level:<5}{reset} ")?;
        write!(writer, "{dim}{target:<TARGET_WIDTH$}{reset} ")?;
        // It still writes the spans, message and fields.
        format::format()
            .without_time()
            .with_level(false)
            .with_target(false)
            .format_event(ctx, writer, event)
    }
}

/// The filter to use, and a warning if `RUST_LOG` isn't valid. It only applies without `-v`.
fn filter(verbose: u8, rust_log: Option<&OsStr>) -> (String, Option<Report>) {
    match verbose {
        0 => {}
        1 => return ("vscode_worktrees=debug".to_owned(), None),
        _ => return ("vscode_worktrees=trace".to_owned(), None),
    }
    let Some(value) = rust_log.filter(|value| !value.is_empty()) else {
        return (DEFAULT.to_owned(), None);
    };
    let parsed = value.to_str().map(with_crate_name).map(|text| {
        let parsed = EnvFilter::try_new(&text);
        (text, parsed)
    });
    let source = match parsed {
        Some((text, Ok(_))) => return (text, None),
        Some((_, Err(e))) => e.into(),
        None => "it isn't valid Unicode".into(),
    };
    let warning = InvalidRustLog {
        value: value.to_owned(),
        source,
    };
    (DEFAULT.to_owned(), Some(warning.into()))
}

/// `text`, with the crate's name in each directive whose target is the program's name, so
/// `RUST_LOG=vscode-worktrees=debug` works too.
fn with_crate_name(text: &str) -> String {
    text.split(',')
        .map(
            |directive| match directive.strip_prefix(env!("CARGO_PKG_NAME")) {
                Some(rest) if rest.is_empty() || rest.starts_with(['=', ':', '[']) => {
                    format!("{}{rest}", env!("CARGO_CRATE_NAME"))
                }
                _ => directive.to_owned(),
            },
        )
        .collect::<Vec<_>>()
        .join(",")
}

/// Runs something, and also returns everything it logged on this thread.
#[cfg(test)]
pub fn capture<T>(run: impl FnOnce() -> T) -> (T, String) {
    use std::io;
    use std::sync::{Arc, Mutex};

    #[derive(Clone, Default)]
    struct Saved(Arc<Mutex<Vec<u8>>>);

    impl io::Write for Saved {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            self.0.lock().unwrap().write(bytes)
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    let saved = Saved::default();
    let writer = saved.clone();
    let subscriber = tracing_subscriber::fmt()
        .with_max_level(tracing::Level::TRACE)
        .with_ansi(false)
        .event_format(Pretty)
        .with_writer(move || writer.clone())
        .finish();
    let result = tracing::subscriber::with_default(subscriber, run);
    let logs = String::from_utf8(saved.0.lock().unwrap().clone()).unwrap();
    (result, logs)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::report::value;

    fn assert_invalid(rust_log: &OsStr) {
        let (filter, warning) = filter(0, Some(rust_log));
        assert_eq!(filter, "vscode_worktrees=warn");
        let warning = value(&*warning.unwrap());
        assert_eq!(warning["code"], "vscode_worktrees::log::filter");
        assert!(warning["help"].as_str().unwrap().starts_with("note: "));
    }

    #[test]
    fn pretty_log_messages_line_up() {
        let ((), logs) = capture(|| {
            tracing::debug!(target: "vscode_worktrees::app", mode = "watch", "short");
            tracing::info!(target: "vscode_worktrees::workspace::folders", "longest");
            tracing::warn!(target: "gix::vscode_worktrees::x", "not ours");
            tracing::error!(target: "another_crate::with::a_long_target", "too long");
        });
        let lines: Vec<_> = logs
            .lines()
            .map(|line| line.split_once(' ').unwrap().1)
            .collect();
        assert_eq!(
            lines,
            [
                "DEBUG app:                short mode=\"watch\"",
                "INFO  workspace::folders: longest",
                "WARN  gix::vscode_worktrees::x: not ours",
                "ERROR another_crate::with::a_long_target: too long",
            ]
        );
    }

    #[test]
    fn filter_follows_the_flags_then_rust_log() {
        for (verbose, rust_log, expected) in [
            (0, None, "vscode_worktrees=warn"),
            (1, None, "vscode_worktrees=debug"),
            (2, None, "vscode_worktrees=trace"),
            (3, None, "vscode_worktrees=trace"),
            (0, Some("gix=info"), "gix=info"),
            (0, Some(""), "vscode_worktrees=warn"),
            (1, Some("gix=info"), "vscode_worktrees=debug"),
            (1, Some("!!!"), "vscode_worktrees=debug"),
        ] {
            let (filter, warning) = filter(verbose, rust_log.map(OsStr::new));
            assert_eq!(filter, expected, "{verbose} {rust_log:?}");
            assert!(warning.is_none(), "{verbose} {rust_log:?}: {warning:?}");
        }
        assert_invalid(OsStr::new("!!!"));
    }

    #[test]
    fn rust_log_can_name_the_program() {
        for (rust_log, expected) in [
            ("vscode-worktrees", "vscode_worktrees"),
            ("vscode-worktrees=debug", "vscode_worktrees=debug"),
            (
                "gix=info,vscode-worktrees::workspace=trace",
                "gix=info,vscode_worktrees::workspace=trace",
            ),
            (
                "vscode-worktrees[sync]=debug",
                "vscode_worktrees[sync]=debug",
            ),
            ("vscode-worktreesx=debug", "vscode-worktreesx=debug"),
            ("gix::vscode-worktrees=info", "gix::vscode-worktrees=info"),
        ] {
            let (filter, _) = filter(0, Some(OsStr::new(rust_log)));
            assert_eq!(filter, expected, "{rust_log}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn rust_log_that_is_not_unicode_is_not_valid() {
        use std::os::unix::ffi::OsStrExt;
        assert_invalid(OsStr::from_bytes(b"\xff"));
    }
}
