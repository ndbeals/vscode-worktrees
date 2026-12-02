# Integration Tests, `-w` and `--interval` Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Let `-w` choose or create a workspace file, add `vscode-worktrees watch --interval`, and test the common ways to use the real program on Windows, Linux and macOS, including in CI.

**Architecture:** `-w` gets its own path through `choose.rs` that never uses `VsCode`, so removing that code later won't affect it. `tests/cli.rs` becomes one test program with several modules: shared helpers run `vscode-worktrees`, press Ctrl+C and check whole files, and `rstest` makes each combination its own test.

**Tech Stack:** Rust 1.100.0, `usage-rs` 7.4.1, `rstest` 0.29.1, `windows-sys` 0.61.2 (Windows tests only), cargo-nextest, GitHub Actions.

**Spec:** `docs/superpowers/specs/2026-12-01-integration-tests-design.md`. Read it with this plan, along with `CLAUDE.md`.

## Global Constraints

- Work in a new worktree from `main` at `4a79fbd` or later. The spec and this plan aren't committed. Before Task 1, **move** both into the worktree and commit them there as `docs: design and plan integration tests`. Copies left in the main checkout would block the merge.
- Commit locally and never push. Never run `vscode-worktrees` in this repo. Tests only use temporary repos, never real VS Code data, and never `--install`.
- With `-w`, never read VS Code's data. Without it, choosing a file doesn't change.
- `--interval` is a `watch` flag in whole seconds, from 1 to 4294967295, with a default of 30. Bad values exit with code 2 and plain text.
- Tests of git changes use `--interval 3600`. Only deleting by hand or changing only the workspace file while `vscode-worktrees` runs uses `--interval 1`.
- Every wait in watch tests has a 60-second limit. Check JSON events and error codes, not message text, except in tests of the text. The only log that tests wait for is `sync finished`.
- There are exactly 64 startup combinations and 36 watch combinations, and each is its own test.
- `unsafe` code only goes in `tests/cli/ctrl_c.rs`, with a `// SAFETY:` comment on every block.
- If a test shows a bug in `vscode-worktrees`, or the Ctrl+C trial fails, stop and ask the user. Never weaken or skip a test to make it pass.
- **Tasks 5 and 6 are written in parallel, as the user asked.** Each has its own worktree, starting from Task 4's reviewed commit. Only check that the code compiles there: don't run any tests. Once both are combined in the main feature worktree, Task 5's tests run first, then Task 6's. Each task is reviewed after its tests have run.
- **Only test what's new until Task 7, as the user asked.** Before each commit, run `mise run fmt` and only the tests that the task adds or changes. Don't run the full suite, lint or release builds. Reviewers don't run them either. Task 7 runs everything.

## Review Focus

1. **Running `vscode-worktrees -w new` twice:** the first run creates the file, and the second uses it (Task 1).
2. **A name with a dot:** `-w my.repo` matches `my.repo.code-workspace`, but `-w my` doesn't (Task 1).
3. **A folder called `x.code-workspace`:** `-w x` gives `vscode_worktrees::create::file`, and the folder isn't changed (Task 1).
4. **A workspace file that's a link to another one:** `-w` uses the link it names, not its target (Task 1, Unix).
5. **The longest interval:** `--interval 4294967295` doesn't overflow, and still stops straight away (Task 2).

## Files

| File | Change |
|---|---|
| `src/workspace/choose.rs` | Add `choose_named` and `Choice::Named`, and update the error help |
| `src/workspace/name.rs` | Add `flag_name`, so `-w` can be checked first |
| `src/app.rs` | Choose with or without `-w`, and remove `report_ignored_flag` |
| `src/ui/event.rs` | Add `Reason::Named` and `Created.named`, and remove `FlagIgnored` |
| `src/cli.rs`, `src/commands/watch.rs`, `src/watch.rs`, `src/system/git_watch.rs` | Help text and `--interval` |
| `tests/cli.rs` → `tests/cli/main.rs` | The existing tests, and the list of modules |
| `tests/cli/program.rs` | Running `vscode-worktrees`, and reading its output |
| `tests/cli/ctrl_c.rs` | Pressing Ctrl+C on each system |
| `tests/cli/watching.rs` | Running `vscode-worktrees` in the background, with time limits |
| `tests/cli/workspace.rs` | Workspace files, and whole-file checks |
| `tests/cli/startup.rs` | The 64 combinations, running outside a repo, and names |
| `tests/cli/once.rs` | One-off runs, and existing files and worktrees |
| `tests/cli/watch.rs` | The 36 combinations, and other watch tests |
| `.github/workflows/test.yml` | CI on all three systems |

`tests/common/mod.rs` doesn't change. Unit tests include it too, so it can't use `CARGO_BIN_EXE_vscode-worktrees`.

---

### Task 1: `-w` chooses or creates a file

**Files:**
- Modify: `src/workspace/{choose,name}.rs`, `src/app.rs`, `src/ui/event.rs`, `src/cli.rs`
- Test: unit tests in those files, and `tests/cli.rs`
- Docs: `CLAUDE.md`, `docs/superpowers/specs/2026-11-30-{workspace-discovery-and-watch,output-errors-and-logging}-design.md`, `docs/superpowers/specs/2026-12-01-event-messages-design.md`

