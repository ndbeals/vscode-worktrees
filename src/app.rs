//! The commands' context, and the steps they share.

use std::path::{Path, PathBuf};
use std::{env, io};

use miette::{Diagnostic, Result};
use thiserror::Error;
use tracing::debug;

use crate::system::paths::Place;
use crate::system::repo::check_root;
use crate::system::vscode::VsCode;
use crate::ui::event::{Event, Reason};
use crate::ui::output;
use crate::workspace::choose::{Choice, Selection, choose, choose_named, choose_path};
use crate::workspace::create::create;
use crate::workspace::folders::Synced;
use crate::workspace::name::{Flag, generate, parse_flag};
use crate::workspace::sync::Target;

#[derive(Debug, Error, Diagnostic)]
enum RunError {
    #[error("can't read the current folder")]
    #[diagnostic(code(vscode_worktrees::cli::folder))]
    Folder { source: io::Error },
}

/// What every command is given.
pub struct Context {
    /// The `-w` value.
    pub workspace: Option<String>,
    pub vscode: VsCode,
}

/// Checks the root, then chooses or creates its workspace file. `flag` is the `-w` value.
pub fn prepare(root: &Path, flag: Option<&str>, vscode: &VsCode) -> Result<Target> {
    check_root(root)?;
    // With `-w`, VS Code's windows aren't read.
    let Selection {
        choice,
        folder_open,
    } = match flag.map(parse_flag).transpose()? {
        Some(Flag::Name(name)) => choose_named(root, name)?,
        Some(Flag::Path(path)) => choose_path(root, &path)?,
        None => choose(root, vscode)?,
    };

    let using = |file: PathBuf, reason| {
        let name = display_name(root, &file);
        output::event(&Event::Using {
            name: name.clone(),
            file: file.clone(),
            reason,
        });
        file
    };
    let (file, needs_opening) = match choice {
        Choice::Open(file) => (using(file, Reason::Open), false),
        Choice::Only(file) => (using(file, Reason::Only), true),
        Choice::Named(file) => (using(file, Reason::Named), true),
        Choice::Create => {
            let name = generate(root, flag)?;
            let file = create(root, &name)?;
            output::event(&Event::Created {
                name: display_name(root, &file),
                file: file.clone(),
                named: flag.is_some(),
            });
            (file, true)
        }
    };
    if needs_opening {
        output::event(&Event::Open {
            file: file.clone(),
            folder_open,
        });
    }
    Ok(Target {
        root: root.to_owned(),
        file,
    })
}

/// Just the filename for a file in the root, or the full path for one stored elsewhere.
fn display_name(root: &Path, file: &Path) -> String {
    let in_root = Place::new(root, file)
        .parent()
        .is_some_and(|folder| folder.same(&Place::new(root, root)));
    if in_root {
        file_name(file)
    } else {
        file.display().to_string()
    }
}

pub fn file_name(file: &Path) -> String {
    file.file_name()
        .unwrap_or(file.as_os_str())
        .to_string_lossy()
        .into_owned()
}

/// Reports a sync's warnings, then what it changed.
pub fn report_sync(synced: Synced) {
    synced.warnings.into_iter().for_each(output::warn);
    let added = synced.added.into_iter();
    let marked = synced.marked.into_iter();
    let removed = synced.removed.into_iter();
    added
        .map(|entry| Event::Added { entry })
        .chain(marked.map(|entry| Event::Marked { entry }))
        .chain(removed.map(|(entry, reason)| Event::Removed { entry, reason }))
        .for_each(|event| output::event(&event));
}

