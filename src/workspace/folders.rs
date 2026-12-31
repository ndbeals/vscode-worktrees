//! Edits to the workspace file's text.
//!
//! This doesn't use the disk, except through `Place` and the check that's passed in.

use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use jsonc_parser::ParseOptions;
use jsonc_parser::cst::{CstArray, CstInputValue, CstNode, CstObject, CstRootNode};
use miette::{Diagnostic, Report, Result};
use thiserror::Error;
use tracing::{debug, trace};

use crate::system::paths::Place;
use crate::system::repo::{CheckError, Snapshot, State, Worktree};
use crate::ui::event::{Entry, Removal};
use crate::ui::report::ParseError;

/// Marks an entry that `vscode-worktrees` can remove once its worktree is gone. Only `true` counts.
const MARKER: &str = "vscode-worktrees-managed";

const BOM: &str = "\u{feff}";

#[derive(Debug, Error, Diagnostic)]
enum FoldersError {
    #[error(transparent)]
    #[diagnostic(
        forward(error),
        code(vscode_worktrees::workspace::invalid),
        help("fix the mistake that's highlighted")
    )]
    Invalid { error: ParseError },
    #[error("there's no `folders` list in {}", .file.display())]
    #[diagnostic(
        code(vscode_worktrees::workspace::no_folders),
        help("add `\"folders\": []` to it")
    )]
    Missing { file: PathBuf },
    #[error("can't add the worktree {}: its path isn't valid UTF-8", .path.display())]
    #[diagnostic(code(vscode_worktrees::sync::not_utf8))]
    NotUtf8 { path: PathBuf },
    #[error("couldn't check the worktree {}", .path.display())]
    #[diagnostic(code(vscode_worktrees::sync::worktree_unknown))]
    WorktreeUnknown { path: PathBuf, source: CheckError },
    #[error("couldn't check the folder {path}")]
    #[diagnostic(code(vscode_worktrees::sync::folder_unknown))]
    FolderUnknown {
        path: String,
        source: Arc<io::Error>,
    },
    #[error("couldn't check whether {path} is another repo's worktree")]
    #[diagnostic(code(vscode_worktrees::sync::owner_unknown))]
    OwnerUnknown { path: String, source: CheckError },
}

#[derive(Debug, Default)]
pub struct Synced {
    pub text: String,
    pub added: Vec<Entry>,
    pub marked: Vec<Entry>,
    pub removed: Vec<(Entry, Removal)>,
    /// How many of the repo's live worktrees have an entry now.
    pub listed: usize,
    pub warnings: Vec<Report>,
}

impl Synced {
    /// Whether anything in the file changed.
    pub fn changed(&self) -> bool {
        !(self.added.is_empty() && self.marked.is_empty() && self.removed.is_empty())
    }
}

