//! The events `vscode-worktrees` sends to stdout, and their text and JSON.

use std::borrow::Cow;
use std::fmt;
use std::path::PathBuf;

use serde::Serialize;

/// How many characters each type takes up in text, before a space.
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
    /// Chosen with `-w`.
    Named,
}

/// Why an entry was removed.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Removal {
    WorktreeGone,
    /// It was directly in `.claude/worktrees/`, but git doesn't list it.
    NotLive,
}

/// An entry in the workspace file. Messages show it as `path [branch]`.
#[derive(Clone, Debug, PartialEq)]
pub struct Entry {
    pub path: String,
    /// The short name of its worktree's branch, if it's known.
    pub branch: Option<String>,
}

impl fmt::Display for Entry {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        f.write_str(&self.path)?;
        match &self.branch {
            Some(branch) => write!(f, " [{branch}]"),
            None => Ok(()),
        }
    }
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
        /// Whether `-w` gave the name.
        named: bool,
    },
    /// The user needs to open `file`. `folder_open` is whether the root is open without it.
    Open {
        file: PathBuf,
        folder_open: bool,
    },
    Added {
        entry: Entry,
    },
    Marked {
        entry: Entry,
    },
    Removed {
        entry: Entry,
        reason: Removal,
    },
    /// `listed` is how many of the repo's live worktrees have an entry.
    UpToDate {
        name: String,
        file: PathBuf,
        listed: usize,
    },
    /// Syncing works again in watch mode, after this many failed syncs in a row.
    Recovered {
        failures: usize,
    },
    /// A single run succeeded, and changed this many entries.
    Done {
        added: usize,
        marked: usize,
        removed: usize,
    },
    /// Ctrl+C stopped watch mode.
    Stopped,
}

/// Its fields are written in this order.
#[derive(Default, Serialize)]
struct EventJson<'a> {
    timestamp: &'a str,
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

/// The number and the noun, which is plural unless there's exactly one.
fn count(number: usize, noun: &str) -> String {
    let plural = if number == 1 { "" } else { "s" };
    format!("{number} {noun}{plural}")
}

impl Event {
    /// The message, without its type or any colour.
    pub fn message(&self) -> String {
        match self {
            Event::Using { name, reason, .. } => {
                let why = match reason {
                    Reason::Open => "open in VS Code",
                    Reason::Only => "only one here, none found open",
                    Reason::Named => "chosen with -w",
                };
                format!("{name} ({why})")
            }
            Event::Created { name, named, .. } => {
                let why = if *named {
                    "named with -w"
                } else {
                    "none found here or open"
                };
                format!("{name} ({why})")
            }
            Event::Open { file, folder_open } => {
                let without = if *folder_open {
                    " (folder open without it)"
                } else {
                    ""
                };
                format!("{} in VS Code to see worktrees{without}", file.display())
            }
            Event::Added { entry } => format!("{entry} (wasn't listed)"),
            Event::Marked { entry } => format!("{entry} (managed until worktree is gone)"),
            Event::Removed { entry, reason } => {
                let why = match reason {
                    Removal::WorktreeGone => "worktree gone",
                    Removal::NotLive => "not a live worktree",
                };
                format!("{entry} from workspace ({why})")
            }
            Event::UpToDate { name, listed, .. } => {
                let worktrees = count(*listed, "worktree");
                format!("{name} (no changes, {worktrees} listed)")
            }
            Event::Recovered { failures } => {
                format!("syncing after {}", count(*failures, "failure"))
            }
            Event::Done {
                added,
                marked,
                removed,
            } => {
                let counts = [(added, "added"), (marked, "marked"), (removed, "removed")];
                let mut parts: Vec<_> = counts
                    .iter()
                    .filter(|(number, _)| **number > 0)
                    .map(|(number, change)| format!("{number} {change}"))
                    .collect();
                if parts.is_empty() {
                    parts.push("no changes".to_owned());
                }
                format!("{}, exiting", parts.join(", "))
            }
            Event::Stopped => "watch ended, exiting".to_owned(),
        }
    }

