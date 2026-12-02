# Integration tests, `-w` and `--interval`

Status: approved on 2026-12-01.

Points marked **(call)** were filled in while writing this up. Everything else was asked for, or
proposed and agreed, in the conversation.

## Why

The integration tests should cover the common ways people use `vscode-worktrees`, by running the real program on
Windows, Linux and macOS. The goal is to also run them on all three in CI, through GitHub Actions.

A manual test found no bugs, but no automated test covers these parts of it:

1. Ctrl+C on Windows. Both tests that press it only run on Linux and macOS.
2. The workspace file's exact contents in watch mode. The test that runs on Windows only checks
   events.
3. Deleting a worktree's folder by hand while watch mode is running, which relies on its timer.

Planning the tests led to two changes to `vscode-worktrees`:

- `-w` should choose existing files as well as create new ones. Two separate flags make no sense.
- Watch mode's timer should be a flag, with a default of 30 seconds. It's useful to people, and lets
  the tests avoid waiting 30 seconds.

## Goals

- `-w <name>` always decides which file `vscode-worktrees` uses, whatever VS Code has open.
- `vscode-worktrees watch --interval <seconds>` sets the timer.
- Tests for every case below, including real Ctrl+C on all three systems.
- A GitHub Actions workflow that runs all the tests on all three systems. **(call)**

## Non-goals

- Removing the code that reads VS Code's windows. That comes later. Without `-w`, how `vscode-worktrees` uses it
  doesn't change, and these tests don't cover it, beyond checking that `-w` ignores it.
- Special handling for running in a linked worktree.
- The rare name and path problems that unit tests already cover.
- **(call)** Other CI checks, such as lint and formatting, and a saved CI build cache.

## Anti-goals

- A setting in `vscode-worktrees` that only tests use.
- Tests that pass for the wrong reason, such as the timer hiding broken change detection, or a
  signal other than Ctrl+C stopping `vscode-worktrees`.
- Tests that can hang, leave `vscode-worktrees` running, or send Ctrl+C to the terminal or CI job running them.
- Tests that use real VS Code data or real workspace files, or the user's git settings.

## Constraints

- Everything in `CLAUDE.md` still applies, apart from the changes under **Docs**. That includes the
  rules for errors, output and `unsafe` code.
- The event messages design is already on `main`, in `4a79fbd`. This design removes its
  `ignored -w …` message, along with that event. **(call)**
- The repo has no Git remote, so the workflow can't run until the user adds one and pushes. Nothing
  here includes pushing. Until it runs, only the Windows results are known.

## Approaches

### The timer in tests

- **A setting that only debug builds read. The first recommendation.** It's small, but it only
  exists for tests, and those tests couldn't run in release mode.
- **A flag, with a default of 30 seconds. Picked by the user instead.** It's a real feature, and the
  tests use it like anyone else, in any build.
- **Really wait 30 seconds.** Nothing changes in `vscode-worktrees`, but 12 of the combinations would each have to
  wait. The watch design rules this out.
- **Test the watch loop from `src/`.** It already takes its timing as a parameter, but that wouldn't
  run the real program.

### Ctrl+C on Windows

Linux and macOS keep using `kill -INT`. On Windows:

- **A. A real Ctrl+C, sent by a short-lived helper. Picked by the user, and the recommendation.**
  Each `vscode-worktrees` has its own hidden console. This needs a little `unsafe` test code and `windows-sys`,
  which is already in `Cargo.lock`.
- **B. Ctrl+Break.** It's simpler, but also needs `unsafe`. `ctrlc` handles both in the same way, so
  the test could pass even if Ctrl+C were ignored.
- **C. A script as the helper.** `cmd` alone can't do this, because it has no command that sends
  Ctrl+C to another program. `taskkill` without `/F` sends a close message instead, which doesn't
  stop a console program without a window, and `/F` ends it without letting it finish. Windows
  PowerShell 5.1 could do this and comes with Windows 10 and 11, so needing PowerShell isn't a real
  problem. But it would call the same Windows functions through C# that's compiled on each run. That
  adds a second language without removing the hard part.

### Running the combinations

- **`rstest`. Picked by the user, and the recommendation.** Each combination is its own named test,
  so nextest can run them in parallel, show every failure and rerun just one. It's a new test-only
  dependency. Version 0.29.1 needs Rust 1.85, and the project uses 1.100.
- **Loops.** There's no new dependency, but a failure hides the rest of its loop. Watch tests in a
  loop run one at a time, unless the tests add threads.
- **Our own macro.** It also gives separate tests, but it's more code to maintain.

### Choosing a file with `-w`

- **Check `-w` before any VS Code code runs. The only sensible way.** VS Code's saved window list can
  be out of date, and the code that reads it will be removed. `-w` shouldn't depend on either.
