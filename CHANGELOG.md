# Changelog

Generated from commit messages by `mise run changelog`. Don't edit it by hand.

## v0.0.1 - 2026-12-02

### Breaking changes

- stop reading VS Code's windows

### Features

- find or create the workspace file, sync worktrees into it, and watch
- show reports, JSON output, logs, panics and completions
- sync on git changes and generate command dispatch
- add timestamps, branches, reasons and counts to events
- let -w choose existing files, add watch --interval, and test on CI
- let -w take paths and complete them, and retry busy files
- let RUST_LOG name the program

### Fixes

- match gone paths written through another spelling of a folder

### Docs

- add a README
- install from the GitHub repo
- design the release workflow
- plan the release workflow

### Refactoring

- derive every error

### Other

- ported ad-hoc tool from other codebase to this independent tool.
- drop bacon, add mise.lock, and update Rust to 1.100.1
- stop the tests after 10 failures, not 1
- cache the pinned Rust toolchain and cargo builds
- add mise run dist for release targets
- generate CHANGELOG.md with git-cliff
- add a manually started release workflow
- stop the release when a tag or release lookup fails

