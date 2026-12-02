//! Choosing the workspace file.

use std::path::{Component, Path, PathBuf};
use std::{fs, io};

use miette::{Diagnostic, Result};
use thiserror::Error;
use tracing::debug;

use crate::system::paths::{Place, is_missing};

#[derive(Debug, PartialEq)]
pub enum Choice {
    /// The only one in the root.
    Only(PathBuf),
    /// There are none in the root.
    Create,
    /// The file that `-w` names.
    Named(PathBuf),
}

/// Each `files` has one file per line.
#[derive(Debug, Error, Diagnostic)]
enum ChooseError {
    #[error("can't tell which workspace file to use")]
    #[diagnostic(
        code(vscode_worktrees::choose::several_found),
        help("choose one with -w <name>, or keep only one of these here:\n{files}")
    )]
    SeveralFound { files: String },
    #[error("the -w file {} doesn't exist", .path.display())]
    #[diagnostic(
        code(vscode_worktrees::choose::no_file),
        help("a new file needs a plain name, without a folder")
    )]
    NoFile { path: PathBuf },
    #[error("couldn't read {}", .path.display())]
    #[diagnostic(code(vscode_worktrees::choose::unreadable))]
    Unreadable { path: PathBuf, source: io::Error },
}

/// Chooses the workspace file for `root`, or stops if it can't tell which one is right.
pub fn choose(root: &Path) -> Result<Choice> {
    let mut files = files_in_root(root)?;
    debug!(root = %root.display(), ?files, "found workspace files");
    if files.len() > 1 {
        let names = files.iter().filter_map(|file| file.file_name());
        let names = names.map(|name| name.to_string_lossy());
        let files = names.collect::<Vec<_>>().join("\n");
        return Err(ChooseError::SeveralFound { files }.into());
    }
    let choice = files.pop().map_or(Choice::Create, Choice::Only);
    debug!(?choice, "chose workspace file");
    Ok(choice)
}

/// Chooses the file that `-w` names. `name` has no extension.
pub fn choose_named(root: &Path, name: &str) -> Result<Choice> {
    let files = files_in_root(root)?;
    let file_name = format!("{name}.code-workspace");
    let path = root.join(&file_name);
    let exact = files.iter().find(|file| {
        file.file_name()
            .is_some_and(|found| found == file_name.as_str())
    });
    let choice = match exact {
        Some(file) => Choice::Named(file.clone()),
        None => match fs::metadata(&path) {
            Err(e) if is_missing(&e) => Choice::Create,
            Err(source) => return Err(ChooseError::Unreadable { path, source }.into()),
            // The disk says it exists under another spelling. If it isn't listed, `create` fails
            // instead of overwriting.
            Ok(_) => {
                let wanted = Place::new(root, &path);
                let same = files
                    .iter()
                    .find(|file| wanted.same(&Place::new(root, file)));
                same.map_or(Choice::Create, |file| Choice::Named(file.clone()))
            }
        },
    };
    debug!(root = %root.display(), name, ?choice, "chose workspace file");
    Ok(choice)
}

/// Chooses the existing file that a `-w` path names.
pub fn choose_path(root: &Path, path: &Path) -> Result<Choice> {
    // Without `.` folders and with native slashes, so messages show it tidily. `..` is kept, so
    // it isn't canonical.
    let file: PathBuf = root
        .join(path)
        .components()
        .filter(|part| *part != Component::CurDir)
        .collect();
    let choice = match fs::metadata(&file) {
        Ok(metadata) if metadata.is_file() => Choice::Named(file),
        Ok(_) => return Err(ChooseError::NoFile { path: file }.into()),
        Err(e) if is_missing(&e) => return Err(ChooseError::NoFile { path: file }.into()),
        Err(source) => return Err(ChooseError::Unreadable { path: file, source }.into()),
    };
    debug!(root = %root.display(), path = %path.display(), ?choice, "chose workspace file");
    Ok(choice)
}

/// The workspace files directly in the root, sorted by name.
fn files_in_root(root: &Path) -> Result<Vec<PathBuf>> {
    let failed = |path: &Path, source| {
        let path = path.to_owned();
        ChooseError::Unreadable { path, source }
    };
    let mut files = Vec::new();
    for entry in fs::read_dir(root).map_err(|e| failed(root, e))? {
        let path = entry.map_err(|e| failed(root, e))?.path();
        // As in VS Code, this is case-sensitive.
        if path.extension().is_none_or(|ext| ext != "code-workspace") {
            continue;
        }
        match fs::metadata(&path) {
            Ok(metadata) if metadata.is_file() => files.push(path),
            Ok(_) => {}
            Err(e) if is_missing(&e) => {}
            Err(e) => return Err(failed(&path, e).into()),
        }
    }
    files.sort();
    Ok(files)
}

#[cfg(test)]
mod tests {
    use tempfile::TempDir;

    use super::*;
    use crate::ui::report::value;

    struct Setup {
        tmp: TempDir,
        root: PathBuf,
    }

