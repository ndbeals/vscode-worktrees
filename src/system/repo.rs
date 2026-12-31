//! Everything that uses `gix`.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::{fs, io};

use gix::discover::upwards::Error as DiscoverError;
use gix::worktree::Proxy;
use miette::{Diagnostic, Result};
use thiserror::Error;
use tracing::debug;

use crate::system::paths::{Place, is_missing};

#[derive(Debug)]
pub enum State {
    Live,
    Gone,
    /// It couldn't be checked, and this is why.
    Unknown(CheckError),
}

impl State {
    /// What logs call it.
    fn label(&self) -> &'static str {
        match self {
            State::Live => "live",
            State::Gone => "gone",
            State::Unknown(_) => "unknown",
        }
    }
}

/// A linked worktree that git lists.
#[derive(Debug)]
pub struct Worktree {
    pub place: Place,
    pub state: State,
    /// The short name of its branch, if it has one and it could be read. It's only for messages.
    pub branch: Option<String>,
}

/// What git says about a repo's checkouts.
#[derive(Debug)]
pub struct Snapshot {
    /// The main checkout; `None` for a bare repo.
    pub main: Option<Place>,
    /// Only the linked worktrees.
    pub worktrees: Vec<Worktree>,
}

/// Why a worktree couldn't be checked.
#[derive(Debug, Error)]
pub enum CheckError {
    #[error(transparent)]
    Disk(#[from] io::Error),
    #[error(transparent)]
    Place(#[from] Arc<io::Error>),
    #[error(transparent)]
    Git(#[from] RepoError),
}

/// Why git data couldn't be read.
#[derive(Debug, Error)]
pub enum DataError {
    #[error(transparent)]
    Disk(#[from] io::Error),
    #[error(transparent)]
    Place(#[from] Arc<io::Error>),
    #[error(transparent)]
    Git(#[from] GitError),
    #[error("this isn't a file")]
    NotFile,
}

/// The text of a `gix` error, with all of its causes.
#[derive(Debug, Error)]
#[error("{message}")]
pub struct GitError {
    message: String,
    source: Option<Box<GitError>>,
}

#[derive(Debug, Error, Diagnostic)]
pub enum RepoError {
    #[error("this isn't a git repo: {}", .root.display())]
    #[diagnostic(
        code(vscode_worktrees::repo::not_found),
        help("run vscode-worktrees from the top of a git checkout")
    )]
    NotFound { root: PathBuf, source: GitError },
    #[error("couldn't read git data at {}", .path.display())]
    #[diagnostic(code(vscode_worktrees::repo::unreadable))]
    Unreadable { path: PathBuf, source: DataError },
    #[error("couldn't check whether git ignores {}", .file.display())]
    #[diagnostic(code(vscode_worktrees::repo::ignore_check))]
    IgnoreCheck { file: PathBuf, source: GitError },
    #[error("this is a bare repo, which has no checkout to open: {}", .root.display())]
    #[diagnostic(
        code(vscode_worktrees::repo::bare),
        help("run vscode-worktrees from one of the repo's worktrees")
    )]
    Bare { root: PathBuf },
    #[error("this isn't the top of the repo")]
    #[diagnostic(
        code(vscode_worktrees::repo::not_top),
        severity(Warning),
        help("run vscode-worktrees from {}", .top.display())
    )]
    NotTop { top: PathBuf },
}

/// Checks that `root` is the top of a checkout.
pub fn check_root(root: &Path) -> Result<()> {
    let repo = gix::discover(root).map_err(|e| {
        // Its other error means that there's a repo, but it isn't trusted.
        let not_found = matches!(
            e.downcast_any_ref(),
            Some(
                DiscoverError::NoGitRepository { .. }
                    | DiscoverError::NoGitRepositoryWithinCeiling { .. }
                    | DiscoverError::NoGitRepositoryWithinFs { .. }
            )
        );
        if not_found {
            let root = root.to_owned();
            let source = git_error(&e);
            RepoError::NotFound { root, source }
        } else {
            unreadable(root, git_error(&e))
        }
    })?;
    let Some(workdir) = repo.workdir() else {
        let root = root.to_owned();
        return Err(RepoError::Bare { root }.into());
    };
    let top = Place::new(repo.current_dir(), workdir);
    let here = Place::new(repo.current_dir(), root);
    if here.same(&top) {
        return Ok(());
    }
    for place in [&here, &top] {
        if let Some(error) = place.error() {
            return Err(unreadable(place.path(), error).into());
        }
    }
    let top = top.path().to_owned();
    Err(RepoError::NotTop { top }.into())
}

