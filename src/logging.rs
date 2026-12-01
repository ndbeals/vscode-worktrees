//! Logs, which explain why `vscode-worktrees` did something. They always go to stderr.
//!
//! Use events, not spans, because work moves between threads. Put paths and other values in
//! fields. Don't log a problem that's also reported.

use std::env;
use std::ffi::OsStr;

use tracing_subscriber::EnvFilter;

use crate::cli::{LogFormat, Cli};
use crate::error::AppError;

const DEFAULT: &str = "vscode_worktrees=warn";

/// Sets up logging. Returns a warning if `RUST_LOG` isn't valid.
pub fn init(args: &Cli) -> Option<AppError> {
    let (filter, warning) = filter(args.verbose, env::var_os("RUST_LOG").as_deref());
    let logs = tracing_subscriber::fmt()
        .with_env_filter(EnvFilter::new(filter))
        .with_writer(anstream::stderr)
        // It would panic while reporting that it can't write to a closed stderr.
        .log_internal_errors(false);
    match format(args.log_format, args.json) {
        // The writer removes the colour when it isn't wanted.
        LogFormat::Pretty => logs.with_ansi(true).init(),
        LogFormat::Json => logs.json().with_ansi(false).init(),
    }
    warning
}

/// The filter to use, and a warning if `RUST_LOG` isn't valid. It only applies without `-v`.
fn filter(verbose: u8, rust_log: Option<&OsStr>) -> (String, Option<AppError>) {
    match verbose {
        0 => {}
        1 => return ("vscode_worktrees=debug".to_owned(), None),
        _ => return ("vscode_worktrees=trace".to_owned(), None),
    }
    let Some(value) = rust_log.filter(|value| !value.is_empty()) else {
        return (DEFAULT.to_owned(), None);
    };
    let checked = value
        .to_str()
        .ok_or_else(|| AppError::new("it isn't valid Unicode"))
        .and_then(|text| match EnvFilter::try_new(text) {
            Ok(_) => Ok(text.to_owned()),
            Err(e) => Err(AppError::from_error(e)),
        });
    match checked {
        Ok(filter) => (filter, None),
        Err(e) => {
            let warning = e
                .context(format!("RUST_LOG isn't valid: {value:?}"))
                .code("vscode_worktrees::log::filter")
                .note(format!("vscode-worktrees uses the default, {DEFAULT}"));
            (DEFAULT.to_owned(), Some(warning))
        }
    }
}

fn format(chosen: Option<LogFormat>, json: bool) -> LogFormat {
    chosen.unwrap_or(if json {
        LogFormat::Json
    } else {
        LogFormat::Pretty
    })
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
        .with_writer(move || writer.clone())
        .finish();
    let result = tracing::subscriber::with_default(subscriber, run);
    let logs = String::from_utf8(saved.0.lock().unwrap().clone()).unwrap();
    (result, logs)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::error::value;

    fn assert_invalid(rust_log: &OsStr) {
        let (filter, warning) = filter(0, Some(rust_log));
        assert_eq!(filter, "vscode_worktrees=warn");
        let warning = value(&warning.unwrap());
        assert_eq!(warning["code"], "vscode_worktrees::log::filter");
        assert!(warning["help"].as_str().unwrap().starts_with("note: "));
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
            let found = filter(verbose, rust_log.map(OsStr::new));
            assert_eq!(found, (expected.to_owned(), None), "{verbose} {rust_log:?}");
        }
        assert_invalid(OsStr::new("!!!"));
    }

    #[cfg(unix)]
    #[test]
    fn rust_log_that_is_not_unicode_is_not_valid() {
        use std::os::unix::ffi::OsStrExt;
        assert_invalid(OsStr::from_bytes(b"\xff"));
    }

    #[test]
    fn format_follows_json_unless_chosen() {
        for json in [false, true] {
            for chosen in [LogFormat::Pretty, LogFormat::Json] {
                assert_eq!(format(Some(chosen), json), chosen);
            }
        }
        assert_eq!(format(None, false), LogFormat::Pretty);
        assert_eq!(format(None, true), LogFormat::Json);
    }
}
