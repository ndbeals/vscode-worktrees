# CLAUDE.md

Guidance for Claude Code (and humans) working in this repo. This file is the shared source of
truth: update it when conventions change or emerge, and prefer it over private memory.

## What this is

`vscode-worktrees`, a small command-line tool that finds or creates the VS Code `.code-workspace`
file for the repo it's run in, then syncs the repo's git worktrees into the file's `folders`, so
they all show in the Explorer. It does this once (`vscode-worktrees` or `vscode-worktrees sync`), or
whenever worktrees change and on a timer, 30 seconds by default (`vscode-worktrees watch`).

Flags, before or after the subcommand: `-w` chooses or creates a file, `--json` is for programs that
call `vscode-worktrees`, `-v`/`-vv` and `--log-format` control logs, `-q` hides normal output, and
`--color`/`--no-color` override the automatic choice.

## How it works

| File | Does |
|---|---|
| `src/main.rs` | setup order, the default command, the final error and exit code |
| `src/app.rs` | the commands' context and shared steps |
| `src/cli.rs` | the command line |
| `src/commands/sync.rs` | `vscode-worktrees sync`, the default |
| `src/commands/watch.rs` | `vscode-worktrees watch` |
| `src/commands/completion.rs` | `vscode-worktrees completion` |
| `src/watch.rs` | the watch loop |
| `src/ui/flags.rs` | output and log flags |
| `src/ui/event.rs` | events, and their text and JSON |
| `src/ui/output.rs` | output settings, and printing |
| `src/ui/report.rs` | turning errors into reports, and `ParseError` |
| `src/ui/logging.rs` | log filter, format and setup |
| `src/ui/panics.rs` | showing panics as reports |
| `src/workspace/choose.rs` | choosing the workspace file |
| `src/workspace/name.rs` | naming a new file |
| `src/workspace/create.rs` | the new file and its ignore rule |
| `src/workspace/folders.rs` | edits to the workspace file's text |
| `src/workspace/sync.rs` | one sync, from disk to disk |
| `src/system/repo.rs` | everything that uses `gix` |
| `src/system/git_watch.rs` | noticing changes to git's data |
| `src/system/paths.rs` | `Place`: comparing and writing paths |
| `src/system/files.rs` | safely replacing and creating files |
| `tests/common/mod.rs` | test repos and folder links, shared with the unit tests |
| `tests/cli/main.rs` | tests that run the built program, and their list of modules |
| `tests/cli/program.rs` | running `vscode-worktrees`, and reading its output |
| `tests/cli/ctrl_c.rs` | pressing Ctrl+C on each system, and its tests |
| `tests/cli/watching.rs` | running `vscode-worktrees` in the background, with time limits |
| `tests/cli/workspace.rs` | making and checking workspace files, and deleting worktrees |
| `tests/cli/startup.rs` | tests of starting up |
| `tests/cli/once.rs` | tests of one-off runs and existing files |
| `tests/cli/watch.rs` | tests of watch mode |

- `ui` is what the user types and sees, `workspace` is the workspace file, and `system` is git and
  the disk. Outside tests, `ui` uses neither of the others, `system` only uses `ui`, and
  `workspace` can use both. None of them uses `app`, `cli`, `commands` or `watch`. Each `mod.rs`
  only lists its modules, with no re-exports.
- Each command is a struct with a `RunAsyncWith<Context>` impl, or `RunWith<Context>` and
  `#[usage(run)]` if it's sync. `usage-rs` generates the dispatch. `main` fills in `sync`, because
  `default_subcommand` would stop suggestions for mistyped commands. Commands that need the current
  folder get it through `app::start`.
- Git, read through `gix` and never the CLI, decides what's a worktree. Never scan directories to
  find them: deleted worktrees can leave folders behind. Don't use `gix`'s `is_prunable()`, because
  it treats a failed read as gone. Failed reads never remove entries.
- Syncing must run from the top of a checkout. It uses the only workspace file there, or creates
  one. If there are several, it stops with an error. It never reads VS Code's data or checks
  whether VS Code is running. Linked worktree roots have no special handling yet.
