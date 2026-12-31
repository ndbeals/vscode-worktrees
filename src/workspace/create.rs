//! Creating a workspace file, and the rule that makes git ignore it.

use std::path::{Path, PathBuf};
use std::{fs, io};

use miette::{Diagnostic, Result};
use thiserror::Error;
use tracing::debug;

use crate::system::files;
use crate::system::paths::is_missing;
use crate::system::repo::{exclude_file, is_ignored};
use crate::ui::output;

const NEW_FILE: &str =
    "{\n\t\"folders\": [\n\t\t{\n\t\t\t\"path\": \".\"\n\t\t}\n\t],\n\t\"settings\": {}\n}\n";

#[derive(Debug, Error, Diagnostic)]
enum CreateError {
    #[error("git doesn't ignore {file_name}, because another ignore rule includes it again")]
    #[diagnostic(code(vscode_worktrees::create::not_ignored))]
    NotIgnored { file_name: String },
    #[error("couldn't create {}", .file.display())]
    #[diagnostic(code(vscode_worktrees::create::file))]
    File { file: PathBuf, source: io::Error },
    #[error("couldn't add an ignore rule to {}", .exclude.display())]
    #[diagnostic(code(vscode_worktrees::create::exclude))]
    Exclude { exclude: PathBuf, source: io::Error },
}

/// Creates `<name>.code-workspace` in `root`, ignored through git's `info/exclude`, and returns
/// its path. Never overwrites a file.
pub fn create(root: &Path, name: &str) -> Result<PathBuf> {
    let file_name = format!("{name}.code-workspace");
    // Add the rule first. In the other order, a failure would leave a file that the next run uses
    // without ignoring it.
    let needed = !is_ignored(root, &file_name)?;
    debug!(file_name, needed, "checked ignore rule");
    if needed {
        add_rule(&exclude_file(root)?, &rule_for(&file_name))?;
        if !is_ignored(root, &file_name)? {
            let file_name = file_name.clone();
            output::warn(CreateError::NotIgnored { file_name }.into());
        }
    }
    let file = root.join(file_name);
    match files::create_new(&file, NEW_FILE.as_bytes()) {
        Ok(()) => Ok(file),
        Err(source) => Err(CreateError::File { file, source }.into()),
    }
}

fn add_rule(exclude: &Path, rule: &str) -> Result<()> {
    let added = files::retry_edit(|| try_add_rule(exclude, rule)).flatten();
    added.map_err(|source| {
        let exclude = exclude.to_owned();
        CreateError::Exclude { exclude, source }.into()
    })
}

/// Gives `None`, and writes nothing, if another program changed the file after this read it.
fn try_add_rule(exclude: &Path, rule: &str) -> io::Result<Option<()>> {
    match fs::read(exclude) {
        Ok(existing) => {
            let updated = with_rule(&existing, rule);
            if updated == existing {
                return Ok(Some(()));
            }
            let replaced = files::replace(exclude, &existing, &updated)?;
            Ok(replaced.then_some(()))
        }
        Err(e) if is_missing(&e) => {
            exclude.parent().map_or(Ok(()), fs::create_dir_all)?;
            files::create_new(exclude, &with_rule(b"", rule)).map(Some)
        }
        Err(e) => Err(e),
    }
}

/// The gitignore rule for a file at the top of a checkout.
fn rule_for(file_name: &str) -> String {
    let mut rule = "/".to_owned();
    for c in file_name.chars() {
        if matches!(c, '\\' | '*' | '?' | '[' | ']') {
            rule.push('\\');
        }
        rule.push(c);
    }
    rule
}

/// Adds `rule` as the last line, unless it's already there. This works on bytes, because the rest
/// of the file might not be valid UTF-8.
fn with_rule(existing: &[u8], rule: &str) -> Vec<u8> {
    let mut lines = existing.split(|byte| *byte == b'\n');
    if lines.any(|line| line.strip_suffix(b"\r").unwrap_or(line) == rule.as_bytes()) {
        return existing.to_owned();
    }
    let line_ending: &[u8] = if existing.windows(2).any(|pair| pair == b"\r\n") {
        b"\r\n"
    } else {
        b"\n"
    };
    let mut updated = existing.to_owned();
    if !(existing.is_empty() || existing.ends_with(b"\n")) {
        updated.extend(line_ending);
    }
    updated.extend(rule.as_bytes());
    updated.extend(line_ending);
    updated
}

#[cfg(test)]
mod tests {
    use serde_json::Value;

    use super::*;
    use crate::test_support::{TestRepo, git};
    use crate::ui::output::warnings;
    use crate::ui::report::value;

    fn exclude(repo: &TestRepo) -> PathBuf {
        repo.root.join(".git/info/exclude")
    }

    fn create_a(root: &Path) -> (Result<PathBuf>, Vec<Value>) {
        let (file, lines) = output::capture(|| create(root, "a"));
        (file, warnings(lines))
    }