**Interfaces:**
- Consumes: `files_in_root(&Path) -> Result<Vec<PathBuf>>`, `Place::same`, `create(&Path, &str) -> Result<PathBuf>`
- Produces: `pub fn choose_named(root: &Path, name: &str) -> Result<Selection>` and `Choice::Named(PathBuf)`; `pub fn flag_name(flag: &str) -> Result<&str>`, which returns the name without its extension or `vscode_worktrees::name::invalid`; `Reason::Named`; `Event::Created { name, file, named: bool }`

- [ ] **Step 1: Write the failing unit tests**

In `choose.rs`:

```rust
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
```

Also check that the help for `several_found` and `several_open` contains `-w <name>`.

In `app.rs`, replace `says_when_the_name_flag_was_ignored` with `the_name_flag_decides_whatever_is_open`. Use a repo with `a` and `b` workspace files, both open in the fake VS Code:
- `-w mine` sends exactly `Created { named: true, … }` and `Open { folder_open: false, … }`.
- `-w mine.code-workspace`, then `-w a`, each sends exactly `Using { reason: Reason::Named, … }` and `Open { folder_open: false, … }` for its own file.
- `-w a/b` gives `vscode_worktrees::name::invalid`, and the workspace files stay the same.

Also in `app.rs`, `a_folder_with_the_flags_name_is_left_alone` creates a folder called `x.code-workspace` containing a file. `-w x` gives `vscode_worktrees::create::file`, and the file is still there. Existing tests expect `named: false` without `-w`.

In `event.rs`, remove `ignored` from `events()`, set `named: false` in the existing `created` row, and add:

| Event | Message | JSON, without `timestamp` and `message` |
|---|---|---|
| `using(Reason::Named)` | `a.code-workspace (chosen with -w)` | `{"event":"using","file":FILE,"reason":"named"}` |
| `Created { named: true, … }` | `a.code-workspace (named with -w)` | `{"event":"created","file":FILE}` |

- [ ] **Step 2: Update and add tests in `tests/cli.rs`**

- `creates_then_reuses_a_workspace_file` expects `created mine.code-workspace (named with -w)`.
- Rename `says_what_it_removed_and_which_name_it_ignored` to `says_what_it_removed`. Its last run has no `-w`, and its output has no `ignored` line.
- Add:

```rust
#[test]
fn running_twice_with_a_new_name_creates_then_uses_it() {
    let repo = repo_with_two_files();
    for (event, reason) in [("created", Value::Null), ("using", "named".into())] {
        let (code, out, err) = vscode_worktrees(&repo, &repo.root, &["-w", "new", "--json"]);
        assert_eq!((code, err.as_str()), (Some(0), ""));
        let first = &json_lines(&out)[0];
        assert_eq!(first["event"], event);
        assert_eq!(first["reason"], reason);
        let file = first["file"].as_str().unwrap();
        assert!(file.ends_with("new.code-workspace"), "{file}");
    }
}
```

- [ ] **Step 3: Check that the tests fail**

Run: `mise exec -- cargo nextest run choose:: app:: event:: says_what_it_removed creates_then_reuses running_twice`
Expected: it doesn't compile, because `choose_named`, `Choice::Named`, `Reason::Named` and `Created.named` don't exist.

- [ ] **Step 4: Make the change**

- **`flag_name`:** move the `-w` check out of `generate`, which now calls this. Keep `CliFlag` as a provider. It's tried first, so `Cargo.toml` isn't read.
- **`choose_named`:** use `files_in_root`, and log `chose workspace file` like `choose` does.
  1. Return the file whose whole filename is exactly `<name>.code-workspace`.
  2. Otherwise, check that path with `fs::metadata`. If it's missing, return `Choice::Create`. Any other error is `ChooseError::Unreadable`.
  3. If it exists, return the listed file that `Place::same` matches, with its name as it's written on disk. If there isn't one, return `Choice::Create`. `create` never overwrites, so it then gives an error.
- **`prepare`:** after `check_root`, call `flag_name`. With `-w`, call `choose_named`. Otherwise, call `choose`. `Choice::Named` sends `Using` and then `Open`. `named` is whether there's a `-w` value.
- Remove `report_ignored_flag` and `Event::FlagIgnored`.
- **Help for `-w`:** `Workspace file to use, or to create if there's no match`.
- **Error help:** for `several_found`, use `choose one with -w <name>, open the one you want in VS Code, or keep only one of these here:\n{files}`. For `several_open`, start with `choose one in this folder with -w <name>, or keep only one of these open in VS Code:\n{files}`, and keep its note.

- [ ] **Step 5: Update the docs**

- **`CLAUDE.md`:** `-w` chooses or creates a file. It's checked before any VS Code code and never uses it, and names follow the disk's case rules. VS Code's windows only matter without `-w`.
- **Discovery design:** the `-w` paragraph, the table of choices, and the notes on invalid names and error help.
- **Output design:** remove `flag_ignored` and the `ignored` type, and add the `named` reason and new error help.
- **Event messages design:** replace the `ignored` line with the two new messages. Say that this later change removed an event and added a `reason` value.

- [ ] **Step 6: Run the command from Step 3 again, with `name::` added.** Expected: all of these tests pass.

- [ ] **Step 7: Commit** as `feat!: let -w choose existing workspace files`, with this footer: `BREAKING CHANGE: the flag_ignored event is gone, because -w is never ignored`.