- `-w` chooses the file with that name in the top folder, or creates it. Names follow the disk's
  case rules. One leading `./`, or `.\`
  on Windows, is allowed, because tab completion adds it. A value with a folder, or an absolute
  path, names an existing file anywhere; it's an error if there's none, because new files need a
  plain name. Its completion suggests
  `*.code-workspace` files and folders (`value_hint` with `extensions`); the shell does the listing.
- Watch mode syncs soon after git's shared data shows a worktree being added, moved or removed, or
  its `config` changes. It also syncs on a timer, because deleting a worktree's folder by hand
  doesn't change git's data. The timer is 30 seconds, or `watch --interval <SECONDS>` (whole
  seconds, 1 or more; only after `watch`). It changes nothing else, such as the settle and recheck
  waits. File events only decide when to sync. They're not a way to find
  worktrees.
- Start a new file watcher before each sync, so every change is seen by one of them. Git deletes
  `.git/worktrees` with the last worktree, which ends any watch on it. Wait a moment after a change,
  because git creates `gitdir` empty and then fills it in. If watching fails, warn and keep using
  the timer.
- Live worktrees' entries get `"vscode-worktrees-managed": true`; no other value counts. Once its
  worktree is gone, a marked entry is removed wherever it is, unless it's a live worktree of another
  repo, since repos can share a workspace file. Entries directly under the main checkout's
  `.claude/worktrees/`, and worktrees git still lists as gone, are removed even without the marker.
  All other folders belong to the user.
- Syncing only edits the workspace file and, when creating one, the repo's shared `info/exclude`.
  `vscode-worktrees completion <shell>` works anywhere, and only writes a file (the shell's
  completion script) with `--install`. Tests never use `--install`, because it writes to the real
  user folders. `vscode-worktrees` never changes `.gitignore`, and never creates, changes or removes
  worktrees.
- Branches are only for messages, and are only read for this repo's worktrees. A failed branch read
  is only logged. It never gives a warning, fails a sync or changes an entry.
- The file is JSONC. Edit it through `jsonc-parser`'s CST so comments, formatting and settings
  survive; never parse and re-serialize it. A one-line entry is marked through its raw `path` value,
  because `append` would spread it over several lines.
- Files are replaced in one step, so a write never leaves one partly written. `replace` first checks
  that the file still has the contents the edit was based on. If another program saved it since,
  the sync or edit starts over from the new contents instead of undoing that save. Known limit: a
  save in the moment between that check and the replacement is still lost. Windows won't replace a
  file that another program has open, so `replace` keeps trying for up to a second. Symlinks and Unix
  permission bits are kept. Known limit: on Windows, a file's own access rules (ACL) and attributes
  such as Hidden are lost.
- Compare paths with `Place`, which handles case, slashes and links, also for paths that are
  gone: those are compared through the nearest folder above them that exists. Never write canonical paths.
  (The one exception is in `worktree_place` in `src/system/repo.rs`, when no other path is right.)
- stdout only has events, `--help`, `--version`, the usage spec, completion scripts and replies to
  completion requests. `vscode-worktrees __usage_spec__` always prints KDL, even with `--json`.
  Completion output, including what `--install` prints to stderr, is always plain text, even with
  `--json`, and `-q` doesn't hide it. Reports (errors, warnings and panics) and logs go to stderr. A
  problem that's reported isn't also logged.
- `Cli::parse()` runs before any other setup except the panic hook. Don't check the raw arguments
  for flags. `usage-rs` prints help, the version, the usage spec, completion replies and bad
  arguments, then exits. Bad arguments are always text on stderr with exit code 2, even with
  `--json`. `--color` and `--no-color` don't affect what it prints, but `NO_COLOR` does.
- JSON reports never contain colour codes, not even escaped ones or ones from a path. Check this on
  the parsed JSON, because the raw JSON hides an escaped ESC.
- Event names, their fields and error codes are an interface for programs that call
  `vscode-worktrees`. Adding one is fine, but changing or removing one is a breaking change.
  Messages, help and log contents can change at any time.
- Text events are `<timestamp> <type><padding> <message>`. The timestamp is the same as in logs. The
  type is a word of up to 7 letters, and the message doesn't repeat it. JSON events have the same
  message, put the time in `timestamp` like JSON logs, and use `event` instead of the type.
- Print our own output through `src/ui/output.rs`, never with a print macro, which can panic if a
  stream is closed.
- Send events and warnings with `output::event` and `output::warn`. Don't pass callbacks or
  reporters around. Tests use `output::capture`, which only sees its own thread. Name providers
  return errors instead, and `first_name` reports them as warnings.
- Logs are `tracing` events, not spans, with paths and other values in fields. Logging never
  changes a decision. `RUST_LOG` targets can use the program's name, `vscode-worktrees`, for the
  crate's, `vscode_worktrees`.
- Tests never use real workspace files. Running `vscode-worktrees` in a real
  repo changes its files, so try it in a temporary one.
- Tests get the paths of worktrees outside the repo from git, with `listed_path`. Don't build them
  from the temporary folder's path, because it can be written in two ways: `/var` and
  `/private/var` on macOS, or short and long names on Windows.
- Tests run `vscode-worktrees` in the background with `Running`, or `Watching` for watch mode with
  JSON. Make the `TestRepo` first, so `vscode-worktrees` is stopped before its repo is deleted.
  Every wait has the same 60-second limit, `LIMIT`.
- Tests press Ctrl+C with `press_ctrl_c`. Linux and macOS send `SIGINT`. On Windows, the test
  program runs itself again as a helper, which leaves its own console, attaches to the console of
  `vscode-worktrees` and sends it a real Ctrl+C. It sends nothing if an earlier step fails. Never
  replace it with Ctrl+Break, which would stop `vscode-worktrees` even if it ignored Ctrl+C.
- On Windows, each `vscode-worktrees` that `Running` starts has its own hidden console, because
  Ctrl+C goes to every process in a console. Otherwise, it could also stop the tests and whatever
  runs them. New processes inherit whether Ctrl+C is ignored, so `prepare` turns it back on before
  starting one. Only the test that checks an ignored Ctrl+C uses `CREATE_NEW_PROCESS_GROUP`, which
  turns it off. `unsafe` code only goes in `tests/cli/ctrl_c.rs`.
- Watch tests of git changes use `--interval 3600`, so the timer can't hide broken change detection.
  Use `--interval 1` only for deleting a worktree by hand, or changing only the workspace file,
  while `vscode-worktrees` runs.
- Before changing anything in a watch test, wait for the first sync's `sync finished` log, as
  `Watching::start` does. `open` is sent before the file watcher starts, so it's too early. Tests
  wait for no other log, and in the tests, its text is only in `tests/cli/watching.rs`.

## Errors

- Functions return `miette::Result`, unless their caller needs a typed error. Every error and
  warning the user sees gets a `vscode_worktrees::<area>::<problem>` code, except bad arguments.
  Only add help if the fix is known, and don't repeat a cause in the message.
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
- Convert every `gix` error with `git_error` in `src/system/repo.rs`, which keeps its causes.

## Toolchain

- **Rust** is pinned in `rust-toolchain.toml` (the single source of truth). `mise.toml` sets
  `idiomatic_version_file_enable_tools = ["rust"]` so mise reads it; never add `rust` to
  `mise.toml` `[tools]`. Check with `mise exec -- rustup show active-toolchain`.
- **Every other tool** the project uses is listed in the project `mise.toml`, even if it's
  installed globally, and `mise.lock` pins its exact version and checksums. A fresh clone plus
  `mise install` must be enough. Exact versions live in `mise.lock`, so `mise.toml` can say `latest`
  (as sccache does). After changing any version, including `rust-toolchain.toml`'s channel, run
  `mise lock`; `mise lock --bump` updates `latest` tools and `mise lock --check` verifies. git can't
  be installed by mise, so it's only named in a comment.
- **sccache** (in `mise.toml`, wired up in `.cargo/config.toml`) shares one machine-wide
  compile cache across all checkouts and worktrees. Each worktree keeps its own `target/` so
  parallel builds never wait on cargo's build lock; never share a `CARGO_TARGET_DIR` between
  worktrees. Its settings are in both files; keep them in sync. Check hits with
  `mise exec -- sccache --show-stats`.
  CI turns it off through `mise.ci.toml` (`RUSTC_WRAPPER = ""`, loaded by `mise_env: ci`), because
  its cache isn't kept between jobs and `Swatinem/rust-cache` restores built dependencies.

## Tasks

| `mise run …` | does |
|---|---|
| `build` / `check` | build / type-check |
| `release` | build with the release profile (slower to build) |
| `dist -- <target>` | build a release binary for one target (used by the release workflow) |
| `changelog` | rebuild `CHANGELOG.md` from git history (never edit it by hand) |
| `prepare-release -- <version>` | release steps 1-4 below |
| `install` | build like `release`, and install `vscode-worktrees` to cargo's bin folder |
| `test` | nextest (passes with zero tests) |
| `fmt` / `lint` | rustfmt / clippy |
| `run` | sync once with `vscode-worktrees`; args after `--` go to it (such as `watch`) |

## Releases

`.github/workflows/release.yml` is started by hand, or by `mise run prepare-release`. It releases the
commit `main` points to as `v<version>` from `Cargo.toml`, after waiting for `Test` to pass on that
exact commit. It
builds six targets (Linux musl and Windows on their own runners, both Macs on a macOS runner), then
`gh release create` makes the tag and the release, with this version's section of `CHANGELOG.md` as
the notes. `cliff.toml` sets the changelog's format; the workflow finds a version by its
`## v<version> - ` heading.

