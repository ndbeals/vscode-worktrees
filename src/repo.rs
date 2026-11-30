//! Everything that uses `gix`.

use std::fs;
use std::path::{Path, PathBuf};

use crate::output::Stop;
use crate::paths::{Place, is_missing};

#[derive(Clone, Debug, PartialEq)]
pub enum State {
    Live,
    Gone,
    /// It couldn't be checked, and this is why.
    Unknown(String),
}

/// A linked worktree that git lists.
#[derive(Clone, Debug)]
pub struct Worktree {
    pub place: Place,
    pub state: State,
}

/// What git says about a repo's checkouts.
#[derive(Debug)]
pub struct Snapshot {
    /// The main checkout; `None` for a bare repo.
    pub main: Option<Place>,
    /// Only the linked worktrees.
    pub worktrees: Vec<Worktree>,
}

/// Checks that `root` is the top of a checkout.
pub fn check_root(root: &Path) -> Result<(), Stop> {
    let repo = gix::discover(root).map_err(|e| in_path(root, e))?;
    let Some(workdir) = repo.workdir() else {
        return Err(Stop::Error(in_path(
            root,
            "this is a bare repo, which has no checkout to open",
        )));
    };
    let top = Place::new(repo.current_dir(), workdir);
    let here = Place::new(repo.current_dir(), root);
    if here.same(&top) {
        return Ok(());
    }
    for place in [&here, &top] {
        if let Some(error) = place.error() {
            return Err(Stop::Error(in_path(place.path(), error)));
        }
    }
    Err(Stop::Warning(format!(
        "run vscode-worktrees from the top of the repo: {}",
        top.path().display()
    )))
}

/// Reads the checkouts of the repo that `root` is the top of. Fails if any of its git data can't
/// be read.
pub fn snapshot(root: &Path) -> Result<Snapshot, String> {
    // Unlike `discover`, this never searches parent folders.
    let repo = gix::open(root).map_err(|e| in_path(root, e))?;
    let main = repo.main_repo().map_err(|e| in_path(root, e))?;
    Ok(Snapshot {
        main: main
            .workdir()
            .map(|workdir| Place::new(main.current_dir(), workdir)),
        worktrees: list_worktrees(&repo)?,
    })
}

/// Whether `folder` is the top of a linked worktree that's live in its own repo, whichever repo
/// that is.
pub fn checkout_state(folder: &Place) -> State {
    if folder.is_missing() {
        return State::Gone;
    }
    if let Some(error) = folder.error() {
        return State::Unknown(error.to_owned());
    }

    // `gix::open` gives the same error for a leftover folder and an invalid `.git` file, so find
    // the leftovers first.
    let dot_git = folder.path().join(".git");
    match fs::symlink_metadata(&dot_git) {
        Ok(metadata) if metadata.is_dir() => return State::Gone,
        Ok(_) => {}
        Err(e) if is_missing(&e) => return State::Gone,
        Err(e) => return State::Unknown(e.to_string()),
    }
    let target = match gix::discover::path::from_gitdir_file(&dot_git) {
        Ok(target) => target,
        Err(e) => return State::Unknown(e.to_string()),
    };
    match fs::metadata(&target) {
        Ok(_) => {}
        Err(e) if is_missing(&e) => return State::Gone,
        Err(e) => return State::Unknown(e.to_string()),
    }

    let listed = gix::open(folder.path())
        .map_err(|e| e.to_string())
        .and_then(|repo| list_worktrees(&repo));
    let worktrees = match listed {
        Ok(worktrees) => worktrees,
        Err(e) => return State::Unknown(e),
    };
    if let Some(worktree) = worktrees.iter().find(|w| w.place.same(folder)) {
        return worktree.state.clone();
    }
    // One that couldn't be checked could be this folder, written another way.
    worktrees
        .into_iter()
        .map(|worktree| worktree.state)
        .find(|state| matches!(state, State::Unknown(_)))
        .unwrap_or(State::Gone)
}

/// The repo's own ignore file, which all of its checkouts share.
pub fn exclude_file(root: &Path) -> Result<PathBuf, String> {
    let repo = gix::open(root).map_err(|e| in_path(root, e))?;
    let common_dir = repo.current_dir().join(repo.common_dir());
    Ok(common_dir.join("info").join("exclude"))
}

/// Whether git ignores `file_name`, directly in `root`.
pub fn is_ignored(root: &Path, file_name: &str) -> Result<bool, String> {
    let check = || -> gix::Result<bool> {
        let repo = gix::open(root)?;
        let index = repo.index_or_empty()?;
        let source = gix::worktree::stack::state::ignore::Source::WorktreeThenIdMappingIfNotSkipped;
        let mut stack = repo.excludes(&index, None, source)?;
        Ok(stack.at_path(file_name, None)?.is_excluded())
    };
    check().map_err(|e| {
        in_path(
            root,
            format!("couldn't check whether git ignores {file_name}: {e}"),
        )
    })
}