    impl Setup {
        fn new() -> Setup {
            let tmp = tempfile::tempdir().unwrap();
            let root = tmp.path().join("root");
            fs::create_dir(&root).unwrap();
            Setup { tmp, root }
        }
        /// Writes a workspace file, relative to the temporary folder, that lists `folder`.
        fn file(&self, path: &str, folder: &str) -> PathBuf {
            // Rebuilding the path gives it only native slashes, as in a path from another program.
            let file: PathBuf = self.tmp.path().join(path).components().collect();
            fs::create_dir_all(file.parent().unwrap()).unwrap();
            fs::write(&file, format!(r#"{{"folders": [{{"path": "{folder}"}}]}}"#)).unwrap();
            file
        }
    }

    #[test]
    fn creates_or_uses_the_only_file() {
        let s = Setup::new();
        assert_eq!(choose(&s.root).unwrap(), Choice::Create);
        let file = s.file("root/a.code-workspace", "elsewhere");
        s.file("root/sub/b.code-workspace", ".");
        assert_eq!(choose(&s.root).unwrap(), Choice::Only(file));
    }

    fn named(s: &Setup, name: &str) -> Choice {
        choose_named(&s.root, name).unwrap()
    }

    #[test]
    fn a_name_uses_its_own_file_or_creates_one() {
        let s = Setup::new();
        assert_eq!(named(&s, "a"), Choice::Create);
        let a = s.file("root/a.code-workspace", ".");
        assert_eq!(named(&s, "b"), Choice::Create);
        let dotted = s.file("root/my.repo.code-workspace", ".");
        assert_eq!(named(&s, "a"), Choice::Named(a));
        assert_eq!(named(&s, "my.repo"), Choice::Named(dotted));
        assert_eq!(named(&s, "my"), Choice::Create);
    }

    #[test]
    fn a_name_follows_the_disks_case_rules() {
        let s = Setup::new();
        let lower = s.file("root/mine.code-workspace", ".");
        if s.root.join("MINE.code-workspace").exists() {
            assert_eq!(named(&s, "MINE"), Choice::Named(lower));
        } else {
            assert_eq!(named(&s, "MINE"), Choice::Create);
            let upper = s.file("root/MINE.code-workspace", ".");
            assert_eq!(named(&s, "MINE"), Choice::Named(upper));
            assert_eq!(named(&s, "mine"), Choice::Named(lower));
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_name_uses_a_link_not_its_target() {
        let s = Setup::new();
        let target = s.file("root/a.code-workspace", ".");
        let link = s.root.join("b.code-workspace");
        std::os::unix::fs::symlink(target, &link).unwrap();
        assert_eq!(named(&s, "b"), Choice::Named(link));
    }

    #[test]
    fn a_path_uses_that_existing_file() {
        let s = Setup::new();
        s.file("root/sub/x.code-workspace", "..");
        s.file("root/other dir/f.code-workspace", "..");
        let elsewhere = s.file("elsewhere/y.code-workspace", "../root");
        for path in [
            "sub/x.code-workspace",
            "other dir/f.code-workspace",
            "../elsewhere/y.code-workspace",
        ] {
            let choice = choose_path(&s.root, Path::new(path)).unwrap();
            assert_eq!(choice, Choice::Named(s.root.join(path)), "{path}");
        }
        assert_eq!(
            choose_path(&s.root, &elsewhere).unwrap(),
            Choice::Named(elsewhere)
        );
    }

    #[test]
    fn a_path_is_kept_without_dot_folders_and_with_native_slashes() {
        let s = Setup::new();
        s.file("root/sub/x.code-workspace", "..");
        let choice = choose_path(&s.root, Path::new("./sub/./x.code-workspace")).unwrap();
        let Choice::Named(file) = choice else {
            panic!("{choice:?}");
        };
        // `PathBuf`'s `==` ignores these differences, so compare the text.
        let expected = s.root.join("sub").join("x.code-workspace");
        assert_eq!(file.as_os_str(), expected.as_os_str());
        let up = choose_path(&s.root, Path::new("sub/../sub/x.code-workspace")).unwrap();
        let expected = s
            .root
            .join("sub")
            .join("..")
            .join("sub")
            .join("x.code-workspace");
        assert_eq!(up, Choice::Named(expected.clone()));
        let Choice::Named(file) = up else {
            unreachable!()
        };
        assert_eq!(
            file.as_os_str(),
            expected.as_os_str(),
            "`..` is kept, not resolved"
        );
    }

    #[test]
    fn a_missing_path_or_a_folder_is_an_error() {
        let s = Setup::new();
        fs::create_dir_all(s.root.join("sub/d.code-workspace")).unwrap();
        for path in ["sub/none.code-workspace", "sub/d.code-workspace"] {
            let error = value(&*choose_path(&s.root, Path::new(path)).unwrap_err());
            assert_eq!(error["code"], "vscode_worktrees::choose::no_file", "{path}");
            let name = Path::new(path).file_name().unwrap().to_str().unwrap();
            assert!(error["message"].as_str().unwrap().contains(name), "{path}");
            assert!(
                error["help"].as_str().unwrap().contains("plain name"),
                "{path}"
            );
        }
        assert!(!s.root.join("sub/none.code-workspace").exists());
    }

    #[test]
    fn several_files_is_an_error() {
        let s = Setup::new();
        s.file("root/b.code-workspace", ".");
        s.file("root/a.code-workspace", ".");
        let error = value(&*choose(&s.root).unwrap_err());
        assert_eq!(error["message"], "can't tell which workspace file to use");
        assert_eq!(error["code"], "vscode_worktrees::choose::several_found");
        let help = error["help"].as_str().unwrap();
        for part in ["a.code-workspace", "b.code-workspace", "-w <name>"] {
            assert!(help.contains(part), "no {part}: {help}");
        }
    }
}