---

### Task 2: `vscode-worktrees watch --interval`

**Files:**
- Modify: `src/commands/watch.rs`, `src/watch.rs`, `src/cli.rs`, `src/system/git_watch.rs`
- Test: unit tests in `src/cli.rs` and `src/watch.rs`, and `tests/cli.rs`
- Docs: `CLAUDE.md`, and the discovery and dispatch designs

**Interfaces:**
- Produces: `Watch { pub interval: NonZeroU32 }`, and `pub fn timing(interval: Duration) -> Timing` in `src/watch.rs`, which replaces `TIMING` and keeps `settle` at 500 ms and `recheck` at 1 s

- [ ] **Step 1: Write the failing tests**

In `src/cli.rs`:

```rust
#[test]
fn the_timer_is_30_seconds_by_default() {
    for (args, expected) in [(&["watch"][..], 30), (&["watch", "--interval", "5"], 5)] {
        let args: Vec<_> = args.iter().map(std::ffi::OsStr::new).collect();
        let Some(Commands::Watch(watch)) = Cli::parse_from(&args).unwrap().command else {
            panic!("{args:?} isn't watch");
        };
        assert_eq!(watch.interval.get(), expected);
    }
}
```

In `src/watch.rs`, `the_longest_interval_still_stops` passes `timing(Duration::from_secs(u32::MAX.into()))` to `watch`. Its first sync returns `Ok(quiet())`, and another thread sends to `stop` 50 ms after that sync. `watch` returns `Ok(())` after exactly one sync, in under 10 seconds.

In `tests/cli.rs`:

```rust
#[test]
fn bad_intervals_are_bad_arguments() {
    let repo = TestRepo::new();
    for args in [
        &["watch", "--interval", "0"][..],
        &["watch", "--interval=-1"],
        &["watch", "--interval", "1.5"],
        &["watch", "--interval", "soon"],
        &["watch", "--interval", "4294967296"],
        &["watch", "--json", "--interval", "0"],
        &["--interval", "5"],
        &["sync", "--interval", "5"],
        &["--interval", "5", "watch"],
    ] {
        let (code, out, err) = vscode_worktrees(&repo, &repo.root, args);
        assert_eq!((code, out.as_str()), (Some(2), ""), "{args:?}");
        assert!(serde_json::from_str::<Value>(&err).is_err(), "{err}");
    }
    assert!(!repo.root.join("main.code-workspace").exists());

    let (code, out, _) = vscode_worktrees(&repo, &repo.base, &["watch", "--help"]);
    assert_eq!(code, Some(0));
    assert!(out.contains("--interval <SECONDS>"), "{out}");
    let after = out.split_once("--interval").unwrap().1;
    assert!(after.contains("default: 30"), "{out}");
}
```

If `usage-rs` shows the default differently, only change the text this expects. The help must still show 30 as the default.

- [ ] **Step 2: Run `mise exec -- cargo nextest run the_timer_is_30 the_longest_interval bad_intervals`.** Expected: it doesn't compile, because `Watch::interval` and `timing` don't exist.

- [ ] **Step 3: Make the change**

- Add `#[usage(long, value_name = "SECONDS", default = "30")] pub interval: NonZeroU32` to `Watch`, described as `Longest wait between syncs, in seconds`. It isn't global. `NonZeroU32` rejects all of the bad values above.
- Pass `timing(Duration::from_secs(self.interval.get().into()))` to `watch`.
- `watch`'s description is now `Sync when worktrees change, and on a timer, until Ctrl+C`. The help for `vscode_worktrees::watch::unavailable` is now `note: vscode-worktrees still syncs on its timer`.

- [ ] **Step 4: Update the docs.** In `CLAUDE.md`, describe `--interval` and its default, and say that it only works after `watch`. Keep the reason for the timer. In the discovery design, update the goal, the non-goal about a setting for the timer, and the watch mode rules. In the dispatch design, update `watch`'s description. Then run `git grep -n "30 seconds"` and fix anything that says the timer is always 30 seconds.

- [ ] **Step 5: Run the command from Step 2 again.** Expected: all three tests pass.

- [ ] **Step 6: Commit** as `feat: add --interval to watch mode`.

---

### Task 3: Ctrl+C on every system, and running watch mode in tests

**Files:**
- Move: `tests/cli.rs` → `tests/cli/main.rs`, with `git mv`
- Create: `tests/cli/{program,ctrl_c,watching}.rs`
- Modify: `Cargo.toml`, `Cargo.lock`, `CLAUDE.md`

**Interfaces:**
- Consumes: `--interval` from Task 2
- Produces:

```rust
// program.rs: moved from tests/cli.rs and made `pub`, otherwise unchanged
// command, isolated, vscode-worktrees, run, without_times, has_escape, json_lines

// ctrl_c.rs: the same functions on every system
pub fn prepare(command: &mut Command);
pub fn press_ctrl_c(child: &Child);

// watching.rs
pub const LIMIT: Duration = Duration::from_secs(60);

/// A running program. Dropping it kills it and waits for it to exit.
pub struct Running { /* private */ }
impl Running {
    /// Calls `ctrl_c::prepare`, then reads stdout and stderr on their own threads.
    pub fn spawn(command: Command) -> Running;
    pub fn next_out(&mut self) -> String;
    pub fn next_err(&mut self) -> String;
    pub fn is_running(&mut self) -> bool;
    pub fn press_ctrl_c(&self);
    /// Waits for it to exit. Returns its exit code and all of its stdout and stderr, including
    /// lines that were already read.
    pub fn finish(self) -> (Option<i32>, String, String);
}

/// `vscode-worktrees watch --json -v --interval <interval> <args>`, run in the repo's root.
pub struct Watching(Running);
impl Watching {
    /// Also waits for the first sync to finish.
    pub fn start(repo: &TestRepo, args: &[&str], interval: u32) -> Watching;
    /// Waits for the next unread `sync finished` log.
    pub fn wait_for_sync(&mut self);
    /// Returns the next unread event with this name, skipping others.
    pub fn wait_for(&mut self, event: &str) -> Value;
    /// Returns the next unread report with this code, skipping others.
    pub fn wait_for_report(&mut self, code: &str) -> Value;
    /// Waits for it to exit by itself.
    pub fn finish(self) -> Ended;
    /// Presses Ctrl+C. Checks for exit code 0, and that `stopped` is the last event.
    pub fn stop(self) -> Ended;
}

/// Everything from the whole run, including what was already read.
pub struct Ended {
    pub code: Option<i32>,
    pub events: Vec<Value>,
    pub reports: Vec<Value>,
    /// How many `sync finished` logs there were.
    pub syncs: usize,
}
impl Ended {
    pub fn assert_no_reports(&self);
    /// Only allows the warnings `vscode_worktrees::repo::unreadable`, if there's also a `recovered` event, and
    /// `vscode_worktrees::sync::worktree_unknown`, only on Windows.
    pub fn assert_only_brief_failures(&self);
}
```

All waits share `LIMIT`. If one reaches it, or the output ends first, it panics with everything read so far. Reports have `severity` and logs have `level`. The text `sync finished` is only in `watching.rs`. Create the `TestRepo` before its `Running` or `Watching`, so that `vscode-worktrees` is stopped before the repo is deleted.

- [ ] **Step 1: Move the tests.** Run `mkdir tests/cli`, then `git mv tests/cli.rs tests/cli/main.rs`. Use `#[path = "../common/mod.rs"] mod common;`, and move the helpers into `program.rs`. Run `mise exec -- cargo nextest list --test cli` before and after the move. Expected: it compiles, and both lists have the same tests.

- [ ] **Step 2: Add the Windows test dependency**

```toml
[target.'cfg(windows)'.dev-dependencies]
windows-sys = { version = "0.61.2", features = ["Win32_System_Console", "Win32_System_Threading"] }
```

- [ ] **Step 3: Write `Running` and the trial tests**

Add both tests to `tests/cli/ctrl_c.rs`. The first replaces the Unix-only `ctrl_c_stops_watch_mode_successfully`. It doesn't use `--json`, so it also checks the text.

```rust
#[test]
fn ctrl_c_stops_watch_mode_successfully() {
    let repo = TestRepo::new();
    repo.add_worktree("wt", "wt");
    let mut program = Running::spawn(command(&repo, &repo.root, &["watch"]));
    while !without_times(&program.next_out()).starts_with("added ") {}
    program.press_ctrl_c();
    let (code, out, err) = program.finish();
    assert_eq!((code, err.as_str()), (Some(0), ""));
    assert!(without_times(&out).ends_with("stopped watch ended, exiting\n"), "{out}");
}

/// Shows that `press_ctrl_c` sends a real Ctrl+C. Ctrl+Break would still stop this.
#[cfg(windows)]
#[test]
fn an_ignored_ctrl_c_does_not_stop_the_program() {
    let repo = TestRepo::new();
    repo.add_worktree("wt", "wt");
    let mut program = Running::spawn_ignoring_ctrl_c(command(&repo, &repo.root, &["watch"]));
    while !without_times(&program.next_out()).starts_with("added ") {}
    program.press_ctrl_c();
    std::thread::sleep(Duration::from_secs(2));
    assert!(program.is_running());
}
```

`Running::spawn_ignoring_ctrl_c` is Windows-only. It calls `prepare`, then replaces the flags with `CREATE_NO_WINDOW | CREATE_NEW_PROCESS_GROUP`. The new process group makes only that process ignore Ctrl+C, so it can't affect other tests. Nothing else uses that flag.

- [ ] **Step 4: Write `ctrl_c.rs`**

- **Linux and macOS:** `prepare` does nothing. `press_ctrl_c` runs `kill -INT <pid>` and checks that it succeeded.
- **Windows `prepare`:** call `SetConsoleCtrlHandler(None, 0)` and check that it worked, then set `creation_flags(CREATE_NO_WINDOW)`.
- **Windows `press_ctrl_c`:** run `env::current_exe()` with `--exact ctrl_c::send_ctrl_c_in_child --ignored --nocapture`, `CREATE_NO_WINDOW`, and the process ID in `VSCODE_WORKTREES_TEST_CTRL_C`. Wait up to `LIMIT`, killing it if it takes longer. Check that it succeeded **and** printed `sent Ctrl+C`. The test runner also succeeds if the name doesn't match any test.
- **`send_ctrl_c_in_child`:** this is `#[ignore = "only for press_ctrl_c"]`, and returns if the variable isn't set. It calls the functions below in order. If one returns 0, it panics with `io::Error::last_os_error()` and doesn't call the rest. Then it prints `sent Ctrl+C`.
  1. `FreeConsole()`
  2. `AttachConsole(pid)`
  3. `SetConsoleCtrlHandler(None, 1)`
  4. `GenerateConsoleCtrlEvent(CTRL_C_EVENT, 0)`

