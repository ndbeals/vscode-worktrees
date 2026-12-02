# Command structs and generated dispatch

Status: approved on 2026-11-30.

Points marked **(call)** were filled in while writing this up. Everything else was asked for, or
proposed and agreed, in the conversation.

## Intent

`vscode-worktrees` uses `usage-rs` for little more than parsing, then routes commands with its own
`match`. Use more of what it offers: each command is a struct with its own `Run*` impl, commands
share a context, and `usage-rs` generates the dispatch.

## Goals

- `watch` implements `RunAsyncWith<Context>`. `sync` and `completion` are sync, and implement
  `RunWith<Context>`. **Changed by the user:** `sync` was async at first.
- A new `vscode-worktrees sync` subcommand, which is the default, so plain `vscode-worktrees` still
  syncs once.
- A mistyped subcommand still gets `usage-rs`'s suggestion, so `vscode-worktrees wach` suggests
  `watch`.
- Each command's struct and impl are together, in one file per command.
- `vscode-worktrees completion` doesn't read the current folder.

## Non-goals

- **(call)** Changing events, existing error codes, or how syncing and watching work. **Changed by
  the user:** `vscode_worktrees::cli::usage` was removed later (see "Bad arguments" below).
- **(call)** `usage-rs`'s config, validation, response files, dynamic commands and environment
  variable features. Nothing here needs them.
- **(call)** Declaring outputs and exit codes. They'd add detail to the generated usage spec, but
  nothing uses that yet. They can be added later.
- **(call)** `usage_rs::test`. Its `command!` can't set the folder and environment that the tests
  need to stay away from real VS Code data.

## Anti-goals

- `ui` using `workspace`, `system` or any of the top-level modules.
- A handwritten `match` on the commands.

## Constraints

`usage-rs` stays at 7.4.1, the latest version on 2026-11-30. These were checked in its source or in
a throwaway crate:

- The derive can't generate a root's dispatch if its subcommand is an `Option`. It can still
  generate the command enum's.
- `default_subcommand` breaks suggestions. It sends any unknown word to `sync`, and the error is
  then written for `sync`, which has no subcommands to suggest. The code that finds similar names is
  private. Plain `vscode-worktrees` would also need `default_subcommand_on_empty`, which the Rust
  guide leaves out.
- The generated dispatch is generic over the context. `RunWith<Context>` can be implemented for the
  library's `Completion` because `Context` is ours. Plain `Run` can't be, without a wrapper.
- Global flags, conflicts and `default_if` still work in a flattened struct, before or after the
  subcommand.
- `negate` needs a `bool`, so it can't replace `--color` and `--no-color`, which also need "auto".

## Approaches

For the layout:

- **A: a file per command, with its struct and impl (picked).** It's easy to see everything a
  command does, and to add another. The root and the command enum have to leave `ui`, so it moves
  the most code.
- **B: structs in `ui/cli.rs`, impls in `app.rs`.** The smallest change, but each command is split
  across two files, and `app.rs` grows with each one.
- **C: A, with a wrapper for `completion` that uses `no_ctx`, and a lazy context.** `completion`
  wouldn't get a context, but this adds a wrapper and a closure to avoid building something cheap.
  The closure can't return an error directly, so it doesn't suit setup that can fail.

For plain `vscode-worktrees`, the user first picked an optional subcommand with a handwritten root
impl. They then asked for `sync` to be a subcommand and the default, and for suggestions to keep
working:

- **X: an optional subcommand, with `sync` filled in after parsing (picked).** One line, and the
  enum's dispatch is still generated. Suggestions, `[SUBCOMMAND]` in help, and `vscode-worktrees --`
  all work as they do now. The usage spec only mentions the default in `sync`'s help text.
- **Y: `default_subcommand`, with errors written from a copy of the spec that doesn't have it.**
  Suggestions work, and the usage spec has the default as its own setting. But it has to copy
  `usage-rs`'s tables and parse bad arguments twice. Help still shows `<SUBCOMMAND>`, and
  `vscode-worktrees --` becomes a bad argument.

Handling typos in `sync` itself doesn't work. `usage-rs` only suggests subcommands of the command
where parsing failed, and `sync` has none. Giving it subcommands, or an argument that only allows
their names, would make `vscode-worktrees sync watch` valid. Catching every word would need our own
matching.

## Design

| File | Does |
|---|---|
| `src/main.rs` | setup order, building the context, the one `block_on`, the final error and exit code |
| `src/cli.rs` | `Cli` and `Commands` |
| `src/commands/sync.rs` | `SyncOnce`: today's `run_once` |
| `src/commands/watch.rs` | `Watch`: today's `run_watch` |
| `src/commands/completion.rs` | `RunWith<Context>` for the library's `Completion` |
| `src/app.rs` | `Context`, and what `sync` and `watch` share |
| `src/watch.rs` | the watch loop, as now |
| `src/ui/flags.rs` | `OutputFlags` and `LogFormat`; replaces `src/ui/cli.rs` |