`mise run prepare-release -- <version>` does all four steps on a clean, up-to-date `main`, and stops
early if anything is off.

1. Bump `version` in `Cargo.toml`.
2. `git fetch --tags` (the workflow makes tags on GitHub, and git-cliff splits history at them),
   then `mise run changelog`.
3. Commit as `chore(release): v<version>`, which the changelog leaves out, and push to `main`.
4. Run **Release** (`gh workflow run release.yml --ref main`). It waits for `Test` itself.

Never edit `CHANGELOG.md` by hand: the next `mise run changelog` rebuilds it. The workflow never
commits. It refuses to run if the tag, a release or a draft for the version exists. If the release
job fails partway, it leaves at most a draft: delete it, then run the workflow again.

## Cross-platform

Developed and used on Windows. Keep the habits below so it works on Linux and macOS too.

- Put OS-specific code behind `cfg`, with the same API everywhere.
- No OS- or shell-specific committed config; task bodies are plain `cargo` commands. The exception
  is a task that needs checks or loops: it's a bash script in `mise-tasks/`, which runs everywhere
  git does (Git for Windows includes bash).
  Machine-specific tweaks (linkers, env) go in uncommitted local config. Settings for a release
  target, such as `rust-lld` for the musl targets in `.cargo/config.toml`, work from any host and
  are committed.