Turn off `unsafe_code`'s lint only for this file, with `#![allow(unsafe_code)]` at the top.

- [ ] **Step 5: Try it, and stop if it fails**

Run each of these on Windows, 5 times:
- `mise exec -- cargo nextest run --test cli ctrl_c`
- `mise exec -- cargo test --test cli ctrl_c`

Expected: both tests pass every time, and neither command is interrupted. Then check in PowerShell that `Get-Process vscode-worktrees -ErrorAction Ignore` doesn't show any processes started by the tests. **If anything fails, stop and ask the user. Don't switch to another approach.**

- [ ] **Step 6: Write `Watching`, and use it in the existing watch tests**

- `watch_mode_syncs_soon_after_worktrees_change` uses `Watching::start(&repo, &[], 3600)`. Keep its three events and its check that `.git/worktrees` is gone. Replace the 20-second check with `stop()` and `assert_no_reports()`.
- `quiet_watch_prints_nothing_to_stdout` runs on every system and uses `Running`. Keep its three sets of arguments and its checks. Wait for the warning with `next_err()`, which comes after the write, then read the file once. On Windows, reading the file while it's being replaced can make the replacement fail.
- Keep `#[cfg(unix)]` on `prints_a_completion_script_after_its_folder_is_deleted`.

- [ ] **Step 7: Update `CLAUDE.md`.** List the new test files. Explain how the tests press Ctrl+C, why each `vscode-worktrees` has its own console, and why `prepare` turns Ctrl+C back on. Add the rules for `--interval` in tests, waiting for `sync finished`, and the time limit.

- [ ] **Step 8: Run `mise exec -- cargo nextest run --test cli ctrl_c watch_mode_syncs quiet_watch`.** Expected: all of these tests pass. Both tests that press Ctrl+C also run on Windows.

- [ ] **Step 9: Commit** as `test: press Ctrl+C on every system`.

---

### Task 4: Starting up

**Files:**
- Create: `tests/cli/{workspace,startup}.rs`
- Create: `tests/cli/{once,watch}.rs`, with only a module doc comment in each, for Tasks 5 and 6
- Modify: `tests/cli/main.rs`, `Cargo.toml`, `Cargo.lock`, `CLAUDE.md`

**Interfaces:**
- Consumes: `vscode-worktrees`, `json_lines`, `command`, `Running`, `Watching`, `Ended` and `LIMIT` from Task 3
- Produces, in `workspace.rs`:

```rust
#[derive(Clone, Copy)]
pub enum Base { New, Existing }

/// The whole file, with these managed entries at the end of `folders`.
pub fn text(base: Base, entries: &[String]) -> String;
/// Writes `text(Base::Existing, &[])` to `<name>.code-workspace` in the root, and returns its path.
pub fn write_existing(repo: &TestRepo, name: &str) -> PathBuf;
/// The path git gives for this worktree. Call it before deleting the worktree.
pub fn listed_path(repo: &TestRepo, worktree: &Path) -> String;
/// Checks the whole file. The managed entries can be in any order.
pub fn assert_text(file: &Path, base: Base, entries: &[String]);
/// Every workspace file in `dir`, by filename, with its bytes.
pub fn workspace_files(dir: &Path) -> BTreeMap<String, Vec<u8>>;

#[derive(Clone, Copy, PartialEq)]
pub enum Delete { Git, ByHand }

/// `Git` runs `git worktree remove`. `ByHand` deletes the folder, and keeps trying until `LIMIT`.
/// A missing folder counts as deleted.
pub fn delete_worktree(repo: &TestRepo, worktree: &Path, how: Delete);
```

Tasks 5 and 6 use `Delete` and `delete_worktree`. Until then, `workspace.rs` can have a temporary `#![allow(dead_code)]`, which Task 6 removes.

- `listed_path` reads `git worktree list --porcelain`. It matches the folder's name, which must be unique in each test, because the rest of the path can be written in two ways.
- `assert_text` sorts the expected entries by where each quoted path first appears in the file. Then it compares the whole text with `assert_eq!`, so missing, extra and repeated entries all fail.
- A managed entry is `{`, `"path": "<path>",`, `"vscode-worktrees-managed": true` and `}` on separate lines, indented with tabs like the `"."` entry below. `Base::New` is `NEW_FILE` from `src/workspace/create.rs`, copied into the tests. `Base::Existing` is this, with tabs and a final newline:

```jsonc
{
	"folders": [
		// my own comment
		{ "path": "../notes", "name": "My notes" },
		{
			"path": "."
		}
	],
	"settings": { "editor.tabSize": 3 }
}
```

- [ ] **Step 1: Add `rstest = { version = "0.29.1", default-features = false }`** to `[dev-dependencies]`.

- [ ] **Step 2: Write `workspace.rs` and the 64 combinations**