    /// The type, coloured and padded, then the message.
    pub fn human(&self) -> String {
        let (word, color) = match self {
            Event::Created { .. } => ("created", GREEN),
            Event::Added { .. } => ("added", GREEN),
            Event::Done { .. } => ("success", GREEN),
            Event::Recovered { .. } => ("resumed", GREEN),
            Event::Using { .. } => ("using", CYAN),
            Event::Open { .. } => ("open", CYAN),
            Event::Marked { .. } => ("marked", CYAN),
            Event::UpToDate { .. } => ("checked", CYAN),
            Event::Stopped => ("stopped", CYAN),
            Event::Removed { .. } => ("removed", YELLOW),
        };
        format!("{color}{word:<COLUMN$}{RESET} {}", self.message())
    }

    /// The event as JSON on one line, without the final newline.
    pub fn json(&self, timestamp: &str) -> String {
        let event = |event| EventJson {
            timestamp,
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
            Event::Added { entry } => EventJson {
                path: Some(&entry.path),
                ..event("added")
            },
            Event::Marked { entry } => EventJson {
                path: Some(&entry.path),
                ..event("marked")
            },
            Event::Removed { entry, .. } => EventJson {
                path: Some(&entry.path),
                ..event("removed")
            },
            Event::UpToDate { file, .. } => EventJson {
                file: Some(file.to_string_lossy()),
                ..event("up_to_date")
            },
            Event::Recovered { .. } => event("recovered"),
            Event::Done {
                added,
                marked,
                removed,
            } => EventJson {
                changed: Some(added + marked + removed > 0),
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

    /// Every event, with its message and its other JSON fields, except `timestamp`. Other programs
    /// rely on the fields.
    fn events() -> Vec<(Event, &'static str, Value)> {
        let name = || "a.code-workspace".to_owned();
        let using = |reason| Event::Using {
            name: name(),
            file: FILE.into(),
            reason,
        };
        let created = |named| Event::Created {
            name: name(),
            file: FILE.into(),
            named,
        };
        let open = |folder_open| Event::Open {
            file: FILE.into(),
            folder_open,
        };
        let entry = |branch: Option<&str>| Entry {
            path: "../x".to_owned(),
            branch: branch.map(str::to_owned),
        };
        let added = |branch| Event::Added {
            entry: entry(branch),
        };
        let marked = |branch| Event::Marked {
            entry: entry(branch),
        };
        let removed = |branch, reason| Event::Removed {
            entry: entry(branch),
            reason,
        };
        let up_to_date = |listed| Event::UpToDate {
            name: name(),
            file: FILE.into(),
            listed,
        };
        let recovered = |failures| Event::Recovered { failures };
        let done = |added, marked, removed| Event::Done {
            added,
            marked,
            removed,
        };
        let path = |event| json!({ "event": event, "path": "../x" });
        let up_to_date_json = || json!({ "event": "up_to_date", "file": FILE });
        let done_json = |changed| json!({ "event": "done", "changed": changed });
        vec![
            (
                using(Reason::Open),
                "a.code-workspace (open in VS Code)",
                json!({ "event": "using", "file": FILE, "reason": "open" }),
            ),
            (
                using(Reason::Only),
                "a.code-workspace (only one here, none found open)",
                json!({ "event": "using", "file": FILE, "reason": "only" }),
            ),
            (
                using(Reason::Named),
                "a.code-workspace (chosen with -w)",
                json!({ "event": "using", "file": FILE, "reason": "named" }),
            ),
            (
                created(false),
                "a.code-workspace (none found here or open)",
                json!({ "event": "created", "file": FILE }),
            ),
            (
                created(true),
                "a.code-workspace (named with -w)",
                json!({ "event": "created", "file": FILE }),
            ),
            (
                open(false),
                r"..\a.code-workspace in VS Code to see worktrees",
                json!({ "event": "open", "file": FILE, "folder_open": false }),
            ),
            (
                open(true),
                r"..\a.code-workspace in VS Code to see worktrees (folder open without it)",
                json!({ "event": "open", "file": FILE, "folder_open": true }),
            ),
            (
                added(Some("fix/x")),
                "../x [fix/x] (wasn't listed)",
                path("added"),
            ),
            (added(None), "../x (wasn't listed)", path("added")),
            (
                marked(Some("fix/x")),
                "../x [fix/x] (managed until worktree is gone)",
                path("marked"),
            ),
            (
                marked(None),
                "../x (managed until worktree is gone)",
                path("marked"),
            ),
            (
                removed(Some("fix/x"), Removal::WorktreeGone),
                "../x [fix/x] from workspace (worktree gone)",
                path("removed"),
            ),
            (
                removed(None, Removal::WorktreeGone),
                "../x from workspace (worktree gone)",
                path("removed"),
            ),
            (
                removed(None, Removal::NotLive),
                "../x from workspace (not a live worktree)",
                path("removed"),
            ),
            (
                up_to_date(0),
                "a.code-workspace (no changes, 0 worktrees listed)",
                up_to_date_json(),
            ),
            (
                up_to_date(1),
                "a.code-workspace (no changes, 1 worktree listed)",
                up_to_date_json(),
            ),
            (
                up_to_date(3),
                "a.code-workspace (no changes, 3 worktrees listed)",
                up_to_date_json(),
            ),
            (
                recovered(1),
                "syncing after 1 failure",
                json!({ "event": "recovered" }),
            ),
            (
                recovered(3),
                "syncing after 3 failures",
                json!({ "event": "recovered" }),
            ),
            (done(0, 0, 0), "no changes, exiting", done_json(false)),
            (done(1, 0, 0), "1 added, exiting", done_json(true)),
            (done(0, 1, 0), "1 marked, exiting", done_json(true)),
            (done(0, 0, 1), "1 removed, exiting", done_json(true)),
            (
                done(2, 0, 1),
                "2 added, 1 removed, exiting",
                done_json(true),
            ),
            (
                done(2, 3, 4),
                "2 added, 3 marked, 4 removed, exiting",
                done_json(true),
            ),
            (
                Event::Stopped,
                "watch ended, exiting",
                json!({ "event": "stopped" }),
            ),
        ]
    }

    #[test]
    fn every_event_has_the_agreed_message() {
        let found: Vec<_> = events().iter().map(|(event, ..)| event.message()).collect();
        let expected: Vec<_> = events().iter().map(|(_, message, _)| *message).collect();
        assert_eq!(found, expected);
    }

    #[test]
    fn messages_line_up_after_a_coloured_type() {
        for (event, ..) in events() {
            let (message, human) = (event.message(), event.human());
            let (start, rest) = human.split_once(RESET).unwrap();
            assert_eq!(rest, format!(" {message}"));
            let (color, padded) = start.split_at(GREEN.len());
            assert!([GREEN, CYAN, YELLOW].contains(&color), "{human:?}");
            assert_eq!(padded.len(), COLUMN, "{human:?}");
            let word = padded.trim_end();
            assert!(word.chars().all(char::is_alphabetic), "{human:?}");
            assert!(!message.starts_with(word), "{human:?}");
        }
        assert_eq!(
            Event::Stopped.human(),
            format!("{CYAN}stopped{RESET} watch ended, exiting")
        );
    }

    #[test]
    fn every_event_has_the_agreed_json() {
        for (event, message, mut expected) in events() {
            expected["timestamp"] = "now".into();
            expected["message"] = message.into();
            let json = event.json("now");
            assert!(!json.contains('\n'));
            assert_eq!(serde_json::from_str::<Value>(&json).unwrap(), expected);
        }

        let added = |path: &str, branch: &str| Event::Added {
            entry: Entry {
                path: path.to_owned(),
                branch: Some(branch.to_owned()),
            },
        };
        let json = added("bad\0path", "x").json("now");
        let json: Value = serde_json::from_str(&json).unwrap();
        assert_eq!(json["path"], "bad\0path");

        assert_eq!(
            added(".claude/worktrees/feature-a", "feature-a").json("now"),
            r#"{"timestamp":"now","event":"added","message":".claude/worktrees/feature-a [feature-a] (wasn't listed)","path":".claude/worktrees/feature-a"}"#
        );
        let done = Event::Done {
            added: 1,
            marked: 0,
            removed: 0,
        };
        assert_eq!(
            done.json("now"),
            r#"{"timestamp":"now","event":"done","message":"1 added, exiting","changed":true}"#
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
        let json: Value = serde_json::from_str(&event.json("now")).unwrap();
        assert!(json["file"].as_str().unwrap().ends_with("a\u{fffd}"));
    }
}
