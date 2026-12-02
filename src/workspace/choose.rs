//! Choosing the workspace file.

use std::path::{Component, Path, PathBuf};
use std::sync::Arc;
use std::{fs, io};

use miette::{Diagnostic, Result};
use thiserror::Error;
use tracing::debug;

use crate::system::paths::{Place, is_missing};
use crate::system::vscode::{VsCode, Window, WindowsError};
use crate::ui::output;
use crate::workspace::folders::folder_paths;

#[derive(Debug, PartialEq)]
pub enum Choice {
    /// The workspace file that's open in VS Code.
    Open(PathBuf),
    /// None is open, and this is the only one in the root.
    Only(PathBuf),
    /// None is open, and there are none in the root.
    Create,
    /// The file that `-w` names.
    Named(PathBuf),
}

#[derive(Debug, PartialEq)]
pub struct Selection {
    pub choice: Choice,
    /// Whether the root is open as a plain folder, or in an "Untitled" workspace.
    pub folder_open: bool,
}

/// Each `files` has one file per line.
#[derive(Debug, Error, Diagnostic)]
enum ChooseError {
    #[error("can't tell which workspace file to use")]
    #[diagnostic(
        code(vscode_worktrees::choose::several_open),
        help(
            "choose one in this folder with -w <name>, or keep only one of these open in \
             VS Code:\n{files}\n\
             note: if that's already true, click into VS Code, then run vscode-worktrees from a terminal \
             outside it"
        )
    )]
    SeveralOpen { files: String },
    #[error("can't tell which workspace file to use")]
    #[diagnostic(
        code(vscode_worktrees::choose::several_found),
        help(
            "choose one with -w <name>, open the one you want in VS Code, or keep only one of \
             these here:\n{files}"
        )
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
    #[error("couldn't check VS Code's open windows")]
    #[diagnostic(
        code(vscode_worktrees::choose::windows_unknown),
        help("note: vscode-worktrees continues as if none were open")
    )]
    WindowsUnknown { source: WindowsError },
    #[error("couldn't check {}", .path.display())]
    #[diagnostic(code(vscode_worktrees::choose::window_ignored))]
    Unchecked {
        path: PathBuf,
        source: Arc<io::Error>,
    },
    #[error("couldn't read the file")]
    #[diagnostic(code(vscode_worktrees::choose::window_ignored))]
    WindowUnreadable { source: io::Error },
}

/// Chooses the workspace file for `root`, or stops if it can't tell which one is right.
pub fn choose(root: &Path, vscode: &VsCode) -> Result<Selection> {
    let windows = vscode.windows().unwrap_or_else(|source| {
        output::warn(ChooseError::WindowsUnknown { source }.into());
        Vec::new()
    });
    let root = Place::new(root, root);
    let mut folder_open = false;
    let mut open: Vec<Place> = Vec::new();
    for window in windows {
        let (Window::Folder(path) | Window::Workspace(path)) = &window;
        let place = Place::new(root.path(), path);
        let found = match window {
            Window::Folder(_) => check_folder(&place, &root),
            Window::Workspace(_) => check_workspace(&place, &root, vscode),
        };
        let (matched, reason) = match &found {
            Ok((Match::None, reason)) => ("none", *reason),
            Ok((Match::Folder, reason)) => ("folder", *reason),
            Ok((Match::File, reason)) => ("file", *reason),
            Err(_) => ("unknown", "it couldn't be checked"),
        };
        debug!(path = %place.path().display(), matched, reason, "checked window");
        match found.map(|(found, _)| found) {
            Ok(Match::None) => {}
            Ok(Match::Folder) => folder_open = true,
            Ok(Match::File) => {
                if !open.iter().any(|other| other.same(&place)) {
                    open.push(place);
                }
            }
            Err(e) => output::warn(e.wrap_err(format!(
                "ignored the VS Code window for {}",
                place.path().display()
            ))),
        }
    }

    let choice = match open.as_slice() {
        [] => choose_in_root(root.path())?,
        [file] => Choice::Open(file.path().to_owned()),
        several => {
            let files = several.iter().map(|file| file.path().display().to_string());
            let files = files.collect::<Vec<_>>().join("\n");
            return Err(ChooseError::SeveralOpen { files }.into());
        }
    };
    let (file, reason) = match &choice {
        Choice::Open(file) => (Some(file), "it's open in VS Code"),
        Choice::Only(file) => (
            Some(file),
            "none is open, and it's the only one in the root",
        ),
        Choice::Create => (None, "none is open or in the root, so it needs a new one"),
        Choice::Named(file) => (Some(file), "-w names it"),
    };
    debug!(?file, reason, "chose workspace file");
    Ok(Selection {
        choice,
        folder_open,
    })
}