fn list_worktrees(repo: &gix::Repository) -> Result<Vec<Worktree>, String> {
    check_gitdir_files(&repo.current_dir().join(repo.common_dir()).join("worktrees"))?;
    let mut worktrees = Vec::new();
    for proxy in repo.worktrees().map_err(|e| e.to_string())? {
        let base = proxy.base().map_err(|e| in_path(proxy.git_dir(), e))?;
        let place = worktree_place(proxy.git_dir(), &base)?;
        let state = worktree_state(&place, proxy.is_locked());
        worktrees.push(Worktree { place, state });
    }
    Ok(worktrees)
}

/// Git can save a worktree's path relative to its data folder, `git_dir`. If `git_dir` was reached
/// through a link, resolving `..` by text can lead to the wrong folder. In that case, this starts
/// from where `git_dir` really is, since no other way to write the path is known to be right.
fn worktree_place(git_dir: &Path, base: &Path) -> Result<Place, String> {
    let by_text = Place::new(git_dir, Place::new(git_dir, base).path());
    let Ok(relative) = base.strip_prefix(git_dir) else {
        return Ok(by_text);
    };
    let real_git_dir = fs::canonicalize(git_dir).map_err(|e| in_path(git_dir, e))?;
    let real = Place::new(&real_git_dir, relative);
    if by_text.same(&real) || (by_text.is_missing() && real.is_missing()) {
        Ok(by_text)
    } else {
        Ok(real)
    }
}

/// Fails if any worktree's `gitdir` can't be read, because `gix` silently skips those. This only
/// checks git's own data. It isn't a way to find worktrees.
fn check_gitdir_files(data: &Path) -> Result<(), String> {
    let entries = match fs::read_dir(data) {
        Ok(entries) => entries,
        Err(e) if is_missing(&e) => return Ok(()),
        Err(e) => return Err(in_path(data, e)),
    };
    for entry in entries {
        let gitdir = entry.map_err(|e| in_path(data, e))?.path().join("gitdir");
        match fs::metadata(&gitdir) {
            Ok(metadata) if metadata.is_file() => {}
            Ok(_) => return Err(in_path(&gitdir, "this isn't a file")),
            Err(e) if is_missing(&e) => {}
            Err(e) => return Err(in_path(&gitdir, e)),
        }
    }
    Ok(())
}

/// `Proxy::is_prunable` is true for any error, even access denied, so this checks the files
/// itself. As with git, a locked worktree is never prunable, but its folder still has to exist.
fn worktree_state(base: &Place, locked: bool) -> State {
    if base.is_missing() {
        return State::Gone;
    }
    match fs::metadata(base.path()) {
        Ok(metadata) if !metadata.is_dir() => return State::Gone,
        Ok(_) => {}
        Err(e) if is_missing(&e) => return State::Gone,
        Err(e) => return State::Unknown(e.to_string()),
    }
    if let Some(error) = base.error() {
        return State::Unknown(error.to_owned());
    }
    if !locked {
        match fs::symlink_metadata(base.path().join(".git")) {
            Ok(_) => {}
            Err(e) if is_missing(&e) => return State::Gone,
            Err(e) => return State::Unknown(e.to_string()),
        }
    }
    State::Live
}

