# Workspace Discovery and Watch Mode Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** `vscode-worktrees` finds or creates the right VS Code workspace file for the repo it's run in, and keeps its folders in step with the repo's git worktrees, once or every 30 seconds.

**Architecture:** Small synchronous modules each do one job: paths, git data, text edits, VS Code's windows, choosing, naming and creating. `sync.rs` runs one sync on disk, and `app.rs` connects the modules. A small `smol` layer runs blocking work on its thread pool and handles the watch timer and Ctrl+C. Anything that could fail or depend on the real machine can be passed in by tests.

**Tech Stack:** Rust 1.100.0 (edition 2024), `gix`, `usage-rs`, `smol`, `jsonc-parser` (CST), `serde`/`serde_json`, `toml`, `url`, `sysinfo`, `tempfile`, `ctrlc`, `anstream`; cargo-nextest through mise.

**Spec:** `docs/superpowers/specs/2026-11-30-workspace-discovery-and-watch-design.md`. Read it with this plan. It has the full rules; this plan has the names, signatures and tests.

## Global Constraints

- Rust stays pinned at 1.100.0. Crate versions: `gix` 0.91.0, `usage-rs` 7.4.1, `smol` 2.0.2, `jsonc-parser` 0.34.0.
- `gix` uses exactly `default-features = false, features = ["sha1", "excludes", "parallel"]`. This was checked: it builds and covers every call here.
- Product code never runs the git CLI. Tests may use it to set up repos.
- Never scan directories to find worktrees. Only git says what is one. Never create, change or remove a worktree.
- Only write the workspace file and the repo's `info/exclude`. Never change `.gitignore`, and never commit.
- Edit the workspace file only through `jsonc-parser`'s CST. Never parse and re-serialize it.
- The marker is exactly `"vscode-worktrees-managed": true`. Any other value counts as unmarked and is never changed.
- Only `NotFound` and `NotADirectory` mean something is missing. Any other I/O error is a failed read, and never causes a removal.
- Written paths use forward slashes on Windows and never have a `\\?\` prefix. Never write canonical paths.
- Put OS-specific code behind `cfg`, with the same API on every OS. `unsafe` is denied, and nothing here needs it.
- Tests never read the real VS Code data or edit a real workspace file. Don't run `vscode-worktrees` in this repo or PCPanel-rs without asking the user. Use a temporary repo.
- Lints only warn, except Clippy `correctness`. Code that isn't used until a later task may give dead-code warnings; don't silence them. There should be none after Task 10.
- Commit locally only, and never push. Implement in a worktree, as `CLAUDE.md` says. A new worktree may need `mise trust` first.
- Run tests with `mise exec -- cargo nextest run <filter>`. The filter matches part of a test's name, which includes its module.

## Review Focus

1. **A workspace file that starts with a UTF-8 BOM:** `jsonc-parser` rejects it. It should sync normally and keep its BOM. (Task 3)
2. **A symlinked workspace file, or one with custom permissions:** update the file it links to, and keep both the link and the permissions. (Task 4)
3. **A `.gitignore` that re-includes the file, such as `!*.code-workspace`:** this overrides `info/exclude`. Create the file, but warn that git doesn't ignore it. (Task 8)
4. **A `package.name` that isn't a safe filename, such as `../x`:** warn and try the next provider. Never write outside the root. (Task 7)
5. **A worktree path that isn't valid UTF-8 (Unix):** warn and skip it. A lossy path would never match, so each check would add it again. (Tasks 1 and 3)

## Verified library facts

These were checked on 2026-11-30, with throwaway code on Windows or in the crates' source. Rely on these over a guess or the docs.

- **`Proxy::is_prunable()` is true for any error,** even access denied. Don't call it. Use `is_locked()` and the file checks in Task 2.
- **`Repository::worktrees()` includes worktrees whose folders are gone,** but silently skips any whose `gitdir` isn't a file or can't be checked. `Proxy::base()` gives an error for an empty `gitdir`.
- **`base()` can contain `..` and mixed slashes,** for example with relative worktree paths. `common_dir()` can too, when opened from a linked worktree.
- **`gix::open()` doesn't search parent folders.** Its "does not appear to be a git repository" error covers both a leftover folder and an invalid `.git` file, so never take it to mean the worktree is gone. Check `.git` first, as in Task 2.
- **`main_repo()?.workdir()`** is `None` when the main repo is bare.
- **`CstObject::append()` spreads a one-line object over several lines.** Task 3 has the fix.
- **A path containing `\0`** gives `InvalidInput` from `canonicalize`, `metadata` and `symlink_metadata`. Use it for failed-read tests.
- **`sysinfo::System::new()` returns a `Result`.**
- **`usage-rs`** accepts a `global` flag before or after the subcommand, and `Option<Subcommand>` makes the subcommand optional. `-w ""` gives `Some("")`.
- **Untitled workspaces** are at `<user data>/Workspaces/<id>/workspace.json`. VS Code recognizes them by that location. Its check for the `.code-workspace` extension is case-sensitive.

## File Structure

| File | Responsibility |
|---|---|
| `src/main.rs` | Command-line types, printing the final error, exit code |
| `src/app.rs` | Connects the modules: checks the root, chooses or creates the file, runs once or watches |
| `src/output.rs` | `Line` and `Stop`, and printing them |
| `src/paths.rs` | `Place`: comparing paths, and writing them for the workspace file |
| `src/repo.rs` | Everything that uses `gix` |
| `src/folders.rs` | Edits to the workspace file's text. No disk access, except what `Place` and the passed-in check do. Replaces `src/worktrees.rs` |
| `src/files.rs` | Safely replacing and creating files |
| `src/sync.rs` | One sync, from disk to disk |
| `src/vscode.rs` | Whether VS Code is running, and its windows |
| `src/choose.rs` | Choosing the workspace file |
| `src/name.rs` | Name providers |
| `src/create.rs` | The ignore rule and the new file |
| `src/watch.rs` | The async watch loop |
| `tests/common/mod.rs` | Test repos and folder links, shared with unit tests |
| `tests/cli.rs` | Tests that run the built program |

`src/worktrees.rs` and `vscode-worktrees worktrees` keep working until Task 9 replaces them. Each task adds its own `mod` lines to `src/main.rs`, and commits `Cargo.lock` when dependencies change.

---

### Task 1: Compare and write paths

**Files:**
- Create: `src/paths.rs`, `tests/common/mod.rs`
- Modify: `src/main.rs`, `Cargo.toml`

**Interfaces:**
- Produces, in `paths.rs`:
  - `pub fn is_missing(error: &io::Error) -> bool`: only `NotFound` or `NotADirectory`
  - `#[derive(Clone, Debug)] pub struct Place`, with:
    - `pub fn new(base: &Path, path: &Path) -> Place`
    - `pub fn path(&self) -> &Path`: the full path, with its original case
    - `pub fn same(&self, other: &Place) -> bool`
    - `pub fn is_missing(&self) -> bool`
    - `pub fn error(&self) -> Option<&str>`: set if canonicalizing failed for any reason except missing
    - `pub fn parent(&self) -> Option<Place>`
    - `pub fn entry_path(&self, folder: &Place) -> Option<String>`: the text to write for this path when the workspace file is in `folder`; `None` if it isn't valid UTF-8
- Produces, in `tests/common/mod.rs`: `pub fn link_dir(target: &Path, link: &Path)`. It uses a symlink on Unix, and `cmd /C mklink /J` on Windows.

- [ ] **Step 1: Add the test setup**

Add `tempfile = "3.27.0"` to `[dependencies]`, since Task 4 uses it in product code. Put `#![allow(dead_code)]` and `link_dir` in `tests/common/mod.rs`. In `main.rs`, add `mod paths;` and:

```rust
#[cfg(test)]
#[path = "../tests/common/mod.rs"]
mod test_support;
```

- [ ] **Step 2: Write the failing tests in `src/paths.rs`**

```rust
#[test]
fn missing_paths_are_compared_by_their_text() {
    let base = Path::new("/vscode-worktrees-nowhere");
    let b = Place::new(base, Path::new("x/../b/"));
    assert!(b.is_missing() && b.error().is_none());
    assert!(b.same(&Place::new(base, Path::new("./b"))));
    assert!(!b.same(&Place::new(base, Path::new("c"))));
    assert!(b.parent().unwrap().same(&Place::new(base, Path::new("."))));
}

#[test]
fn a_link_matches_its_target_but_keeps_its_own_path() {
    let tmp = tempfile::tempdir().unwrap();
    let (real, link) = (tmp.path().join("real"), tmp.path().join("link"));
    fs::create_dir_all(real.join("child")).unwrap();
    link_dir(&real, &link);
    let linked = Place::new(tmp.path(), Path::new("link"));
    assert!(linked.same(&Place::new(tmp.path(), &real)));
    assert_eq!(linked.path(), link);
    let child = Place::new(&link, Path::new("child"));
    assert_eq!(child.entry_path(&Place::new(tmp.path(), &real)).as_deref(), Some("child"));
}

#[test]
fn a_failed_check_is_not_missing() {
    let tmp = tempfile::tempdir().unwrap();
    let bad = Place::new(tmp.path(), Path::new("bad\0path"));
    assert!(!bad.is_missing() && bad.error().is_some());
    assert!(bad.same(&bad.clone()));
    assert!(!bad.same(&Place::new(tmp.path(), Path::new("."))));
}

#[test]
fn writes_relative_paths_inside_the_folder_and_full_paths_outside() {
    let folder = Place::new(Path::new("/repo"), Path::new("."));
    let entry = |path: &str| Place::new(Path::new("/repo"), Path::new(path)).entry_path(&folder);
    assert_eq!(entry("a/x/../b").as_deref(), Some("a/b"));
    assert_eq!(entry(".").as_deref(), Some("."));
    assert_eq!(entry("/repository/a").as_deref(), Some("/repository/a"));
}

#[cfg(windows)]
#[test]
fn windows_ignores_case_slashes_and_verbatim_prefixes() {
    let place = |path: &str| Place::new(Path::new(r"C:\"), Path::new(path));
    assert!(place(r"Q:\Repo\Wt").same(&place("q:/repo/wt")));
    assert!(place(r"\\?\Q:\Repo").same(&place("q:/repo")));
    assert_eq!(place(r"Q:\Repo\Wt\A").entry_path(&place("q:/repo")).as_deref(), Some("Wt/A"));
    assert_eq!(place(r"\\?\Q:\Wt\A").entry_path(&place("q:/repo")).as_deref(), Some("Q:/Wt/A"));
    assert_eq!(
        place(r"\\?\UNC\server\share\a").entry_path(&place("q:/repo")).as_deref(),
        Some("//server/share/a")
    );
}

#[cfg(target_os = "linux")]
#[test]
fn a_path_that_is_not_utf8_has_no_entry_path() {
    use std::{ffi::OsStr, os::unix::ffi::OsStrExt};
    let root = Place::new(Path::new("/repo"), Path::new("."));
    let odd = Place::new(root.path(), Path::new(OsStr::from_bytes(b"bad\xff")));
    assert_eq!(odd.entry_path(&root), None);
}
```