/// Chooses the file that `-w` names, without reading VS Code's windows. `name` has no extension.
pub fn choose_named(root: &Path, name: &str) -> Result<Selection> {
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
    Ok(Selection {
        choice,
        folder_open: false,
    })
}

/// Chooses the existing file that a `-w` path names, without reading VS Code's windows.
pub fn choose_path(root: &Path, path: &Path) -> Result<Selection> {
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
    Ok(Selection {
        choice,
        folder_open: false,
    })
}

/// How a window matches the root.
enum Match {
    None,
    /// As a plain folder.
    Folder,
    /// With a saved workspace file.
    File,
}

/// Fails if any of `places` couldn't be checked.
fn check_all<'a>(places: impl IntoIterator<Item = &'a Place>) -> Result<()> {
    for place in places {
        if let Some(source) = place.error() {
            let path = place.path().to_owned();
            return Err(ChooseError::Unchecked { path, source }.into());
        }
    }
    Ok(())
}

/// Also returns the reason, for logs.
fn check_folder(folder: &Place, root: &Place) -> Result<(Match, &'static str)> {
    if folder.same(root) {
        return Ok((Match::Folder, "it's the root"));
    }
    check_all([folder, root])?;
    Ok((Match::None, "it's another folder"))
}

/// Also returns the reason, for logs.
fn check_workspace(file: &Place, root: &Place, vscode: &VsCode) -> Result<(Match, &'static str)> {
    if file.is_missing() {
        return Ok((Match::None, "the file is missing"));
    }
    check_all([file])?;
    let untitled = vscode.is_untitled(file.path());
    // A file in the root always matches, so this doesn't need to read it.
    if !untitled && file.parent().is_some_and(|folder| folder.same(root)) {
        return Ok((Match::File, "the file is in the root"));
    }
    Ok(match lists_root(file, root)? {
        true if untitled => (Match::Folder, "it's untitled, and lists the root"),
        true => (Match::File, "the file lists the root"),
        false => (Match::None, "the file doesn't list the root"),
    })
}

/// Whether a workspace file lists the root as a folder.
fn lists_root(file: &Place, root: &Place) -> Result<bool> {
    let text = fs::read_to_string(file.path())
        .map_err(|source| ChooseError::WindowUnreadable { source })?;
    let base = file.path().parent().unwrap_or(file.path());
    let folders: Vec<_> = folder_paths(&text, file.path())?
        .iter()
        .map(|path| Place::new(base, Path::new(path)))
        .collect();
    if folders.iter().any(|folder| folder.same(root)) {
        return Ok(true);
    }
    check_all(folders.iter().chain([root]))?;
    Ok(false)
}

