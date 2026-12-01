//! Connects the modules.

use std::path::{Path, PathBuf};

use tracing::debug;

use crate::choose::{Choice, Selection, choose};
use crate::create::create;
use crate::error::{AppResultExt, ContextExt, Result};
use crate::folders::Synced;
use crate::name::{generate, without_extension};
use crate::output::{self, Event, Line, Reason};
use crate::paths::Place;
use crate::repo::check_root;
use crate::sync::{Target, sync};
use crate::vscode::VsCode;
use crate::watch::{TIMING, watch};

/// Checks the root, then chooses or creates its workspace file. `flag` is the `-w` value.
pub fn prepare(
    root: &Path,
    flag: Option<&str>,
    vscode: &VsCode,
    print: &mut dyn FnMut(Line),
) -> Result<Target> {
    check_root(root)?;
    let Selection {
        choice,
        folder_open,
    } = choose(root, vscode, &mut |error| print(Line::Warning(error)))?;

    let mut using = |file: PathBuf, reason| {
        print(Line::Event(Event::Using {
            name: display_name(root, &file),
            file: file.clone(),
            reason,
        }));
        report_ignored_flag(&file, flag, print);
        file
    };
    let (file, needs_opening) = match choice {
        Choice::Open(file) => (using(file, Reason::Open), false),
        Choice::Only(file) => (using(file, Reason::Only), true),
        Choice::Create => {
            let mut warn = |error| print(Line::Warning(error));
            let name = generate(root, flag, &mut warn)?;
            let file = create(root, &name, &mut warn)?;
            print(Line::Event(Event::Created {
                name: display_name(root, &file),
                file: file.clone(),
            }));
            (file, true)
        }
    };
    if needs_opening {
        print(Line::Event(Event::Open {
            file: file.clone(),
            folder_open,
        }));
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

fn file_name(file: &Path) -> String {
    file.file_name()
        .unwrap_or(file.as_os_str())
        .to_string_lossy()
        .into_owned()
}

/// Says that `-w` was ignored, unless the existing file already has that name.
fn report_ignored_flag(file: &Path, flag: Option<&str>, print: &mut dyn FnMut(Line)) {
    let Some(flag) = flag else {
        return;
    };
    let name = file_name(file);
    let (name, flag) = (without_extension(&name), without_extension(flag));
    let same = if cfg!(windows) {
        name.to_lowercase() == flag.to_lowercase()
    } else {
        name == flag
    };
    if !same {
        print(Line::Event(Event::FlagIgnored));
    }
}

/// Prints what a sync changed, but not its warnings.
pub fn report(synced: &Synced, print: &mut dyn FnMut(Line)) {
    let added = synced.added.iter().cloned();
    let marked = synced.marked.iter().cloned();
    let removed = synced.removed.iter().cloned();
    added
        .map(|path| Event::Added { path })
        .chain(marked.map(|path| Event::Marked { path }))
        .chain(removed.map(|path| Event::Removed { path }))
        .for_each(|event| print(Line::Event(event)));
}

fn log_start(root: &Path, mode: &str) {
    let version = env!("CARGO_PKG_VERSION");
    debug!(root = %root.display(), version, mode, "starting");
}

/// Syncs once. `flag` is the `-w` value.
pub async fn run_once(root: PathBuf, flag: Option<String>, vscode: VsCode) -> Result<()> {
    log_start(&root, "once");
    let target = prepare_and_print(root, flag, vscode).await?;
    let file = target.file.clone();
    let synced = smol::unblock(move || sync(&target)).await?;

    let mut print = output::print;
    for warning in &synced.warnings {
        print(Line::Warning(warning.clone()));
    }
    report(&synced, &mut print);
    let changed = synced.changed();
    if !changed {
        let name = file_name(&file);
        print(Line::Event(Event::UpToDate { name, file }));
    }
    print(Line::Event(Event::Done { changed }));
    Ok(())
}

/// Runs `prepare` on the blocking thread pool.
async fn prepare_and_print(root: PathBuf, flag: Option<String>, vscode: VsCode) -> Result<Target> {
    smol::unblock(move || prepare(&root, flag.as_deref(), &vscode, &mut output::print)).await
}

/// Keeps syncing until Ctrl+C. `flag` is the `-w` value.
pub async fn run_watch(root: PathBuf, flag: Option<String>, vscode: VsCode) -> Result<()> {
    log_start(&root, "watch");
    // Set this up first, so that Ctrl+C never interrupts creating the file.
    let (send, stop) = smol::channel::bounded(1);
    ctrlc::set_handler(move || {
        // If this is full, it's already stopping.
        let _ = send.try_send(());
    })
    .context("can't set up Ctrl+C")
    .code("vscode_worktrees::cli::ctrl_c")?;

    let target = prepare_and_print(root, flag, vscode).await?;
    let sync = move || sync(&target);
    watch(sync, stop, TIMING, &mut output::print).await?;
    output::print(Line::Event(Event::Stopped));
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;
    use crate::test_support::TestRepo;
    use crate::vscode::{Window, fake};

    fn prepared(repo: &TestRepo, flag: Option<&str>, windows: &[Window]) -> (Target, Vec<Line>) {
        let mut lines = vec![];
        let vscode = fake(&repo.base.join("data"), windows);
        let target = prepare(&repo.root, flag, &vscode, &mut |line| lines.push(line)).unwrap();
        (target, lines)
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
    fn says_when_the_name_flag_was_ignored() {
        let repo = TestRepo::new();
        let (target, _) = prepared(&repo, Some("mine"), &[]);
        assert_eq!(target.file, repo.root.join("mine.code-workspace"));
        for (flag, expected) in [
            ("mine", false),
            ("mine.code-workspace", false),
            ("other", true),
            ("a/b", true),
        ] {
            let (_, lines) = prepared(&repo, Some(flag), &[]);
            let ignored = lines.contains(&Line::Event(Event::FlagIgnored));
            assert_eq!(ignored, expected, "{flag}");
        }
    }
}