/// Reads the checkouts of the repo that `root` is the top of. Fails if any of its git data can't
/// be read.
pub fn snapshot(root: &Path) -> Result<Snapshot> {
    // Unlike `discover`, this never searches parent folders.
    let repo = gix::open(root).map_err(|e| unreadable(root, git_error(&e)))?;
    let main = repo
        .main_repo()
        .map_err(|e| unreadable(root, git_error(&e)))?;
    let worktrees = list_worktrees(&repo, |proxy| read_branch(&repo, proxy))?;
    for Worktree { place, state, .. } in &worktrees {
        let (path, state) = (place.path().display(), state.label());
        debug!(%path, state, "found worktree");
    }
    Ok(Snapshot {
        main: main
            .workdir()
            .map(|workdir| Place::new(main.current_dir(), workdir)),
        worktrees,
    })
}

/// Whether `folder` is the top of a linked worktree that's live in its own repo, whichever repo
/// that is.
pub fn checkout_state(folder: &Place) -> State {
    if folder.is_missing() {
        return State::Gone;
    }
    if let Some(error) = folder.error() {
        return State::Unknown(error.into());
    }

    // `gix::open` gives the same error for a leftover folder and an invalid `.git` file, so find
    // the leftovers first.
    let dot_git = folder.path().join(".git");
    match fs::symlink_metadata(&dot_git) {
        Ok(metadata) if metadata.is_dir() => return State::Gone,
        Ok(_) => {}
        Err(e) if is_missing(&e) => return State::Gone,
        Err(e) => return State::Unknown(e.into()),
    }
    let target = match gix::discover::path::from_gitdir_file(&dot_git) {
        Ok(target) => target,
        Err(e) => return State::Unknown(unreadable(&dot_git, git_error(&e)).into()),
    };
    match fs::metadata(&target) {
        Ok(_) => {}
        Err(e) if is_missing(&e) => return State::Gone,
        Err(e) => return State::Unknown(e.into()),
    }

    let listed = gix::open(folder.path())
        .map_err(|e| unreadable(folder.path(), git_error(&e)))
        .and_then(|repo| list_worktrees(&repo, |_| None));
    let mut worktrees = match listed {
        Ok(worktrees) => worktrees,
        Err(e) => return State::Unknown(e.into()),
    };
    if let Some(index) = worktrees.iter().position(|w| w.place.same(folder)) {
        return worktrees.swap_remove(index).state;
    }
    // One that couldn't be checked could be this folder, written another way.
    worktrees
        .into_iter()
        .map(|worktree| worktree.state)
        .find(|state| matches!(state, State::Unknown(_)))
        .unwrap_or(State::Gone)
}

/// The folder with the git data that all of the repo's checkouts share.
pub fn common_dir(root: &Path) -> Result<PathBuf> {
    let repo = gix::open(root).map_err(|e| unreadable(root, git_error(&e)))?;
    Ok(repo.current_dir().join(repo.common_dir()))
}

/// The repo's own ignore file, which all of its checkouts share.
pub fn exclude_file(root: &Path) -> Result<PathBuf> {
    Ok(common_dir(root)?.join("info").join("exclude"))
}

/// Whether git ignores `file_name`, directly in `root`.
pub fn is_ignored(root: &Path, file_name: &str) -> Result<bool> {
    let check = || -> gix::Result<bool> {
        let repo = gix::open(root)?;
        let index = repo.index_or_empty()?;
        let source = gix::worktree::stack::state::ignore::Source::WorktreeThenIdMappingIfNotSkipped;
        let mut stack = repo.excludes(&index, None, source)?;
        Ok(stack.at_path(file_name, None)?.is_excluded())
    };
    check().map_err(|e| {
        let file = root.join(file_name);
        let source = git_error(&e);
        RepoError::IgnoreCheck { file, source }.into()
    })
}