- [ ] **Step 3: Run `mise exec -- cargo nextest run paths::`.** Expected: it doesn't compile, because there's no `Place`.

- [ ] **Step 4: Implement `Place`**

- **Full path:** remove any `\\?\` or `\\?\UNC\` prefix on Windows, then resolve `.` and `..` by text, as `normalize` does in `worktrees.rs`. As there, a path like `/repo` doesn't get a drive letter.
- **Comparison key:** the full path, lowercased on Windows.
- **Disk result:** call `fs::canonicalize` once, in `new`, on `base.join(path)` before resolving any `..`, and save whether it exists (with its canonical path), is missing or failed.
- **`same`:** true if the keys match. Otherwise, true only if both exist and their canonical paths match.
- **`entry_path`:** return `"."` if `self.same(folder)`. Otherwise, go up `self`'s parents until one is `same` as `folder`, then join the remaining original path parts with `/`. If none match, return the full path. Only replace `\` with `/` on Windows.

- [ ] **Step 5: Run `mise exec -- cargo nextest run paths::`.** Expected: PASS.

- [ ] **Step 6: Commit**

```bash
git add Cargo.toml Cargo.lock src/main.rs src/paths.rs tests/common/mod.rs
git commit -m "feat: compare and write paths safely"
```

---

### Task 2: Read worktrees with gix

**Files:**
- Create: `src/repo.rs`, `src/output.rs`
- Modify: `src/main.rs`, `Cargo.toml`, `tests/common/mod.rs`

**Interfaces:**
- Consumes: `Place`, `is_missing` and `link_dir` (Task 1)
- Produces, in `output.rs`:
  - `#[derive(Clone, Debug, PartialEq)] pub enum Line { Info(String), Warning(String) }`
  - `#[derive(Debug, PartialEq)] pub enum Stop { Error(String), Warning(String) }`: both exit with a failure code
  - `impl From<String> for Stop`, which gives `Stop::Error`
- Produces, in `repo.rs`:
  - `#[derive(Clone, Debug, PartialEq)] pub enum State { Live, Gone, Unknown(String) }`
  - `#[derive(Clone, Debug)] pub struct Worktree { pub place: Place, pub state: State }`
  - `#[derive(Debug)] pub struct Snapshot { pub main: Option<Place>, pub worktrees: Vec<Worktree> }`: `main` is `None` for a bare repo, and `worktrees` only has linked worktrees
  - `pub fn check_root(root: &Path) -> Result<(), Stop>`
  - `pub fn snapshot(root: &Path) -> Result<Snapshot, String>`
  - `pub fn checkout_state(folder: &Place) -> State`: whether this is the top of a linked worktree that's live in its own repo
- Produces, in `tests/common/mod.rs`:
  - `pub fn git(dir: &Path, args: &[&str]) -> String`: returns stdout, and panics with stderr if git fails. It passes `-c user.name=t -c user.email=t@example.com`, and sets `GIT_CONFIG_NOSYSTEM=1` and `GIT_CONFIG_GLOBAL` to a file that doesn't exist.
  - `pub struct TestRepo { pub base: PathBuf, pub root: PathBuf, .. }`: owns its `TempDir`; `root` is `base/main`
  - `TestRepo::new()`: has one empty commit on `main`
  - `TestRepo::add_worktree(&self, name: &str, path: &str) -> PathBuf`: `name` is the new branch, and `path` is relative to `base`. End `path` with `name`, because git names its data folder after the last part of the path.

- [ ] **Step 1: Add the `gix` dependency from Global Constraints, the `output.rs` types, the test helpers, and `mod output; mod repo;`**

- [ ] **Step 2: Write the failing tests in `src/repo.rs`**

```rust
fn place(path: &Path) -> Place {
    Place::new(path, Path::new("."))
}

fn state_of(snapshot: &Snapshot, path: &Path) -> Option<State> {
    let wanted = place(path);
    snapshot.worktrees.iter().find(|w| w.place.same(&wanted)).map(|w| w.state.clone())
}

#[test]
fn only_the_top_of_a_checkout_is_a_root() {
    let repo = TestRepo::new();
    let linked = repo.add_worktree("wt", "wt");
    let (sub, link, bare) = (repo.root.join("sub"), repo.base.join("link"), repo.base.join("bare.git"));
    fs::create_dir(&sub).unwrap();
    link_dir(&repo.root, &link);
    git(&repo.base, &["init", "-q", "--bare", "bare.git"]);

    for root in [&repo.root, &linked, &link] {
        assert_eq!(check_root(root), Ok(()));
    }
    let Err(Stop::Warning(text)) = check_root(&sub) else { panic!("accepted a subfolder") };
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
    git(&repo.base.join("bare.git"), &["worktree", "add", "-q", "-b", "bw", "../bw"]);
    let found = snapshot(&repo.base.join("bw")).unwrap();
    assert!(found.main.is_none());
    assert_eq!(state_of(&found, &repo.base.join("bw")), Some(State::Live));

    git(&repo.root, &["-c", "worktree.useRelativePaths=true", "worktree", "add", "-q", "-b", "rel", "../rel"]);
    let rel = repo.base.join("rel");
    assert_eq!(state_of(&snapshot(&repo.root).unwrap(), &rel), Some(State::Live));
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
        assert!(matches!(checkout_state(&place(path)), State::Unknown(_)), "{path:?}");
    }
}

#[test]
fn a_failed_folder_check_is_unknown() {
    assert!(matches!(worktree_state(&place(Path::new("bad\0path")), false), State::Unknown(_)));
}
```

- [ ] **Step 3: Run `mise exec -- cargo nextest run repo::`.** Expected: it doesn't compile, because the `repo` functions don't exist yet.

- [ ] **Step 4: Implement `repo.rs`**

- **`check_root`:** use `gix::discover(root)` and compare its `workdir()` with the root using `Place::same`. If they don't match and either has an `error()`, return `Stop::Error`. If neither does, return `Stop::Warning("run vscode-worktrees from the top of the repo: <workdir>")`. A bare repo or a failed discovery is a `Stop::Error`.
- **`snapshot`:** use `gix::open(root)`, never `discover`. Get `main` from `main_repo()?.workdir()`.
- **Listing worktrees:** use one private function for `snapshot` and `checkout_state`. Before calling `repo.worktrees()`, go through the folders in `<common_dir>/worktrees` and check each one's `gitdir`. This only checks git's own data for entries `gix` would skip; it isn't a way to find worktrees. Skip it if it's missing. If it isn't a file, or has any other error, return an error. No `worktrees` folder means there are none. Any error from `base()` also fails the whole list.
- **`fn worktree_state(base: &Place, locked: bool) -> State`:** use the first rule that applies:
  1. `base` is missing or isn't a folder: `Gone`.
  2. Checking or canonicalizing it fails: `Unknown`.
  3. It isn't locked, and `symlink_metadata(base/.git)` says missing: `Gone`. Any other error is `Unknown`.
  4. Otherwise: `Live`.
- **`checkout_state`:** use the first rule that applies:
  1. The folder is missing: `Gone`. If it has an `error()`: `Unknown`.
  2. Check `.git` with `symlink_metadata`. If it's missing or a folder: `Gone`. Any other error: `Unknown`.
  3. Read the target with `gix::discover::path::from_gitdir_file`. An error is `Unknown`. If the target is missing: `Gone`. If checking it fails another way: `Unknown`.
  4. Open the folder with `gix::open` and list its repo's worktrees. An error from either is `Unknown`.
  5. If a listed worktree is the `same` as this folder, return its state. If none is, return `Unknown` if any listed worktree is `Unknown`, or `Gone` if not.

- [ ] **Step 5: Run `mise exec -- cargo nextest run repo::`.** Expected: PASS.

- [ ] **Step 6: Commit**

```bash
git add Cargo.toml Cargo.lock src/main.rs src/output.rs src/repo.rs tests/common/mod.rs
git commit -m "feat: read worktrees with gix"
```

---

### Task 3: Add, mark and remove folder entries

**Files:**
- Create: `src/folders.rs`. Copy `sync_folders`, `folder_path` and their tests from `src/worktrees.rs`, which stays in use until Task 9.
- Modify: `src/main.rs`

**Interfaces:**
- Consumes: `Place` (Task 1); `Snapshot`, `Worktree` and `State` (Task 2)
- Produces:
  - `#[derive(Clone, Debug, Default, PartialEq)] pub struct Synced { pub text: String, pub added: Vec<String>, pub marked: Vec<String>, pub removed: Vec<String>, pub warnings: Vec<String> }`
  - `impl Synced { pub fn changed(&self) -> bool }`: true if anything was added, marked or removed
  - `pub fn sync_folders(text: &str, folder: &Place, repo: &Snapshot, other_repo: &dyn Fn(&Place) -> State) -> Result<Synced, String>`: `folder` is the workspace file's folder, and `other_repo` is `checkout_state` outside tests
  - `pub fn folder_paths(text: &str) -> Result<Vec<String>, String>`: each entry's `path`, skipping entries without one

- [ ] **Step 1: Copy the code and tests, then update the tests**

Don't copy `normalize`, which `Place` replaces, or the porcelain test. Add `mod folders;`. Use these helpers, and keep the old `sync(text, &[..])` helper as a wrapper around `sync_with`:

```rust
fn place(path: &str) -> Place {
    Place::new(Path::new("/repo"), Path::new(path))
}

fn repo(worktrees: &[(&str, State)]) -> Snapshot {
    let worktrees = worktrees
        .iter()
        .map(|(path, state)| Worktree { place: place(path), state: state.clone() })
        .collect();
    Snapshot { main: Some(place(".")), worktrees }
}

fn sync_with(text: &str, worktrees: &[(&str, State)], other: State) -> Synced {
    sync_folders(text, &place("."), &repo(worktrees), &|_| other.clone()).unwrap()
}

fn sync(text: &str, live: &[&str]) -> Synced {
    let live: Vec<_> = live.iter().map(|path| (*path, State::Live)).collect();
    sync_with(text, &live, State::Gone)
}
```

Keep all the other copied tests' inputs. Update their calls for the new helpers and signature, and update expected text only where the marker is now added. In `appends_missing_worktrees_in_the_files_own_style`, each new entry is `{\n\t\t\t"path": "...",\n\t\t\t"vscode-worktrees-managed": true\n\t\t}`, and the `"."` entry doesn't change.

- [ ] **Step 2: Add the new failing tests**

```rust
#[test]
fn marks_entries_without_reformatting_them() {
    let text = r#"{"folders": [{ "path": "a", "name": "A" }, /* why */ { "path": "./a", }]}"#;
    let synced = sync(text, &["a"]);
    assert_eq!(
        synced.text,
        r#"{"folders": [{ "path": "a", "vscode-worktrees-managed": true, "name": "A" }, /* why */ { "path": "./a", "vscode-worktrees-managed": true, }]}"#
    );
    assert_eq!(synced.marked, ["a", "./a"]);
    assert!(synced.added.is_empty() && synced.changed());

    let multiline = "{\n\t\"folders\": [\n\t\t{\n\t\t\t\"path\": \"a\" // mine\n\t\t}\n\t]\n}";
    let synced = sync(multiline, &["a"]);
    assert!(synced.text.contains("// mine\n"), "{}", synced.text);
    assert!(synced.text.contains("\n\t\t\t\"vscode-worktrees-managed\": true\n\t\t}"), "{}", synced.text);
    assert!(!sync(&synced.text, &["a"]).changed());
}

#[test]
fn puts_back_a_lost_marker() {
    let first = sync(ONLY_ROOT, &["a"]);
    let lost = first.text.replace(",\n\t\t\t\"vscode-worktrees-managed\": true", "");
    assert_ne!(lost, first.text);
    assert_eq!(sync(&lost, &["a"]).text, first.text);
}

#[test]
fn only_true_counts_as_marked() {
    for value in ["false", "null", "1", "\"true\""] {
        let text = format!(r#"{{"folders": [{{ "path": "../a", "vscode-worktrees-managed": {value} }}]}}"#);
        assert!(!sync(&text, &["../a"]).changed(), "{value}");
        assert!(!sync(&text, &[]).changed(), "{value}");
    }
}

#[test]
fn removes_marked_entries_anywhere_but_not_the_users_own() {
    let text = r#"{"folders": [{ "path": "../mine" }, { "path": "../old", "vscode-worktrees-managed": true }]}"#;
    let synced = sync(text, &[]);
    assert_eq!(synced.removed, ["../old"]);
    assert_eq!(folder_paths(&synced.text).unwrap(), ["../mine"]);
    // Added again by the user, so it has no marker.
    assert!(!sync(r#"{"folders": [{ "path": "../old" }]}"#, &[]).changed());
}

#[test]
fn keeps_entries_that_are_live_or_unknown_in_another_repo() {
    let text = r#"{"folders": [{ "path": "../b", "vscode-worktrees-managed": true }]}"#;
    let live = sync_with(text, &[], State::Live);
    assert!(!live.changed() && live.warnings.is_empty());
    let unknown = sync_with(text, &[], State::Unknown("denied".into()));
    assert!(!unknown.changed());
    assert!(unknown.warnings[0].contains("../b") && unknown.warnings[0].contains("denied"));
}

#[test]
fn removes_an_unmarked_entry_git_still_lists_as_gone() {
    let text = r#"{"folders": [{ "path": "../gone" }]}"#;
    let synced = sync_with(text, &[("../gone", State::Gone)], State::Live);
    assert_eq!(synced.removed, ["../gone"]);
}

#[test]
fn an_unknown_worktree_is_left_alone_while_the_rest_syncs() {
    let worktrees = [("../u", State::Unknown("denied".into())), ("new", State::Live)];
    for text in [
        r#"{"folders": [{ "path": "../u" }]}"#,
        r#"{"folders": [{ "path": "../u", "vscode-worktrees-managed": true }]}"#,
        r#"{"folders": []}"#,
    ] {
        let synced = sync_with(text, &worktrees, State::Gone);
        assert_eq!(synced.added, ["new"]);
        assert!(synced.marked.is_empty() && synced.removed.is_empty());
        assert_eq!(synced.warnings.len(), 1);
        assert!(synced.warnings[0].contains("denied"));
    }
}

#[test]
fn an_entry_that_cannot_be_checked_is_left_alone_while_the_rest_syncs() {
    let text = r#"{"folders": [
        { "path": "bad\u0000path", "vscode-worktrees-managed": true },
        { "path": ".claude/worktrees/bad\u0000path" }
    ]}"#;
    let synced = sync(text, &["new"]);
    assert_eq!(synced.added, ["new"]);
    assert!(synced.removed.is_empty());
    assert_eq!(synced.warnings.len(), 2);
}

#[test]
fn a_linked_folder_is_recognized_as_its_live_worktree() {
    let tmp = tempfile::tempdir().unwrap();
    fs::create_dir(tmp.path().join("wt")).unwrap();
    link_dir(&tmp.path().join("wt"), &tmp.path().join("link"));
    let at = |path: &str| Place::new(tmp.path(), Path::new(path));
    let repo = Snapshot {
        main: Some(at(".")),
        worktrees: vec![Worktree { place: at("wt"), state: State::Live }],
    };
    let text = r#"{"folders": [{ "path": "link" }]}"#;
    let synced = sync_folders(text, &at("."), &repo, &|_| State::Gone).unwrap();
    assert_eq!((synced.added.len(), synced.marked), (0, vec!["link".to_owned()]));
}

#[test]
fn entries_are_relative_to_the_workspace_files_own_folder() {
    let text = r#"{"folders": [
        { "path": "../repo/.claude/worktrees/gone" },
        { "path": ".claude/worktrees/mine" }
    ]}"#;
    let repo = repo(&[("a", State::Live)]);
    let synced = sync_folders(text, &place("/ws"), &repo, &|_| State::Gone).unwrap();
    assert_eq!(synced.added, ["/repo/a"]);
    assert_eq!(synced.removed, ["../repo/.claude/worktrees/gone"]);
}

#[test]
fn a_bare_repo_has_no_claude_worktrees_rule() {
    let text = r#"{"folders": [{ "path": ".claude/worktrees/mine" }]}"#;
    let bare = Snapshot { main: None, worktrees: vec![] };
    assert!(!sync_folders(text, &place("."), &bare, &|_| State::Gone).unwrap().changed());
}

#[test]
fn keeps_a_byte_order_mark() {
    let text = format!("\u{feff}{ONLY_ROOT}");
    assert_eq!(sync(&text, &[]).text, text);
    assert!(sync(&text, &["a"]).text.starts_with("\u{feff}{"));
    assert_eq!(folder_paths(&text).unwrap(), ["."]);
}

#[cfg(target_os = "linux")]
#[test]
fn skips_a_worktree_whose_path_is_not_utf8() {
    use std::{ffi::OsStr, os::unix::ffi::OsStrExt};
    let odd = Place::new(Path::new("/repo"), Path::new(OsStr::from_bytes(b"bad\xff")));
    let repo = Snapshot { main: None, worktrees: vec![Worktree { place: odd, state: State::Live }] };
    let synced = sync_folders(ONLY_ROOT, &place("."), &repo, &|_| State::Gone).unwrap();
    assert!(!synced.changed());
    assert_eq!(synced.warnings.len(), 1);
}
```

- [ ] **Step 3: Run `mise exec -- cargo nextest run folders::`.** Expected: it doesn't compile, because `sync_folders` still has its old signature.

- [ ] **Step 4: Implement the new `sync_folders` and `folder_paths`**

Remove any BOM before parsing, and put it back at the start of `text` afterwards. Warn once for each `Unknown` worktree. For each entry with a `path`, make its `Place` relative to `folder`, then use the first rule that applies:

1. It's the `same` as a `Live` worktree: count that worktree as listed. If the entry has no `vscode-worktrees-managed` key, mark it.
2. It's the `same` as an `Unknown` worktree: leave it alone.
3. It has an `error()`: warn and leave it alone.
4. It's the `same` as a `Gone` worktree, or its `parent()` is the `same` as `<main>/.claude/worktrees`: remove it.
5. It's marked: call `other_repo`. Remove the entry for `Gone`, keep it for `Live`, and keep it with a warning for `Unknown`.
6. Otherwise, leave it alone.

Then add each `Live` worktree that isn't listed, in the snapshot's order, with both `path` and the marker. If `entry_path` returns `None`, warn instead.

To mark an entry that takes up several lines, use `CstObject::append`. For a one-line entry, edit the raw `path` value, because `append` would spread it over several lines. Add a comment explaining why:

```rust
path_literal.set_raw_value(format!("{}, \"vscode-worktrees-managed\": true", path_literal.raw_value()));
```

- [ ] **Step 5: Run `mise exec -- cargo nextest run folders::`.** Expected: PASS, including the copied tests.

- [ ] **Step 6: Commit**

```bash
git add src/main.rs src/folders.rs
git commit -m "feat: mark managed folders and remove them anywhere"
```

---

### Task 4: Sync a workspace file on disk

**Files:**
- Create: `src/files.rs`, `src/sync.rs`
- Modify: `src/main.rs`

**Interfaces:**
- Consumes: `is_missing` and `Place` (Task 1); `snapshot`, `checkout_state` and the test helpers (Task 2); `sync_folders` and `Synced` (Task 3)
- Produces, in `files.rs`:
  - `pub fn replace(file: &Path, contents: &[u8]) -> io::Result<()>`
  - `pub fn create_new(file: &Path, contents: &[u8]) -> io::Result<()>`: gives `AlreadyExists` instead of overwriting