```rust
#[derive(Clone, Copy, PartialEq)]
enum Mode { Once, Watch }

enum Expected {
    /// `None` is the package's name, or the folder's if there's no `Cargo.toml`.
    Created(Option<&'static str>),
    /// The file's name, and the `using` reason.
    Used(&'static str, &'static str),
    SeveralFound,
}
use Expected::*;

#[rstest]
#[case::none(&[], None, Created(None))]
#[case::none_named(&[], Some("chosen"), Created(Some("chosen")))]
#[case::one(&["first"], None, Used("first", "only"))]
#[case::one_match(&["first"], Some("first"), Used("first", "named"))]
#[case::one_no_match(&["first"], Some("chosen"), Created(Some("chosen")))]
#[case::several(&["first", "second"], None, SeveralFound)]
#[case::several_match(&["first", "second"], Some("second"), Used("second", "named"))]
#[case::several_no_match(&["first", "second"], Some("chosen"), Created(Some("chosen")))]
fn starts(
    #[case] files: &[&str],
    #[case] flag: Option<&str>,
    #[case] expected: Expected,
    #[values(false, true)] cargo: bool,
    #[values(false, true)] worktree: bool,
    #[values(Mode::Once, Mode::Watch)] mode: Mode,
)
```

`Cargo.toml` is `[package]\nname = "from-cargo"`. The worktree is `repo.add_worktree("wt", "wt")`. Save `workspace_files` before running. Use `Watching::start` with 3600 for watch mode, except for `SeveralFound`, which uses `Running` with `["watch", "--json"]` and `finish`. Check:
- **Success:**
  - The first event is `created`, or `using` with the right `reason`. Its `file` has the right filename.
  - The second event is `open`, with `folder_open: false` and the same `file`.
  - There's one `added` event with `listed_path` if there's a worktree, and none if not.
  - `assert_text` passes, using `Base::New` for `Created` and `Base::Existing` for `Used`.
  - The only new file is the created one, if any. The bytes of every file that wasn't chosen are the same.
- **One-off success:** the exit code is 0, stderr is empty, and the last event is `done`. Its `changed` value is `worktree`.
- **Watch success:** use `stop()` and `assert_no_reports()`, then check the file.
- **`SeveralFound`:** the exit code is 1 and stdout is empty. The only report is the error `vscode_worktrees::choose::several_found`, and `workspace_files` hasn't changed.

- [ ] **Step 3: Run the combinations**

Run: `mise exec -- cargo nextest run --test cli startup::starts`
Expected: exactly 64 tests run, and all pass. They should pass straight away, because Task 1 made the change. Task 7 checks that they can fail.

- [ ] **Step 4: Add the other startup tests**

Run each of these with one-off and watch modes, as `rstest` values. Use `Running` for watch runs that should exit by themselves, and `Watching` for the others.

| Test | Checks |
|---|---|
| `outside_a_repo_changes_nothing`, with and without `-w chosen` | In `repo.base`, with an existing workspace file: exit code 1, no events, only `vscode_worktrees::repo::not_found`, and no changes to `workspace_files` |
| `a_broken_manifest_warns_and_uses_the_folder` | `Cargo.toml` is `[package`. Creates `main`, and the only report is the warning `vscode_worktrees::name::cargo`. |
| `a_broken_manifest_is_not_read_if_there_is_a_name_or_file`, for `-w chosen` and for one existing file | Creates `chosen`, or uses the existing file. There are no reports. |
| `a_name_can_have_its_extension` | `-w first.code-workspace` uses `first` (`named`), and doesn't create another file |
| `a_name_follows_the_disks_case_rules` | With a `mine` file, `-w MINE` uses it (`named`) if `MINE.code-workspace` already exists on disk. Its event and `workspace_files` still say `mine`. If not, it creates `MINE`, and `mine`'s bytes stay the same. |
| `an_invalid_name_changes_nothing`, with 0, 1 and 2 files, for an empty name and `a/b` | Exit code 1, no events, only `vscode_worktrees::name::invalid`, and no changes to `workspace_files` or `.git/info/exclude` |
| `a_name_never_reads_vscode_data` | Write `?` to `code.lock` in both `no-vscode/Code` and `no-vscode/Library/Application Support/Code` in `repo.base`, which covers all three systems. Without `-w`, the only report is `vscode_worktrees::choose::windows_unknown`. With `-w first`, it uses that file with no reports. |

- [ ] **Step 5: Update `CLAUDE.md`** with `workspace.rs`, `startup.rs`, `once.rs` and `watch.rs`. Add `mod once;` and `mod watch;` to `main.rs`, so Tasks 5 and 6 don't both have to change it. Say that tests get the paths of worktrees outside the repo from git, and why.

- [ ] **Step 6: Run `mise exec -- cargo nextest run --test cli startup::`.** Expected: all of these tests pass.

- [ ] **Step 7: Commit** as `test: cover every way to start vscode-worktrees`.

---

### Task 5: One-off runs and existing files

**Files:**
- Modify: only `tests/cli/once.rs`, which Task 4 created. If another file needs to change, stop and ask.

**Interfaces:**
- Consumes: everything in `workspace.rs`, `vscode-worktrees`, `json_lines`, `Running`, `Watching` and `LIMIT`

**Writing it in parallel:** do Step 1, run `mise run fmt`, and check that `mise exec -- cargo check --test cli` succeeds. Then do the commit in Step 3. Step 2 runs later, once Tasks 5 and 6 are combined.