## Priorities

Fast local iteration until there are usable builds. CI (`.github/workflows/test.yml`) runs the
tests on Windows, Linux and macOS. Its other checks (cargo-deny, hooks, strict lints) come later,
driven by real usage. Lints warn; warnings never fail a build. The exceptions
are `unsafe` code, which fails any build, and Clippy's `correctness` lints, which fail
`mise run lint`.

## Docs and worktrees

Design docs and plans live in `docs/superpowers/{specs,plans}/`. When brainstorming in the
foreground, write them in the main checkout so they're visible in the editor; a worktree starts
when implementation starts. Background jobs work in a worktree and commit locally; share local
file paths to the docs.

To merge a worktree branch into `main`, exit the worktree first (`ExitWorktree` with
`action: "keep"`, or `cd` to the root checkout), then run `git merge --squash <branch>` from the
root checkout and commit. Give a branch of several commits a message that sums it up, with their
subjects listed under `Squashes:`. `main` is checked out there, so it can't be checked out or
merged into from inside a worktree.

Never make merge commits. `main` has a GitHub ruleset that requires linear history, pull
requests can only be squash-merged, and `git config merge.ff only` (run it once in a new clone)
makes a plain `git merge` refuse to make one.

## Git

Never push to the remote unless explicitly asked. Commit locally only.
