//! Making and checking workspace files, and deleting worktrees.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::thread;
use std::time::{Duration, Instant};

use serde_json::Value;

use crate::common::{TestRepo, git};
use crate::watching::LIMIT;

/// The same as in `src/workspace/create.rs`.
const NEW_FILE: &str =
    "{\n\t\"folders\": [\n\t\t{\n\t\t\t\"path\": \".\"\n\t\t}\n\t],\n\t\"settings\": {}\n}\n";

const EXISTING_FILE: &str = r#"{
	"folders": [
		// my own comment
		{ "path": "../notes", "name": "My notes" },
		{
			"path": "."
		}
	],
	"settings": { "editor.tabSize": 3 }
}
"#;

/// What a workspace file has before any worktrees are added.
#[derive(Clone, Copy)]
pub enum Base {
    /// A file that `vscode-worktrees` created.
    New,
    /// The user's own file, from `write_existing`.
    Existing,
}

/// The whole file, with these managed entries at the end of `folders`.
pub fn text(base: Base, entries: &[String]) -> String {
    let base = match base {
        Base::New => NEW_FILE,
        Base::Existing => EXISTING_FILE,
    };
    let entry = |path: &String| {
        let path = quoted(path);
        format!(
            ",\n\t\t{{\n\t\t\t\"path\": {path},\n\t\t\t\"vscode-worktrees-managed\": true\n\t\t}}"
        )
    };
    let entries: String = entries.iter().map(entry).collect();
    base.replace("\n\t],", &format!("{entries}\n\t],"))
}

/// The path as JSON.
fn quoted(path: &str) -> String {
    Value::from(path).to_string()
}

/// Writes `text(Base::Existing, &[])` to `<name>.code-workspace` in the root, and returns its path.
pub fn write_existing(repo: &TestRepo, name: &str) -> PathBuf {
    let file = repo.root.join(format!("{name}.code-workspace"));
    fs::write(&file, text(Base::Existing, &[])).unwrap();
    file
}

/// The path git gives for this worktree. Call it before deleting the worktree. This matches the
/// folder's name, which must be unique in each test, because the rest of the path can be written
/// in two ways.
pub fn listed_path(repo: &TestRepo, worktree: &Path) -> String {
    let listed = git(&repo.root, &["worktree", "list", "--porcelain"]);
    let paths: Vec<_> = listed
        .lines()
        .filter_map(|line| line.strip_prefix("worktree "))
        .filter(|path| Path::new(path).file_name() == worktree.file_name())
        .collect();
    let [path] = paths[..] else {
        panic!("{} isn't listed once:\n{listed}", worktree.display());
    };
    path.to_owned()
}

/// Checks the whole file. The managed entries can be in any order. Only call this when
/// `vscode-worktrees` can't be writing the file, because reading it can make the write fail on
/// Windows.
pub fn assert_text(file: &Path, base: Base, entries: &[String]) {
    let found = fs::read_to_string(file).unwrap();
    let mut entries = entries.to_vec();
    entries.sort_by_key(|path| found.find(&quoted(path)));
    assert_eq!(found, text(base, &entries));
}

/// Every workspace file in `dir`, by filename, with its bytes. Only call this when
/// `vscode-worktrees` can't be writing one, for the same reason as `assert_text`.
pub fn workspace_files(dir: &Path) -> BTreeMap<String, Vec<u8>> {
    fs::read_dir(dir)
        .unwrap()
        .map(|entry| entry.unwrap())
        .map(|entry| (entry.file_name().into_string().unwrap(), entry.path()))
        .filter(|(name, _)| name.ends_with(".code-workspace"))
        .map(|(name, path)| (name, fs::read(path).unwrap()))
        .collect()
}

#[derive(Clone, Copy, PartialEq)]
pub enum Delete {
    Git,
    ByHand,
}

/// `Git` runs `git worktree remove`. `ByHand` deletes the folder, and keeps trying until `LIMIT`,
/// because this can briefly fail on Windows while another program is using the folder. A missing
/// folder counts as deleted.
pub fn delete_worktree(repo: &TestRepo, worktree: &Path, how: Delete) {
    match how {
        Delete::Git => {
            let remove = ["worktree", "remove", worktree.to_str().unwrap()];
            git(&repo.root, &remove);
        }
        Delete::ByHand => {
            let deadline = Instant::now() + LIMIT;
            while let Err(error) = fs::remove_dir_all(worktree) {
                if matches!(worktree.try_exists(), Ok(false)) {
                    return;
                }
                assert!(Instant::now() < deadline, "{error}");
                thread::sleep(Duration::from_millis(100));
            }
        }
    }
}