- [ ] **Step 1: Write the tests.** Successful one-off runs have exit code 0 and no stderr.

| Test | Checks |
|---|---|
| `follows_worktrees_between_runs`, for both `Delete` values | Run, add `wt` and run, then delete it and run. After each run, check the whole file (`Base::New`). `changed` is `false`, `true` and `true`. The second run has one `added` event, and the third has one `removed` event, with the same `path`. |
| `running_again_changes_nothing`, with and without a worktree | On the second run, the bytes stay the same, there's an `up_to_date` event, and `changed` is `false` |
| `marks_live_worktrees_and_removes_old_claude_ones` | List `.claude/worktrees/live`, which is live, and `.claude/worktrees/old`, which doesn't exist, both without the marker. There's one `marked` and one `removed` event. The whole file is `text(Base::Existing, &[".claude/worktrees/live".to_owned()])`. To make the starting file, use that text without the live entry's marker line or the comma before it, and add the old entry after it in the same format. |
| `writes_relative_paths_inside_the_repo_and_full_paths_outside` | The whole file has `.claude/worktrees/inside`, and `listed_path` for a worktree beside the repo, which is an absolute path |
| `git_ignores_a_new_file_without_changing_gitignore`, with and without `-w chosen` | `.gitignore` starts as `target\n`, and its bytes stay the same. `git check-ignore <file>` succeeds. The file's rule appears once in `.git/info/exclude`. |
| `a_broken_file_is_an_error_and_is_not_changed`, in both modes, with and without a matching `-w` | `{` gives `vscode_worktrees::workspace::invalid` and `{}` gives `vscode_worktrees::workspace::no_folders`. Each gives exit code 1, with no `done` or `stopped` event and no changes to `workspace_files`. Watch mode exits by itself, using `Running`. |

- [ ] **Step 2: Run the tests**

Run: `mise exec -- cargo nextest run --test cli once::`
Expected: all pass, because this is how `vscode-worktrees` already works. If one fails, find out why before changing anything. If it's a bug in `vscode-worktrees`, stop and ask the user. Task 7 checks that the whole-file check can fail.

- [ ] **Step 3: Commit** as `test: cover one-off runs and existing files`.

---

### Task 6: Watch mode

**Files:**
- Modify: `tests/cli/watch.rs`, which Task 4 created. In `tests/cli/{watching,workspace}.rs`, only remove the temporary `#![allow(dead_code)]`. If anything else needs to change, stop and ask.

**Interfaces:**
- Consumes: everything in `workspace.rs` and `watching.rs`

**Writing it in parallel:** do Step 1's code, and Steps 3 and 4. Remove both `#![allow(dead_code)]` lines, run `mise run fmt`, and check that `mise exec -- cargo check --test cli` succeeds. Warnings about code that only Task 5 uses are fine until the tasks are combined, but report them. Then do the commit in Step 5. Step 2 and Step 5's test command run later, after Task 5's tests.

- [ ] **Step 1: Write the 36 combinations**

```rust
#[derive(Clone, Copy, PartialEq)]
enum Scenario { AddWhileRunning, AddBefore, DeleteWhileStopped }

#[rstest]
#[case::none(&[], &[], "main", Base::New)]
#[case::one(&["first"], &[], "first", Base::Existing)]
#[case::several(&["first", "second"], &["-w", "second"], "second", Base::Existing)]
fn follows_worktrees(
    #[case] files: &[&str],
    #[case] args: &[&str],
    #[case] chosen: &str,
    #[case] base: Base,
    #[values(Scenario::AddWhileRunning, Scenario::AddBefore, Scenario::DeleteWhileStopped)]
    scenario: Scenario,
    #[values(false, true)] another: bool,
    #[values(Delete::Git, Delete::ByHand)] how: Delete,
)
```

- The interval is 1 for `ByHand`, unless the scenario is `DeleteWhileStopped`. Otherwise, it's 3600.
- If `another`, add `another` beside the repo first. Every check expects its entry too. The worktree to delete is `wt`, also beside the repo.
- **`AddWhileRunning`:** start, and check the file if `another` is set (after its `added` event) or the file already existed. Add `wt`, wait for its `added` event and check. Delete it, wait for its `removed` event, check and stop.
- **`AddBefore`:** add `wt` and start. Wait for its `added` event and check. Then delete and stop it in the same way.
- **`DeleteWhileStopped`:** add `wt` and start. Wait for its `added` event, check and stop. Save `workspace_files`, delete `wt`, and check that they're the same. Start again with the same `args`. Wait for its `removed` event, check and stop. Nothing else happens in the second run, so only its first sync can remove the entry. Also check that this run's `Ended.syncs` is 1.
- For `added` and `removed`, keep calling `wait_for` until `path` is the right worktree's. Save `listed_path` before deleting it.
- With `Delete::Git`, after deleting, `.git/worktrees` exists only if `another` is set.
- Every time, use `stop()`. Then use `assert_only_brief_failures()` with an interval of 1, and `assert_no_reports()` otherwise. Files that weren't chosen never change.

- [ ] **Step 2: Run the combinations**

Run: `mise exec -- cargo nextest run --test cli watch::follows_worktrees`
Expected: exactly 36 tests run, and all pass. Task 7 checks that the timer can't hide broken change detection.

