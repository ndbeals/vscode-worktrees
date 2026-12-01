# CLAUDE.md

Guidance for Claude Code (and humans) working in this repo. This file is the shared source of
truth: update it when conventions change or emerge, and prefer it over private memory.

## What this is

`vscode-worktrees`, a small command-line tool that finds or creates the VS Code `.code-workspace` file for the
repo it's run in, then syncs the repo's git worktrees into the file's `folders`, so they all show in
the Explorer. It does this once (`vscode-worktrees`) or every 30 seconds (`vscode-worktrees watch`).

Flags, before or after `watch`: `-w` names a new file, `--json` is for programs that call `vscode-worktrees`,
`-v`/`-vv` and `--log-format` control logs, `-q` hides normal output, and `--color`/`--no-color`
override the automatic choice.

## How it works

| File | Does |
|---|---|
| `src/main.rs` | setup order, the final error and exit code |
| `src/cli.rs` | command line, and bad arguments |
| `src/app.rs` | connects the modules |
| `src/report.rs` | turning errors into reports, and `ParseError` |
| `src/output.rs` | events, output settings, and printing |
| `src/logging.rs` | log filter, format and setup |
| `src/panics.rs` | showing panics as reports |
| `src/paths.rs` | `Place`: comparing and writing paths |
| `src/repo.rs` | everything that uses `gix` |
| `src/folders.rs` | edits to the workspace file's text |
| `src/files.rs` | safely replacing and creating files |
| `src/sync.rs` | one sync, from disk to disk |
| `src/vscode.rs` | whether VS Code is running, and its windows |
| `src/choose.rs` | choosing the workspace file |
| `src/name.rs` | naming a new file |
| `src/create.rs` | the new file and its ignore rule |
| `src/watch.rs` | the watch loop |
| `tests/common/mod.rs` | test repos and folder links, shared with the unit tests |
| `tests/cli.rs` | tests that run the built program |

- Git, read through `gix` and never the CLI, decides what's a worktree. Never scan directories to
  find them: deleted worktrees can leave folders behind. Don't use `gix`'s `is_prunable()`, because
  it treats a failed read as gone. Failed reads never remove entries.
- Syncing must run from the top of a checkout. It uses the workspace file VS Code has open for that
  folder, then the only one there, or creates one. If it can't tell which to use, it stops with an
  error. Linked worktree roots have no special handling yet.
- VS Code's window list comes from its `storage.json`, which can be out of date. It only counts if
  VS Code is running.
- Live worktrees' entries get `"vscode-worktrees-managed": true`; no other value counts. Once its worktree is
  gone, a marked entry is removed wherever it is, unless it's a live worktree of another repo, since
  repos can share a workspace file. Entries directly under the main checkout's
  `.claude/worktrees/`, and worktrees git still lists as gone, are removed even without the marker.
  All other folders belong to the user.