- Produces, in `sync.rs`:
  - `#[derive(Clone, Debug)] pub struct Target { pub root: PathBuf, pub file: PathBuf }`
  - `#[derive(Clone, Debug, PartialEq)] pub enum SyncError { FileMissing(PathBuf), RootMissing(PathBuf), Failed(String) }`, with `Display`. The messages are `the workspace file was deleted: <path>`, `the repo folder was deleted: <path>`, and the `Failed` text.
  - `pub fn sync(target: &Target) -> Result<Synced, SyncError>`

- [ ] **Step 1: Add `mod files; mod sync;` and write the failing tests**

In `files.rs`:

```rust
#[test]
fn replaces_and_creates_files_without_leaving_extras() {
    let tmp = tempfile::tempdir().unwrap();
    let file = tmp.path().join("a.code-workspace");
    create_new(&file, b"one").unwrap();
    assert_eq!(create_new(&file, b"two").unwrap_err().kind(), io::ErrorKind::AlreadyExists);
    assert_eq!(fs::read(&file).unwrap(), b"one");
    replace(&file, b"three").unwrap();
    assert_eq!(fs::read(&file).unwrap(), b"three");
    assert_eq!(fs::read_dir(tmp.path()).unwrap().count(), 1);
}

#[cfg(unix)]
#[test]
fn replacing_keeps_symlinks_and_permissions() {
    use std::os::unix::fs::{PermissionsExt, symlink};
    let tmp = tempfile::tempdir().unwrap();
    let (file, link) = (tmp.path().join("real"), tmp.path().join("link"));
    fs::write(&file, "old").unwrap();
    fs::set_permissions(&file, fs::Permissions::from_mode(0o640)).unwrap();
    symlink(&file, &link).unwrap();
    replace(&link, b"new").unwrap();
    assert!(fs::symlink_metadata(&link).unwrap().is_symlink());
    assert_eq!(fs::read(&file).unwrap(), b"new");
    assert_eq!(fs::metadata(&file).unwrap().permissions().mode() & 0o777, 0o640);
}
```

In `sync.rs`:

```rust
const EMPTY: &str = "{\n\t\"folders\": [],\n\t\"settings\": {}\n}\n";

fn target(repo: &TestRepo, file: PathBuf) -> Target {
    if !file.exists() {
        fs::write(&file, EMPTY).unwrap();
    }
    Target { root: repo.root.clone(), file }
}

#[test]
fn adds_then_leaves_the_file_alone_then_removes() {
    let repo = TestRepo::new();
    let wt = repo.add_worktree("wt", "wt");
    let target = target(&repo, repo.root.join("a.code-workspace"));
    assert_eq!(sync(&target).unwrap().added.len(), 1);

    let old = SystemTime::UNIX_EPOCH + Duration::from_secs(1_000_000_000);
    File::options().write(true).open(&target.file).unwrap().set_modified(old).unwrap();
    assert!(!sync(&target).unwrap().changed());
    assert_eq!(fs::metadata(&target.file).unwrap().modified().unwrap(), old);

    git(&repo.root, &["worktree", "remove", wt.to_str().unwrap()]);
    assert_eq!(sync(&target).unwrap().removed.len(), 1);
    assert_eq!(fs::read_to_string(&target.file).unwrap(), sync(&target).unwrap().text);
}

#[test]
fn repos_sharing_a_file_keep_each_others_live_worktrees() {
    let (a, b) = (TestRepo::new(), TestRepo::new());
    a.add_worktree("wa", "wa");
    let wb = b.add_worktree("wb", "wb");
    let in_a = target(&a, a.base.join("shared.code-workspace"));
    let in_b = Target { root: b.root.clone(), file: in_a.file.clone() };
    assert_eq!(sync(&in_a).unwrap().added.len(), 1);
    assert_eq!(sync(&in_b).unwrap().added.len(), 1);
    assert!(!sync(&in_a).unwrap().changed());
    git(&b.root, &["worktree", "remove", wb.to_str().unwrap()]);
    assert_eq!(sync(&in_a).unwrap().removed.len(), 1);
}

#[test]
fn removes_a_marked_leftover_inside_the_repo() {
    let repo = TestRepo::new();
    repo.add_worktree("left", "main/left");
    let target = target(&repo, repo.root.join("a.code-workspace"));
    sync(&target).unwrap();
    fs::remove_file(repo.root.join("left/.git")).unwrap();
    git(&repo.root, &["worktree", "prune", "--expire=now"]);
    assert_eq!(sync(&target).unwrap().removed, ["left"]);
    assert!(repo.root.join("left").is_dir());
}

#[test]
fn failures_change_nothing_and_say_what_is_missing() {
    let repo = TestRepo::new();
    repo.add_worktree("wt", "wt");
    let target = target(&repo, repo.root.join("a.code-workspace"));
    fs::write(&target.file, "{").unwrap();
    assert!(matches!(sync(&target), Err(SyncError::Failed(_))));
    assert_eq!(fs::read_to_string(&target.file).unwrap(), "{");

    fs::write(&target.file, EMPTY).unwrap();
    let gitdir = repo.root.join(".git/worktrees/wt/gitdir");
    let saved = fs::read(&gitdir).unwrap();
    fs::write(&gitdir, "").unwrap();
    assert!(matches!(sync(&target), Err(SyncError::Failed(_))));
    assert_eq!(fs::read_to_string(&target.file).unwrap(), EMPTY);
    fs::write(&gitdir, saved).unwrap();

    fs::remove_file(&target.file).unwrap();
    assert_eq!(sync(&target), Err(SyncError::FileMissing(target.file.clone())));
    let no_root = Target { root: repo.base.join("missing"), ..target };
    assert_eq!(sync(&no_root), Err(SyncError::RootMissing(no_root.root.clone())));
}
```

- [ ] **Step 2: Run `mise exec -- cargo nextest run files:: sync::`.** Expected: it doesn't compile, because the functions and types don't exist yet.

- [ ] **Step 3: Implement `files.rs`**

For both functions, write to a `tempfile` named `.vscode-worktrees-*` in the destination folder, then call `sync_all`. `replace` first canonicalizes `file`, so it updates the file a symlink points to. It copies the old file's permissions, then uses `persist`. `create_new` uses `persist_noclobber`. On Unix, it creates the temporary file with `Builder::permissions(0o666)`, so the umask applies as usual.

- [ ] **Step 4: Implement `sync`**

Check that the root exists, take the snapshot, then read the file just before editing it. Use `is_missing` to tell `RootMissing` and `FileMissing` from `Failed`. Pass `checkout_state` as `other_repo`. Only call `replace` if `changed()` is true. Include the file's path in parse, read and write errors.

- [ ] **Step 5: Run `mise exec -- cargo nextest run files:: sync::`.** Expected: PASS.

- [ ] **Step 6: Commit**

```bash
git add src/main.rs src/files.rs src/sync.rs
git commit -m "feat: sync a workspace file on disk"
```

---

### Task 5: Read VS Code's open windows

**Files:**
- Create: `src/vscode.rs`
- Modify: `src/main.rs`, `Cargo.toml`

**Interfaces:**
- Consumes: `is_missing` and `Place` (Task 1)
- Produces:
  - `#[derive(Clone, Debug, PartialEq)] pub enum Window { Folder(PathBuf), Workspace(PathBuf) }`
  - `#[derive(Clone, Debug)] pub struct VsCode { pub user_data: Option<PathBuf>, pub is_vscode: fn(u32) -> bool }`
  - `VsCode::detect() -> VsCode`
  - `VsCode::windows(&self) -> Result<Vec<Window>, String>`: an empty list if VS Code isn't running or `user_data` is `None`; `Err` if it can't tell
  - `VsCode::is_untitled(&self, file: &Path) -> bool`
  - `#[cfg(test)] pub fn fake(user_data: &Path, windows: &[Window]) -> VsCode`: writes `code.lock` and `storage.json`, and its check always says VS Code is running. One window is saved only as `lastActiveWindow`. With several, all go in `openedWindows`, and the last is also `lastActiveWindow`.

- [ ] **Step 1: Add the dependencies and `mod vscode;`**

```toml
serde_json = "1"
sysinfo = { version = "0.40.5", default-features = false, features = ["system"] }
url = "2.5.9"
```

- [ ] **Step 2: Write the failing tests**