`main` uses `cli`, `commands` and `app`. `cli` uses `commands`, and `commands` uses `app` and
`watch`. `ui`, `workspace` and `system` use none of these. `src/commands/mod.rs` only lists its
modules.

```rust
/// Keeps a VS Code workspace file in step with the repo's git worktrees.
#[derive(Cli)]
#[usage(bin = "vscode-worktrees", version, completion, unknown_flags = "error")]
pub struct Cli {
    /// Workspace file to use, or to create if there's no match
    #[usage(short = 'w', long, global)]
    pub workspace: Option<String>,
    #[usage(flatten)]
    pub output: OutputFlags,
    #[usage(subcommand)]
    pub command: Option<Commands>,
}

#[derive(Subcommands)]
#[usage(run_async_with)]
pub enum Commands {
    /// Sync once (default)
    #[usage(run)]
    Sync(SyncOnce),
    /// Sync when worktrees change, and on a timer, until Ctrl+C
    Watch(Watch),
    /// Generate shell completions
    #[usage(run)]
    Completion(Completion),
}
```

- **Default:** `main` uses `args.command.unwrap_or(Commands::Sync(SyncOnce {}))`. The
  `(default)` in help is part of `sync`'s doc comment, so shell completion shows it too.
- **Context:** `Context` has the `-w` value and `VsCode`. `main` builds it, then runs
  `smol::block_on(command.run_async_with(context))`. Commands own the context. Every `Output` is
  `miette::Result<()>`.
- **Name:** **(call)** The struct is `SyncOnce`, because `Sync` would hide Rust's own `Sync` trait.
- **Current folder:** `sync` and `watch` read it through shared code in `app.rs`. `watch` still
  sets up Ctrl+C before anything that could create the workspace file.
- **Errors:** each moves to the code that returns it. `vscode_worktrees::cli::folder` goes to
  `app.rs`, `vscode_worktrees::cli::ctrl_c` to `watch` and `vscode_worktrees::cli::completion` to
  `completion`. No codes change.
- **Sync code:** `sync`, `completion`, `app::start` and each of the watch loop's syncs run directly
  in `block_on`, because nothing else needs to run there at the same time. **Changed by the user:**
  all of these except `completion` used `smol::unblock` at first, and `sync` and `app::start` were
  async.
- **Output flags:** `OutputFlags` has the six flags other than `-w`, and `settings()`.
  `logging::init` takes it instead of `Cli`. **Changed by the user:** `raw_settings` is
  removed. Output is only set up after parsing.
- **Log format:** it's a plain `LogFormat`, with `default = "pretty"`,
  `default_if("--json", "json")` and `hide_default_value`. This replaces `logging::format`. The
  help text still explains the default, because the generated `(default: pretty)` would be wrong
  with `--json`.
- **Bad arguments:** **(call)** `unknown_flags = "error"` makes `vscode-worktrees completion --bad`
  report an unknown flag, instead of an invalid shell. **Changed by the user:** parsing uses
  `Cli::parse()`, which prints bad arguments as text even with `--json`.
  `vscode_worktrees::cli::usage`, our own `parse` and its handling of completion requests are
  removed. See [the output design](2026-11-30-output-errors-and-logging-design.md).
- **Usage spec:** **(call)** `vscode-worktrees __usage_spec__` stays on, as it is now. It prints a
  description of the CLI, generated from the derive, that the `usage` tool can turn into docs and
  man pages. `CLAUDE.md` just needs to list it as allowed on stdout. It's always KDL, even with
  `--json`. [The output design](2026-11-30-output-errors-and-logging-design.md) lists a KDL usage
  spec as a non-goal, but keeps the command line in the derive, which is where this one comes from.

## Tests

- `vscode-worktrees sync` and plain `vscode-worktrees` do the same thing, and flags work before or
  after `sync`.
- Help lists `sync` as the default, and shell completion suggests it.
- `vscode-worktrees wach` suggests `watch` and `vscode-worktrees syn` suggests `sync`, with and
  without `--json`. Both exit with 2 and print nothing to stdout. `vscode-worktrees --` still syncs.
- `__usage_spec__` prints a spec that includes `sync`, and `completion --bad` reports an unknown
  flag.
- On Unix, `completion` works after its current folder is deleted.
- The existing integration tests still pass. The `--log-format` ones cover what the unit test for
  `logging::format` did, so that unit test is removed. The `raw_settings` test is removed too.

## Docs

Update `CLAUDE.md`: `vscode-worktrees sync`, the file table, the module rules, and the usage spec as
allowed stdout output. **Changed by the user:** it no longer says what's async or when to use
`smol::unblock`.

## Left to the builder

Names of private helpers, how `sync` and `watch` share their setup, and the order of the work.