/// Finds the current folder, then prepares it. `mode` is only for logs.
pub fn start(context: Context, mode: &'static str) -> Result<Target> {
    let root = env::current_dir().map_err(|source| RunError::Folder { source })?;
    let version = env!("CARGO_PKG_VERSION");
    debug!(root = %root.display(), version, mode, "starting");
    prepare(&root, context.workspace.as_deref(), &context.vscode)
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;
    use crate::system::vscode::{Window, fake};
    use crate::test_support::TestRepo;
    use crate::ui::output::Line;

    fn prepared(repo: &TestRepo, flag: Option<&str>, windows: &[Window]) -> (Target, Vec<Line>) {
        let vscode = fake(&repo.base.join("data"), windows);
        output::capture(|| prepare(&repo.root, flag, &vscode).unwrap())
    }

    fn using(name: String, file: &Path, reason: Reason) -> Line {
        let file = file.to_owned();
        Line::Event(Event::Using { name, file, reason })
    }

    #[test]
    fn says_which_file_it_chose_and_what_to_open() {
        let repo = TestRepo::new();
        let file = repo.root.join("main.code-workspace");
        let name = || "main.code-workspace".to_owned();
        let open = |folder_open| {
            let file = file.clone();
            Line::Event(Event::Open { file, folder_open })
        };

        let (target, lines) = prepared(&repo, None, &[]);
        assert_eq!(target.file, file);
        let created = Event::Created {
            name: name(),
            file: file.clone(),
            named: false,
        };
        assert_eq!(lines, [Line::Event(created), open(false)]);

        let (_, lines) = prepared(&repo, None, &[Window::Folder(repo.root.clone())]);
        assert_eq!(lines, [using(name(), &file, Reason::Only), open(true)]);

        let (_, lines) = prepared(&repo, None, &[Window::Workspace(file.clone())]);
        assert_eq!(lines, [using(name(), &file, Reason::Open)]);
    }

    #[test]
    fn shows_the_full_path_of_an_open_file_stored_elsewhere() {
        let repo = TestRepo::new();
        let file = repo.base.join("all.code-workspace");
        fs::write(&file, r#"{"folders": [{"path": "main"}]}"#).unwrap();
        let (_, lines) = prepared(&repo, None, &[Window::Workspace(file.clone())]);
        let name = file.display().to_string();
        assert_eq!(lines, [using(name, &file, Reason::Open)]);
    }

    #[test]
    fn the_name_flag_decides_whatever_is_open() {
        let repo = TestRepo::new();
        let a = repo.root.join("a.code-workspace");
        let b = repo.root.join("b.code-workspace");
        for file in [&a, &b] {
            fs::write(file, "{}").unwrap();
        }
        let windows = [Window::Workspace(a.clone()), Window::Workspace(b.clone())];
        let open = |file: &Path| {
            let file = file.to_owned();
            Line::Event(Event::Open {
                file,
                folder_open: false,
            })
        };

        let (target, lines) = prepared(&repo, Some("mine"), &windows);
        let mine = repo.root.join("mine.code-workspace");
        assert_eq!(target.file, mine);
        let created = Event::Created {
            name: "mine.code-workspace".to_owned(),
            file: mine.clone(),
            named: true,
        };
        assert_eq!(lines, [Line::Event(created), open(&mine)]);

        for (flag, file) in [("mine.code-workspace", &mine), ("a", &a)] {
            let (target, lines) = prepared(&repo, Some(flag), &windows);
            assert_eq!(target.file, *file, "{flag}");
            let name = file_name(file);
            let expected = [using(name, file, Reason::Named), open(file)];
            assert_eq!(lines, expected, "{flag}");
        }

        let before = [&a, &b].map(|file| fs::read(file).unwrap());
        let vscode = fake(&repo.base.join("data"), &windows);
        let error = output::capture(|| prepare(&repo.root, Some("a/"), &vscode)).0;
        let error = crate::ui::report::value(&*error.unwrap_err());
        assert_eq!(error["code"], "vscode_worktrees::name::invalid");
        assert_eq!(before, [&a, &b].map(|file| fs::read(file).unwrap()));
    }

    #[test]
    fn a_folder_with_the_flags_name_is_left_alone() {
        let repo = TestRepo::new();
        let folder = repo.root.join("x.code-workspace");
        fs::create_dir(&folder).unwrap();
        fs::write(folder.join("inner"), "x").unwrap();
        let vscode = fake(&repo.base.join("data"), &[]);
        let error = output::capture(|| prepare(&repo.root, Some("x"), &vscode)).0;
        let error = crate::ui::report::value(&*error.unwrap_err());
        assert_eq!(error["code"], "vscode_worktrees::create::file");
        assert!(folder.join("inner").is_file());
    }
}
