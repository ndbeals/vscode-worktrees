//! The events `vscode-worktrees` sends to stdout, and their text and JSON.

use std::borrow::Cow;
use std::path::PathBuf;

use serde::Serialize;

/// How many characters the first word of most messages takes up, before a space.
const COLUMN: usize = 7;

const GREEN: &str = "\x1b[32m";
const CYAN: &str = "\x1b[36m";
const YELLOW: &str = "\x1b[33m";
const RESET: &str = "\x1b[0m";

/// Why an existing workspace file was chosen.
#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Reason {
    Open,
    Only,
}

/// A message on stdout. Each `name` is how `file` is shown in the message.
///
/// The events and fields in `json` are an interface for other programs. New ones can be added,
/// but changing or removing one is a breaking change.
#[derive(Clone, Debug, PartialEq)]
pub enum Event {
    Using {
        name: String,
        file: PathBuf,
        reason: Reason,
    },
    Created {
        name: String,
        file: PathBuf,
    },
    /// The user needs to open `file`. `folder_open` is whether the root is open without it.
    Open {
        file: PathBuf,
        folder_open: bool,
    },
    FlagIgnored,
    Added {
        path: String,
    },
    Marked {
        path: String,
    },
    Removed {
        path: String,
    },
    UpToDate {
        name: String,
        file: PathBuf,
    },
    /// Syncing works again in watch mode.
    Recovered,
    /// A single run succeeded. `changed` is whether the sync changed the file.
    Done {
        changed: bool,
    },
    /// Ctrl+C stopped watch mode.
    Stopped,
}

/// Its fields are written in this order.
#[derive(Default, Serialize)]
struct EventJson<'a> {
    event: &'static str,
    message: String,
    /// Text, because `serde` can't write paths that aren't valid UTF-8.
    #[serde(skip_serializing_if = "Option::is_none")]
    file: Option<Cow<'a, str>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    reason: Option<Reason>,
    #[serde(skip_serializing_if = "Option::is_none")]
    folder_open: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    path: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    changed: Option<bool>,
}

impl Event {
    /// The message with single spaces and no colour.
    pub fn message(&self) -> String {
        match self {
            Event::Using { name, reason, .. } => {
                let why = match reason {
                    Reason::Open => "open in VS Code",
                    Reason::Only => "the only workspace file here",
                };
                format!("using {name} ({why})")
            }
            Event::Created { name, .. } => {
                format!("created {name} (none found here or open in VS Code)")
            }
            Event::Open { file, folder_open } => {
                let without = if *folder_open {
                    " (this folder is open without it)"
                } else {
                    ""
                };
                format!(
                    "open {} in VS Code to see your worktrees{without}",
                    file.display()
                )
            }
            Event::FlagIgnored => "ignored -w, because it only names new files".to_owned(),
            Event::Added { path } => format!("added {path}"),
            Event::Marked { path } => format!("marked {path}"),
            Event::Removed { path } => format!("removed {path}"),
            Event::UpToDate { name, .. } => format!("{name} is already up to date"),
            Event::Recovered => "syncing works again".to_owned(),
            Event::Done { .. } => "success. exiting".to_owned(),
            Event::Stopped => "stopped. exiting".to_owned(),
        }
    }

    /// The message with padded columns, and colour codes for its first word.
    pub fn human(&self) -> String {
        let (word, color) = match self {
            Event::Created { .. } => ("created", GREEN),
            Event::Added { .. } => ("added", GREEN),
            Event::Done { .. } => ("success", GREEN),
            Event::Using { .. } => ("using", CYAN),
            Event::Open { .. } => ("open", CYAN),
            Event::Marked { .. } => ("marked", CYAN),
            Event::Stopped => ("stopped", CYAN),
            Event::Removed { .. } => ("removed", YELLOW),
            Event::FlagIgnored | Event::UpToDate { .. } | Event::Recovered => {
                return self.message();
            }
        };
        let message = self.message();
        let rest = message.strip_prefix(word).unwrap_or(&message);
        let padding = " ".repeat(COLUMN.saturating_sub(word.len()));
        format!("{color}{word}{RESET}{padding}{rest}")
    }

