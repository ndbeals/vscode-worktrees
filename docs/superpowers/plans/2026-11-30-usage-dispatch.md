# Command Structs and Generated Dispatch Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Each `vscode-worktrees` command is a struct with its own `Run*` impl and a shared context, `usage-rs` generates the dispatch, and `vscode-worktrees sync` is the default command.

**Architecture:** `src/cli.rs` has the root, the command enum and parsing, and `src/commands/` has one file per command. The shared output flags stay in `ui`, as a flattened struct. `main` fills in `sync` if there's no subcommand, builds a `Context`, and runs the generated dispatch in one `block_on`.

**Tech Stack:** Rust 1.100.0 (edition 2024), `usage-rs` 7.4.1, `smol`, `miette`, `thiserror`; cargo-nextest through mise.

**Spec:** `docs/superpowers/specs/2026-11-30-usage-dispatch-design.md`. Read it with this plan. It has the exact `Cli` and `Commands` declarations, and the reasons for them.

## Global Constraints

- `usage-rs` stays at 7.4.1 with only the `completions` feature. Don't add any dependencies.
- Don't use `default_subcommand`, because it breaks suggestions. Don't write a `match` on the commands.
- `ui` doesn't use `workspace`, `system`, `app`, `cli`, `commands` or `watch`. `workspace` and `system` don't use those last four either. `mod.rs` files only list their modules.
- Events and error codes don't change: `vscode_worktrees::cli::usage`, `vscode_worktrees::cli::folder`, `vscode_worktrees::cli::ctrl_c` and `vscode_worktrees::cli::completion`. Exit codes stay 0 for success, 1 for failure and 2 for bad arguments.
- `vscode-worktrees __usage_spec__` stays on. Don't set `spec_endpoint`.
- Everything in `CLAUDE.md` applies. Tests never use `--install`, real VS Code data or real workspace files. Only run `vscode-worktrees` in temporary repos.
- Run tests with `mise exec -- cargo nextest run <filter>`. Before each commit, run `mise run fmt`, `mise run lint` and `mise run test`. Tests must pass, without new warnings.
- Implement in a worktree (it may need `mise trust`), commit locally, and never push.

## Review Focus

1. **An extra word after the default command's name (`vscode-worktrees sync extra`):** exit with 2, and don't create a workspace file. (Task 2)
2. **Log flags on both sides of a subcommand:** `watch -v --json` gives JSON logs, but `--log-format pretty watch -v --json` gives pretty ones. (Task 1)
3. **A colour code in a bad argument, with `--json`:** the parsed JSON has the word without the colour code, even though `strip_str` is gone. (Task 1)
4. **`completion` with `--json -q`:** it still prints the plain script. (Task 2)
5. **Bad places to run `vscode-worktrees sync`, such as a subfolder or a folder with two workspace files:** the same errors as plain `vscode-worktrees`. (Task 2)

## Verified library facts

Checked on 2026-11-30 in `usage-rs`'s source or with throwaway code on Windows. Rely on these over a guess.

- `impl RunWith<Context> for usage_rs::completion::Completion` compiles, because `Context` is ours. With `#[usage(run)]` on its variant, an enum with `#[usage(run_async_with)]` calls it without awaiting it.
- `command.run_async_with(context)` needs `usage_rs::RunAsyncWith` in scope. Impls can use `async fn run_async_with`.
- The derive adds `Cli::command()`, so don't add a method with that name.
- In a flattened struct, global flags, conflicts and `default_if("--json", "json")` work before and after the subcommand. An explicit `--log-format` always wins.
- With an optional root subcommand, `wach` gives `tip: a similar subcommand exists: 'watch'`, and `--` parses with no subcommand.

---

### Task 1: Flags and parsing

**Files:**
- Create: `src/cli.rs`, `src/ui/flags.rs`
- Delete: `src/ui/cli.rs`
- Modify: `src/main.rs`, `src/ui/mod.rs`, `src/ui/logging.rs`, `CLAUDE.md`
- Test: `tests/cli.rs`, `src/ui/flags.rs`

**Interfaces:**
- Produces, in `ui::flags`:
  - `pub struct OutputFlags { pub json: bool, pub verbose: u8, pub quiet: bool, pub color: bool, pub no_color: bool, pub log_format: LogFormat }`, which derives `Args`
  - `pub fn settings(&self) -> Settings` on `OutputFlags`
  - `pub enum LogFormat { Pretty, Json }`, with its current derives
  - `pub fn raw_settings(args: &[OsString]) -> Settings`