/// Chooses when no workspace file is open.
fn choose_in_root(root: &Path) -> Result<Choice> {
    let mut files = files_in_root(root)?;
    debug!(root = %root.display(), ?files, "found workspace files");
    if files.len() > 1 {
        let names = files.iter().filter_map(|file| file.file_name());
        let names = names.map(|name| name.to_string_lossy());
        let files = names.collect::<Vec<_>>().join("\n");
        return Err(ChooseError::SeveralFound { files }.into());
    }
    Ok(files.pop().map_or(Choice::Create, Choice::Only))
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
    use serde_json::Value;
    use tempfile::TempDir;

    use super::*;
    use crate::system::vscode::fake;
    use crate::ui::logging::capture;
    use crate::ui::output::warnings;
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
            // Rebuilding the path gives it only native slashes, as in a path from VS Code.
            let file: PathBuf = self.tmp.path().join(path).components().collect();
            fs::create_dir_all(file.parent().unwrap()).unwrap();
            fs::write(&file, format!(r#"{{"folders": [{{"path": "{folder}"}}]}}"#)).unwrap();
            file
        }
        fn choose(&self, windows: &[Window]) -> (Result<Selection>, Vec<Value>) {
            let vscode = fake(&self.tmp.path().join("data"), windows);
            let (result, lines) = output::capture(|| choose(&self.root, &vscode));
            (result, warnings(lines))
        }
        /// Like `choose`, but panics if it fails.
        fn pick(&self, windows: &[Window]) -> (Selection, Vec<Value>) {
            let (result, warnings) = self.choose(windows);
            (result.unwrap(), warnings)
        }
        /// Checks the error's code, and that its help has each of `parts`.
        fn assert_cannot_choose(&self, windows: &[Window], code: &str, parts: &[String]) {
            let error = value(&*self.choose(windows).0.unwrap_err());
            assert_eq!(error["message"], "can't tell which workspace file to use");
            assert_eq!(error["code"], code);
            let help = error["help"].as_str().unwrap();
            for part in parts {
                assert!(help.contains(part), "no {part}: {help}");
            }
        }
    }

    fn picked(choice: Choice, folder_open: bool) -> (Selection, Vec<Value>) {
        let selection = Selection {
            choice,
            folder_open,
        };
        (selection, vec![])
    }

    #[test]
    fn creates_or_uses_the_only_file_when_none_is_open() {
        let s = Setup::new();
        let folder = Window::Folder(s.root.clone());
        assert_eq!(s.pick(&[]), picked(Choice::Create, false));
        assert_eq!(
            s.pick(std::slice::from_ref(&folder)),
            picked(Choice::Create, true)
        );
        let file = s.file("root/a.code-workspace", "elsewhere");
        s.file("root/sub/b.code-workspace", ".");
        assert_eq!(s.pick(&[]), picked(Choice::Only(file.clone()), false));
        assert_eq!(s.pick(&[folder]), picked(Choice::Only(file), true));
    }

    fn named(s: &Setup, name: &str) -> Choice {
        let selection = choose_named(&s.root, name).unwrap();
        assert!(!selection.folder_open);
        selection.choice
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
            let selection = choose_path(&s.root, Path::new(path)).unwrap();
            assert_eq!(selection.choice, Choice::Named(s.root.join(path)), "{path}");
            assert!(!selection.folder_open);
        }
        let selection = choose_path(&s.root, &elsewhere).unwrap();
        assert_eq!(selection.choice, Choice::Named(elsewhere));
    }

    #[test]
    fn a_path_is_kept_without_dot_folders_and_with_native_slashes() {
        let s = Setup::new();
        s.file("root/sub/x.code-workspace", "..");
        let selection = choose_path(&s.root, Path::new("./sub/./x.code-workspace")).unwrap();
        let Choice::Named(file) = selection.choice else {
            panic!("{:?}", selection.choice);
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
        assert_eq!(up.choice, Choice::Named(expected.clone()));
        let Choice::Named(file) = up.choice else {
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
    fn several_files_with_none_open_is_an_error() {
        let s = Setup::new();
        s.file("root/b.code-workspace", ".");
        s.file("root/a.code-workspace", ".");
        let files = ["a.code-workspace", "b.code-workspace", "-w <name>"].map(str::to_owned);
        for windows in [vec![], vec![Window::Folder(s.root.clone())]] {
            s.assert_cannot_choose(&windows, "vscode_worktrees::choose::several_found", &files);
        }
    }

    #[test]
    fn an_open_file_wins_in_the_root_or_elsewhere() {
        let s = Setup::new();
        s.file("root/a.code-workspace", ".");
        let here = s.file("root/b.code-workspace", "elsewhere");
        let away = s.file("away/all.code-workspace", "../root");
        let unrelated = s.file("away/other.code-workspace", "../other");
        for open in [here, away] {
            let windows = [
                Window::Workspace(unrelated.clone()),
                Window::Workspace(open.clone()),
            ];
            assert_eq!(s.pick(&windows), picked(Choice::Open(open), false));
        }
    }

    #[test]
    fn several_open_files_is_an_error_but_one_file_twice_is_not() {
        let s = Setup::new();
        let a = s.file("root/a.code-workspace", ".");
        let b = s.file("away/b.code-workspace", "../root");
        let respelled = s.root.join("../root/a.code-workspace");
        let twice = [Window::Workspace(a.clone()), Window::Workspace(respelled)];
        assert_eq!(s.pick(&twice), picked(Choice::Open(a.clone()), false));

        let parts = [
            a.display().to_string(),
            b.display().to_string(),
            "-w <name>".to_owned(),
            "\nnote: if that's already true, click into VS Code, then run vscode-worktrees from a terminal \
             outside it"
                .to_owned(),
        ];
        let both = [Window::Workspace(a), Window::Workspace(b)];
        s.assert_cannot_choose(&both, "vscode_worktrees::choose::several_open", &parts);
    }

    #[test]
    fn an_untitled_workspace_counts_as_a_plain_folder() {
        let s = Setup::new();
        let untitled = s.file("data/Workspaces/1/workspace.json", "../../../root");
        assert_eq!(
            s.pick(&[Window::Workspace(untitled)]),
            picked(Choice::Create, true)
        );
    }

    #[test]
    fn ignores_open_files_that_are_gone_and_warns_about_ones_it_cannot_check() {
        let s = Setup::new();
        let gone = Window::Workspace(s.root.join("gone.code-workspace"));
        assert_eq!(s.pick(&[gone]), picked(Choice::Create, false));

        let broken = s.file("away/broken.code-workspace", "x");
        fs::write(&broken, "{").unwrap();
        let uncheckable = s.file("away/uncheckable.code-workspace", "bad\\u0000path");
        for (file, code) in [
            (broken, "vscode_worktrees::workspace::invalid"),
            (uncheckable, "vscode_worktrees::choose::window_ignored"),
        ] {
            let (result, warnings) = s.choose(&[Window::Workspace(file.clone())]);
            assert_eq!(result.unwrap().choice, Choice::Create);
            assert_eq!(warnings.len(), 1);
            let warning = &warnings[0];
            assert_eq!(warning["code"], code);
            let message = warning["message"].as_str().unwrap();
            assert!(message.contains(&file.display().to_string()), "{message}");
            assert_ne!(
                warning["causes"].as_array().unwrap().as_slice(),
                [] as [&str; 0]
            );
        }
    }

    #[test]
    fn logs_why_each_window_matched() {
        let s = Setup::new();
        let windows = [Window::Folder(s.root.clone())];
        let (_, logs) = capture(|| s.choose(&windows));
        let line = logs.lines().find(|line| line.contains("checked window"));
        assert!(line.unwrap().contains("reason="), "{logs}");
    }

    #[test]
    fn an_open_file_in_the_root_is_used_even_if_it_is_broken() {
        let s = Setup::new();
        let file = s.file("root/a.code-workspace", ".");
        fs::write(&file, "{").unwrap();
        assert_eq!(
            s.pick(&[Window::Workspace(file.clone())]),
            picked(Choice::Open(file), false)
        );
    }

    #[test]
    fn unreadable_vscode_data_warns_and_continues() {
        let s = Setup::new();
        let file = s.file("root/a.code-workspace", ".");
        let vscode = fake(&s.tmp.path().join("data"), &[]);
        fs::write(s.tmp.path().join("data/code.lock"), "?").unwrap();
        let (result, lines) = output::capture(|| choose(&s.root, &vscode));
        let warnings = warnings(lines);
        assert_eq!(
            result.unwrap(),
            Selection {
                choice: Choice::Only(file),
                folder_open: false
            }
        );
        assert_eq!(warnings.len(), 1);
        let warning = &warnings[0];
        assert_eq!(warning["code"], "vscode_worktrees::choose::windows_unknown");
        assert!(warning["help"].as_str().unwrap().starts_with("note: "));
        assert_ne!(
            warning["causes"].as_array().unwrap().as_slice(),
            [] as [&str; 0]
        );
    }
}