fn in_path(path: &Path, error: impl std::fmt::Display) -> String {
    format!("{}: {error}", path.display())
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;
    use crate::test_support::{TestRepo, git, link_dir};

    fn place(path: &Path) -> Place {
        Place::new(path, Path::new("."))
    }

    fn state_of(snapshot: &Snapshot, path: &Path) -> Option<State> {
        let wanted = place(path);
        snapshot
            .worktrees
            .iter()
            .find(|w| w.place.same(&wanted))
            .map(|w| w.state.clone())
    }

    #[test]
    fn only_the_top_of_a_checkout_is_a_root() {
        let repo = TestRepo::new();
        let linked = repo.add_worktree("wt", "wt");
        let (sub, link, bare) = (
            repo.root.join("sub"),
            repo.base.join("link"),
            repo.base.join("bare.git"),
        );
        fs::create_dir(&sub).unwrap();
        link_dir(&repo.root, &link);
        git(&repo.base, &["init", "-q", "--bare", "bare.git"]);

        for root in [&repo.root, &linked, &link] {
            assert_eq!(check_root(root), Ok(()));
        }
        let Err(Stop::Warning(text)) = check_root(&sub) else {
            panic!("accepted a subfolder")
        };
        assert!(text.contains(&repo.root.display().to_string()), "{text}");
        assert!(matches!(check_root(&repo.base), Err(Stop::Error(_))));
        assert!(matches!(check_root(&bare), Err(Stop::Error(_))));
    }

    #[test]
    fn reports_the_state_of_each_linked_worktree_from_any_checkout() {
        let repo = TestRepo::new();
        let live = repo.add_worktree("live", "main/.claude/worktrees/live");
        let [gone, locked, left, forgot] =
            ["gone", "locked", "left", "forgot"].map(|name| repo.add_worktree(name, name));
        git(&repo.root, &["worktree", "lock", locked.to_str().unwrap()]);
        fs::remove_dir_all(&gone).unwrap();
        fs::remove_dir_all(&locked).unwrap();
        fs::remove_file(left.join(".git")).unwrap();
        fs::remove_dir_all(repo.root.join(".git/worktrees/forgot")).unwrap();

        for root in [&repo.root, &live] {
            let found = snapshot(root).unwrap();
            assert!(found.main.as_ref().unwrap().same(&place(&repo.root)));
            assert_eq!(state_of(&found, &live), Some(State::Live));
            for path in [&gone, &locked, &left] {
                assert_eq!(state_of(&found, path), Some(State::Gone), "{path:?}");
            }
            assert_eq!(state_of(&found, &forgot), None);
            assert_eq!(state_of(&found, &repo.root), None);
        }
    }

    #[test]
    fn handles_bare_repos_and_relative_worktree_paths() {
        let repo = TestRepo::new();
        git(&repo.base, &["clone", "-q", "--bare", "main", "bare.git"]);
        git(
            &repo.base.join("bare.git"),
            &["worktree", "add", "-q", "-b", "bw", "../bw"],
        );
        let found = snapshot(&repo.base.join("bw")).unwrap();
        assert!(found.main.is_none());
        assert_eq!(state_of(&found, &repo.base.join("bw")), Some(State::Live));

        git(
            &repo.root,
            &[
                "-c",
                "worktree.useRelativePaths=true",
                "worktree",
                "add",
                "-q",
                "-b",
                "rel",
                "../rel",
            ],
        );
        let rel = repo.base.join("rel");
        assert_eq!(
            state_of(&snapshot(&repo.root).unwrap(), &rel),
            Some(State::Live)
        );
        assert_eq!(checkout_state(&place(&rel)), State::Live);
    }

    #[test]
    fn unreadable_git_data_fails_the_whole_snapshot() {
        let repo = TestRepo::new();
        repo.add_worktree("wt", "wt");
        let gitdir = repo.root.join(".git/worktrees/wt/gitdir");
        fs::write(&gitdir, "").unwrap();
        assert!(snapshot(&repo.root).is_err());
        fs::remove_file(&gitdir).unwrap();
        fs::create_dir(&gitdir).unwrap(); // gix silently skips this one
        assert!(snapshot(&repo.root).is_err());
    }

    #[test]
    fn never_uses_a_parent_folders_repo() {
        let repo = TestRepo::new();
        let sub = repo.root.join("sub");
        fs::create_dir(&sub).unwrap();
        assert!(snapshot(&sub).is_err());
        assert_eq!(checkout_state(&place(&sub)), State::Gone);
    }

    #[test]
    fn tells_live_worktrees_from_leftovers_and_failed_reads() {
        let repo = TestRepo::new();
        let live = repo.add_worktree("live", "live");
        let forgot = repo.add_worktree("forgot", "main/forgot");
        fs::remove_dir_all(repo.root.join(".git/worktrees/forgot")).unwrap();
        let [copy, garbage] = ["copy", "garbage"].map(|name| repo.base.join(name));
        for dir in [&copy, &garbage] {
            fs::create_dir(dir).unwrap();
        }
        fs::copy(live.join(".git"), copy.join(".git")).unwrap(); // its repo doesn't list this folder
        fs::write(garbage.join(".git"), "garbage").unwrap();

        assert_eq!(checkout_state(&place(&live)), State::Live);
        for path in [&forgot, &copy, &repo.root, &repo.base.join("missing")] {
            assert_eq!(checkout_state(&place(path)), State::Gone, "{path:?}");
        }
        for path in [garbage.as_path(), Path::new("bad\0path")] {
            assert!(
                matches!(checkout_state(&place(path)), State::Unknown(_)),
                "{path:?}"
            );
        }
    }

    #[test]
    fn a_failed_folder_check_is_unknown() {
        assert!(matches!(
            worktree_state(&place(Path::new("bad\0path")), false),
            State::Unknown(_)
        ));
    }

    #[test]
    fn finds_a_relative_worktree_through_a_link_to_the_root() {
        let repo = TestRepo::new();
        git(
            &repo.root,
            &[
                "-c",
                "worktree.useRelativePaths=true",
                "worktree",
                "add",
                "-q",
                "-b",
                "rel",
                "../rel",
            ],
        );
        let link = repo.base.join("links/elsewhere/main");
        fs::create_dir_all(link.parent().unwrap()).unwrap();
        link_dir(&repo.root, &link);

        let found = snapshot(&link).unwrap();
        assert_eq!(state_of(&found, &repo.base.join("rel")), Some(State::Live));
        // The path has to be right too, because it's written to the workspace file.
        assert!(found.worktrees[0].place.path().is_dir(), "{found:?}");
    }
}