```rust
fn write_state(user_data: &Path, state: &str) {
    let dir = user_data.join("User/globalStorage");
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("storage.json"), state).unwrap();
}

#[test]
fn reads_one_or_several_windows_without_duplicates() {
    let tmp = tempfile::tempdir().unwrap();
    let folder = Window::Folder(tmp.path().join("my repo"));
    let workspace = Window::Workspace(tmp.path().join("b/b.code-workspace"));
    for windows in [vec![folder.clone()], vec![workspace, folder]] {
        assert_eq!(fake(tmp.path(), &windows).windows(), Ok(windows));
    }
}

#[test]
fn ignores_remote_and_empty_windows() {
    let tmp = tempfile::tempdir().unwrap();
    let vscode = fake(tmp.path(), &[]);
    let local = Url::from_file_path(tmp.path()).unwrap();
    write_state(tmp.path(), &format!(
        r#"{{"windowsState": {{"openedWindows": [
            {{"folder": "{local}", "remoteAuthority": "wsl+x"}},
            {{"folder": "vscode-remote://ssh-remote%2Bx/y"}},
            {{"backupPath": "x"}}
        ]}}}}"#
    ));
    assert_eq!(vscode.windows(), Ok(vec![]));
}

#[cfg(windows)]
#[test]
fn decodes_windows_paths() {
    let tmp = tempfile::tempdir().unwrap();
    let vscode = fake(tmp.path(), &[]);
    write_state(tmp.path(), r#"{"windowsState": {"lastActiveWindow": {"folder": "file:///c%3A/my%20repo"}}}"#);
    assert_eq!(vscode.windows(), Ok(vec![Window::Folder(r"c:\my repo".into())]));
}

#[test]
fn a_saved_window_is_not_open_if_vscode_is_not_running() {
    let tmp = tempfile::tempdir().unwrap();
    let vscode = fake(tmp.path(), &[Window::Folder(tmp.path().to_owned())]);
    let reused_id = VsCode { is_vscode: |_| false, ..vscode.clone() };
    assert_eq!(reused_id.windows(), Ok(vec![]));
    fs::remove_file(tmp.path().join("code.lock")).unwrap();
    assert_eq!(vscode.windows(), Ok(vec![]));
    assert_eq!(VsCode { user_data: None, ..vscode }.windows(), Ok(vec![]));
}

#[test]
fn tells_no_windows_from_unreadable_data() {
    let tmp = tempfile::tempdir().unwrap();
    let vscode = fake(tmp.path(), &[]);
    write_state(tmp.path(), "{}");
    assert_eq!(vscode.windows(), Ok(vec![]));
    for bad in ["{", "[]", r#"{"windowsState": 1}"#, r#"{"windowsState": {"openedWindows": 1}}"#] {
        write_state(tmp.path(), bad);
        assert!(vscode.windows().is_err(), "{bad}");
    }
    fs::remove_file(tmp.path().join("User/globalStorage/storage.json")).unwrap();
    assert!(vscode.windows().is_err());
    fs::write(tmp.path().join("code.lock"), "not a number").unwrap();
    assert!(vscode.windows().is_err());
}

#[test]
fn untitled_workspaces_are_recognized_by_location() {
    let tmp = tempfile::tempdir().unwrap();
    let vscode = fake(tmp.path(), &[]);
    assert!(vscode.is_untitled(&tmp.path().join("Workspaces/123/workspace.json")));
    assert!(!vscode.is_untitled(&tmp.path().join("a/workspace.json")));
}

#[test]
fn another_program_is_not_vscode() {
    assert!(!process_is_vscode(std::process::id()));
}

#[test]
fn finds_the_user_data_folder() {
    let env = |name: &str| -> Option<OsString> {
        match name {
            "APPDATA" => Some("/appdata".into()),
            "HOME" => Some("/home/me".into()),
            _ => None,
        }
    };
    let expected = if cfg!(windows) {
        "/appdata/Code"
    } else if cfg!(target_os = "macos") {
        "/home/me/Library/Application Support/Code"
    } else {
        "/home/me/.config/Code"
    };
    assert_eq!(user_data_dir(&env), Some(expected.into()));
    assert_eq!(user_data_dir(&|_| None), None);
}

#[cfg(all(unix, not(target_os = "macos")))]
#[test]
fn linux_uses_xdg_config_home_if_set() {
    let env = |name: &str| -> Option<OsString> { (name == "XDG_CONFIG_HOME").then(|| "/xdg".into()) };
    assert_eq!(user_data_dir(&env), Some("/xdg/Code".into()));
}
```

- [ ] **Step 3: Run `mise exec -- cargo nextest run vscode::`.** Expected: it doesn't compile, because the `vscode` types and functions don't exist yet.

- [ ] **Step 4: Implement `vscode.rs`**

- **Private functions:** `fn user_data_dir(env: &dyn Fn(&str) -> Option<OsString>) -> Option<PathBuf>` and `fn process_is_vscode(pid: u32) -> bool`. `detect()` uses the real environment and `process_is_vscode`.
- **Running check:** if `code.lock` is missing, VS Code isn't running. If it has any other read error, or isn't a number, return `Err`. Otherwise, pass its ID to `is_vscode`.
- **`process_is_vscode`:** use `sysinfo` to load just that process and its program path. If there's no such process, return false. Otherwise, check for `Code.exe` (ignoring case) on Windows, a path containing `Visual Studio Code.app` on macOS, or a program named `code` on Linux. If the path isn't available, compare the process name with `Code.exe` (ignoring case) on Windows, `Code` or `Electron` on macOS, or `code` on Linux.
- **Windows list:** read `openedWindows` first, then `lastActiveWindow`. A missing or null value means there are none. Any other unexpected type for these, for `windowsState` or for the whole file is an `Err`. Skip a window if it has a `remoteAuthority`, isn't a `file:` URI or can't be converted with `Url::to_file_path`.
- **`is_untitled`:** use `Place` to check whether any parent of the file is `<user data>/Workspaces`.

- [ ] **Step 5: Run `mise exec -- cargo nextest run vscode::`.** Expected: PASS.

- [ ] **Step 6: Commit**

```bash
git add Cargo.toml Cargo.lock src/main.rs src/vscode.rs
git commit -m "feat: read VS Code's open windows"
```

---

### Task 6: Choose the workspace file

**Files:**
- Create: `src/choose.rs`
- Modify: `src/main.rs`

**Interfaces:**
- Consumes: `Place` and `is_missing` (Task 1); `Stop` (Task 2); `folder_paths` (Task 3); `VsCode`, `Window` and `fake` (Task 5)
- Produces:
  - `#[derive(Debug, PartialEq)] pub enum Choice { Open(PathBuf), Only(PathBuf), Create }`: table rows 2, 4 and 5
  - `#[derive(Debug, PartialEq)] pub struct Selection { pub choice: Choice, pub folder_open: bool }`: `folder_open` is true if a plain-folder or Untitled window matches the root
  - `pub fn choose(root: &Path, vscode: &VsCode, warn: &mut dyn FnMut(String)) -> Result<Selection, Stop>`

- [ ] **Step 1: Add `mod choose;` and write the failing tests**

```rust
struct Setup { tmp: TempDir, root: PathBuf }

impl Setup {
    fn new() -> Setup {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("root");
        fs::create_dir(&root).unwrap();
        Setup { root, tmp }
    }
    /// Writes a workspace file, relative to the temporary folder, that lists `folder`.
    fn file(&self, path: &str, folder: &str) -> PathBuf {
        let file = self.tmp.path().join(path);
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
    (Ok(Selection { choice, folder_open }), vec![])
}

#[test]
fn creates_or_uses_the_only_file_when_none_is_open() {
    let s = Setup::new();
    let folder = Window::Folder(s.root.clone());
    assert_eq!(s.choose(&[]), picked(Choice::Create, false));
    assert_eq!(s.choose(&[folder.clone()]), picked(Choice::Create, true));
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
        let windows = [Window::Workspace(unrelated.clone()), Window::Workspace(open.clone())];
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
        a.display(), b.display()
    );
    let both = [Window::Workspace(a), Window::Workspace(b)];
    assert_eq!(s.choose(&both).0, Err(Stop::Error(expected)));
}

#[test]
fn an_untitled_workspace_counts_as_a_plain_folder() {
    let s = Setup::new();
    let untitled = s.file("data/Workspaces/1/workspace.json", "../../../root");
    assert_eq!(s.choose(&[Window::Workspace(untitled)]), picked(Choice::Create, true));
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
        assert!(warnings[0].contains(&file.display().to_string()), "{warnings:?}");
    }
}

#[test]
fn an_open_file_in_the_root_is_used_even_if_it_is_broken() {
    let s = Setup::new();
    let file = s.file("root/a.code-workspace", ".");
    fs::write(&file, "{").unwrap();
    assert_eq!(s.choose(&[Window::Workspace(file.clone())]), picked(Choice::Open(file), false));
}

#[test]
fn unreadable_vscode_data_warns_and_continues() {
    let s = Setup::new();
    let file = s.file("root/a.code-workspace", ".");
    let vscode = fake(&s.tmp.path().join("data"), &[]);
    fs::write(s.tmp.path().join("data/code.lock"), "?").unwrap();
    let mut warnings = vec![];
    let result = choose(&s.root, &vscode, &mut |text| warnings.push(text));
    assert_eq!(result, Ok(Selection { choice: Choice::Only(file), folder_open: false }));
    assert_eq!(warnings.len(), 1);
}
```

- [ ] **Step 2: Run `mise exec -- cargo nextest run choose::`.** Expected: it doesn't compile, because `choose` doesn't exist yet.

- [ ] **Step 3: Implement `choose`**

- **Matching windows:** use `Place` for all path comparisons. Check whether a window is Untitled before checking whether it's in the root. Silently skip an open file that's missing. If checking it fails another way, warn and skip it.
- **Files outside the root, and Untitled workspaces:** read each one, get its `folder_paths`, and resolve them from the file's own folder. If any is the `same` as the root, it matches. If none is, but the root or an entry has an `error()`, warn and skip that window. Do the same if the file can't be read or parsed.
- **Plain folders:** if the folder isn't the `same` as the root and either has an `error()`, warn and skip that window.
- **Files in the root:** only look at files directly in it. Their extension must be exactly `code-workspace`, as in VS Code. Sort them by name. If the root can't be read, return an error.

- [ ] **Step 4: Run `mise exec -- cargo nextest run choose::`.** Expected: PASS.

- [ ] **Step 5: Commit**

```bash
git add src/main.rs src/choose.rs
git commit -m "feat: choose the workspace file"
```

---

### Task 7: Generate the file's name

**Files:**
- Create: `src/name.rs`
- Modify: `src/main.rs`, `Cargo.toml`

**Interfaces:**
- Consumes: `is_missing` (Task 1)
- Produces:
  - `#[derive(Debug, PartialEq)] pub struct Status { pub enabled: bool, pub priority: u8 }`
  - The trait:
    ```rust
    pub trait NameProvider {
        fn name(&self, warn: &mut dyn FnMut(String)) -> Option<String>;
        fn status(&self) -> Status { Status { enabled: true, priority: 99 } }
    }
    ```
  - Providers: `CliFlag { name: Option<String> }`, `Cargo { root: PathBuf }` and `RootFolder { root: PathBuf }`
  - `pub fn first_name(providers: &[&dyn NameProvider], warn: &mut dyn FnMut(String)) -> Option<String>`
  - `pub fn generate(root: &Path, flag: Option<&str>, warn: &mut dyn FnMut(String)) -> Result<String, String>`: the name without its extension
  - `pub fn without_extension(flag: &str) -> &str`: removes one `.code-workspace` from the end

- [ ] **Step 1: Add the dependencies and `mod name;`**

```toml
serde = { version = "1", features = ["derive"] }
toml = { version = "1.2.3", default-features = false, features = ["parse", "serde"] }
```