- Produces, in `cli`: `Cli { workspace: Option<String>, output: OutputFlags, command: Option<Commands> }`, `Commands`, `Watch` (until Task 2), and `pub fn parse(args: &[OsString]) -> Result<Cli, ExitCode>`
- Produces, in `ui::logging`: `pub fn init(flags: &OutputFlags) -> Option<Report>`

- [ ] **Step 1: Add the tests to `tests/cli.rs`**

```rust
#[test]
fn an_unknown_completion_flag_is_not_a_shell() {
    let repo = TestRepo::new();
    let (code, out, err) = vscode_worktrees(&repo, &repo.base, &["completion", "--bad"]);
    assert_eq!((code, out.as_str()), (Some(2), ""));
    assert!(err.contains("unexpected argument '--bad'"), "{err}");
}

#[test]
fn json_bad_arguments_remove_colour_codes() {
    let repo = TestRepo::new();
    let args = ["--json", "\x1b[31mbad\x1b[0m"];
    let (code, out, err) = vscode_worktrees(&repo, &repo.root, &args);
    assert_eq!((code, out.as_str()), (Some(2), ""));
    // `json_lines` fails if there's any colour.
    let reports = json_lines(&err);
    assert_eq!(reports[0]["code"], "vscode_worktrees::cli::usage");
    assert!(reports[0]["message"].as_str().unwrap().contains("'bad'"));
}

#[test]
fn prints_its_usage_spec_even_with_json() {
    let repo = TestRepo::new();
    for args in [&["__usage_spec__"][..], &["__usage_spec__", "--json"]] {
        let (code, out, err) = vscode_worktrees(&repo, &repo.base, args);
        assert_eq!((code, err.as_str()), (Some(0), ""), "{args:?}");
        assert!(out.starts_with("name vscode-worktrees\n") && out.contains("\ncmd watch "), "{out}");
    }
}
```

At the end of `log_format_only_changes_logs`, add:

```rust
    let (_, _, err) = vscode_worktrees(&repo, &repo.root, &["watch", "-v", "--json"]);
    assert!(err.lines().all(is_json), "{err}");
    let args = ["--log-format", "pretty", "watch", "-v", "--json"];
    let (_, _, err) = vscode_worktrees(&repo, &repo.root, &args);
    assert!(err.lines().any(|line| !is_json(line)), "{err}");
    let (_, out, _) = vscode_worktrees(&repo, &repo.root, &["--help"]);
    assert!(!out.contains("(default: pretty)"), "{out}");
```

- [ ] **Step 2: Run the new tests**

Run: `mise exec -- cargo nextest run an_unknown_completion_flag json_bad_arguments prints_its_usage_spec log_format_only`
Expected: only `an_unknown_completion_flag_is_not_a_shell` fails, with `invalid value '--bad'`. The others pass, and make sure this task doesn't change what they check.

- [ ] **Step 3: Create `src/ui/flags.rs`**

Move `LogFormat`, `color`, `raw_settings` and its test, `settings`, and every flag except `-w` from `src/ui/cli.rs`. Keep their help text, `global` and conflicts. Only `log_format` changes:

```rust
    /// Format for logs only [default: json with --json, otherwise pretty]
    #[usage(
        long, global, value_enum,
        default = "pretty", default_if("--json", "json"), hide_default_value
    )]
    pub log_format: LogFormat,
```

- [ ] **Step 4: Create `src/cli.rs`, and delete `src/ui/cli.rs`**

Move `UsageError`, `Cli`, `Commands`, `Watch` and `parse`. Declare `Cli` as in the spec. Leave dispatch attributes and `Sync` for Task 2. In `parse`, replace `strip_str(&exit.text).to_string()` with `exit.text`, still trimming the end. Keep `embedded_outcome`, and answer completion requests before it, without `anstream`.

- [ ] **Step 5: Update `main` and `logging`**

`main` uses `args.output.settings()` and `logging::init(&args.output)`. `init` uses `flags.log_format` directly. Delete `logging::format` and its test, `format_follows_json_unless_chosen`.

- [ ] **Step 6: Update `CLAUDE.md`**

- In the file table, replace the `src/ui/cli.rs` row with `src/cli.rs` ("command line, parsing, and bad arguments") and `src/ui/flags.rs` ("output and log flags").
- Change "None of them uses `app` or `watch`" to "None of them uses `app`, `cli` or `watch`".
- In the stdout rule, add "the usage spec" to the list. Add: "`vscode-worktrees __usage_spec__` always prints KDL, even with `--json`."

- [ ] **Step 7: Run everything**

Run: `mise run fmt`, `mise run lint`, then `mise run test`
Expected: every test passes, with no new warnings.

- [ ] **Step 8: Commit**

```bash
git add -A src tests CLAUDE.md
git commit -m "refactor: share output flags and let usage-rs choose the log format"
```

