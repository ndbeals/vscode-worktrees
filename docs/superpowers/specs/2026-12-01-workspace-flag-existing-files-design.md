# Completing `-w` with workspace files

Status: approved on 2026-12-01. Points marked **(call)** were filled in while writing this up.

## Why

The user wants `-w <Tab>` to suggest the `*.code-workspace` files and folders in the current folder,
and `-w folder/<Tab>` to do the same inside `folder/`. Today `-w` has no completion rule, so the
shell offers every file.

## Already on `main`

These came from the integration tests design
(`docs/superpowers/specs/2026-12-01-integration-tests-design.md`), in `bb3f984` and `699219a`:

- `-w <name>` chooses the file with that name directly in the root, or creates it. VS Code's windows
  aren't read. `.code-workspace` is optional, and one leading `./`, or `.\` on Windows, is allowed
  because tab completion adds it.
- A value with any other folder part, such as `./sub/mine` or `../mine`, is a `vscode_worktrees::name::invalid`
  error, checked before anything else.
- `flag_ignored` is gone (a breaking change). `using` has the reason `named`, and `created` says
  `(named with -w)`. `open` is always sent with `-w`.
- The help says "Workspace file to use, or to create if there's no match".

So the earlier draft of this doc is mostly done. What's left is completion, and the open question.

## Completion

On the `workspace` field in `src/cli.rs`:

```rust
#[usage(short = 'w', long, global, value_hint = usage_rs::ValueHint::FilePath, extensions("code-workspace"))]
```

The binary answers `\x01extensions\tcode-workspace`. The generated script lists paths with the shell's
own file completion, keeping only those files and folders. A spike against usage-rs 7.4.1 showed:

| Typed | pwsh 7 and Windows PowerShell 5.1 | bash |
|---|---|---|
| `-w <Tab>` | `.\a.code-workspace`, `.\folder`, `'.\other dir'` | `a.code-workspace`, `folder`, `other dir` |
| `-w folder/<Tab>` | `.\folder\c.code-workspace`, `.\folder\sub` | `folder/c.code-workspace`, `folder/sub` |

`b.txt` and `folder/d.txt` were never offered. The `.\` that PowerShell adds is already accepted.

Folders are always offered: `extensions` keeps them, and usage-rs has no setting to drop them.

## Approaches

- **`value_hint = FilePath` plus `extensions` (proposed).** One attribute. The shell does the
  listing, so quoting, `~` and folders with spaces keep working. It offers folders, so `-w` accepts
  paths to existing files (below). Chosen.
- **A `complete = fn` completer.** Rejected, because the user wants to browse into folders. It would read the root itself and offer bare names, with no folders
  and no `.\`. That matches today's root-only `-w` exactly, but it's more code, and it has to handle
  prefixes and quoting itself.
- **No completer (today).** It offers every file.

## `-w` accepts paths to existing files

The user chose this, so completion's folders lead somewhere `-w` accepts.

- **A plain name** (after one leading `./`, or `.\` on Windows): unchanged. It chooses or creates
  the file directly in the root.
- **A value with any other folder part, or an absolute path:** it names an **existing** file. Add
  `.code-workspace` unless it already ends with it, as for names. Resolve it against the root (the
  current folder). If that's a file, use it: `Choice::Named`, the `using` event with reason
  `named`, and `open` as for any `-w` file. Store the path as the root joined with the value,
  never canonicalized.
- **It doesn't exist, or isn't a file:** an error, and nothing is created or changed. **(call)** A
  new code, `vscode_worktrees::choose::no_file` (it's raised where the file is chosen): "the -w file <path> doesn't exist", with the help "a new file
  needs a plain name, without a folder". It's checked before any VS Code code, like the rest of `-w`.
- **It can't be checked** (any other error): `vscode_worktrees::choose::unreadable`, as `choose_named` does now.
- **(call)** The file doesn't have to list the root. Choosing it with `-w` is the user's decision,
  and syncing adds the worktrees as for any file stored elsewhere.
- Case and links follow the disk, since the path is used as written.
- New files outside the root stay a non-goal, so `flag_name`'s rule for new names doesn't change.
- `flag_name`, which checks new names, doesn't change, so `a_flag_can_start_with_the_current_folder`
  still passes. A new parser decides between a name and a path: `./sub/mine`, `.\sub\mine`,
  `../mine` and `././mine` are paths. **(call)** `./` alone, and any value ending in a folder
  separator, stay invalid, because they have no file name.
- How `flag_name` tells the two apart, and whether `choose_named` takes an enum, are left to the
  builder, within the layering in `CLAUDE.md`.

## Tests and docs

- `answers_completion_requests` in `tests/cli/main.rs` expects `\x01extensions\tcode-workspace`
  after `vscode-worktrees -w ` and `vscode-worktrees --workspace `, instead of `\x01files`.
- Unit tests: a path to an existing file in a subfolder and outside the root is chosen; a missing
  path and a folder are `vscode_worktrees::choose::no_file` with nothing changed; a plain name still creates.
- A test in `tests/cli/once.rs`: `-w sub/x.code-workspace` uses that file and leaves the root's
  files alone.
- `CLAUDE.md`: `-w` also takes a path to an existing file, and completes workspace files and
  folders. Update the `-w` line about one leading `./`.
- The help: "Workspace file to use, or to create if there's no match" still fits. **(call)** Unchanged.
- The discovery design's `-w` paragraph and the integration tests design's "directly in the root":
  add a line about paths.