- Syncing only edits the workspace file and, when creating one, the repo's shared `info/exclude`.
  `vscode-worktrees completion <shell>` works anywhere, and only writes a file (the shell's completion script)
  with `--install`. Tests never use `--install`, because it writes to the real user folders. `vscode-worktrees`
  never changes `.gitignore`, and never creates, changes or removes worktrees.
- The file is JSONC. Edit it through `jsonc-parser`'s CST so comments, formatting and settings
  survive; never parse and re-serialize it. A one-line entry is marked through its raw `path` value,
  because `append` would spread it over several lines.
- Files are replaced in one step, so a write never leaves one partly written. Symlinks and Unix
  permission bits are kept. Known limit: on Windows, a file's own access rules (ACL) and attributes
  such as Hidden are lost.
- Compare paths with `Place`, which handles case, slashes and links. Never write canonical paths.
  (The one exception is in `worktree_place` in `src/repo.rs`, when no other path is right.)
- stdout only has events, `--help`, `--version`, completion scripts and replies to completion
  requests. Completion output, including what `--install` prints to stderr, is always plain text,
  even with `--json`, and `-q` doesn't hide it. Write the replies without `anstream`, which removes
  control characters that shells need. Reports (errors, warnings and panics) and logs
  go to stderr. A problem that's reported isn't also logged.
- JSON reports never contain colour codes, not even escaped ones or ones from a path. Check this on
  the parsed JSON, because the raw JSON hides an escaped ESC.
- Event names, their fields and error codes are an interface for programs that call `vscode-worktrees`. Adding
  one is fine, but changing or removing one is a breaking change. Messages, help and log contents
  can change at any time.
- Print through `src/output.rs`, never with a print macro, which can panic if a stream is closed.
- Send events and warnings with `output::event` and `output::warn`. Don't pass callbacks or
  reporters around. Tests use `output::capture`, which only sees its own thread. Name providers
  return errors instead, and `first_name` reports them as warnings.
- Logs are `tracing` events, not spans, with paths and other values in fields. Logging never
  changes a decision.
- Blocking work runs through `smol::unblock`. Only the watch loop and the code that starts each mode
  are async.
- Tests never use real VS Code data or real workspace files. Running `vscode-worktrees` in a real repo changes
  its files, so try it in a temporary one.

## Errors

- Functions return `miette::Result`, unless their caller needs a typed error. Every error and
  warning the user sees gets a `vscode_worktrees::<area>::<problem>` code. Only add help if the fix is known, and
  don't repeat a cause in the message.
- Give every one of them a type that derives `thiserror::Error` and `miette::Diagnostic`, even if
  it's only used once. Put the message in `#[error]`, and the code, help and severity in
  `#[diagnostic]`. Group related ones in an enum for each module. Use a `#[help]` field if the help
  isn't fixed text.
- If it wraps another error, such as an I/O error, make that its `source`. Keep the source typed. A
  `Report` isn't an `Error`, so it can't be a source. Only make one at the end.
- A type that's only used as a source doesn't need `Diagnostic` or a code. If it can hold different
  errors, use `#[error(transparent)]` for them, so no cause is repeated or lost.
- Use `wrap_err` to add a message and keep the code, help, severity and labels.
- If a derived error's code depends on where it's used, as with `ParseError`, wrap it in a variant
  with `#[error(transparent)]` and `#[diagnostic(forward(error), code(…))]`. `forward` keeps
  everything the variant doesn't set.
- Outside tests, don't use `diagnostic!` or `miette!`.
- Never use `#[diagnostic_source]`, because JSON reports leave out that diagnostic's details.
- Move errors instead of cloning or comparing them. The exception is the I/O error in a `Place`,
  which is shared because the same place can be reported more than once.
- `output::warn` shows any error as a warning. Watch mode reports every failed sync and every
  warning, including repeats.
- Don't use miette's hook or a `Report`'s `Debug` output to show reports. Use `report::json` and
  `report::graphical`.
- Convert every `gix` error with `git_error` in `src/repo.rs`, which keeps its causes.

## Toolchain

- **Rust** is pinned in `rust-toolchain.toml` (the single source of truth). `mise.toml` sets
  `idiomatic_version_file_enable_tools = ["rust"]` so mise reads it; never add `rust` to
  `mise.toml` `[tools]`. Check with `mise exec -- rustup show active-toolchain`.
- **Every other tool** the project uses is pinned in the project `mise.toml`, even if it's
  installed globally. A fresh clone plus `mise install` must be enough.
- **sccache** (pinned in `mise.toml`, wired up in `.cargo/config.toml`) shares one machine-wide
  compile cache across all checkouts and worktrees. Each worktree keeps its own `target/` so
  parallel builds never wait on cargo's build lock; never share a `CARGO_TARGET_DIR` between
  worktrees. Its settings are in both files; keep them in sync. Check hits with
  `mise exec -- sccache --show-stats`.

## Tasks

| `mise run …` | does |
|---|---|
| `build` / `check` | build / type-check |
| `release` | build with the release profile (slower to build) |
| `install` | build like `release`, and install `vscode-worktrees` to cargo's bin folder |
| `test` | nextest (passes with zero tests) |
| `fmt` / `lint` | rustfmt / clippy |
| `dev` | bacon watch loop |
| `run` | sync once with `vscode-worktrees`; args after `--` go to it (such as `watch`) |

## Cross-platform

Developed and used on Windows. Keep the habits below so it works on Linux and macOS too.

- Put OS-specific code behind `cfg`, with the same API everywhere.
- No OS- or shell-specific committed config; task bodies are plain `cargo` commands.
  Machine-specific tweaks (linkers, env) go in uncommitted local config.

## Priorities

Fast local iteration until there are usable builds. Quality gates (CI, cargo-deny, hooks, strict
lints) come later, driven by real usage. Lints warn; warnings never fail a build. The exceptions
are `unsafe` code, which fails any build, and Clippy's `correctness` lints, which fail
`mise run lint`.

## Docs and worktrees

Design docs and plans live in `docs/superpowers/{specs,plans}/`. When brainstorming in the
foreground, write them in the main checkout so they're visible in the editor; a worktree starts
when implementation starts. Background jobs work in a worktree and commit locally; share local
file paths to the docs.

To merge a worktree branch into `main`, exit the worktree first (`ExitWorktree` with
`action: "keep"`, or `cd` to the root checkout), then run the merge from the root checkout.
`main` is checked out there, so it can't be checked out or merged into from inside a worktree.

## Git

Never push to the remote unless explicitly asked. Commit locally only.