---

### Task 2: Commands, context and `vscode-worktrees sync`

**Files:**
- Create: `src/commands/mod.rs`, `src/commands/sync.rs`, `src/commands/watch.rs`, `src/commands/completion.rs`
- Modify: `src/cli.rs`, `src/main.rs`, `src/app.rs`, `CLAUDE.md`
- Test: `tests/cli.rs`

**Interfaces:**
- Consumes: Task 1's `cli::{Cli, Commands, parse}`, and the existing `app::{prepare, report_sync, file_name}` and `watch::{watch, TIMING}`
- Produces, in `app`:
  - `pub struct Context { pub workspace: Option<String>, pub vscode: VsCode }`
  - `pub async fn start(context: Context, mode: &'static str) -> Result<Target>`
  - `file_name`, which is now `pub`
- Produces, in `commands`:
  - `sync::SyncOnce {}` and `watch::Watch {}`, which derive `Args` and implement `RunAsyncWith<Context, Output = miette::Result<()>>`
  - `RunWith<Context, Output = miette::Result<()>>` for `usage_rs::completion::Completion`, in `completion`

- [ ] **Step 1: Add the tests to `tests/cli.rs`**

```rust
#[test]
fn sync_is_the_default_command() {
    let repo = synced_repo();
    let expected = vscode_worktrees(&repo, &repo.root, &[]);
    assert_eq!(expected.0, Some(0));
    for args in [&["sync"][..], &["--"]] {
        assert_eq!(vscode_worktrees(&repo, &repo.root, args), expected, "{args:?}");
    }
    let json = vscode_worktrees(&repo, &repo.root, &["--json"]);
    for args in [&["sync", "--json"][..], &["--json", "sync"]] {
        assert_eq!(vscode_worktrees(&repo, &repo.root, args), json, "{args:?}");
    }

    for args in [&["-w", "mine", "sync"][..], &["sync", "-w", "mine"]] {
        let repo = TestRepo::new();
        assert_eq!(vscode_worktrees(&repo, &repo.root, args).0, Some(0), "{args:?}");
        assert!(repo.root.join("mine.code-workspace").exists(), "{args:?}");
    }

    let (code, out, _) = vscode_worktrees(&repo, &repo.base, &["--help"]);
    assert_eq!(code, Some(0));
    assert!(out.contains("[SUBCOMMAND]"), "{out}");
    let is_sync = |line: &str| {
        let line = line.trim();
        line.starts_with("sync ") && line.ends_with("Sync once (default)")
    };
    assert!(out.lines().any(is_sync), "{out}");
}

#[test]
fn mistyped_commands_get_suggestions() {
    let repo = TestRepo::new();
    for (typed, suggested) in [("wach", "watch"), ("syn", "sync")] {
        let tip = format!("a similar subcommand exists: '{suggested}'");
        let (code, out, err) = vscode_worktrees(&repo, &repo.root, &[typed]);
        assert_eq!((code, out.as_str()), (Some(2), ""));
        assert!(err.contains(&tip), "{err}");

        let (code, out, err) = vscode_worktrees(&repo, &repo.root, &["--json", typed]);
        assert_eq!((code, out.as_str()), (Some(2), ""));
        let reports = json_lines(&err);
        assert_eq!(reports[0]["code"], "vscode_worktrees::cli::usage");
        assert!(reports[0]["message"].as_str().unwrap().contains(&tip));
    }
}

#[test]
fn sync_takes_no_arguments() {
    let repo = TestRepo::new();
    let (code, out, err) = vscode_worktrees(&repo, &repo.root, &["sync", "extra"]);
    assert_eq!((code, out.as_str()), (Some(2), ""));
    assert!(err.contains("unexpected argument 'extra'"), "{err}");
    assert!(!repo.root.join("main.code-workspace").exists());
}

#[cfg(unix)]
#[test]
fn prints_a_completion_script_after_its_folder_is_deleted() {
    let repo = TestRepo::new();
    let dir = repo.base.join("deleted");
    fs::create_dir(&dir).unwrap();
    let mut shell = Command::new("sh");
    shell
        .args(["-c", r#"rmdir "$1" && exec "$0" completion fish"#])
        .arg(env!("CARGO_BIN_EXE_vscode-worktrees"))
        .arg(&dir);
    let (code, out, err) = run(&mut isolated(shell, &repo, &dir));
    assert_eq!((code, err.as_str()), (Some(0), ""));
    assert!(out.contains("__complete_word__"), "{out}");
}
```