/// Adds and marks the repo's live worktrees in the workspace file's `folders`, and removes the
/// entries whose worktree is gone. Everything else in the file, comments and formatting included,
/// stays as it is.
///
/// `file` is the workspace file's full path, for errors, and `folder` is its folder. A `true`
/// marker doesn't say which repo its entry belongs to, and `.claude/worktrees` can hold any repo's
/// worktrees, so `other_repo` checks for another repo's live worktree before removing an entry for
/// either reason.
pub fn sync_folders(
    text: &str,
    file: &Path,
    folder: &Place,
    repo: Snapshot,
    other_repo: &dyn Fn(&Place) -> State,
) -> Result<Synced> {
    let (bom, root, folders) = parse(text, file)?;
    let claude_worktrees = repo
        .main
        .as_ref()
        .map(|main| Place::new(main.path(), Path::new(".claude/worktrees")));
    let mut listed: Vec<&Place> = Vec::new();
    let mut synced = Synced::default();

    for entry in folders.elements() {
        let Some(path) = folder_path(&entry) else {
            trace!(reason = "it has no local path", "kept entry");
            continue;
        };
        let place = Place::new(folder.path(), Path::new(&path));
        let matches = |state: fn(&State) -> bool| {
            repo.worktrees
                .iter()
                .position(|worktree| state(&worktree.state) && worktree.place.same(&place))
        };

        if let Some(index) = matches(|state| matches!(state, State::Live)) {
            let worktree = &repo.worktrees[index];
            // It can have more than one entry.
            if !listed.iter().any(|place| place.same(&worktree.place)) {
                listed.push(&worktree.place);
                synced.listed += 1;
            }
            if mark(&entry) {
                let reason = "it's a live worktree without a marker";
                debug!(path, reason, "marked entry");
                let branch = worktree.branch.clone();
                synced.marked.push(Entry { path, branch });
            } else {
                trace!(path, reason = "it's a live worktree", "kept entry");
            }
            continue;
        }
        if matches(|state| matches!(state, State::Unknown(_))).is_some() {
            let reason = "its worktree couldn't be checked";
            trace!(path, reason, "kept entry");
            continue; // The worktree gets its own warning.
        }
        if let Some(source) = place.error() {
            trace!(path, reason = "it couldn't be checked", "kept entry");
            let warning = FoldersError::FolderUnknown { path, source };
            synced.warnings.push(warning.into());
            continue;
        }

        let in_claude_worktrees = match (&claude_worktrees, place.parent()) {
            (Some(claude_worktrees), Some(parent)) => parent.same(claude_worktrees),
            _ => false,
        };
        let gone = matches(|state| matches!(state, State::Gone));
        // Why to remove it, for logs and for the user, or why to keep it.
        let decision = if gone.is_some() {
            Ok(("git lists its worktree as gone", Removal::WorktreeGone))
        } else if in_claude_worktrees || is_marked(&entry) {
            match other_repo(&place) {
                State::Gone if in_claude_worktrees => Ok((
                    "it's in .claude/worktrees, but isn't a live worktree",
                    Removal::NotLive,
                )),
                State::Gone => Ok((
                    "it's marked, and its worktree is gone",
                    Removal::WorktreeGone,
                )),
                State::Live => Err("it's another repo's live worktree"),
                State::Unknown(source) => {
                    let path = path.clone();
                    let warning = FoldersError::OwnerUnknown { path, source };
                    synced.warnings.push(warning.into());
                    Err("it could be another repo's worktree")
                }
            }
        } else {
            Err("it belongs to the user")
        };
        match decision {
            Ok((reason, removal)) => {
                debug!(path, reason, "removed entry");
                entry.remove();
                let branch = gone.and_then(|index| repo.worktrees[index].branch.clone());
                synced.removed.push((Entry { path, branch }, removal));
            }
            Err(reason) => trace!(path, reason, "kept entry"),
        }
    }

    for worktree in &repo.worktrees {
        let is_listed = || listed.iter().any(|place| place.same(&worktree.place));
        if !matches!(worktree.state, State::Live) || is_listed() {
            continue;
        }
        listed.push(&worktree.place);
        let Some(path) = worktree.place.entry_path(folder) else {
            let path = worktree.place.path().to_owned();
            synced.warnings.push(FoldersError::NotUtf8 { path }.into());
            continue;
        };
        folders.append(CstInputValue::Object(vec![
            ("path".to_owned(), path.clone().into()),
            (MARKER.to_owned(), true.into()),
        ]));
        let reason = "it's a live worktree that wasn't listed";
        debug!(path, reason, "added entry");
        let branch = worktree.branch.clone();
        synced.added.push(Entry { path, branch });
        synced.listed += 1;
    }

    // This moves the errors out of `repo`, so it has to be last. Their warnings still go first.
    let mut warnings = unknown_warnings(repo.worktrees);
    warnings.append(&mut synced.warnings);
    synced.warnings = warnings;

    synced.text = format!("{bom}{root}");
    Ok(synced)
}

