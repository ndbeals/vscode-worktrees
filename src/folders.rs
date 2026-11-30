//! Edits to the workspace file's text.
//!
//! This doesn't use the disk, except through `Place` and the check that's passed in.

use std::path::Path;

use jsonc_parser::ParseOptions;
use jsonc_parser::cst::{CstArray, CstInputValue, CstNode, CstObject, CstRootNode};

use crate::paths::Place;
use crate::repo::{Snapshot, State};

/// Marks an entry that `vscode-worktrees` can remove once its worktree is gone. Only `true` counts.
const MARKER: &str = "vscode-worktrees-managed";

const BOM: &str = "\u{feff}";

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Synced {
    pub text: String,
    pub added: Vec<String>,
    pub marked: Vec<String>,
    pub removed: Vec<String>,
    pub warnings: Vec<String>,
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
/// `folder` is the workspace file's folder. A `true` marker doesn't say which repo its entry
/// belongs to, so `other_repo` checks for another repo's live worktree before a marked entry is
/// removed.
pub fn sync_folders(
    text: &str,
    folder: &Place,
    repo: &Snapshot,
    other_repo: &dyn Fn(&Place) -> State,
) -> Result<Synced, String> {
    let (bom, root, folders) = parse(text)?;
    let claude_worktrees = repo
        .main
        .as_ref()
        .map(|main| Place::new(main.path(), Path::new(".claude/worktrees")));
    let mut listed: Vec<&Place> = Vec::new();
    let mut synced = Synced::default();

    for worktree in &repo.worktrees {
        if let State::Unknown(error) = &worktree.state {
            let path = worktree.place.path().display();
            synced
                .warnings
                .push(format!("couldn't check the worktree {path}: {error}"));
        }
    }

    for entry in folders.elements() {
        let Some(path) = folder_path(&entry) else {
            continue;
        };
        let place = Place::new(folder.path(), Path::new(&path));
        let matches = |state: fn(&State) -> bool| {
            repo.worktrees
                .iter()
                .position(|worktree| state(&worktree.state) && worktree.place.same(&place))
        };

        if let Some(index) = matches(|state| *state == State::Live) {
            listed.push(&repo.worktrees[index].place);
            if mark(&entry) {
                synced.marked.push(path);
            }
            continue;
        }
        if matches(|state| matches!(state, State::Unknown(_))).is_some() {
            continue; // It already has a warning.
        }
        if let Some(error) = place.error() {
            synced
                .warnings
                .push(format!("couldn't check the folder {path}: {error}"));
            continue;
        }

        let in_claude_worktrees = || match (&claude_worktrees, place.parent()) {
            (Some(claude_worktrees), Some(parent)) => parent.same(claude_worktrees),
            _ => false,
        };
        let remove = if matches(|state| *state == State::Gone).is_some() || in_claude_worktrees() {
            true
        } else if is_marked(&entry) {
            match other_repo(&place) {
                State::Gone => true,
                State::Live => false,
                State::Unknown(error) => {
                    synced.warnings.push(format!(
                        "couldn't check whether {path} is another repo's worktree: {error}"
                    ));
                    false
                }
            }
        } else {
            false
        };
        if remove {
            entry.remove();
            synced.removed.push(path);
        }
    }

    for worktree in &repo.worktrees {
        let is_listed = || listed.iter().any(|place| place.same(&worktree.place));
        if worktree.state != State::Live || is_listed() {
            continue;
        }
        listed.push(&worktree.place);
        let Some(path) = worktree.place.entry_path(folder) else {
            let path = worktree.place.path().display();
            synced.warnings.push(format!(
                "can't add the worktree {path}: its path isn't valid UTF-8"
            ));
            continue;
        };
        folders.append(CstInputValue::Object(vec![
            ("path".to_owned(), path.clone().into()),
            (MARKER.to_owned(), true.into()),
        ]));
        synced.added.push(path);
    }

    synced.text = format!("{bom}{root}");
    Ok(synced)
}

/// Each `folders` entry's `path`, skipping entries without one.
pub fn folder_paths(text: &str) -> Result<Vec<String>, String> {
    let (_, _root, folders) = parse(text)?;
    Ok(folders.elements().iter().filter_map(folder_path).collect())
}

/// Returns the byte order mark, if there is one, the parsed file and its `folders`.
/// `jsonc-parser` rejects a byte order mark, so it's kept separately.
fn parse(text: &str) -> Result<(&'static str, CstRootNode, CstArray), String> {
    let (bom, text) = match text.strip_prefix(BOM) {
        Some(rest) => (BOM, rest),
        None => ("", text),
    };
    let root = CstRootNode::parse(text, &ParseOptions::default()).map_err(|e| e.to_string())?;
    let folders = root
        .object_value()
        .and_then(|object| object.array_value("folders"))
        .ok_or("it has no `folders` list")?;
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
    use crate::repo::Worktree;
    use crate::test_support::link_dir;

    const ONLY_ROOT: &str =
        "{\n\t\"folders\": [\n\t\t{\n\t\t\t\"path\": \".\"\n\t\t}\n\t],\n\t\"settings\": {}\n}";

    fn place(path: &str) -> Place {
        Place::new(Path::new("/repo"), Path::new(path))
    }

    fn repo(worktrees: &[(&str, State)]) -> Snapshot {
        let worktrees = worktrees
            .iter()
            .map(|(path, state)| Worktree {
                place: place(path),
                state: state.clone(),
            })
            .collect();
        Snapshot {
            main: Some(place(".")),
            worktrees,
        }
    }

    fn sync_with(text: &str, worktrees: &[(&str, State)], other: State) -> Synced {
        sync_folders(text, &place("."), &repo(worktrees), &|_| other.clone()).unwrap()
    }

    fn sync(text: &str, live: &[&str]) -> Synced {
        let live: Vec<_> = live.iter().map(|path| (*path, State::Live)).collect();
        sync_with(text, &live, State::Gone)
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
        assert_eq!(synced.added, [".claude/worktrees/a", ".claude/worktrees/b"]);
    }

    #[test]
    fn syncing_again_changes_nothing() {
        let worktrees = ["/repo/.claude/worktrees/a"];
        let first = sync(ONLY_ROOT, &worktrees);
        assert_eq!(first.added.len(), 1);
        let second = sync(&first.text, &worktrees);
        assert_eq!(
            second,
            Synced {
                text: first.text,
                ..Synced::default()
            }
        );
    }

    #[test]
    fn a_worktree_outside_the_repo_gets_its_full_path() {
        let synced = sync(ONLY_ROOT, &["/elsewhere/a"]);
        assert_eq!(synced.added, ["/elsewhere/a"]);
    }

    #[test]
    fn recognizes_a_listed_worktree_however_its_path_is_written() {
        let text = r#"{"folders": [{"path": "./.claude/x/../worktrees/a/"}, {"path": "/repo/b"}]}"#;
        let synced = sync(text, &["/repo/.claude/worktrees/a", "/repo/b", "/repo/c"]);
        assert_eq!(synced.added, ["c"]);
        assert!(synced.removed.is_empty());
    }

    #[cfg(windows)]
    #[test]
    fn windows_paths_match_across_case_and_slashes() {
        let text = r#"{"folders": [{"path": ".claude\\Worktrees\\A"}]}"#;
        let synced = sync(
            text,
            &["/repo/.claude/worktrees/a", "/repo/.claude/worktrees/b"],
        );
        assert_eq!(synced.added, [".claude/worktrees/b"]);
        assert!(synced.removed.is_empty());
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
        assert_eq!(synced.removed, [".claude/worktrees/gone"]);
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
        assert_eq!(synced.added, ["a"]);
        for kept in [
            "// my folders",
            r#"{ "path": ".", "name": "main" }"#,
            "// the root",
            r#""settings": { "a.b": [1, 2], /* why */ },"#,
        ] {
            assert!(synced.text.contains(kept), "lost {kept}:\n{}", synced.text);
        }
        assert!(sync(&synced.text, &["/repo/a"]).added.is_empty());
    }

    #[test]
    fn rejects_a_file_it_cannot_understand() {
        for text in ["", "{", "[]", "{}", r#"{"folders": {}}"#] {
            assert!(
                sync_folders(text, &place("."), &repo(&[]), &|_| State::Gone).is_err(),
                "accepted {text:?}"
            );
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
        assert_eq!(synced.marked, ["a", "./a"]);
        assert!(synced.added.is_empty() && synced.changed());

        let multiline = "{\n\t\"folders\": [\n\t\t{\n\t\t\t\"path\": \"a\" // mine\n\t\t}\n\t]\n}";
        let synced = sync(multiline, &["a"]);
        assert!(synced.text.contains("// mine\n"), "{}", synced.text);
        assert!(
            synced.text.contains("\n\t\t\t\"vscode-worktrees-managed\": true\n\t\t}"),
            "{}",
            synced.text
        );
        assert!(!sync(&synced.text, &["a"]).changed());
    }

    #[test]
    fn a_worktree_git_lists_twice_is_added_once() {
        let first = sync(ONLY_ROOT, &["a", "./a"]);
        assert_eq!(first.added, ["a"]);
        assert!(!sync(&first.text, &["a", "./a"]).changed());
    }

    #[test]
    fn puts_back_a_lost_marker() {
        let first = sync(ONLY_ROOT, &["a"]);
        let lost = first.text.replace(",\n\t\t\t\"vscode-worktrees-managed\": true", "");
        assert_ne!(lost, first.text);
        assert_eq!(sync(&lost, &["a"]).text, first.text);
    }

    #[test]
    fn only_true_counts_as_marked() {
        for value in ["false", "null", "1", "\"true\""] {
            let text = format!(r#"{{"folders": [{{ "path": "../a", "vscode-worktrees-managed": {value} }}]}}"#);
            assert!(!sync(&text, &["../a"]).changed(), "{value}");
            assert!(!sync(&text, &[]).changed(), "{value}");
        }
    }

    #[test]
    fn removes_marked_entries_anywhere_but_not_the_users_own() {
        let text =
            r#"{"folders": [{ "path": "../mine" }, { "path": "../old", "vscode-worktrees-managed": true }]}"#;
        let synced = sync(text, &[]);
        assert_eq!(synced.removed, ["../old"]);
        assert_eq!(folder_paths(&synced.text).unwrap(), ["../mine"]);
        // Added again by the user, so it has no marker.
        assert!(!sync(r#"{"folders": [{ "path": "../old" }]}"#, &[]).changed());
    }

    #[test]
    fn keeps_entries_that_are_live_or_unknown_in_another_repo() {
        let text = r#"{"folders": [{ "path": "../b", "vscode-worktrees-managed": true }]}"#;
        let live = sync_with(text, &[], State::Live);
        assert!(!live.changed() && live.warnings.is_empty());
        let unknown = sync_with(text, &[], State::Unknown("denied".into()));
        assert!(!unknown.changed());
        assert!(unknown.warnings[0].contains("../b") && unknown.warnings[0].contains("denied"));
    }

    #[test]
    fn removes_an_unmarked_entry_git_still_lists_as_gone() {
        let text = r#"{"folders": [{ "path": "../gone" }]}"#;
        let synced = sync_with(text, &[("../gone", State::Gone)], State::Live);
        assert_eq!(synced.removed, ["../gone"]);
    }

    #[test]
    fn an_unknown_worktree_is_left_alone_while_the_rest_syncs() {
        let worktrees = [
            ("../u", State::Unknown("denied".into())),
            ("new", State::Live),
        ];
        for text in [
            r#"{"folders": [{ "path": "../u" }]}"#,
            r#"{"folders": [{ "path": "../u", "vscode-worktrees-managed": true }]}"#,
            r#"{"folders": []}"#,
        ] {
            let synced = sync_with(text, &worktrees, State::Gone);
            assert_eq!(synced.added, ["new"]);
            assert!(synced.marked.is_empty() && synced.removed.is_empty());
            assert_eq!(synced.warnings.len(), 1);
            assert!(synced.warnings[0].contains("denied"));
        }
    }

    #[test]
    fn an_entry_that_cannot_be_checked_is_left_alone_while_the_rest_syncs() {
        let text = r#"{"folders": [
        { "path": "bad\u0000path", "vscode-worktrees-managed": true },
        { "path": ".claude/worktrees/bad\u0000path" }
    ]}"#;
        let synced = sync(text, &["new"]);
        assert_eq!(synced.added, ["new"]);
        assert!(synced.removed.is_empty());
        assert_eq!(synced.warnings.len(), 2);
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
            }],
        };
        let text = r#"{"folders": [{ "path": "link" }]}"#;
        let synced = sync_folders(text, &at("."), &repo, &|_| State::Gone).unwrap();
        assert_eq!(
            (synced.added.len(), synced.marked),
            (0, vec!["link".to_owned()])
        );
    }

    #[test]
    fn entries_are_relative_to_the_workspace_files_own_folder() {
        let text = r#"{"folders": [
        { "path": "../repo/.claude/worktrees/gone" },
        { "path": ".claude/worktrees/mine" }
    ]}"#;
        let repo = repo(&[("a", State::Live)]);
        let synced = sync_folders(text, &place("/ws"), &repo, &|_| State::Gone).unwrap();
        assert_eq!(synced.added, ["/repo/a"]);
        assert_eq!(synced.removed, ["../repo/.claude/worktrees/gone"]);
    }

    #[test]
    fn a_bare_repo_has_no_claude_worktrees_rule() {
        let text = r#"{"folders": [{ "path": ".claude/worktrees/mine" }]}"#;
        let bare = Snapshot {
            main: None,
            worktrees: vec![],
        };
        assert!(
            !sync_folders(text, &place("."), &bare, &|_| State::Gone)
                .unwrap()
                .changed()
        );
    }

    #[test]
    fn keeps_a_byte_order_mark() {
        let text = format!("\u{feff}{ONLY_ROOT}");
        assert_eq!(sync(&text, &[]).text, text);
        assert!(sync(&text, &["a"]).text.starts_with("\u{feff}{"));
        assert_eq!(folder_paths(&text).unwrap(), ["."]);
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
            }],
        };
        let synced = sync_folders(ONLY_ROOT, &place("."), &repo, &|_| State::Gone).unwrap();
        assert!(!synced.changed());
        assert_eq!(synced.warnings.len(), 1);
    }
}