Also change these:
- Move the folder and environment setup from `command` into `fn isolated(mut command: Command, repo: &TestRepo, dir: &Path) -> Command`. `command` adds its arguments and calls it. The Unix test above uses it too.
- In `explains_where_to_run_it` and `cannot_choose_between_files_in_either_mode`, loop over `[&[][..], &["sync"], &["watch"]]`.
- In `prints_a_completion_script_outside_a_repo`, loop over `["completion", "powershell"]` and `["completion", "powershell", "--json", "-q"]`, with the same checks.
- In `answers_completion_requests`, check that the line `vscode-worktrees s` gives output starting with `sync\tSync once (default)`.
- In `prints_its_usage_spec_even_with_json`, also check for `\ncmd sync `.

- [ ] **Step 2: Run the tests to check that they fail**

Run: `mise exec -- cargo nextest run --no-fail-fast --test cli`
Expected: these fail because `sync` doesn't exist yet: `sync_is_the_default_command`, `mistyped_commands_get_suggestions` (for `syn`), `sync_takes_no_arguments`, `explains_where_to_run_it`, `cannot_choose_between_files_in_either_mode`, `answers_completion_requests` and `prints_its_usage_spec_even_with_json`. On Unix, `prints_a_completion_script_after_its_folder_is_deleted` also fails, with `vscode_worktrees::cli::folder`. All the others pass.

- [ ] **Step 3: Add `Context` and `start` to `src/app.rs`**

`start` does all its work in one `smol::unblock`: read the current folder, log `starting` with the same fields as now, then call `prepare`. If it can't read the folder, it returns `RunError::Folder { source: io::Error }`, with the message `can't read the current folder` and the code `vscode_worktrees::cli::folder`. `start` replaces `prepare_and_print`. Keep `prepare`'s signature, because the unit tests use it.

- [ ] **Step 4: Create the command files**

- `sync.rs`: move `run_once`'s body into `SyncOnce`'s impl. It starts with `app::start(context, "once").await?`.
- `watch.rs`: move `run_watch`'s body into `Watch`'s impl, and move `Watch` from `cli.rs`. Set up Ctrl+C **before** `app::start(context, "watch").await?`. Its error keeps the message `can't set up Ctrl+C` and the code `vscode_worktrees::cli::ctrl_c`.
- `completion.rs`: ignore the context, and keep the `run_split("vscode-worktrees", …)` call from `main`. Its error keeps the message `can't set up completions`, the code `vscode_worktrees::cli::completion`, and the source's type and comment.

Delete `run_once` and `run_watch` from `app.rs`, and `MainError` from `main.rs`.

- [ ] **Step 5: Connect the dispatch**

Declare `Commands` in `src/cli.rs` exactly as in the spec. In `main.rs`, `run` becomes:

```rust
fn run(args: Cli) -> Result<()> {
    let command = args.command.unwrap_or(Commands::Sync(SyncOnce {}));
    let context = Context {
        workspace: args.workspace,
        vscode: VsCode::detect(),
    };
    smol::block_on(command.run_async_with(context))
}
```

- [ ] **Step 6: Update `CLAUDE.md`**

- In "What this is", change "once (`vscode-worktrees`)" to "once (`vscode-worktrees` or `vscode-worktrees sync`)", and "before or after `watch`" to "before or after the subcommand".
- In the file table, change `src/app.rs` to "the commands' context and shared steps", and `src/main.rs` to "setup order, the default command, the final error and exit code". Add `src/commands/sync.rs` ("`vscode-worktrees sync`, the default"), `src/commands/watch.rs` ("`vscode-worktrees watch`") and `src/commands/completion.rs` ("`vscode-worktrees completion`").
- Change "None of them uses `app`, `cli` or `watch`" to "None of them uses `app`, `cli`, `commands` or `watch`".
- After that rule, add: "Each command is a struct with a `RunAsyncWith<Context>` impl, or `RunWith<Context>` and `#[usage(run)]` if it's sync. `usage-rs` generates the dispatch. `main` fills in `sync`, because `default_subcommand` would stop suggestions for mistyped commands. Commands that need the current folder get it through `app::start`."
- Replace the `smol::unblock` rule with: "Blocking work runs through `smol::unblock`, except in `completion`. It's sync and runs directly in `block_on`, because nothing else is running there. Only the watch loop, `sync`, `watch` and `app::start` are async."

- [ ] **Step 7: Run everything**

Run: `mise run fmt`, `mise run lint`, then `mise run test`
Expected: every test passes, with no new warnings. Windows doesn't build the `cfg(unix)` tests. Unless they were run on Linux or macOS, say in the final report that they weren't.

- [ ] **Step 8: Commit**

```bash
git add -A src tests CLAUDE.md
git commit -m "feat: add vscode-worktrees sync and generate command dispatch"
```