- Anything that still reads the windows first keeps that dependency.

## `-w`

Without `-w`, choosing a file works as it does today. With it, after checking that this is the top of
a checkout, `vscode-worktrees` doesn't read VS Code's data at all. It only looks at the workspace files directly
in the root. (A later change also lets a `-w` path name an existing file in any folder; see
`2026-12-01-workspace-flag-existing-files-design.md`.)

| Files in the root | `-w` matches one | `-w` doesn't match |
|---|---|---|
| None | – | Creates the `-w` file |
| One | Uses it | Creates the `-w` file. Today, it uses the existing file. |
| Several | Uses the match. Today, this is an error. | Creates the `-w` file. Today, this is an error. |

- It works the same in both modes. A file that VS Code has open never changes the result, even if
  several are open or it's stored elsewhere.
- As today, `.code-workspace` is optional in the value. **Added after the review, at the user's
  request:** one leading `./`, or `.\` on Windows, is allowed, because tab completion adds it. **(call)** An exact match wins. Otherwise, a
  name matches if the disk treats it as the same file. Windows and macOS disks usually ignore case,
  and Linux ones usually don't. `vscode-worktrees` uses the name as it's written on disk. With today's
  Windows-only rule, `-w MINE` on most Macs would neither match `mine.code-workspace` nor be able to
  create its own file.
- An invalid name is always a `vscode_worktrees::name::invalid` error, even if there are already workspace files.
  **(call)** It's checked before looking for files, so nothing is created or changed.
- If the matching file is broken, that's an error, and the file isn't replaced.
- A new file is created and ignored as it is today. `Cargo.toml` isn't read when there's a `-w`
  value, so a broken one gives no warning. Other workspace files aren't changed.
- **A mistyped name creates another file.** If that leaves several, plain `vscode-worktrees` stops with an error,
  unless one of them is open in VS Code. The help for `vscode_worktrees::choose::several_found` also suggests
  `-w <name>`. **(call)** So does the help for `vscode_worktrees::choose::several_open`.

### Events

- `flag_ignored` is removed, because `-w` is never ignored. **This is a breaking change** for
  programs that use `--json`, so mark the commit as one. **(call)** Releasing a new version is
  separate.
- When `-w` matches a file, `using` has a new `reason`. **(call)** It's `"named"`, and the message
  says that `-w` chose the file.
- When `-w` creates a file, the `created` message says that `-w` named it. It can't say that there
  are no others. Its fields don't change.
- With `-w`, `open` is always sent, even if the file is already open. Its `folder_open` is always
  `false`, which here means that `vscode-worktrees` didn't check.

## `--interval`

- **(call)** The flag is `vscode-worktrees watch --interval <seconds>`. It only works with `watch`, after the
  subcommand, and the help shows its default, 30. It's the longest wait between one sync finishing
  and the next one starting. Git changes still sync sooner.
- **(call)** It takes a whole number of seconds, from 1 to 4294967295 (`u32`). Anything else,
  including 0, is a bad argument: plain text and exit code 2.
- The half-second wait after a git change and the one-second recheck for a missing file don't
  change.
- Anything that always says "every 30 seconds" needs new wording, including `watch`'s help and the
  help for `vscode_worktrees::watch::unavailable`. That help doesn't need to give the actual interval. **(call)**

## Tests

### How they check

- Use `--json`, and check event names, fields and error codes. Only check message text if the text
  is what's being tested, because it can change at any time. The only exception is the log that
  watch tests wait for, described below.
- Successful runs check the **whole workspace file**, not only parts of it. One-off runs, errors and
  Ctrl+C also check the exit code. A run that should change nothing compares every workspace file's
  bytes, and checks that no new ones appeared.
- For worktrees outside the repo, the expected path is the one `git worktree list --porcelain`
  gives. Don't build it from the test's temporary folder, because its name can be written in two
  ways: `/var` and `/private/var` on macOS, or short and long names on Windows. Those inside the repo
  have relative paths.
- Existing files start with a comment, a setting and a folder of the user's own, so each successful
  run checks that they're kept.
- Keep the existing isolation: an empty VS Code data folder, and git without the user's or system's
  settings. The exception is the test that `-w` ignores VS Code's data, which puts made-up data in
  that folder. To show that `vscode-worktrees` doesn't read it, make the data unreadable as JSON or as a process
  ID. Without `-w`, that gives `vscode_worktrees::choose::windows_unknown`. With it, there's no warning. **(call)**

### Watch mode

- Tests of git changes use `--interval 3600`, so only change detection can make them pass. This
  includes the existing test. Only tests that need the timer use `--interval 1`: those that delete
  by hand or change only the workspace file while `vscode-worktrees` is running.
- Every wait has a 60-second limit, including waiting for an event or for `vscode-worktrees` to exit. **(call)**
  Reading a line can block forever, so read on another thread. Read stderr too, so that a full pipe
  can't block `vscode-worktrees`.
- If a test fails, `vscode-worktrees` is still stopped, before its repo is deleted.
- After a change, wait for its event and then read the file. Events are sent after the write, so
  the test never reads the file while it's being replaced.
- After starting watch mode, wait for the first sync to finish before changing anything or pressing
  Ctrl+C. `open` is too early, because it's sent before the file watcher starts. If a worktree were
  added then, the first sync could find it and hide broken change detection. It could also read
  git's half-written data and exit. The first sync sends no event if nothing changes, so use `-v`
  and wait for the `sync finished` log. **(call)** Keep its text in one place in the test helpers.
  If it changes, the tests reach their time limit and fail, instead of passing for the wrong reason.
  The alternative is a new event, which would be a permanent part of the JSON interface.
- A later sync can still read git's half-written data, then warn and send `recovered` after the next
  sync. This can happen with `--interval 1`, or when several worktrees are added quickly. On
  Windows, a sync can also briefly fail to check a worktree that's being deleted. Those tests allow
  these two warnings, but still check the final file. Other watch tests fail if there's a warning
  they don't expect. **(call)**
- Deleting by hand can briefly fail on Windows while another program is using the folder. Retry
  until the time limit. **(call)**

### Starting up: 64 combinations

16 setups × with or without a worktree × one-off or watch. The setups are:

| Files in the root | `-w` | `Cargo.toml` | Expected |
|---|---|---|---|
| None | No | No | Creates one named after the root folder |
| None | No | Yes | Creates one named after the package |
| None | Yes | No or yes | Creates the `-w` file |
| One | No | No or yes | Uses it |
| One | Matches | No or yes | Uses it |
| One | Doesn't match | No or yes | Creates the `-w` file, and leaves the other one alone |
| Several | No | No or yes | `vscode_worktrees::choose::several_found` and exit code 1, with nothing changed |
| Several | Matches | No or yes | Uses the match, and leaves the others alone |
| Several | Doesn't match | No or yes | Creates the `-w` file, and leaves the others alone |

`Cargo.toml` has a package name that's different from the folder's and from every file's. Each
success checks which file was chosen, the `using` reason or `created`, and the whole file. Watch
mode then stops with Ctrl+C, a `stopped` event and exit code 0. With several files and no `-w`, it
exits before it starts watching.

### Watch scenarios: 36 combinations

3 scenarios × 3 starting setups × with or without another worktree × 2 ways to delete.

- **Scenarios:**
  1. Start watch mode, add a worktree and check. Delete it and check.
  2. Add a worktree, start watch mode and check. Delete the worktree and check.
  3. Add a worktree, start watch mode and check. Stop watch mode, delete the worktree, and check that
     the file hasn't changed. Start watch mode again and check that the first sync removes the
     entry. This uses `--interval 3600` with both ways to delete, so it can't be the timer.
- **Starting setups:** no file, one file, or several files with a matching `-w`. Scenario 3 uses the
  same arguments both times.
- **Another worktree:** if there is one, its entry is there at every check. Without one, `git worktree
  remove` also deletes `.git/worktrees`, so this covers that too.
- **Ways to delete:** `git worktree remove`, or deleting the folder by hand.

Every time watch mode stops, it's with Ctrl+C, a `stopped` event and exit code 0. Names don't matter
once `vscode-worktrees` has chosen a file, so they aren't part of these combinations.

### Other tests

**Outside a repo, both modes, with and without `-w`:** `vscode_worktrees::repo::not_found` and exit code 1. An
existing workspace file isn't changed, and none is created.

**Names and `-w`:**

- A broken `Cargo.toml` gives a warning and uses the folder name. With `-w`, it gives no warning. It
  also has no effect when using an existing file.
- The value can end in `.code-workspace`. A value that only differs by case matches if the disk
  treats both names as the same file, and creates a new file if not. The test checks the disk
  instead of assuming from the system.
- An invalid `-w` is an error with no files, one or several, and nothing changes.
- `-w` doesn't read VS Code's data, as described above.

**One-off runs:**

- Run, add a worktree and run. Then delete it each way and run. Check each time.
- Run again with nothing changed: the file's bytes stay the same, and `done` has `changed: false`.

**Existing files and worktrees:**

- A live worktree that's listed without `vscode-worktrees-managed` gets it. An old entry directly in
  `.claude/worktrees/` is removed even without it.
- Worktrees in `.claude/worktrees/` get relative paths, and ones outside the repo get full paths.
- Git ignores a new file, and `.gitignore` doesn't change.
- An invalid file, or one without `folders`, is an error in both modes and isn't changed.

**While watching:**

- `git worktree move` removes the old path and adds the new one.
- If the user edits the file and then a worktree is added, the edit is kept.
- If the file becomes invalid, `vscode-worktrees` warns and keeps running. Once it's fixed, `vscode-worktrees` sends
  `recovered`. If the file is deleted, `vscode-worktrees` exits with `vscode_worktrees::workspace::deleted` and exit code 1.
- If several worktrees are added quickly, each is listed once. Their order doesn't matter.

**`--interval`:** the help shows the default. 0, negative numbers, text and using it without `watch`
are bad arguments. Deleting by hand with `--interval 1` shows that the value is used. A unit test
checks that the default is 30 seconds. **(call)**

The existing tests stay, but the unit test for `flag_ignored` is replaced. Existing tests that the
new ones fully cover can be merged into them. **(call)** Both tests that press Ctrl+C now run on
Windows too. The test that runs `vscode-worktrees` from a deleted folder stays on Linux and macOS.

## Ctrl+C in tests

`press_ctrl_c(&child)` works the same way on every system. Linux and macOS send `SIGINT`, as today.
On Windows:

1. Before starting `vscode-worktrees`, turn Ctrl+C back on in the test's own process with
   `SetConsoleCtrlHandler(NULL, FALSE)`. New processes inherit whether it's ignored. In the manual
   test, that made both `vscode-worktrees` and `ping -t` ignore Ctrl+C.
2. Start `vscode-worktrees` with `CREATE_NO_WINDOW`, so it has its own console. Don't use
   `CREATE_NEW_PROCESS_GROUP`, because that turns Ctrl+C off.
3. To press Ctrl+C, the test program runs itself again as a helper, as the panic tests do. The helper
   leaves its console, attaches to `vscode-worktrees`', ignores Ctrl+C itself and sends `CTRL_C_EVENT` to that
   console. It stops without sending anything if a step fails, and the test fails. Using a separate
   process keeps the test's own console out of it.

`windows-sys` is a Windows-only test dependency, with only the features this needs. The `unsafe`
code is in one small module with its own `#![allow(unsafe_code)]`, and a `// SAFETY:` comment on
every block.

