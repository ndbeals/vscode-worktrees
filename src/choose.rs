//! Choosing the workspace file.

use std::fs;
use std::path::{Path, PathBuf};

use crate::folders::folder_paths;
use crate::output::Stop;
use crate::paths::{Place, is_missing};
use crate::vscode::{VsCode, Window};

#[derive(Debug, PartialEq)]
pub enum Choice {
    /// The workspace file that's open in VS Code.
    Open(PathBuf),
    /// None is open, and this is the only one in the root.
    Only(PathBuf),
    /// None is open, and there are none in the root.
    Create,
}

#[derive(Debug, PartialEq)]
pub struct Selection {
    pub choice: Choice,
    /// Whether the root is open as a plain folder, or in an "Untitled" workspace.
    pub folder_open: bool,
}

/// Chooses the workspace file for `root`, or stops if it can't tell which one is right.
pub fn choose(
    root: &Path,
    vscode: &VsCode,
    warn: &mut dyn FnMut(String),
) -> Result<Selection, Stop> {
    let windows = vscode.windows().unwrap_or_else(|e| {
        warn(format!("couldn't check VS Code's open windows: {e}"));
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
        match found {
            Ok(Match::None) => {}
            Ok(Match::Folder) => folder_open = true,
            Ok(Match::File) => {
                if !open.iter().any(|other| other.same(&place)) {
                    open.push(place);
                }
            }
            Err(e) => warn(format!(
                "ignored the VS Code window for {}: {e}",
                place.path().display()
            )),
        }
    }

    let choice = match open.as_slice() {
        [] => choose_in_root(root.path())?,
        [file] => Choice::Open(file.path().to_owned()),
        several => {
            let files = several.iter().map(|file| file.path().display().to_string());
            return Err(Stop::Error(format!(
                "can't tell which workspace file to use\n  \
                 open:  {}\n  \
                 fix:   keep only one of these open in VS Code\n  \
                 note:  if that's already true, click into VS Code, then run vscode-worktrees from a terminal \
                 outside it",
                files.collect::<Vec<_>>().join(", ")
            )));
        }
    };
    Ok(Selection {
        choice,
        folder_open,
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

fn check_folder(folder: &Place, root: &Place) -> Result<Match, String> {
    if folder.same(root) {
        return Ok(Match::Folder);
    }
    match folder.error().or(root.error()) {
        Some(error) => Err(error.to_owned()),
        None => Ok(Match::None),
    }
}

fn check_workspace(file: &Place, root: &Place, vscode: &VsCode) -> Result<Match, String> {
    if file.is_missing() {
        return Ok(Match::None);
    }
    if let Some(error) = file.error() {
        return Err(error.to_owned());
    }
    let untitled = vscode.is_untitled(file.path());
    // A file in the root always matches, so this doesn't need to read it.
    if !untitled && file.parent().is_some_and(|folder| folder.same(root)) {
        return Ok(Match::File);
    }
    Ok(match lists_root(file, root)? {
        true if untitled => Match::Folder,
        true => Match::File,
        false => Match::None,
    })
}

/// Whether a workspace file lists the root as a folder.
fn lists_root(file: &Place, root: &Place) -> Result<bool, String> {
    let text = fs::read_to_string(file.path()).map_err(|e| e.to_string())?;
    let base = file.path().parent().unwrap_or(file.path());
    let folders: Vec<_> = folder_paths(&text)?
        .iter()
        .map(|path| Place::new(base, Path::new(path)))
        .collect();
    if folders.iter().any(|folder| folder.same(root)) {
        return Ok(true);
    }
    match folders.iter().chain([root]).find_map(Place::error) {
        Some(error) => Err(error.to_owned()),
        None => Ok(false),
    }
}

/// Chooses when no workspace file is open.
fn choose_in_root(root: &Path) -> Result<Choice, Stop> {
    let mut files = files_in_root(root)?;
    if files.len() > 1 {
        let names = files.iter().filter_map(|file| file.file_name());
        let names: Vec<_> = names.map(|name| name.to_string_lossy()).collect();
        return Err(Stop::Error(format!(
            "can't tell which workspace file to use\n  \
             found: {}\n  \
             fix:   open the one you want in VS Code, or keep only one here",
            names.join(", ")
        )));
    }
    Ok(files.pop().map_or(Choice::Create, Choice::Only))
}

/// The workspace files directly in the root, sorted by name.
fn files_in_root(root: &Path) -> Result<Vec<PathBuf>, String> {
    let in_path = |path: &Path, e| format!("{}: {e}", path.display());
    let mut files = Vec::new();
    for entry in fs::read_dir(root).map_err(|e| in_path(root, e))? {
        let path = entry.map_err(|e| in_path(root, e))?.path();
        // As in VS Code, this is case-sensitive.
        if path.extension().is_none_or(|ext| ext != "code-workspace") {
            continue;
        }
        match fs::metadata(&path) {
            Ok(metadata) if metadata.is_file() => files.push(path),
            Ok(_) => {}
            Err(e) if is_missing(&e) => {}
            Err(e) => return Err(in_path(&path, e)),
        }
    }
    files.sort();
    Ok(files)
}

#[cfg(test)]
mod tests {
    use tempfile::TempDir;

    use super::*;
    use crate::vscode::fake;

    struct Setup {
        tmp: TempDir,
        root: PathBuf,
    }

    impl Setup {
        fn new() -> Setup {
            let tmp = tempfile::tempdir().unwrap();
            let root = tmp.path().join("root");
            fs::create_dir(&root).unwrap();
            Setup { root, tmp }
        }
        /// Writes a workspace file, relative to the temporary folder, that lists `folder`.
        fn file(&self, path: &str, folder: &str) -> PathBuf {
            // Rebuilding the path gives it only native slashes, as in a path from VS Code.
            let file: PathBuf = self.tmp.path().join(path).components().collect();
            fs::create_dir_all(file.parent().unwrap()).unwrap();
            fs::write(&file, format!(r#"{{"folders": [{{"path": "{folder}"}}]}}"#)).unwrap();
            file
        }
        fn choose(&self, windows: &[Window]) -> (Result<Selection, Stop>, Vec<String>) {
            let mut warnings = vec![];
            let vscode = fake(&self.tmp.path().join("data"), windows);
            let result = choose(&self.root, &vscode, &mut |text| warnings.push(text));
            (result, warnings)
        }
    }

    fn picked(choice: Choice, folder_open: bool) -> (Result<Selection, Stop>, Vec<String>) {
        (
            Ok(Selection {
                choice,
                folder_open,
            }),
            vec![],
        )
    }

    #[test]
    fn creates_or_uses_the_only_file_when_none_is_open() {
        let s = Setup::new();
        let folder = Window::Folder(s.root.clone());
        assert_eq!(s.choose(&[]), picked(Choice::Create, false));
        assert_eq!(
            s.choose(std::slice::from_ref(&folder)),
            picked(Choice::Create, true)
        );
        let file = s.file("root/a.code-workspace", "elsewhere");
        s.file("root/sub/b.code-workspace", ".");
        assert_eq!(s.choose(&[]), picked(Choice::Only(file.clone()), false));
        assert_eq!(s.choose(&[folder]), picked(Choice::Only(file), true));
    }

    #[test]
    fn several_files_with_none_open_is_an_error() {
        let s = Setup::new();
        s.file("root/b.code-workspace", ".");
        s.file("root/a.code-workspace", ".");
        let expected = "can't tell which workspace file to use\n  \
            found: a.code-workspace, b.code-workspace\n  \
            fix:   open the one you want in VS Code, or keep only one here";
        for windows in [vec![], vec![Window::Folder(s.root.clone())]] {
            assert_eq!(s.choose(&windows).0, Err(Stop::Error(expected.into())));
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
            assert_eq!(s.choose(&windows), picked(Choice::Open(open), false));
        }
    }

    #[test]
    fn several_open_files_is_an_error_but_one_file_twice_is_not() {
        let s = Setup::new();
        let a = s.file("root/a.code-workspace", ".");
        let b = s.file("away/b.code-workspace", "../root");
        let respelled = s.root.join("../root/a.code-workspace");
        let twice = [Window::Workspace(a.clone()), Window::Workspace(respelled)];
        assert_eq!(s.choose(&twice), picked(Choice::Open(a.clone()), false));

        let expected = format!(
            "can't tell which workspace file to use\n  open:  {}, {}\n  \
            fix:   keep only one of these open in VS Code\n  \
            note:  if that's already true, click into VS Code, then run vscode-worktrees from a terminal outside it",
            a.display(),
            b.display()
        );
        let both = [Window::Workspace(a), Window::Workspace(b)];
        assert_eq!(s.choose(&both).0, Err(Stop::Error(expected)));
    }

    #[test]
    fn an_untitled_workspace_counts_as_a_plain_folder() {
        let s = Setup::new();
        let untitled = s.file("data/Workspaces/1/workspace.json", "../../../root");
        assert_eq!(
            s.choose(&[Window::Workspace(untitled)]),
            picked(Choice::Create, true)
        );
    }

    #[test]
    fn ignores_open_files_that_are_gone_and_warns_about_ones_it_cannot_check() {
        let s = Setup::new();
        let gone = Window::Workspace(s.root.join("gone.code-workspace"));
        assert_eq!(s.choose(&[gone]), picked(Choice::Create, false));

        let broken = s.file("away/broken.code-workspace", "x");
        fs::write(&broken, "{").unwrap();
        let uncheckable = s.file("away/uncheckable.code-workspace", "bad\\u0000path");
        for file in [broken, uncheckable] {
            let (result, warnings) = s.choose(&[Window::Workspace(file.clone())]);
            assert_eq!(result.unwrap().choice, Choice::Create);
            assert_eq!(warnings.len(), 1);
            assert!(
                warnings[0].contains(&file.display().to_string()),
                "{warnings:?}"
            );
        }
    }

    #[test]
    fn an_open_file_in_the_root_is_used_even_if_it_is_broken() {
        let s = Setup::new();
        let file = s.file("root/a.code-workspace", ".");
        fs::write(&file, "{").unwrap();
        assert_eq!(
            s.choose(&[Window::Workspace(file.clone())]),
            picked(Choice::Open(file), false)
        );
    }

    #[test]
    fn unreadable_vscode_data_warns_and_continues() {
        let s = Setup::new();
        let file = s.file("root/a.code-workspace", ".");
        let vscode = fake(&s.tmp.path().join("data"), &[]);
        fs::write(s.tmp.path().join("data/code.lock"), "?").unwrap();
        let mut warnings = vec![];
        let result = choose(&s.root, &vscode, &mut |text| warnings.push(text));
        assert_eq!(
            result,
            Ok(Selection {
                choice: Choice::Only(file),
                folder_open: false
            })
        );
        assert_eq!(warnings.len(), 1);
    }
}
