# CLAUDE.md

Guidance for Claude Code (and humans) working in this repo. This file is the shared source of
truth: update it when conventions change or emerge, and prefer it over private memory.

## What this is

`vscode-worktrees`, a small command-line tool that syncs a repo's git worktrees into the `folders` of its VS
Code `.code-workspace` file, so they all show in the Explorer.

## How it works

`src/main.rs` is the command line; `src/worktrees.rs` does the sync and holds the unit tests.

- Git decides what's a worktree (`git worktree list --porcelain -z`). Never scan directories:
  deleted worktrees can leave folders behind. Worktrees git calls prunable, or whose folder is
  gone, are skipped.
- It edits the main checkout's workspace file, whichever checkout it runs from.
- It only removes entries directly under `.claude/worktrees/` that are no longer live worktrees.
  Other folders belong to the user.
- It only edits the workspace file; it never creates, changes or removes worktrees.
- The file is JSONC. Edit it through `jsonc-parser`'s CST so comments, formatting and settings
  survive; never parse and re-serialize it.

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
| `run` | run `vscode-worktrees`; args after `--` go to it |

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