    #[test]
    fn creates_an_ignored_file_even_without_an_info_folder() {
        let repo = TestRepo::new();
        let _ = fs::remove_dir_all(repo.root.join(".git/info"));
        let file = repo.root.join("a.code-workspace");
        let (created, warnings) = create_a(&repo.root);
        assert_eq!((created.unwrap(), warnings), (file.clone(), vec![]));
        assert_eq!(
            fs::read_to_string(&file).unwrap(),
            "{\n\t\"folders\": [\n\t\t{\n\t\t\t\"path\": \".\"\n\t\t}\n\t],\n\t\"settings\": {}\n}\n"
        );
        assert_eq!(
            fs::read_to_string(exclude(&repo)).unwrap(),
            "/a.code-workspace\n"
        );
        assert!(!repo.root.join(".gitignore").exists());
        assert_eq!(git(&repo.root, &["status", "--porcelain"]), "");
    }

    #[test]
    fn a_linked_worktree_uses_the_shared_exclude_file() {
        let repo = TestRepo::new();
        let wt = repo.add_worktree("wt", "wt");
        let (created, warnings) = create_a(&wt);
        let file = wt.join("a.code-workspace");
        assert_eq!((created.unwrap(), warnings), (file, vec![]));
        assert!(
            fs::read_to_string(exclude(&repo))
                .unwrap()
                .contains("/a.code-workspace\n")
        );
        assert_eq!(git(&wt, &["status", "--porcelain"]), "");
    }

    #[test]
    fn adds_no_rule_if_gitignore_already_ignores_the_file() {
        let repo = TestRepo::new();
        fs::write(repo.root.join(".gitignore"), "*.code-workspace\n").unwrap();
        let before = fs::read(exclude(&repo)).ok();
        create_a(&repo.root).0.unwrap();
        assert_eq!(fs::read(exclude(&repo)).ok(), before);
        assert_eq!(
            fs::read_to_string(repo.root.join(".gitignore")).unwrap(),
            "*.code-workspace\n"
        );
    }

    #[test]
    fn warns_if_another_rule_includes_the_file_again() {
        let repo = TestRepo::new();
        fs::write(repo.root.join(".gitignore"), "!*.code-workspace\n").unwrap();
        for _ in 0..2 {
            let (file, warnings) = create_a(&repo.root);
            assert_eq!(warnings.len(), 1);
            assert_eq!(warnings[0]["code"], "vscode_worktrees::create::not_ignored");
            fs::remove_file(file.unwrap()).unwrap();
        }
        let rules = fs::read_to_string(exclude(&repo)).unwrap();
        assert_eq!(rules.matches("/a.code-workspace").count(), 1);
    }

    #[test]
    fn creates_nothing_if_the_rule_cannot_be_added() {
        let repo = TestRepo::new();
        let _ = fs::remove_file(exclude(&repo));
        fs::create_dir_all(exclude(&repo)).unwrap();
        let error = create_a(&repo.root).0.unwrap_err();
        assert_eq!(value(&*error)["code"], "vscode_worktrees::create::exclude");
        assert!(!repo.root.join("a.code-workspace").exists());
    }

    #[test]
    fn never_overwrites_an_existing_file() {
        let repo = TestRepo::new();
        let file = repo.root.join("a.code-workspace");
        fs::write(&file, "mine").unwrap();
        let error = create_a(&repo.root).0.unwrap_err();
        assert_eq!(value(&*error)["code"], "vscode_worktrees::create::file");
        assert_eq!(fs::read_to_string(&file).unwrap(), "mine");
    }

    #[test]
    fn keeps_existing_rules_and_line_endings() {
        let rule = "/a.code-workspace";
        assert_eq!(with_rule(b"", rule), b"/a.code-workspace\n");
        assert_eq!(
            with_rule(b"# \xff\n*.log", rule),
            b"# \xff\n*.log\n/a.code-workspace\n"
        );
        assert_eq!(
            with_rule(b"# x\r\n*.log", rule),
            b"# x\r\n*.log\r\n/a.code-workspace\r\n"
        );
        assert_eq!(
            with_rule(b"/a.code-workspace\r\n", rule),
            b"/a.code-workspace\r\n"
        );
    }

    #[test]
    fn escapes_special_characters() {
        assert_eq!(
            rule_for("we[ird]*?.code-workspace"),
            r"/we\[ird\]\*\?.code-workspace"
        );
        let repo = TestRepo::new();
        let (file, lines) = output::capture(|| create(&repo.root, "#we[ird]!"));
        file.unwrap();
        assert!(lines.is_empty(), "{lines:?}");
        assert_eq!(
            git(
                &repo.root,
                &["status", "--porcelain", "--", "*.code-workspace"]
            ),
            ""
        );
    }
}
