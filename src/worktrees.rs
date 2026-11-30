//! Keeps the VS Code workspace file's folders in step with the repo's git worktrees.

use std::collections::HashSet;
use std::error::Error;
use std::fs;
use std::path::{Component, Path, PathBuf};
use std::process::{Command, Stdio};

use jsonc_parser::ParseOptions;
use jsonc_parser::cst::{CstInputValue, CstNode, CstRootNode};

const WORKSPACE_FILE: &str = "PCPanel-rs.code-workspace";

/// Syncs the main checkout's workspace file. Works from any of the repo's checkouts.
pub fn run() -> Result<(), Box<dyn Error>> {
    let git = Command::new("git")
        .args(["worktree", "list", "--porcelain", "-z"])
        .stderr(Stdio::inherit())
        .output()?;
    if !git.status.success() {
        return Err(format!("`git worktree list` failed ({})", git.status).into());
    }
    let mut checkouts =
        parse_checkouts(&String::from_utf8(git.stdout)?).ok_or("git listed no worktrees")?;
    // Git never calls a locked worktree prunable, even when its directory is gone.
    checkouts.linked.retain(|path| path.is_dir());

    let file = checkouts.main.join(WORKSPACE_FILE);
    let in_file = |e: &dyn std::fmt::Display| format!("{}: {e}", file.display());
    let text = fs::read_to_string(&file).map_err(|e| in_file(&e))?;
    let synced =
        sync_folders(&text, &checkouts.main, &checkouts.linked).map_err(|e| in_file(&e))?;

    if synced.added.is_empty() && synced.removed.is_empty() {
        println!("{WORKSPACE_FILE} is already up to date");
        return Ok(());
    }
    fs::write(&file, &synced.text).map_err(|e| in_file(&e))?;
    for path in &synced.added {
        println!("added   {path}");
    }
    for path in &synced.removed {
        println!("removed {path}");
    }
    Ok(())
}

/// The repo's checkouts, as git reports them.
#[derive(Debug, PartialEq)]
struct Checkouts {
    main: PathBuf,
    /// Linked worktrees, without those git says are prunable (their directory is gone).
    linked: Vec<PathBuf>,
}

#[derive(Debug, Default, PartialEq)]
struct Synced {
    text: String,
    added: Vec<String>,
    removed: Vec<String>,
}

/// Parses `git worktree list --porcelain -z`, which always lists the main checkout first.
fn parse_checkouts(porcelain: &str) -> Option<Checkouts> {
    let mut records = porcelain.split("\0\0").filter_map(|record| {
        let mut fields = record.split('\0');
        let path = PathBuf::from(fields.next()?.strip_prefix("worktree ")?);
        let prunable = fields.any(|field| field.split(' ').next() == Some("prunable"));
        Some((path, prunable))
    });
    let (main, _) = records.next()?;
    let linked = records
        .filter(|(_, prunable)| !prunable)
        .map(|(path, _)| path)
        .collect();
    Some(Checkouts { main, linked })
}

/// Adds the worktrees missing from the workspace file's `folders`, and removes the entries
/// directly under `.claude/worktrees` that are no longer worktrees. Everything else in the file,
/// comments and formatting included, stays as it is.
fn sync_folders(text: &str, main: &Path, worktrees: &[PathBuf]) -> Result<Synced, String> {
    let root = CstRootNode::parse(text, &ParseOptions::default()).map_err(|e| e.to_string())?;
    let folders = root
        .object_value()
        .and_then(|object| object.array_value("folders"))
        .ok_or("it has no `folders` list")?;

    let live: HashSet<_> = worktrees.iter().map(|path| normalize(main, path)).collect();
    let managed = normalize(main, Path::new(".claude/worktrees"));
    let mut listed = HashSet::new();
    let mut synced = Synced::default();

    for folder in folders.elements() {
        let Some(path) = folder_path(&folder) else {
            continue;
        };
        let full = normalize(main, Path::new(&path));
        if full.parent() == Some(&managed) && !live.contains(&full) {
            folder.remove();
            synced.removed.push(path);
        } else {
            listed.insert(full);
        }
    }

    for worktree in worktrees {
        if listed.insert(normalize(main, worktree)) {
            let path = worktree.strip_prefix(main).unwrap_or(worktree);
            // Forward slashes work on every OS, and git already uses them on Windows.
            let path = path.to_string_lossy().into_owned();
            folders.append(CstInputValue::Object(vec![(
                "path".to_owned(),
                path.clone().into(),
            )]));
            synced.added.push(path);
        }
    }

    synced.text = root.to_string();
    Ok(synced)
}

/// A `folders` entry's `path`; `None` for other kinds of entry, such as remote `uri` folders.
fn folder_path(folder: &CstNode) -> Option<String> {
    let path = folder.as_object()?.get("path")?.value()?;
    path.as_string_lit()?.decoded_value().ok()
}

/// Makes `path` absolute (relative to `base`) and comparable, without touching the disk: stale
/// entries no longer exist there.
fn normalize(base: &Path, path: &Path) -> PathBuf {
    let mut full = PathBuf::new();
    for component in base.join(path).components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                full.pop();
            }
            other => full.push(other),
        }
    }
    if cfg!(windows) {
        full = full.to_string_lossy().to_lowercase().into();
    }
    full
}

#[cfg(test)]
mod tests {
    use super::*;

    const ONLY_ROOT: &str =
        "{\n\t\"folders\": [\n\t\t{\n\t\t\t\"path\": \".\"\n\t\t}\n\t],\n\t\"settings\": {}\n}";

    fn sync(text: &str, worktrees: &[&str]) -> Synced {
        let worktrees: Vec<_> = worktrees.iter().map(PathBuf::from).collect();
        sync_folders(text, Path::new("/repo"), &worktrees).unwrap()
    }

    #[test]
    fn separates_the_main_checkout_from_live_worktrees() {
        let porcelain = "worktree /repo\0HEAD 1\0branch refs/heads/main\0\0\
            worktree /repo/wt/with space\0HEAD 2\0detached\0locked in use\0\0\
            worktree /repo/wt/gone\0HEAD 3\0branch refs/heads/b\0prunable gitdir is missing\0\0";
        assert_eq!(
            parse_checkouts(porcelain),
            Some(Checkouts {
                main: "/repo".into(),
                linked: vec!["/repo/wt/with space".into()],
            })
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
             \t\t{\n\t\t\t\"path\": \".claude/worktrees/a\"\n\t\t},\n\
             \t\t{\n\t\t\t\"path\": \".claude/worktrees/b\"\n\t\t}\n\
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
                sync_folders(text, Path::new("/repo"), &[]).is_err(),
                "accepted {text:?}"
            );
        }
    }
}
