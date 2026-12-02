# Remove VS Code window reading

Status: approved on 2026-12-01.

Points marked **(call)** were filled in while writing this up. Everything else was asked for, or
proposed and agreed, in the conversation.

## Why

`vscode-worktrees` reads VS Code's window list (`code.lock` and `storage.json`) to find which
workspace file is open. That makes it depend on a GUI's state, which isn't right for a
command-line tool any more.

## Goals

- Choosing the workspace file uses only the disk and `-w`: the only `.code-workspace` file in the
  top folder, or a new one if there are none, or an error if there are several.
- No code reads VS Code's data or checks whether VS Code is running.

## Non-goals

- No change to `-w`, syncing, watch mode or how a new file is named and created.
- No replacement way of finding the open file.

## Approaches

- **A. Remove everything, including the `open` event's `folder_open` field. Picked.** Breaking
  change. A field that's always `false` would tell programs something untrue.
- **B. Remove the reader, keep `folder_open` as always `false`.** No breaking change, but a dead
  field stays in the interface.

## Changes

- Delete `src/system/vscode.rs` and its `mod` line, and the `sysinfo` and `url` dependencies.
- `src/workspace/choose.rs`: `choose(root)` becomes what `choose_in_root` does now. Remove
  `Choice::Open`, `Selection.folder_open` (so `Selection` may collapse to `Choice`, **(call)**
  if it leaves nothing else) and the window-only errors: `several_open`, `windows_unknown`,
  `window_ignored`. The `several_found` help drops "open the one you want in VS Code".
- `src/app.rs`, `src/main.rs`: remove `Context.vscode` and the `vscode` parameters.
- `src/ui/event.rs`: remove `Reason::Open` and `Event::Open`'s `folder_open`, and the
  "(this folder is open without it)" text. **(call)** `Reason::Only`'s text becomes "only one
  here".
- Tests: delete the ones that fake windows (in `choose.rs`, `app.rs`, `event.rs`), and
  `a_name_never_reads_vscode_data` in `tests/cli/startup.rs`. **(call)** `isolated` in
  `tests/cli/program.rs` stops pointing `APPDATA`/`HOME`/`XDG_CONFIG_HOME` at `no-vscode`.
- `CLAUDE.md`: drop `src/system/vscode.rs` from the table and the rules about VS Code's windows
  and `storage.json`; "uses the workspace file VS Code has open" goes from the syncing rule.

## Left to the builder

- Whether `Selection` survives as a struct.
- Exact wording of help text that mentioned VS Code's windows.
