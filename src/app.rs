//! Connects the modules.

use std::path::{Path, PathBuf};

use crate::choose::{Choice, Selection, choose};
use crate::create::create;
use crate::folders::Synced;
use crate::name::{generate, without_extension};
use crate::output::{self, Line, Stop};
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
) -> Result<Target, Stop> {
    check_root(root)?;
    let Selection {
        choice,
        folder_open,
    } = choose(root, vscode, &mut |text| print(Line::Warning(text)))?;

    let (file, needs_opening) = match choice {
        Choice::Open(file) => {
            let name = display_name(root, &file);
            print(Line::Info(format!("using   {name} (open in VS Code)")));
            report_ignored_flag(&file, flag, print);
            (file, false)
        }
        Choice::Only(file) => {
            let name = display_name(root, &file);
            print(Line::Info(format!(
                "using   {name} (the only workspace file here)"
            )));
            report_ignored_flag(&file, flag, print);
            (file, true)
        }
        Choice::Create => {
            let mut warn = |text| print(Line::Warning(text));
            let name = generate(root, flag, &mut warn)?;
            let file = create(root, &name, &mut warn)?;
            let name = display_name(root, &file);
            print(Line::Info(format!(
                "created {name} (none found here or open in VS Code)"
            )));
            (file, true)
        }
    };
    if needs_opening {
        let without = if folder_open {
            " (this folder is open without it)"
        } else {
            ""
        };
        print(Line::Info(format!(
            "open    {} in VS Code to see your worktrees{without}",
            file.display()
        )));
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
        let text = "ignored -w, because it only names new files";
        print(Line::Info(text.to_owned()));
    }
}

/// Prints what a sync changed, but not its warnings.
pub fn report(synced: &Synced, print: &mut dyn FnMut(Line)) {
    for (label, paths) in [
        ("added  ", &synced.added),
        ("marked ", &synced.marked),
        ("removed", &synced.removed),
    ] {
        for path in paths {
            print(Line::Info(format!("{label} {path}")));
        }
    }
}

/// Syncs once. `flag` is the `-w` value.
pub async fn run_once(root: PathBuf, flag: Option<String>, vscode: VsCode) -> Result<(), Stop> {
    let target = prepare_and_print(root, flag, vscode).await?;
    let name = file_name(&target.file);
    let synced = smol::unblock(move || sync(&target))
        .await
        .map_err(|e| Stop::Error(e.to_string()))?;

    let mut print = |line| output::print(&line);
    for warning in &synced.warnings {
        print(Line::Warning(warning.clone()));
    }
    report(&synced, &mut print);
    if !synced.changed() {
        print(Line::Info(format!("{name} is already up to date")));
    }
    Ok(())
}

/// Runs `prepare` on the blocking thread pool.
async fn prepare_and_print(
    root: PathBuf,
    flag: Option<String>,
    vscode: VsCode,
) -> Result<Target, Stop> {
    smol::unblock(move || {
        prepare(&root, flag.as_deref(), &vscode, &mut |line| {
            output::print(&line);
        })
    })
    .await
}

/// Keeps syncing until Ctrl+C. `flag` is the `-w` value.
pub async fn run_watch(root: PathBuf, flag: Option<String>, vscode: VsCode) -> Result<(), Stop> {
    // Set this up first, so that Ctrl+C never interrupts creating the file.
    let (send, stop) = smol::channel::bounded(1);
    ctrlc::set_handler(move || {
        // If this is full, it's already stopping.
        let _ = send.try_send(());
    })
    .map_err(|e| format!("can't set up Ctrl+C: {e}"))?;

    let target = prepare_and_print(root, flag, vscode).await?;
    let sync = move || sync(&target);
    watch(sync, stop, TIMING, &mut |line| output::print(&line))
        .await
        .map_err(|e| Stop::Error(e.to_string()))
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

    fn info(text: String) -> Line {
        Line::Info(text)
    }

    #[test]
    fn says_which_file_it_chose_and_what_to_open() {
        let repo = TestRepo::new();
        let file = repo.root.join("main.code-workspace");
        let open = format!(
            "open    {} in VS Code to see your worktrees",
            file.display()
        );

        let (target, lines) = prepared(&repo, None, &[]);
        assert_eq!(target.file, file);
        let created = "created main.code-workspace (none found here or open in VS Code)";
        assert_eq!(lines, [info(created.into()), info(open.clone())]);

        let using = "using   main.code-workspace (the only workspace file here)";
        let (_, lines) = prepared(&repo, None, &[Window::Folder(repo.root.clone())]);
        let without = format!("{open} (this folder is open without it)");
        assert_eq!(lines, [info(using.into()), info(without)]);

        let (_, lines) = prepared(&repo, None, &[Window::Workspace(file)]);
        assert_eq!(
            lines,
            [info("using   main.code-workspace (open in VS Code)".into())]
        );
    }

    #[test]
    fn shows_the_full_path_of_an_open_file_stored_elsewhere() {
        let repo = TestRepo::new();
        let file = repo.base.join("all.code-workspace");
        fs::write(&file, r#"{"folders": [{"path": "main"}]}"#).unwrap();
        let (_, lines) = prepared(&repo, None, &[Window::Workspace(file.clone())]);
        assert_eq!(
            lines,
            [info(format!(
                "using   {} (open in VS Code)",
                file.display()
            ))]
        );
    }

    #[test]
    fn says_when_the_name_flag_was_ignored() {
        let repo = TestRepo::new();
        let (target, _) = prepared(&repo, Some("mine"), &[]);
        assert_eq!(target.file, repo.root.join("mine.code-workspace"));
        let ignored = "ignored -w, because it only names new files".to_owned();
        for (flag, expected) in [
            ("mine", false),
            ("mine.code-workspace", false),
            ("other", true),
            ("a/b", true),
        ] {
            let (_, lines) = prepared(&repo, Some(flag), &[]);
            assert_eq!(lines.contains(&info(ignored.clone())), expected, "{flag}");
        }
    }
}