- [ ] **Step 2: Write the failing tests**

```rust
struct Fake(Option<&'static str>, bool, u8);

impl NameProvider for Fake {
    fn name(&self, _: &mut dyn FnMut(String)) -> Option<String> {
        self.0.map(str::to_owned)
    }
    fn status(&self) -> Status {
        Status { enabled: self.1, priority: self.2 }
    }
}

/// Generates a name in a folder called `my-repo`, with `manifest` as its Cargo.toml.
fn generated(manifest: Option<&str>, flag: Option<&str>) -> (Result<String, String>, usize) {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("my-repo");
    fs::create_dir(&root).unwrap();
    if let Some(text) = manifest {
        fs::write(root.join("Cargo.toml"), text).unwrap();
    }
    let mut warnings = 0;
    (generate(&root, flag, &mut |_| warnings += 1), warnings)
}

#[test]
fn the_lowest_enabled_priority_with_a_name_wins() {
    let providers: [&dyn NameProvider; 4] = [
        &Fake(Some("late"), true, 99),
        &Fake(Some("disabled"), false, 0),
        &Fake(None, true, 1),
        &Fake(Some("early"), true, 50),
    ];
    assert_eq!(first_name(&providers, &mut |_| {}).as_deref(), Some("early"));
    assert_eq!(first_name(&providers[1..3], &mut |_| {}), None);
}

#[test]
fn providers_have_the_agreed_status() {
    let root = PathBuf::from("x");
    assert_eq!(CliFlag { name: Some("a".into()) }.status(), Status { enabled: true, priority: 0 });
    assert!(!CliFlag { name: None }.status().enabled);
    assert_eq!(Cargo { root: root.clone() }.status(), Status { enabled: true, priority: 50 });
    assert_eq!(RootFolder { root }.status(), Status { enabled: true, priority: 99 });
}

#[test]
fn uses_the_flag_then_the_package_then_the_folder() {
    let package = Some("[package]\nname = \"pkg\"\nversion.workspace = true\n[workspace]");
    let name = |text: &str| Ok(text.to_owned());
    assert_eq!(generated(package, Some("mine")), (name("mine"), 0));
    assert_eq!(generated(package, Some("mine.code-workspace")), (name("mine"), 0));
    assert_eq!(generated(package, None), (name("pkg"), 0));
    assert_eq!(generated(Some("[workspace]\nmembers = []"), None), (name("my-repo"), 0));
    assert_eq!(generated(None, None), (name("my-repo"), 0));
}

#[test]
fn a_broken_manifest_or_unsafe_package_name_warns_and_moves_on() {
    for manifest in ["[package", "[package]\nname = 1", "[package]\nname = \"../x\""] {
        assert_eq!(generated(Some(manifest), None), (Ok("my-repo".into()), 1), "{manifest}");
    }
}

#[test]
fn an_invalid_flag_is_an_error_about_the_flag() {
    let mut invalid = vec!["", " ", ".", "..", "a/b", r"a\b", "a\nb", ".code-workspace"];
    if cfg!(windows) {
        invalid.extend(["a:b", "a?", "NUL", "com1.x"]);
    }
    for flag in invalid {
        let error = generated(None, Some(flag)).0.expect_err(flag);
        assert!(error.contains("-w"), "{error}");
    }
}

#[test]
fn no_name_is_an_error_that_suggests_the_flag() {
    assert!(generate(Path::new("/"), None, &mut |_| {}).unwrap_err().contains("-w"));
}
```

- [ ] **Step 3: Run `mise exec -- cargo nextest run name::`.** Expected: it doesn't compile, because the `name` types and functions don't exist yet.

- [ ] **Step 4: Implement `name.rs`**

- **`first_name`:** use a stable sort by priority, so providers with the same priority stay in order.
- **`generate`:** remove the flag's extension and check the name before creating `CliFlag`, so an invalid name never reaches the next provider. Pass providers to `first_name` in this order: flag, Cargo, root folder.
- **`Cargo`:** read `package.name` with a small serde struct. A missing `Cargo.toml` gives `None` without a warning. Warn and return `None` if it can't be read or parsed, or if the name isn't valid.
- **Valid names:** use one private function, `fn is_valid(name: &str) -> bool`, for both the flag and Cargo. It rejects blank names, `.`, `..`, slashes of either kind and control characters. On Windows, it also rejects `<>:"|?*` and device names: `CON`, `PRN`, `AUX`, `NUL`, `COM1`–`COM9` and `LPT1`–`LPT9`. To check device names, ignore case, anything after the first `.`, and any spaces just before it.

- [ ] **Step 5: Run `mise exec -- cargo nextest run name::`.** Expected: PASS.

- [ ] **Step 6: Commit**

```bash
git add Cargo.toml Cargo.lock src/main.rs src/name.rs
git commit -m "feat: generate workspace file names from providers"
```

---

### Task 8: Create an ignored workspace file

**Files:**
- Create: `src/create.rs`
- Modify: `src/repo.rs`, `src/main.rs`

**Interfaces:**
- Consumes: `is_missing` (Task 1); `repo.rs` and the test helpers (Task 2); `files::replace` and `files::create_new` (Task 4)
- Produces, in `repo.rs`:
  - `pub fn exclude_file(root: &Path) -> Result<PathBuf, String>`: `common_dir()/info/exclude`
  - `pub fn is_ignored(root: &Path, file_name: &str) -> Result<bool, String>`
- Produces, in `create.rs`: `pub fn create(root: &Path, name: &str, warn: &mut dyn FnMut(String)) -> Result<PathBuf, String>`. `name` has no extension, and it returns the new file's path.

- [ ] **Step 1: Add `mod create;` and write the failing tests in `src/create.rs`**

```rust
fn exclude(repo: &TestRepo) -> PathBuf {
    repo.root.join(".git/info/exclude")
}

fn create_a(root: &Path) -> (Result<PathBuf, String>, Vec<String>) {
    let mut warnings = vec![];
    (create(root, "a", &mut |text| warnings.push(text)), warnings)
}

#[test]
fn creates_an_ignored_file_even_without_an_info_folder() {
    let repo = TestRepo::new();
    let _ = fs::remove_dir_all(repo.root.join(".git/info"));
    let file = repo.root.join("a.code-workspace");
    assert_eq!(create_a(&repo.root), (Ok(file.clone()), vec![]));
    assert_eq!(
        fs::read_to_string(&file).unwrap(),
        "{\n\t\"folders\": [\n\t\t{\n\t\t\t\"path\": \".\"\n\t\t}\n\t],\n\t\"settings\": {}\n}\n"
    );
    assert_eq!(fs::read_to_string(exclude(&repo)).unwrap(), "/a.code-workspace\n");
    assert!(!repo.root.join(".gitignore").exists());
    assert_eq!(git(&repo.root, &["status", "--porcelain"]), "");
}

#[test]
fn a_linked_worktree_uses_the_shared_exclude_file() {
    let repo = TestRepo::new();
    let wt = repo.add_worktree("wt", "wt");
    assert_eq!(create_a(&wt), (Ok(wt.join("a.code-workspace")), vec![]));
    assert!(fs::read_to_string(exclude(&repo)).unwrap().contains("/a.code-workspace\n"));
    assert_eq!(git(&wt, &["status", "--porcelain"]), "");
}

#[test]
fn adds_no_rule_if_gitignore_already_ignores_the_file() {
    let repo = TestRepo::new();
    fs::write(repo.root.join(".gitignore"), "*.code-workspace\n").unwrap();
    let before = fs::read(exclude(&repo)).ok();
    create_a(&repo.root).0.unwrap();
    assert_eq!(fs::read(exclude(&repo)).ok(), before);
    assert_eq!(fs::read_to_string(repo.root.join(".gitignore")).unwrap(), "*.code-workspace\n");
}

#[test]
fn warns_if_another_rule_includes_the_file_again() {
    let repo = TestRepo::new();
    fs::write(repo.root.join(".gitignore"), "!*.code-workspace\n").unwrap();
    for _ in 0..2 {
        let (file, warnings) = create_a(&repo.root);
        assert_eq!(warnings.len(), 1);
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
    assert!(create_a(&repo.root).0.is_err());
    assert!(!repo.root.join("a.code-workspace").exists());
}

#[test]
fn never_overwrites_an_existing_file() {
    let repo = TestRepo::new();
    let file = repo.root.join("a.code-workspace");
    fs::write(&file, "mine").unwrap();
    assert!(create_a(&repo.root).0.is_err());
    assert_eq!(fs::read_to_string(&file).unwrap(), "mine");
}

#[test]
fn keeps_existing_rules_and_line_endings() {
    let rule = "/a.code-workspace";
    assert_eq!(with_rule(b"", rule), b"/a.code-workspace\n");
    assert_eq!(with_rule(b"# \xff\n*.log", rule), b"# \xff\n*.log\n/a.code-workspace\n");
    assert_eq!(with_rule(b"# x\r\n*.log", rule), b"# x\r\n*.log\r\n/a.code-workspace\r\n");
    assert_eq!(with_rule(b"/a.code-workspace\r\n", rule), b"/a.code-workspace\r\n");
}

#[test]
fn escapes_special_characters() {
    assert_eq!(rule_for("we[ird]*?.code-workspace"), r"/we\[ird\]\*\?.code-workspace");
    let repo = TestRepo::new();
    create(&repo.root, "#we[ird]!", &mut |text| panic!("{text}")).unwrap();
    assert_eq!(git(&repo.root, &["status", "--porcelain", "--", "*.code-workspace"]), "");
}
```

- [ ] **Step 2: Run `mise exec -- cargo nextest run create::`.** Expected: it doesn't compile, because `create` doesn't exist yet.

- [ ] **Step 3: Implement the two `repo.rs` functions**

Open the root with `gix::open`. These calls were checked for `is_ignored`:

```rust
let index = repo.index_or_empty()?;
let source = gix::worktree::stack::state::ignore::Source::WorktreeThenIdMappingIfNotSkipped;
let mut stack = repo.excludes(&index, None, source)?;
let ignored = stack.at_path(file_name, None)?.is_excluded();
```

- [ ] **Step 4: Implement `create.rs`**