/// A warning for each worktree that couldn't be checked.
fn unknown_warnings(worktrees: Vec<Worktree>) -> Vec<Report> {
    let mut warnings = Vec::new();
    for worktree in worktrees {
        if let State::Unknown(source) = worktree.state {
            let path = worktree.place.path().to_owned();
            warnings.push(FoldersError::WorktreeUnknown { path, source }.into());
        }
    }
    warnings
}

/// Each `folders` entry's `path`, skipping entries without one. `file` is the workspace file's
/// full path, for errors. Only tests use it now.
#[cfg(test)]
pub fn folder_paths(text: &str, file: &Path) -> Result<Vec<String>> {
    let (_, _root, folders) = parse(text, file)?;
    Ok(folders.elements().iter().filter_map(folder_path).collect())
}

/// Returns the byte order mark, if there is one, the parsed file and its `folders`.
/// `jsonc-parser` rejects a byte order mark, so it's kept separately, and positions in errors
/// start after it.
fn parse(text: &str, file: &Path) -> Result<(&'static str, CstRootNode, CstArray)> {
    let (bom, text) = match text.strip_prefix(BOM) {
        Some(rest) => (BOM, rest),
        None => ("", text),
    };
    let root = CstRootNode::parse(text, &ParseOptions::default()).map_err(|e| {
        let span = e.range().start..e.range().end;
        let error = ParseError::new(file, text, e.kind().to_string(), Some(span));
        FoldersError::Invalid { error }
    })?;
    let folders = root
        .object_value()
        .and_then(|object| object.array_value("folders"))
        .ok_or_else(|| FoldersError::Missing {
            file: file.to_owned(),
        })?;
    Ok((bom, root, folders))
}

/// A `folders` entry's `path`; `None` for other kinds of entry, such as remote `uri` folders.
fn folder_path(folder: &CstNode) -> Option<String> {
    let path = folder.as_object()?.get("path")?.value()?;
    path.as_string_lit()?.decoded_value().ok()
}

fn is_marked(entry: &CstNode) -> bool {
    let marker = || entry.as_object()?.get(MARKER)?.value()?.as_boolean_lit();
    marker().is_some_and(|marker| marker.value())
}

/// Marks an entry, unless it already has the key. Returns whether it changed. The user may have
/// set the key to something else, which is never changed.
fn mark(entry: &CstNode) -> bool {
    let Some(object) = entry.as_object() else {
        return false;
    };
    object.get(MARKER).is_none() && add_marker(&object).is_some()
}