    /// The event as JSON on one line, without the final newline.
    pub fn json(&self) -> String {
        let event = |event| EventJson {
            event,
            message: self.message(),
            ..EventJson::default()
        };
        let json = match self {
            Event::Using { file, reason, .. } => EventJson {
                file: Some(file.to_string_lossy()),
                reason: Some(*reason),
                ..event("using")
            },
            Event::Created { file, .. } => EventJson {
                file: Some(file.to_string_lossy()),
                ..event("created")
            },
            Event::Open { file, folder_open } => EventJson {
                file: Some(file.to_string_lossy()),
                folder_open: Some(*folder_open),
                ..event("open")
            },
            Event::FlagIgnored => event("flag_ignored"),
            Event::Added { path } => EventJson {
                path: Some(path),
                ..event("added")
            },
            Event::Marked { path } => EventJson {
                path: Some(path),
                ..event("marked")
            },
            Event::Removed { path } => EventJson {
                path: Some(path),
                ..event("removed")
            },
            Event::UpToDate { file, .. } => EventJson {
                file: Some(file.to_string_lossy()),
                ..event("up_to_date")
            },
            Event::Recovered => event("recovered"),
            Event::Done { changed } => EventJson {
                changed: Some(*changed),
                ..event("done")
            },
            Event::Stopped => event("stopped"),
        };
        serde_json::to_string(&json).expect("text and booleans can always be written as JSON")
    }
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::*;

    const FILE: &str = r"..\a.code-workspace";

    /// Every event, with its JSON fields other than `message`. Other programs rely on these.
    fn events() -> Vec<(Event, Value)> {
        let name = || "a.code-workspace".to_owned();
        let path = || "x".to_owned();
        let using = |reason| Event::Using {
            name: name(),
            file: FILE.into(),
            reason,
        };
        let created = Event::Created {
            name: name(),
            file: FILE.into(),
        };
        let open = |folder_open| Event::Open {
            file: FILE.into(),
            folder_open,
        };
        let up_to_date = Event::UpToDate {
            name: name(),
            file: FILE.into(),
        };
        vec![
            (
                using(Reason::Open),
                json!({ "event": "using", "file": FILE, "reason": "open" }),
            ),
            (
                using(Reason::Only),
                json!({ "event": "using", "file": FILE, "reason": "only" }),
            ),
            (created, json!({ "event": "created", "file": FILE })),
            (
                open(false),
                json!({ "event": "open", "file": FILE, "folder_open": false }),
            ),
            (
                open(true),
                json!({ "event": "open", "file": FILE, "folder_open": true }),
            ),
            (Event::FlagIgnored, json!({ "event": "flag_ignored" })),
            (
                Event::Added { path: path() },
                json!({ "event": "added", "path": "x" }),
            ),
            (
                Event::Marked { path: path() },
                json!({ "event": "marked", "path": "x" }),
            ),
            (
                Event::Removed { path: path() },
                json!({ "event": "removed", "path": "x" }),
            ),
            (up_to_date, json!({ "event": "up_to_date", "file": FILE })),
            (Event::Recovered, json!({ "event": "recovered" })),
            (
                Event::Done { changed: true },
                json!({ "event": "done", "changed": true }),
            ),
            (
                Event::Done { changed: false },
                json!({ "event": "done", "changed": false }),
            ),
            (Event::Stopped, json!({ "event": "stopped" })),
        ]
    }

    #[test]
    fn only_the_first_word_is_coloured() {
        for (event, _) in events() {
            let (message, human) = (event.message(), event.human());
            if !human.contains('\x1b') {
                assert_eq!(human, message);
                continue;
            }
            let word = message.split([' ', '.']).next().unwrap();
            let (color, rest) = human.split_once(word).unwrap();
            assert!(color.starts_with("\x1b["), "{human:?}");
            let rest = rest.strip_prefix(RESET).unwrap();
            assert!(!rest.contains('\x1b'), "{human:?}");
        }
    }

    #[test]
    fn every_event_has_the_agreed_json() {
        for (event, mut expected) in events() {
            expected["message"] = event.message().into();
            let json = event.json();
            assert!(!json.contains('\n'));
            assert_eq!(serde_json::from_str::<Value>(&json).unwrap(), expected);
        }

        let path = "bad\0path".to_owned();
        let json: Value = serde_json::from_str(&Event::Added { path }.json()).unwrap();
        assert_eq!(json["path"], "bad\0path");

        let path = ".claude/worktrees/feature-a".to_owned();
        assert_eq!(
            Event::Added { path }.json(),
            r#"{"event":"added","message":"added .claude/worktrees/feature-a","path":".claude/worktrees/feature-a"}"#
        );
        assert_eq!(
            Event::Done { changed: true }.json(),
            r#"{"event":"done","message":"success. exiting","changed":true}"#
        );
    }

    #[cfg(unix)]
    #[test]
    fn an_invalid_utf8_path_still_has_json() {
        use std::{ffi::OsStr, os::unix::ffi::OsStrExt};
        let event = Event::Open {
            file: OsStr::from_bytes(b"a\xff").into(),
            folder_open: false,
        };
        let json: Value = serde_json::from_str(&event.json()).unwrap();
        assert!(json["file"].as_str().unwrap().ends_with("a\u{fffd}"));
    }
}