- [ ] **Step 3: Add the other watch tests.** Each ends with `stop()` and `assert_no_reports()`, unless it says otherwise.

| Test | Interval | Checks |
|---|---|---|
| `follows_a_moved_worktree` | 3600 | `git worktree move` gives `removed` for the old path and `added` for the new one. The whole file only has the new one. |
| `keeps_edits_made_while_watching` | 3600 | Start with `Base::Existing`, and change `My notes` to `Edited notes`. Then add `wt`. After `added`, the whole file is the expected text with that same change. |
| `recovers_once_a_broken_file_is_fixed` | 1 | Write `{`, wait for the `vscode_worktrees::workspace::invalid` warning, and check that the file is still `{`. Put the original text back, wait for `recovered`, and check the whole file. Every report is that warning. |
| `exits_if_the_file_is_deleted` | 1 | Delete the file and use `finish()`. The exit code is 1, there's no `stopped` event, the only report is the error `vscode_worktrees::workspace::deleted`, and the file isn't created again. |
| `lists_worktrees_added_quickly_once_each` | 3600 | Add `a`, `b` and `c` without waiting in between. Wait for all three `added` events, in any order, and check the whole file. There's exactly one `added` event for each. Ends with `assert_only_brief_failures()`. |
| `a_short_interval_notices_a_folder_deleted_by_hand` | 1 | Start with `wt`, delete it by hand, and wait for `removed`. That takes under 25 seconds, so it wasn't the default timer. Ends with `assert_only_brief_failures()`. |

When a test changes the workspace file while `vscode-worktrees` is running, it writes to a temporary file beside it and then renames it over the original. This way, `vscode-worktrees` never reads a partly written file. Retry the rename until `LIMIT`, because it can briefly fail on Windows.

- [ ] **Step 4: Remove tests that are now repeated.** Remove `watch_mode_syncs_soon_after_worktrees_change` only if the 36 combinations cover removing the last worktree **and then adding another one to the same running `vscode-worktrees`**. They don't, so keep it. Don't remove an existing test unless the new ones check everything it does.

- [ ] **Step 5: Run `mise exec -- cargo nextest run --test cli watch::`, and commit.** Expected: all of these tests pass, with no unused code warnings. Commit as `test: cover watch mode from start to stop`.

---

### Task 7: CI and final checks

**Files:**
- Create: `.github/workflows/test.yml`
- Modify: `CLAUDE.md`

- [ ] **Step 1: Check the action versions.** Run `git ls-remote --tags https://github.com/actions/checkout v7.0.1` and `git ls-remote --tags https://github.com/jdx/mise-action v5.5.0`. Expected: they start with the same commits as below. If not, stop and ask the user.

- [ ] **Step 2: Add the workflow**

```yaml
name: Test

on: [push, pull_request]

permissions:
  contents: read

jobs:
  test:
    strategy:
      fail-fast: false
      matrix:
        os: [windows-latest, ubuntu-latest, macos-latest]
    runs-on: ${{ matrix.os }}
    timeout-minutes: 30
    steps:
      - uses: actions/checkout@3d3c42e5aac5ba805825da76410c181273ba90b1 # v7.0.1
        with:
          persist-credentials: false
      - uses: jdx/mise-action@7e2b3c3d1450331892809a84e22e30e3f52c1e92 # v5.5.0
      - run: mise run test
```

- [ ] **Step 3: Update `CLAUDE.md`.** Under **Priorities**, say that CI runs the tests on all three systems, and that its other checks still come later. Then compare the file with the spec's **Docs** section, and add anything that's missing.

- [ ] **Step 4: Check that the new tests can fail.** Make one change at a time, run only the tests listed, then undo it. Don't commit any of these changes.

| Temporary change | Run | Expected failures |
|---|---|---|
| In `startup.rs`, `one_match` expects the `using` reason `"only"` | `startup::starts` | Exactly 8 |
| `text` in `workspace.rs` leaves out `vscode-worktrees-managed` | `once::follows_worktrees_between_runs` | Both tests |
| `matters` in `src/system/git_watch.rs` always returns `false` | `watch::follows_worktrees` | Only the 12 `Delete::Git` tests for `AddWhileRunning` and `AddBefore`, at the time limit |

Afterwards, check that `git diff -- src tests` is empty.

- [ ] **Step 5: Run the big test on Windows**

1. Run `mise exec -- cargo nextest list --test cli`. Expected: 64 tests start with `startup::starts`, and 36 start with `watch::follows_worktrees`.
2. Run `mise run test` 5 times, then `mise exec -- cargo test --test cli` once. Expected: every run passes. Don't use retries. If a test only fails sometimes, find the cause.
3. Run `mise exec -- cargo nextest run --release --test cli watch::`. Expected: all pass, because `--interval` also works in release builds.
4. Check that no `vscode-worktrees` started by the tests is still running. Don't stop one that the user started.
5. Run `mise run lint`, `mise exec -- cargo fmt --check` and `git status --short`. Expected: no new lint warnings, no formatting changes, and only this task's files are listed.

- [ ] **Step 6: Commit** as `ci: run the tests on Windows, Linux and macOS`. Don't push.

- [ ] **Step 7: Report the results.** Say that Linux, macOS and the workflow haven't been tested. They can't be until the user adds a Git remote and pushes.