fn add_marker(object: &CstObject) -> Option<()> {
    if object.to_string().contains('\n') {
        object.append(MARKER, true.into());
    } else {
        // `append` would spread a one-line entry over several lines. Writing the marker as part
        // of the path's raw text keeps the entry on one line. This is only safe because the file
        // is turned back into text without reading this value again.
        let path = object.get("path")?.value()?;
        let path = path.as_string_lit()?;
        path.set_raw_value(format!("{}, \"{MARKER}\": true", path.raw_value()));
    }
    Some(())
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;
    use crate::test_support::link_dir;
    use crate::ui::logging::capture;
    use crate::ui::report::{self, value};

    const ONLY_ROOT: &str =
        "{\n\t\"folders\": [\n\t\t{\n\t\t\t\"path\": \".\"\n\t\t}\n\t],\n\t\"settings\": {}\n}";

    fn file() -> &'static Path {
        Path::new("/repo/a.code-workspace")
    }

    fn place(path: &str) -> Place {
        Place::new(Path::new("/repo"), Path::new(path))
    }

    fn repo(worktrees: Vec<(&str, State)>) -> Snapshot {
        let worktrees = worktrees
            .into_iter()
            .map(|(path, state)| Worktree {
                place: place(path),
                state,
                branch: None,
            })
            .collect();
        Snapshot {
            main: Some(place(".")),
            worktrees,
        }
    }

    fn denied() -> State {
        State::Unknown(io::Error::other("denied").into())
    }

    fn sync_with(text: &str, worktrees: Vec<(&str, State)>, other: fn() -> State) -> Synced {
        sync_folders(text, file(), &place("."), repo(worktrees), &|_| other()).unwrap()
    }

    fn sync(text: &str, live: &[&str]) -> Synced {
        let live = live.iter().map(|path| (*path, State::Live)).collect();
        sync_with(text, live, || State::Gone)
    }

    fn entry(path: &str, branch: Option<&str>) -> Entry {
        Entry {
            path: path.to_owned(),
            branch: branch.map(str::to_owned),
        }
    }

    fn paths(entries: &[Entry]) -> Vec<&str> {
        entries.iter().map(|entry| entry.path.as_str()).collect()
    }

    fn removed(synced: &Synced) -> Vec<&str> {
        let removed = synced.removed.iter();
        removed.map(|(entry, _)| entry.path.as_str()).collect()
    }

    /// Checks that there's one warning, with `denied` only as its cause.
    fn assert_denied(warnings: &[Report], code: &str, path: &str) {
        assert_eq!(warnings.len(), 1);
        let warning = value(&*warnings[0]);
        assert_eq!(warning["code"], code);
        assert_eq!(warning["causes"], serde_json::json!(["denied"]));
        let message = warning["message"].as_str().unwrap();
        assert!(
            message.contains(path) && !message.contains("denied"),
            "{message}"
        );
    }

    #[test]
    fn appends_missing_worktrees_in_the_files_own_style() {
        let synced = sync(
            ONLY_ROOT,
            &["/repo/.claude/worktrees/a", "/repo/.claude/worktrees/b"],
        );
        assert_eq!(
            synced.text,
            "{\n\t\"folders\": [\n\t\t{\n\t\t\t\"path\": \".\"\n\t\t},\n\
             \t\t{\n\t\t\t\"path\": \".claude/worktrees/a\",\n\t\t\t\"vscode-worktrees-managed\": true\n\t\t},\n\
             \t\t{\n\t\t\t\"path\": \".claude/worktrees/b\",\n\t\t\t\"vscode-worktrees-managed\": true\n\t\t}\n\
             \t],\n\t\"settings\": {}\n}"
        );
        assert_eq!(
            paths(&synced.added),
            [".claude/worktrees/a", ".claude/worktrees/b"]
        );
    }

    #[test]
    fn syncing_again_changes_nothing() {
        let worktrees = ["/repo/.claude/worktrees/a"];
        let first = sync(ONLY_ROOT, &worktrees);
        assert_eq!(first.added.len(), 1);
        let second = sync(&first.text, &worktrees);
        assert_eq!(second.text, first.text);
        assert!(!second.changed() && second.warnings.is_empty());
    }

    #[test]
    fn a_worktree_outside_the_repo_gets_its_full_path() {
        let synced = sync(ONLY_ROOT, &["/elsewhere/a"]);
        assert_eq!(paths(&synced.added), ["/elsewhere/a"]);
    }

    #[test]
    fn recognizes_a_listed_worktree_however_its_path_is_written() {
        let text = r#"{"folders": [{"path": "./.claude/x/../worktrees/a/"}, {"path": "/repo/b"}]}"#;
        let synced = sync(text, &["/repo/.claude/worktrees/a", "/repo/b", "/repo/c"]);
        assert_eq!(paths(&synced.added), ["c"]);
        assert_eq!(removed(&synced), [] as [&str; 0]);
    }

    #[cfg(windows)]
    #[test]
    fn windows_paths_match_across_case_and_slashes() {
        let text = r#"{"folders": [{"path": ".claude\\Worktrees\\A"}]}"#;
        let synced = sync(
            text,
            &["/repo/.claude/worktrees/a", "/repo/.claude/worktrees/b"],
        );
        assert_eq!(paths(&synced.added), [".claude/worktrees/b"]);
        assert_eq!(removed(&synced), [] as [&str; 0]);
    }

    #[test]
    fn removes_only_direct_children_of_the_worktrees_folder() {
        let text = r#"{
	"folders": [
		{ "path": "." },
		{ "path": ".claude/worktrees/gone" },
		{ "path": ".claude/worktrees/gone/crates/kept" },
		{ "path": "../PCPanel" },
		{ "uri": "vscode-remote://host/kept" }
	]
}"#;
        let synced = sync(text, &[]);
        assert_eq!(removed(&synced), [".claude/worktrees/gone"]);
        assert_eq!(
            synced.text,
            text.replace("\t\t{ \"path\": \".claude/worktrees/gone\" },\n", "")
        );
    }

    #[test]
    fn keeps_comments_names_and_settings() {
        let text = r#"{
	// my folders
	"folders": [
		{ "path": ".", "name": "main" }, // the root
	],
	"settings": { "a.b": [1, 2], /* why */ },
}
"#;
        let synced = sync(text, &["/repo/a"]);
        assert_eq!(paths(&synced.added), ["a"]);
        for kept in [
            "// my folders",
            r#"{ "path": ".", "name": "main" }"#,
            "// the root",
            r#""settings": { "a.b": [1, 2], /* why */ },"#,
        ] {
            assert!(synced.text.contains(kept), "lost {kept}:\n{}", synced.text);
        }
        let again = sync(&synced.text, &["/repo/a"]);
        assert_eq!(paths(&again.added), [] as [&str; 0]);
    }

    #[test]
    fn rejects_a_file_it_cannot_understand() {
        for text in ["", "{", "[]", "{}", r#"{"folders": {}}"#] {
            assert!(
                sync_folders(text, file(), &place("."), repo(vec![]), &|_| State::Gone).is_err(),
                "accepted {text:?}"
            );
        }
    }

    #[test]
    fn points_to_the_mistake() {
        let plain = r#"{"folders": [}"#;
        let non_ascii = format!("// é😀\n{plain}");
        let with_bom = format!("{BOM}{non_ascii}");
        for text in [plain, &non_ascii, &with_bom] {
            let error = value(&*folder_paths(text, file()).unwrap_err());
            assert_eq!(error["code"], "vscode_worktrees::workspace::invalid");
            assert_eq!(error["filename"], file().display().to_string());
            let offset = text.trim_start_matches(BOM).rfind('}').unwrap();
            assert_eq!(
                error["labels"],
                serde_json::json!([{
                    "label": "Unexpected close brace",
                    "span": { "offset": offset, "length": 1 }
                }])
            );
        }
    }

    #[test]
    fn a_mistake_at_the_end_still_has_a_label() {
        let error = folder_paths("{", file()).unwrap_err();
        assert_eq!(value(&*error)["labels"].as_array().unwrap().len(), 1);
        let text = report::graphical(&*error, false);
        assert!(text.contains("Unterminated object"), "{text}");
    }

    #[test]
    fn an_unclosed_bracket_does_not_show_the_whole_file() {
        for newline in ["\n", "\r\n"] {
            let text = ["{", "\t\"folders\": [],", "\t\"a\": 1,", "\t\"b\": 2", ""].join(newline);
            let error = folder_paths(&text, file()).unwrap_err();
            assert_eq!(
                value(&*error)["labels"],
                serde_json::json!([{
                    "label": "Unterminated object",
                    "span": { "offset": 0, "length": 1 }
                }])
            );
            let shown = report::graphical(&*error, false);
            assert!(shown.contains("Unterminated object"), "{shown}");
            assert!(!shown.contains("\"b\": 2"), "{shown}");
        }
    }

    #[test]
    fn a_file_without_folders_says_so() {
        for text in ["", "// only a comment", "[]", "{}", r#"{"folders": {}}"#] {
            let error = value(&*folder_paths(text, file()).unwrap_err());
            assert_eq!(
                error["code"], "vscode_worktrees::workspace::no_folders",
                "{text}"
            );
            let message = error["message"].as_str().unwrap();
            assert!(message.contains(&file().display().to_string()), "{message}");
            assert_eq!(error["labels"], serde_json::json!([]));
            let help = error["help"].as_str().unwrap();
            assert!(help.contains(r#""folders": []"#), "{help}");
        }
    }

    #[test]
    fn marks_entries_without_reformatting_them() {
        let text = r#"{"folders": [{ "path": "a", "name": "A" }, /* why */ { "path": "./a", }]}"#;
        let synced = sync(text, &["a"]);
        assert_eq!(
            synced.text,
            r#"{"folders": [{ "path": "a", "vscode-worktrees-managed": true, "name": "A" }, /* why */ { "path": "./a", "vscode-worktrees-managed": true, }]}"#
        );
        assert_eq!(paths(&synced.marked), ["a", "./a"]);
        assert!(synced.added.is_empty() && synced.changed());

        let multiline = "{\n\t\"folders\": [\n\t\t{\n\t\t\t\"path\": \"a\" // mine\n\t\t}\n\t]\n}";
        let synced = sync(multiline, &["a"]);
        assert!(synced.text.contains("// mine\n"), "{}", synced.text);
        assert!(
            synced
                .text
                .contains("\n\t\t\t\"vscode-worktrees-managed\": true\n\t\t}"),
            "{}",
            synced.text
        );
        assert!(!sync(&synced.text, &["a"]).changed());
    }

    #[test]
    fn a_worktree_git_lists_twice_is_added_once() {
        let first = sync(ONLY_ROOT, &["a", "./a"]);
        assert_eq!(paths(&first.added), ["a"]);
        assert!(!sync(&first.text, &["a", "./a"]).changed());
    }

    #[test]
    fn changed_entries_have_their_worktrees_branch() {
        let text = r#"{"folders": [
        { "path": "old" },
        { "path": "../gone" },
        { "path": "../unlisted", "vscode-worktrees-managed": true }
    ]}"#;
        let mut repo = repo(vec![
            ("new", State::Live),
            ("detached", State::Live),
            ("old", State::Live),
            ("../gone", State::Gone),
        ]);
        for (index, branch) in [(0, "fix/new"), (2, "fix/old"), (3, "fix/gone")] {
            repo.worktrees[index].branch = Some(branch.to_owned());
        }
        let synced = sync_folders(text, file(), &place("."), repo, &|_| State::Gone).unwrap();
        assert_eq!(
            synced.added,
            [entry("new", Some("fix/new")), entry("detached", None)]
        );
        assert_eq!(synced.marked, [entry("old", Some("fix/old"))]);
        let gone = entry("../gone", Some("fix/gone"));
        let unlisted = entry("../unlisted", None);
        assert_eq!(
            synced.removed,
            [gone, unlisted].map(|entry| (entry, Removal::WorktreeGone))
        );
    }

    #[test]
    fn says_why_each_entry_was_removed() {
        let cases = [
            (
                ".claude/worktrees/gone",
                Removal::WorktreeGone,
                "git lists its worktree as gone",
            ),
            (
                ".claude/worktrees/left",
                Removal::NotLive,
                "it's in .claude/worktrees, but isn't a live worktree",
            ),
            (
                "../old",
                Removal::WorktreeGone,
                "it's marked, and its worktree is gone",
            ),
        ];
        for (path, reason, log) in cases {
            let text = format!(
                r#"{{"folders": [{{ "path": "{path}", "vscode-worktrees-managed": true }}]}}"#
            );
            let gone = vec![(".claude/worktrees/gone", State::Gone)];
            let (synced, logs) = capture(|| sync_with(&text, gone, || State::Gone));
            assert_eq!(synced.removed, [(entry(path, None), reason)]);
            assert!(logs.contains(log), "no {log}:\n{logs}");
        }
    }

    #[test]
    fn counts_each_live_worktree_with_an_entry_once() {
        let text = r#"{"folders": [
        { "path": "." },
        { "path": "../mine" },
        { "path": "../other-repos", "vscode-worktrees-managed": true },
        { "path": "../unknown", "vscode-worktrees-managed": true },
        { "path": "a" },
        { "path": "b" },
        { "path": "./a" }
    ]}"#;
        let count = |text: &str, live: &[&str]| {
            let mut worktrees: Vec<_> = live.iter().map(|path| (*path, State::Live)).collect();
            worktrees.extend([("../unknown", denied()), ("../gone", State::Gone)]);
            let synced = sync_with(text, worktrees, || State::Live);
            (synced.added.len(), synced.listed, synced.text)
        };
        assert_eq!(count(text, &[]).1, 0);
        assert_eq!(count(text, &["a"]).1, 1);
        let (added, listed, text) = count(text, &["a", "b", "c", "./c"]);
        assert_eq!((added, listed), (1, 3));
        let (added, listed, _) = count(&text, &["a", "b", "c", "./c"]);
        assert_eq!((added, listed), (0, 3));
    }

    #[test]
    fn puts_back_a_lost_marker() {
        let first = sync(ONLY_ROOT, &["a"]);
        let lost = first
            .text
            .replace(",\n\t\t\t\"vscode-worktrees-managed\": true", "");
        assert_ne!(lost, first.text);
        assert_eq!(sync(&lost, &["a"]).text, first.text);
    }

    #[test]
    fn only_true_counts_as_marked() {
        for value in ["false", "null", "1", "\"true\""] {
            let text = format!(
                r#"{{"folders": [{{ "path": "../a", "vscode-worktrees-managed": {value} }}]}}"#
            );
            assert!(!sync(&text, &["../a"]).changed(), "{value}");
            assert!(!sync(&text, &[]).changed(), "{value}");
        }
    }

    #[test]
    fn removes_marked_entries_anywhere_but_not_the_users_own() {
        let text = r#"{"folders": [{ "path": "../mine" }, { "path": "../old", "vscode-worktrees-managed": true }]}"#;
        let synced = sync(text, &[]);
        assert_eq!(removed(&synced), ["../old"]);
        assert_eq!(folder_paths(&synced.text, file()).unwrap(), ["../mine"]);
        // Added again by the user, so it has no marker.
        assert!(!sync(r#"{"folders": [{ "path": "../old" }]}"#, &[]).changed());
    }

    #[test]
    fn keeps_entries_that_are_live_or_unknown_in_another_repo() {
        for (text, path) in [
            (
                r#"{"folders": [{ "path": "../b", "vscode-worktrees-managed": true }]}"#,
                "../b",
            ),
            (
                r#"{"folders": [{ "path": ".claude/worktrees/b" }]}"#,
                ".claude/worktrees/b",
            ),
        ] {
            let live = sync_with(text, vec![], || State::Live);
            assert!(!live.changed() && live.warnings.is_empty());
            let unknown = sync_with(text, vec![], denied);
            assert!(!unknown.changed());
            let code = "vscode_worktrees::sync::owner_unknown";
            assert_denied(&unknown.warnings, code, path);
        }
    }

    #[test]
    fn removes_an_unmarked_entry_git_still_lists_as_gone() {
        let text = r#"{"folders": [{ "path": "../gone" }]}"#;
        let synced = sync_with(text, vec![("../gone", State::Gone)], || State::Live);
        assert_eq!(removed(&synced), ["../gone"]);
    }

    #[test]
    fn an_unknown_worktree_is_left_alone_while_the_rest_syncs() {
        for text in [
            r#"{"folders": [{ "path": "../u" }]}"#,
            r#"{"folders": [{ "path": "../u", "vscode-worktrees-managed": true }]}"#,
            r#"{"folders": []}"#,
        ] {
            let worktrees = vec![("../u", denied()), ("new", State::Live)];
            let synced = sync_with(text, worktrees, || State::Gone);
            assert_eq!(paths(&synced.added), ["new"]);
            assert!(synced.marked.is_empty() && synced.removed.is_empty());
            let path = place("../u").path().display().to_string();
            assert_denied(
                &synced.warnings,
                "vscode_worktrees::sync::worktree_unknown",
                &path,
            );
        }
    }

    #[test]
    fn an_entry_that_cannot_be_checked_is_left_alone_while_the_rest_syncs() {
        let text = r#"{"folders": [
        { "path": "bad\u0000path", "vscode-worktrees-managed": true },
        { "path": ".claude/worktrees/bad\u0000path" }
    ]}"#;
        let synced = sync(text, &["new"]);
        assert_eq!(paths(&synced.added), ["new"]);
        assert_eq!(removed(&synced), [] as [&str; 0]);
        assert_eq!(synced.warnings.len(), 2);
        for warning in &synced.warnings {
            let warning = value(&**warning);
            assert_eq!(warning["code"], "vscode_worktrees::sync::folder_unknown");
            assert_ne!(
                warning["causes"].as_array().unwrap().as_slice(),
                [] as [&str; 0]
            );
        }
    }

    #[test]
    fn a_linked_folder_is_recognized_as_its_live_worktree() {
        let tmp = tempfile::tempdir().unwrap();
        fs::create_dir(tmp.path().join("wt")).unwrap();
        link_dir(&tmp.path().join("wt"), &tmp.path().join("link"));
        let at = |path: &str| Place::new(tmp.path(), Path::new(path));
        let repo = Snapshot {
            main: Some(at(".")),
            worktrees: vec![Worktree {
                place: at("wt"),
                state: State::Live,
                branch: None,
            }],
        };
        let text = r#"{"folders": [{ "path": "link" }]}"#;
        let synced = sync_folders(text, file(), &at("."), repo, &|_| State::Gone).unwrap();
        assert_eq!(
            (synced.added.len(), paths(&synced.marked)),
            (0, vec!["link"])
        );
    }

    #[test]
    fn entries_are_relative_to_the_workspace_files_own_folder() {
        let text = r#"{"folders": [
        { "path": "../repo/.claude/worktrees/gone" },
        { "path": ".claude/worktrees/mine" }
    ]}"#;
        let repo = repo(vec![("a", State::Live)]);
        let synced = sync_folders(text, file(), &place("/ws"), repo, &|_| State::Gone).unwrap();
        assert_eq!(paths(&synced.added), ["/repo/a"]);
        assert_eq!(removed(&synced), ["../repo/.claude/worktrees/gone"]);
    }

    #[test]
    fn a_bare_repo_has_no_claude_worktrees_rule() {
        let text = r#"{"folders": [{ "path": ".claude/worktrees/mine" }]}"#;
        let bare = Snapshot {
            main: None,
            worktrees: vec![],
        };
        assert!(
            !sync_folders(text, file(), &place("."), bare, &|_| State::Gone)
                .unwrap()
                .changed()
        );
    }

    #[test]
    fn keeps_a_byte_order_mark() {
        let text = format!("\u{feff}{ONLY_ROOT}");
        assert_eq!(sync(&text, &[]).text, text);
        assert!(sync(&text, &["a"]).text.starts_with("\u{feff}{"));
        assert_eq!(folder_paths(&text, file()).unwrap(), ["."]);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn skips_a_worktree_whose_path_is_not_utf8() {
        use std::{ffi::OsStr, os::unix::ffi::OsStrExt};
        let odd = Place::new(Path::new("/repo"), Path::new(OsStr::from_bytes(b"bad\xff")));
        let repo = Snapshot {
            main: None,
            worktrees: vec![Worktree {
                place: odd,
                state: State::Live,
                branch: None,
            }],
        };
        let synced = sync_folders(ONLY_ROOT, file(), &place("."), repo, &|_| State::Gone).unwrap();
        assert!(!synced.changed());
        assert_eq!(synced.listed, 0);
        assert_eq!(synced.warnings.len(), 1);
        assert_eq!(
            value(&*synced.warnings[0])["code"],
            "vscode_worktrees::sync::not_utf8"
        );
    }
}