- **Private functions:** `fn rule_for(file_name: &str) -> String` adds `/` at the start and escapes `\`, `*`, `?`, `[` and `]`. `fn with_rule(existing: &[u8], rule: &str) -> Vec<u8>` works on bytes, uses CRLF if the file already contains it, and doesn't add a line that's already there.
- **`create`:** follow these steps in order, and stop at the first error:
  1. If git doesn't ignore the file, update `info/exclude`. Create its folder if needed. Use `files::replace` if `info/exclude` exists, or `files::create_new` if it doesn't. Skip the write if nothing changed.
  2. If you did step 1, check again. If git still doesn't ignore the file, warn that another ignore rule includes it again.
  3. Create the workspace file with `files::create_new`.

- [ ] **Step 5: Run `mise exec -- cargo nextest run create:: repo::`.** Expected: PASS.

- [ ] **Step 6: Commit**

```bash
git add src/main.rs src/create.rs src/repo.rs
git commit -m "feat: create an ignored workspace file"
```

---

### Task 9: Replace the command line and sync once

**Files:**
- Create: `src/app.rs`, `tests/cli.rs`
- Modify: `src/main.rs`, `src/output.rs`, `Cargo.toml`
- Delete: `src/worktrees.rs`

**Interfaces:**
- Consumes: `check_root`, `Line` and `Stop` (Task 2); `Synced` (Task 3); `sync` and `Target` (Task 4); `VsCode` (Task 5), plus `Window` and `fake` in tests; `choose`, `Choice` and `Selection` (Task 6); `generate` and `without_extension` (Task 7); `create` (Task 8)
- Produces:
  - In `output.rs`: `pub fn print(line: &Line)` and `pub fn print_stop(stop: &Stop)`
  - In `app.rs`:
    - `pub fn prepare(root: &Path, flag: Option<&str>, vscode: &VsCode, print: &mut dyn FnMut(Line)) -> Result<Target, Stop>`: checks the root first, then chooses or creates the file
    - `pub fn report(synced: &Synced, print: &mut dyn FnMut(Line))`: prints changes only, not warnings
    - `pub async fn run_once(root: PathBuf, flag: Option<String>, vscode: VsCode) -> Result<(), Stop>`

- [ ] **Step 1: Add `usage-rs = "7.4.1"`, `smol = "2.0.2"` and `anstream = "1.0.0"`, then `mod app;`**

- [ ] **Step 2: Write the failing tests in `src/app.rs`**

```rust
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
    let open = format!("open    {} in VS Code to see your worktrees", file.display());

    let (target, lines) = prepared(&repo, None, &[]);
    assert_eq!(target.file, file);
    let created = "created main.code-workspace (none found here or open in VS Code)";
    assert_eq!(lines, [info(created.into()), info(open.clone())]);

    let using = "using   main.code-workspace (the only workspace file here)";
    let (_, lines) = prepared(&repo, None, &[Window::Folder(repo.root.clone())]);
    let without = format!("{open} (this folder is open without it)");
    assert_eq!(lines, [info(using.into()), info(without)]);

    let (_, lines) = prepared(&repo, None, &[Window::Workspace(file)]);
    assert_eq!(lines, [info("using   main.code-workspace (open in VS Code)".into())]);
}

#[test]
fn shows_the_full_path_of_an_open_file_stored_elsewhere() {
    let repo = TestRepo::new();
    let file = repo.base.join("all.code-workspace");
    fs::write(&file, r#"{"folders": [{"path": "main"}]}"#).unwrap();
    let (_, lines) = prepared(&repo, None, &[Window::Workspace(file.clone())]);
    assert_eq!(lines, [info(format!("using   {} (open in VS Code)", file.display()))]);
}

#[test]
fn says_when_the_name_flag_was_ignored() {
    let repo = TestRepo::new();
    let (target, _) = prepared(&repo, Some("mine"), &[]);
    assert_eq!(target.file, repo.root.join("mine.code-workspace"));
    let ignored = "ignored -w, because it only names new files".to_owned();
    for (flag, expected) in [("mine", false), ("mine.code-workspace", false), ("other", true), ("a/b", true)] {
        let (_, lines) = prepared(&repo, Some(flag), &[]);
        assert_eq!(lines.contains(&info(ignored.clone())), expected, "{flag}");
    }
}
```

- [ ] **Step 3: Write the failing tests in `tests/cli.rs`**

```rust
mod common;

/// `vscode-worktrees`, with VS Code's data folder pointed at an empty place.
fn command(repo: &TestRepo, dir: &Path, args: &[&str]) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_vscode-worktrees"));
    command.current_dir(dir).args(args);
    for name in ["APPDATA", "HOME", "XDG_CONFIG_HOME"] {
        command.env(name, repo.base.join("no-vscode"));
    }
    command
}

fn vscode_worktrees(repo: &TestRepo, dir: &Path, args: &[&str]) -> (Option<i32>, String, String) {
    let output = command(repo, dir, args).output().unwrap();
    let text = |bytes| String::from_utf8(bytes).unwrap();
    (output.status.code(), text(output.stdout), text(output.stderr))
}

#[test]
fn creates_then_reuses_a_workspace_file() {
    let repo = TestRepo::new();
    repo.add_worktree("wt", "main/.claude/worktrees/wt");
    let (code, out, err) = vscode_worktrees(&repo, &repo.root, &["-w", "mine"]);
    assert_eq!((code, err.as_str()), (Some(0), ""));
    assert!(out.starts_with("created mine.code-workspace") && out.contains("\nopen    "), "{out}");
    assert!(out.ends_with("added   .claude/worktrees/wt\n"), "{out}");
    let text = fs::read_to_string(repo.root.join("mine.code-workspace")).unwrap();
    assert_eq!(text.matches("\"vscode-worktrees-managed\": true").count(), 1);

    let (code, out, _) = vscode_worktrees(&repo, &repo.root, &[]);
    assert_eq!(code, Some(0));
    assert!(out.ends_with("mine.code-workspace is already up to date\n"), "{out}");
}

#[test]
fn explains_where_to_run_it() {
    let repo = TestRepo::new();
    let sub = repo.root.join("sub");
    fs::create_dir(&sub).unwrap();
    for args in [&[][..], &["watch"]] {
        let (code, _, err) = vscode_worktrees(&repo, &sub, args);
        assert_eq!(code, Some(1));
        assert!(err.starts_with("warning: ") && err.contains(&repo.root.display().to_string()), "{err}");
        let (code, _, err) = vscode_worktrees(&repo, &repo.base, args);
        assert_eq!(code, Some(1));
        assert!(err.starts_with("error: "), "{err}");
    }
}

#[test]
fn cannot_choose_between_files_in_either_mode() {
    let repo = TestRepo::new();
    for name in ["a", "b"] {
        fs::write(repo.root.join(format!("{name}.code-workspace")), "{}").unwrap();
    }
    for args in [&[][..], &["watch"]] {
        let (code, _, err) = vscode_worktrees(&repo, &repo.root, args);
        assert_eq!(code, Some(1));
        assert!(err.starts_with("error: can't tell which workspace file to use\n  found: a.code-workspace, b.code-workspace\n"), "{err}");
    }
}