/// `branch` gets each worktree's branch, if it's needed.
fn list_worktrees(
    repo: &gix::Repository,
    branch: impl Fn(&Proxy<'_>) -> Option<String>,
) -> Result<Vec<Worktree>, RepoError> {
    let data = repo.current_dir().join(repo.common_dir()).join("worktrees");
    check_gitdir_files(&data)?;
    let mut worktrees = Vec::new();
    for proxy in repo
        .worktrees()
        .map_err(|e| unreadable(&data, git_error(&e)))?
    {
        let base = proxy
            .base()
            .map_err(|e| unreadable(proxy.git_dir(), git_error(&e)))?;
        let place = worktree_place(proxy.git_dir(), &base)?;
        let state = worktree_state(&place, proxy.is_locked());
        let branch = branch(&proxy);
        worktrees.push(Worktree {
            place,
            state,
            branch,
        });
    }
    Ok(worktrees)
}

/// Branches are only for messages, so a failed read is only logged.
fn read_branch(repo: &gix::Repository, proxy: &Proxy<'_>) -> Option<String> {
    let read = || -> gix::Result<Option<String>> {
        let name = format!("worktrees/{}/HEAD", proxy.id()?);
        // This doesn't follow `HEAD`, so the branch doesn't need to have any commits.
        let head = repo.find_reference(&name)?;
        let target = head.target();
        Ok(target.try_name().map(|branch| branch.shorten().to_string()))
    };
    read().unwrap_or_else(|e| {
        let (path, error) = (proxy.git_dir().join("HEAD"), git_error(&e));
        debug!(path = %path.display(), %error, "couldn't read branch");
        None
    })
}

/// Git can save a worktree's path relative to its data folder, `git_dir`. If `git_dir` was reached
/// through a link, resolving `..` by text can lead to the wrong folder. In that case, this starts
/// from where `git_dir` really is, since no other way to write the path is known to be right.
fn worktree_place(git_dir: &Path, base: &Path) -> Result<Place, RepoError> {
    let by_text = Place::new(git_dir, Place::new(git_dir, base).path());
    let Ok(relative) = base.strip_prefix(git_dir) else {
        return Ok(by_text);
    };
    let real_git_dir = fs::canonicalize(git_dir).map_err(|e| unreadable(git_dir, e))?;
    let real = Place::new(&real_git_dir, relative);
    if by_text.same(&real) || (by_text.is_missing() && real.is_missing()) {
        Ok(by_text)
    } else {
        Ok(real)
    }
}

/// Fails if any worktree's `gitdir` can't be read, because `gix` silently skips those. This only
/// checks git's own data. It isn't a way to find worktrees.
fn check_gitdir_files(data: &Path) -> Result<(), RepoError> {
    let failed = |path: &Path, e: io::Error| Err(unreadable(path, e));
    let entries = match fs::read_dir(data) {
        Ok(entries) => entries,
        Err(e) if is_missing(&e) => return Ok(()),
        Err(e) => return failed(data, e),
    };
    for entry in entries {
        let gitdir = match entry {
            Ok(entry) => entry.path().join("gitdir"),
            Err(e) => return failed(data, e),
        };
        match fs::metadata(&gitdir) {
            Ok(metadata) if metadata.is_file() => {}
            Ok(_) => return Err(unreadable(&gitdir, DataError::NotFile)),
            Err(e) if is_missing(&e) => {}
            Err(e) => return failed(&gitdir, e),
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
        Err(e) => return State::Unknown(e.into()),
    }
    if let Some(error) = base.error() {
        return State::Unknown(error.into());
    }
    if !locked {
        match fs::symlink_metadata(base.path().join(".git")) {
            Ok(_) => {}
            Err(e) if is_missing(&e) => return State::Gone,
            Err(e) => return State::Unknown(e.into()),
        }
    }
    State::Live
}

/// Adds the path that `source` is about.
fn unreadable(path: &Path, source: impl Into<DataError>) -> RepoError {
    let (path, source) = (path.to_owned(), source.into());
    RepoError::Unreadable { path, source }
}

/// Keeps all of the error's causes. Its `source` also gives markers, which `iter_errors` leaves
/// out.
fn git_error(error: &gix::Error) -> GitError {
    let mut errors: Vec<_> = error.iter_errors().map(ToString::to_string).collect();
    let message = errors.pop().unwrap_or_else(|| error.to_string());
    let last = GitError {
        message,
        source: None,
    };
    errors.into_iter().rev().fold(last, |source, message| {
        let source = Some(Box::new(source));
        GitError { message, source }
    })
}

#[cfg(test)]
mod tests {
    use std::fs;

    use serde_json::json;

    use super::*;
    use crate::test_support::{TestRepo, git, link_dir};
    use crate::ui::logging::capture;
    use crate::ui::report::value;

    fn place(path: &Path) -> Place {
        Place::new(path, Path::new("."))
    }

    fn find<'a>(snapshot: &'a Snapshot, path: &Path) -> Option<&'a Worktree> {
        let wanted = place(path);
        let mut worktrees = snapshot.worktrees.iter();
        worktrees.find(|w| w.place.same(&wanted))
    }

    fn state_of<'a>(snapshot: &'a Snapshot, path: &Path) -> Option<&'a State> {
        find(snapshot, path).map(|w| &w.state)
    }

    fn branch_of<'a>(snapshot: &'a Snapshot, path: &Path) -> Option<&'a str> {
        find(snapshot, path).unwrap().branch.as_deref()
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
            assert!(check_root(root).is_ok(), "{root:?}");
        }
        for root in [&sub, &repo.base, &bare] {
            assert!(check_root(root).is_err(), "{root:?}");
        }
    }

    #[test]
    fn root_errors_have_the_right_code() {
        let repo = TestRepo::new();
        let (sub, bare) = (repo.root.join("sub"), repo.base.join("bare.git"));
        fs::create_dir(&sub).unwrap();
        git(&repo.base, &["init", "-q", "--bare", "bare.git"]);
        let check = |root: &Path| value(&*check_root(root).unwrap_err());

        let not_found = check(&repo.base);
        assert_eq!(not_found["code"], "vscode_worktrees::repo::not_found");
        assert_eq!(not_found["severity"], "error");
        assert!(not_found["help"].is_string());

        let in_bare = check(&bare);
        assert_eq!(in_bare["code"], "vscode_worktrees::repo::bare");
        assert_eq!(in_bare["severity"], "error");
        assert!(in_bare["help"].is_string());

        let not_top = check(&sub);
        assert_eq!(not_top["code"], "vscode_worktrees::repo::not_top");
        assert_eq!(not_top["severity"], "warning");
        let help = not_top["help"].as_str().unwrap();
        assert!(help.contains(&repo.root.display().to_string()), "{help}");

        fs::write(repo.root.join(".git/config"), "[").unwrap();
        let unreadable = check(&repo.root);
        assert_eq!(unreadable["code"], "vscode_worktrees::repo::unreadable");
        assert_eq!(unreadable["severity"], "error");
        assert_eq!(unreadable.get("help"), None, "{unreadable}");
    }

    #[test]
    fn git_errors_list_their_causes() {
        let repo = TestRepo::new();
        let error = value(&*snapshot(&repo.base.join("missing")).unwrap_err());
        let causes = error["causes"].as_array().unwrap();
        assert!(!causes.is_empty(), "{error}");
        assert!(!causes.contains(&json!("NotFound")), "{error}");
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
            assert!(matches!(state_of(&found, &live), Some(State::Live)));
            for path in [&gone, &locked, &left] {
                let state = state_of(&found, path);
                assert!(matches!(state, Some(State::Gone)), "{path:?}: {state:?}");
            }
            assert!(state_of(&found, &forgot).is_none());
            assert!(state_of(&found, &repo.root).is_none());
        }
    }

    #[test]
    fn reads_each_worktrees_branch_from_any_checkout() {
        let repo = TestRepo::new();
        // Git can't use the same name for both of these worktrees' data folders.
        let live = repo.add_worktree("fix/login", "fix/login");
        let same_name = repo.add_worktree("old/login", "old/login");
        let [gone, detached, empty] =
            ["gone", "detached", "empty"].map(|name| repo.add_worktree(name, name));
        fs::remove_dir_all(&gone).unwrap();
        git(&detached, &["checkout", "-q", "--detach"]);
        git(&empty, &["checkout", "-q", "--orphan", "no-commits"]);

        for root in [&repo.root, &live] {
            let found = snapshot(root).unwrap();
            assert_eq!(branch_of(&found, &live), Some("fix/login"));
            assert_eq!(branch_of(&found, &same_name), Some("old/login"));
            assert_eq!(branch_of(&found, &gone), Some("gone"));
            assert!(matches!(state_of(&found, &gone), Some(State::Gone)));
            assert_eq!(branch_of(&found, &detached), None);
            assert_eq!(branch_of(&found, &empty), Some("no-commits"));
        }
        let (_, logs) = capture(|| snapshot(&repo.root).unwrap());
        assert!(!logs.contains("couldn't read branch"), "{logs}");
    }

    #[test]
    fn a_failed_branch_read_is_only_logged() {
        let repo = TestRepo::new();
        let live = repo.add_worktree("live", "live");
        let [bad, gone] = ["bad", "gone"].map(|name| repo.add_worktree(name, name));
        fs::remove_dir_all(&gone).unwrap();
        let heads = ["bad", "gone"].map(|name| {
            let data = repo.root.join(".git/worktrees").join(name);
            data.join("HEAD")
        });
        let check = || {
            for root in [&repo.root, &live] {
                let (found, logs) = capture(|| snapshot(root).unwrap());
                assert_eq!(branch_of(&found, &live), Some("live"));
                for path in [&bad, &gone] {
                    assert_eq!(branch_of(&found, path), None);
                }
                assert!(matches!(state_of(&found, &bad), Some(State::Live)));
                assert!(matches!(state_of(&found, &gone), Some(State::Gone)));
                let count = logs.matches("couldn't read branch").count();
                assert_eq!(count, 2, "{logs}");
            }
            // This reads the same worktrees, but not their branches.
            let (state, logs) = capture(|| checkout_state(&place(&live)));
            assert!(matches!(state, State::Live), "{state:?}");
            assert!(!logs.contains("couldn't read branch"), "{logs}");
        };

        for text in ["", "garbage", "ref: refs/heads/a..b"] {
            for head in &heads {
                fs::write(head, text).unwrap();
            }
            check();
        }
        for head in &heads {
            fs::remove_file(head).unwrap();
        }
        check();
        for head in &heads {
            fs::create_dir(head).unwrap();
        }
        check();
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
        let state = state_of(&found, &repo.base.join("bw"));
        assert!(matches!(state, Some(State::Live)), "{state:?}");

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
        let found = snapshot(&repo.root).unwrap();
        assert!(matches!(state_of(&found, &rel), Some(State::Live)));
        assert!(matches!(checkout_state(&place(&rel)), State::Live));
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
        assert!(matches!(checkout_state(&place(&sub)), State::Gone));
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

        assert!(matches!(checkout_state(&place(&live)), State::Live));
        for path in [&forgot, &copy, &repo.root, &repo.base.join("missing")] {
            let state = checkout_state(&place(path));
            assert!(matches!(state, State::Gone), "{path:?}: {state:?}");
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
    fn a_submodule_has_its_own_main_checkout_and_worktrees() {
        let (repo, library) = (TestRepo::new(), TestRepo::new());
        let url = library.root.to_str().unwrap().replace('\\', "/");
        let allow = "protocol.file.allow=always";
        git(
            &repo.root,
            &["-c", allow, "submodule", "add", "-q", &url, "sub"],
        );
        let (sub, wt) = (repo.root.join("sub"), repo.base.join("wt"));
        git(&sub, &["worktree", "add", "-q", "-b", "wt", "../../wt"]);

        for root in [&sub, &wt] {
            check_root(root).unwrap();
            let found = snapshot(root).unwrap();
            assert!(found.main.as_ref().unwrap().same(&place(&sub)), "{found:?}");
            assert!(matches!(state_of(&found, &wt), Some(State::Live)));
        }
        assert!(snapshot(&repo.root).unwrap().worktrees.is_empty());
        assert!(matches!(checkout_state(&place(&wt)), State::Live));
        assert!(matches!(checkout_state(&place(&sub)), State::Gone));
    }

    #[test]
    fn a_checkout_can_keep_its_git_data_elsewhere() {
        let repo = TestRepo::new();
        let root = repo.base.join("separate");
        git(
            &repo.base,
            &["init", "-q", "--separate-git-dir", "data", "separate"],
        );
        git(&root, &["commit", "-q", "--allow-empty", "-m", "first"]);
        git(&root, &["worktree", "add", "-q", "-b", "wt", "../wt"]);

        check_root(&root).unwrap();
        let found = snapshot(&root).unwrap();
        assert!(
            found.main.as_ref().unwrap().same(&place(&root)),
            "{found:?}"
        );
        let wt = repo.base.join("wt");
        assert!(matches!(state_of(&found, &wt), Some(State::Live)));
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
        let state = state_of(&found, &repo.base.join("rel"));
        assert!(matches!(state, Some(State::Live)), "{state:?}");
        // The path has to be right too, because it's written to the workspace file.
        assert!(found.worktrees[0].place.path().is_dir(), "{found:?}");
    }
}