**This exact setup hasn't been tried, so try it before building the tests on it.** Check that it
stops `vscode-worktrees watch` with `stopped` and exit code 0, and that a `vscode-worktrees` started with Ctrl+C ignored
*doesn't* stop. That shows it's a real Ctrl+C. Run it with both nextest and `cargo test`, and check
that neither is interrupted. If it doesn't work, stop and ask the user. Don't switch to another
approach.

## CI

**(call)** Add `.github/workflows/test.yml`:

- It runs on every push and pull request, on `windows-latest`, `ubuntu-latest` and `macos-latest`. A
  failure on one doesn't cancel the others.
- It installs the pinned tools with mise and runs `mise run test`, the same command as locally.
- It only has read access to the repo, pins each action to a full commit, and has a 30-minute limit.
- There's no build cache to start with. `sccache` still runs, because cargo is set up to use it.

This is the first time any of the tests will run on these CI systems, so existing tests could fail
too. Fix problems in the tests. If one shows a bug in `vscode-worktrees`, ask the user before changing what `vscode-worktrees`
does. Never skip a test on one system just to make it pass.

## Docs

- **`CLAUDE.md`:** what `-w` does, `--interval`, how a file is chosen, watch mode's timer, the test
  files, and how the tests press Ctrl+C. Under **Priorities**, say that CI now runs the tests, and
  that the other checks still come later. VS Code's windows only matter without `-w`.
- **Help:** `-w` chooses a workspace file, or names a new one if there's no match. Update `watch`'s
  description for the new flag.
- **Older designs:** update what they say about `-w`, its event, error help and the 30-second timer.

## Order

1. `-w`, starting with its tests.
2. `--interval`, starting with its tests.
3. Try Ctrl+C on Windows, then build the shared test helpers.
4. The remaining integration tests.
5. The workflow.

Update the docs along with the change they describe. Run the full test suite on Windows several
times at the end, to find tests that only fail sometimes. Afterwards, check that no `vscode-worktrees` is still
running.

## Left to the builder

- How the code and test files are split up. Unit tests also include `tests/common/mod.rs`, and
  `CARGO_BIN_EXE_vscode-worktrees` isn't available there, so code that runs the program can't go in it.
- Names of types, functions and tests, and exact wording, within the rules above.
- Whether `-w` is still a name provider when it creates a file.
- How `usage-rs` checks the interval.
- How `rstest` lists the combinations, as long as each is its own test and the totals are 64 and 36.
- Which mise action to use, and its version.