#[test]
fn has_a_version_and_no_worktrees_command() {
    let repo = TestRepo::new();
    let (code, out, _) = vscode_worktrees(&repo, &repo.root, &["--version"]);
    assert_eq!((code, out.trim()), (Some(0), concat!("vscode-worktrees ", env!("CARGO_PKG_VERSION"))));
    assert_eq!(vscode_worktrees(&repo, &repo.root, &["worktrees"]).0, Some(2));
}
```

- [ ] **Step 4: Run `mise exec -- cargo nextest run app:: --bin vscode-worktrees`.** Expected: it doesn't compile, because there's no `prepare`.

- [ ] **Step 5: Implement `app.rs` and the printing functions**

- **`prepare`:** the messages and their order are fixed by the tests. Show just the filename for a file in the root, or its full path if it's stored elsewhere. If `folder_open` is true and the user needs to open the file, add ` (this folder is open without it)` to the `open` line. For an existing file, compare its name with `without_extension(flag)`, ignoring case on Windows. If they differ, print the `ignored -w` line. Send `warn` messages to `print` as `Line::Warning`.
- **`report`:** print a `Line::Info` for each change, in the order `added   <path>`, `marked  <path>`, `removed <path>`.
- **`run_once`:** use `smol::unblock` for both `prepare` and `sync`. Print each line as it comes, then the sync's warnings and its report. If nothing changed, print `<filename> is already up to date`.
- **Printing:** send `Info` to stdout, and everything else to stderr. Use `anstream` so colour is only used in a terminal, and never when `NO_COLOR` is set. `error:` is bold red (`\x1b[1;31m`), and `warning:` is bold yellow (`\x1b[1;33m`).

- [ ] **Step 6: Replace `main.rs`'s command line, and delete `src/worktrees.rs`**

This form of the `usage-rs` types was checked:

```rust
/// Keeps a VS Code workspace file in step with the repo's git worktrees.
#[derive(Cli)]
#[usage(bin = "vscode-worktrees", version = "0.0.1")]
struct Cli {
    /// Name for a new workspace file
    #[usage(short = 'w', long, global)]
    workspace: Option<String>,
    #[usage(subcommand)]
    command: Option<Commands>,
}

#[derive(Subcommands)]
enum Commands {
    /// Sync now, then every 30 seconds until Ctrl+C
    Watch(Watch),
}

#[derive(Args)]
struct Watch {}
```

`main` uses `Cli::parse()` (which exits with code 2 for bad arguments), `env::current_dir()` as the root, `VsCode::detect()` and `smol::block_on`. If there's a `Stop`, print it and return `ExitCode::FAILURE`. Until Task 10, `watch` does its startup checks with `prepare`, then returns `Stop::Error("watch mode isn't built yet")`.

- [ ] **Step 7: Run `mise run test`.** Expected: all tests PASS.

- [ ] **Step 8: Commit**

```bash
git add -A Cargo.toml Cargo.lock src tests
git commit -m "feat: choose or create a workspace file and sync it once"
```

---

### Task 10: Watch mode and docs

**Files:**
- Create: `src/watch.rs`
- Modify: `src/app.rs`, `src/main.rs`, `Cargo.toml`, `tests/cli.rs`, `CLAUDE.md`

**Interfaces:**
- Consumes: `Line` and `Stop` (Task 2); `Synced` (Task 3); `sync`, `SyncError` and `Target` (Task 4); `VsCode` (Task 5); `prepare` and `report` (Task 9)
- Produces, in `watch.rs`:
  - `#[derive(Clone, Copy)] pub struct Timing { pub interval: Duration, pub recheck: Duration }`
  - `pub const TIMING: Timing`: 30 seconds and 1 second
  - The loop:
    ```rust
    pub async fn watch<S>(
        sync: S,
        stop: smol::channel::Receiver<()>,
        timing: Timing,
        print: &mut dyn FnMut(Line),
    ) -> Result<(), SyncError>
    where
        S: Fn() -> Result<Synced, SyncError> + Clone + Send + 'static;
    ```
- Produces, in `app.rs`: `pub async fn run_watch(root: PathBuf, flag: Option<String>, vscode: VsCode) -> Result<(), Stop>`

- [ ] **Step 1: Add `ctrlc = "3.5.3"` and `mod watch;`, then write the failing tests in `src/watch.rs`**

```rust
const FAST: Timing = Timing { interval: Duration::from_millis(1), recheck: Duration::from_millis(1) };

type Outcome = Result<Synced, SyncError>;

/// Plays back `outcomes`, then stops. Also returns how many of them were used.
fn run(outcomes: Vec<Outcome>) -> (Result<(), SyncError>, Vec<Line>, usize) {
    let total = outcomes.len();
    let queue = Arc::new(Mutex::new(VecDeque::from(outcomes)));
    let (send, stop) = smol::channel::bounded(1);
    let sync = {
        let queue = queue.clone();
        move || {
            let mut queue = queue.lock().unwrap();
            let next = queue.pop_front().expect("synced after being told to stop");
            if queue.is_empty() {
                let _ = send.try_send(());
            }
            next
        }
    };
    let mut lines = vec![];
    let result = smol::block_on(watch(sync, stop, FAST, &mut |line| lines.push(line)));
    let used = total - queue.lock().unwrap().len();
    (result, lines, used)
}

fn quiet() -> Outcome {
    Ok(Synced::default())
}
fn failed() -> Outcome {
    Err(SyncError::Failed("bad file".into()))
}
fn missing() -> Outcome {
    Err(SyncError::FileMissing("f".into()))
}
fn warned(text: &str) -> Outcome {
    Ok(Synced { warnings: vec![text.into()], ..Synced::default() })
}

#[test]
fn a_failed_first_sync_exits() {
    for first in [failed(), missing()] {
        let (result, lines, used) = run(vec![first.clone(), quiet()]);
        assert_eq!((result, lines, used), (first.map(|_| ()), vec![], 1));
    }
}

#[test]
fn later_failures_warn_once_then_say_when_syncing_works_again() {
    let (result, lines, _) = run(vec![quiet(), failed(), failed(), quiet(), failed(), quiet()]);
    let warning = Line::Warning("sync failed, will try again: bad file".into());
    let again = Line::Info("syncing works again".into());
    assert_eq!(result, Ok(()));
    assert_eq!(lines, [warning.clone(), again.clone(), warning, again]);
}

#[test]
fn a_briefly_missing_file_is_fine_but_a_deleted_one_exits() {
    assert_eq!(run(vec![quiet(), missing(), quiet(), quiet()]), (Ok(()), vec![], 4));
    let (result, _, used) = run(vec![quiet(), missing(), missing(), quiet()]);
    assert_eq!((result, used), (missing().map(|_| ()), 3));
}

#[test]
fn a_deleted_root_exits() {
    let gone = SyncError::RootMissing("r".into());
    let (result, _, used) = run(vec![quiet(), Err(gone.clone()), quiet()]);
    assert_eq!((result, used), (Err(gone), 2));
}

#[test]
fn prints_changes_and_only_new_warnings() {
    let added = Ok(Synced { added: vec!["a".into()], ..Synced::default() });
    let (_, lines, _) = run(vec![added, warned("w"), warned("w"), failed(), warned("w"), quiet(), warned("w")]);
    let warning = Line::Warning("w".into());
    assert_eq!(lines, [
        Line::Info("added   a".into()),
        warning.clone(),
        Line::Warning("sync failed, will try again: bad file".into()),
        Line::Info("syncing works again".into()),
        warning,
    ]);
}

#[test]
fn stopping_lets_a_sync_finish_and_interrupts_the_wait() {
    let finished = Arc::new(AtomicBool::new(false));
    let (send, stop) = smol::channel::bounded(1);
    let sync = {
        let finished = finished.clone();
        move || {
            let _ = send.try_send(());
            std::thread::sleep(Duration::from_millis(50));
            finished.store(true, Ordering::SeqCst);
            quiet()
        }
    };
    let hour = Timing { interval: Duration::from_secs(3600), ..FAST };
    let started = Instant::now();
    assert_eq!(smol::block_on(watch(sync, stop, hour, &mut |_| {})), Ok(()));
    assert!(finished.load(Ordering::SeqCst));
    assert!(started.elapsed() < Duration::from_secs(10));
}

#[test]
fn checks_every_30_seconds() {
    assert_eq!((TIMING.interval, TIMING.recheck), (Duration::from_secs(30), Duration::from_secs(1)));
}
```

- [ ] **Step 2: Add this failing test to `tests/cli.rs`**

```rust
#[cfg(unix)]
#[test]
fn ctrl_c_stops_watch_mode_successfully() {
    let repo = TestRepo::new();
    repo.add_worktree("wt", "wt");
    let mut child = command(&repo, &repo.root, &["watch"]).stdout(Stdio::piped()).spawn().unwrap();
    let mut lines = BufReader::new(child.stdout.take().unwrap()).lines();
    assert!(lines.any(|line| line.unwrap().starts_with("added ")));
    Command::new("kill").args(["-INT", &child.id().to_string()]).status().unwrap();
    assert!(child.wait().unwrap().success());
}
```

- [ ] **Step 3: Run `mise exec -- cargo nextest run watch::`.** Expected: it doesn't compile, because the `watch` function doesn't exist yet.

- [ ] **Step 4: Implement `watch`**

- **Running a sync:** await each `smol::unblock(sync.clone())` by itself. Never race it against `stop`, so a sync always finishes.
- **Waiting:** use `smol::future::or` to wait for either `stop` or a `smol::Timer`. Listen for `stop` first, so it wins if both are ready. The wait starts after the sync ends. A stop ends either wait and returns `Ok(())`.
- **First sync:** return any error.
- **Later syncs:** return `RootMissing` straight away. For `FileMissing`, wait for `recheck`, then sync again. If the file is still missing, return that error; otherwise, handle the new result as usual. For `Failed`, print the warning only if its text differs from the last failure. After the next successful sync, print `syncing works again` and clear the saved failure.
- **Successful syncs:** print warnings that weren't in the last successful sync, then use `app::report`. Failed syncs don't change the saved warnings.

- [ ] **Step 5: Add `run_watch` and connect it to the `watch` command**

Set up Ctrl+C before `prepare`: create a `bounded(1)` channel, and have `ctrlc::set_handler` call `try_send(())` on it. If that setup fails, return a `Stop::Error`. Run `prepare` with `smol::unblock`, then call `watch` with `sync(&target)` and `TIMING`. Turn a `SyncError` into a `Stop::Error` using its `Display` text. Remove the placeholder from Task 9.

- [ ] **Step 6: Run `mise run test`.** Expected: all tests PASS. The Ctrl+C test only runs on Unix.

- [ ] **Step 7: Update `CLAUDE.md`**

- **What this is:** `vscode-worktrees` finds or creates a workspace file for the repo it's run in, then syncs the repo's worktrees into it, once or every 30 seconds (`vscode-worktrees watch`).
- **How it works:** replace the first line with a short version of this plan's File Structure table. Then replace the rules with these:
  - Git, read through `gix` and never the CLI, decides what's a worktree. Never scan directories to find them. Don't use `is_prunable()`, because it treats a failed read as gone. Failed reads never remove entries.
  - It must run from the top of a checkout. It uses the file VS Code has open for that folder, then the only one there, or creates one. If it can't tell which to use, it stops with an error. Linked worktree roots have no special handling yet.
  - VS Code's window list comes from `storage.json`, which can be out of date, and only counts if VS Code is running.
  - Live worktrees' entries get `"vscode-worktrees-managed": true`. Once the worktree is gone, a marked entry is removed wherever it is, unless it's live in another repo. Entries directly under the main checkout's `.claude/worktrees/`, and worktrees git lists as gone, don't need the marker. All other folders belong to the user.
  - It only edits the workspace file and, when creating one, the repo's shared `info/exclude`. It never changes `.gitignore` or any worktree.
  - Keep the existing JSONC/CST rule. Add that a one-line entry is marked through its raw `path` value, because `append` would reformat it.
  - Compare paths with `Place`, and never write canonical paths.
  - Blocking work runs through `smol::unblock`. Only the watch loop and the code that starts each mode are async.
  - Tests never use real VS Code data or real workspace files.
- **Tasks:** change the `run` row to `sync once with vscode-worktrees; args after -- go to it (such as watch)`.

- [ ] **Step 8: Run the final checks**

Run `mise run fmt`, `mise run lint`, `mise run test` and `git diff --check`. Expected: no Clippy `correctness` errors, no dead-code warnings, all tests PASS, and no whitespace errors. Report any other warnings instead of silencing them.

Then try the built program in a new temporary repo, never this repo or PCPanel-rs. Set `APPDATA`, `HOME` and `XDG_CONFIG_HOME` to an empty temporary folder. Run `vscode-worktrees watch`, add a worktree outside `.claude/worktrees/`, and check that its marked entry appears within about 30 seconds. Remove it with `git worktree remove`, and check that the entry goes away. On Windows, ask the user to press Ctrl+C in a real terminal and confirm that it exits with code 0, since no automated test covers that. If they can't check, say it wasn't tested.

- [ ] **Step 9: Commit**

```bash
git add Cargo.toml Cargo.lock CLAUDE.md src tests
git commit -m "feat: add watch mode"
```
