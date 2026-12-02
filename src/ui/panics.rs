//! Showing panics as reports, in the same format as other errors.

use std::backtrace::Backtrace;
use std::error::Error;
use std::ffi::OsStr;
use std::{env, panic};

use miette::Diagnostic;

use crate::ui::output;

/// Its source is the panic's own message.
#[derive(Debug, thiserror::Error, Diagnostic)]
#[error("vscode-worktrees crashed")]
#[diagnostic(code(vscode_worktrees::internal::panic))]
struct Crashed {
    source: Box<dyn Error + Send + Sync>,
    #[help]
    help: String,
}

/// Reports every panic, with the output settings at that time. miette's own hook can't write JSON.
pub fn install() {
    panic::set_hook(Box::new(|info| {
        let message = info.payload_as_str().unwrap_or("unknown panic");
        let location = info.location().map(ToString::to_string);
        let backtrace = wants_backtrace(env::var_os("RUST_BACKTRACE").as_deref())
            .then(|| Backtrace::force_capture().to_string());
        // This ignores failed writes. A second panic here would hide the first.
        output::print_error(&crashed(message, location.as_deref(), backtrace.as_deref()));
    }));
}

fn crashed(message: &str, location: Option<&str>, backtrace: Option<&str>) -> Crashed {
    let location = location.map(|location| format!("note: it happened at {location}\n"));
    let backtrace = match backtrace {
        Some(backtrace) => format!("backtrace:\n{backtrace}"),
        None => "set RUST_BACKTRACE=1 to see a backtrace".to_owned(),
    };
    Crashed {
        source: message.into(),
        help: format!("{}note: {backtrace}", location.unwrap_or_default()),
    }
}

/// Whether `RUST_BACKTRACE` is set to anything but `0`.
fn wants_backtrace(value: Option<&OsStr>) -> bool {
    value.is_some_and(|value| value != "0")
}

#[cfg(test)]
mod tests {
    use std::process::Command;

    use serde_json::{Value, json};

    use super::*;
    use crate::ui::output::Settings;
    use crate::ui::report::{self, value};

    #[test]
    fn a_panic_has_the_agreed_report() {
        let location = Some("src/x.rs:1:2");
        let json = value(&crashed("boom", location, None));
        assert_eq!(json["code"], "vscode_worktrees::internal::panic");
        assert_eq!(json["severity"], "error");
        assert_eq!(json["message"], "vscode-worktrees crashed");
        assert_eq!(json["causes"], json!(["boom"]));
        let help: Vec<_> = json["help"].as_str().unwrap().lines().collect();
        assert!(help.iter().all(|line| line.starts_with("note: ")));
        assert!(help[0].contains("src/x.rs:1:2"), "{help:?}");
        assert!(help[1].contains("RUST_BACKTRACE=1"), "{help:?}");

        let error = crashed("boom", location, Some("a\nb"));
        assert!(!report::json(&error).contains('\n'));
        let json = value(&error);
        let help = json["help"].as_str().unwrap();
        assert!(help.contains("a\nb"), "{help}");
        assert!(!help.contains("RUST_BACKTRACE=1"), "{help}");
    }

    #[test]
    fn backtraces_follow_rust_backtrace() {
        for (value, expected) in [
            (None, false),
            (Some("0"), false),
            (Some("1"), true),
            (Some("full"), true),
            (Some(""), true),
        ] {
            assert_eq!(
                wants_backtrace(value.map(OsStr::new)),
                expected,
                "{value:?}"
            );
        }
    }

    /// Crashes, but only when `a_panic_gives_one_report` runs it.
    #[test]
    #[ignore = "only for a_panic_gives_one_report"]
    fn crash_in_child() {
        let Ok(format) = env::var("VSCODE_WORKTREES_TEST_PANIC") else {
            return;
        };
        output::configure(Settings {
            json: format == "json",
            quiet: true,
            color: Some(true),
        });
        install();
        smol::block_on(smol::unblock(|| panic!("boom")));
    }

    #[test]
    fn a_panic_gives_one_report() {
        for format in ["json", "human"] {
            for backtrace in [None, Some("1")] {
                let mut child = Command::new(env::current_exe().unwrap());
                child
                    .args(["--exact", "ui::panics::tests::crash_in_child"])
                    .args(["--ignored", "--nocapture"])
                    .env("VSCODE_WORKTREES_TEST_PANIC", format)
                    .env_remove("RUST_BACKTRACE");
                if let Some(backtrace) = backtrace {
                    child.env("RUST_BACKTRACE", backtrace);
                }
                let output = child.output().unwrap();
                let err = String::from_utf8(output.stderr).unwrap();
                assert_eq!(output.status.code(), Some(101), "{err}");
                assert_eq!(
                    err.matches("vscode_worktrees::internal::panic").count(),
                    1,
                    "{err}"
                );
                assert!(err.contains("boom") && !err.contains("Error: "), "{err}");
                if format == "json" {
                    assert_eq!(err.lines().count(), 1, "{err}");
                    let report: Value = serde_json::from_str(&err).unwrap();
                    assert!(report.is_object(), "{err}");
                    for key in ["message", "help"] {
                        assert!(!report[key].as_str().unwrap().contains('\x1b'), "{err}");
                    }
                    assert_eq!(report["causes"], json!(["boom"]));
                }
            }
        }
    }
}
