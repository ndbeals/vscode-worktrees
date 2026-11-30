# CLAUDE.md

Guidance for Claude Code (and humans) working in this repo. This file is the shared source of
truth: update it when conventions change or emerge, and prefer it over private memory.

## What this is

`vscode-worktrees`, a small command-line tool that finds or creates the VS Code `.code-workspace` file for the
repo it's run in, then syncs the repo's git worktrees into the file's `folders`, so they all show in
the Explorer. It does this once (`vscode-worktrees`) or every 30 seconds (`vscode-worktrees watch`).

## How it works

| File | Does |
|---|---|
| `src/main.rs` | command line and exit code |
| `src/app.rs` | connects the modules |
| `src/output.rs` | messages, and printing them |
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
- It must run from the top of a checkout. It uses the workspace file VS Code has open for that
  folder, then the only one there, or creates one. If it can't tell which to use, it stops with an
  error. Linked worktree roots have no special handling yet.
- VS Code's window list comes from its `storage.json`, which can be out of date. It only counts if
  VS Code is running.
- Live worktrees' entries get `"vscode-worktrees-managed": true`; no other value counts. Once its worktree is
  gone, a marked entry is removed wherever it is, unless it's a live worktree of another repo, since
  repos can share a workspace file. Entries directly under the main checkout's
  `.claude/worktrees/`, and worktrees git still lists as gone, are removed even without the marker.
  All other folders belong to the user.
- It only edits the workspace file and, when creating one, the repo's shared `info/exclude`. It
  never changes `.gitignore`, and never creates, changes or removes worktrees.
- The file is JSONC. Edit it through `jsonc-parser`'s CST so comments, formatting and settings
  survive; never parse and re-serialize it. A one-line entry is marked through its raw `path` value,
  because `append` would spread it over several lines.
- Files are replaced in one step, so a write never leaves one partly written. Symlinks and Unix
  permission bits are kept. Known limit: on Windows, a file's own access rules (ACL) and attributes
  such as Hidden are lost.
- Compare paths with `Place`, which handles case, slashes and links. Never write canonical paths.
  (The one exception is in `worktree_place` in `src/repo.rs`, when no other path is right.)
- Blocking work runs through `smol::unblock`. Only the watch loop and the code that starts each mode
  are async.
- Tests never use real VS Code data or real workspace files. Running `vscode-worktrees` in a real repo changes
  its files, so try it in a temporary one.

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
