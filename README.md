# vscode-worktrees

Keeps a VS Code `.code-workspace` file in sync with your repo's git worktrees, so every worktree
shows up as a folder in the Explorer.

## Install

Download the archive for your system from the
[latest release](https://github.com/ndbeals/vscode-worktrees/releases/latest), and put
`vscode-worktrees` somewhere on your `PATH`. Or install it with [mise](https://mise.jdx.dev):

```sh
mise use -g github:ndbeals/vscode-worktrees
```

Or build it yourself, with Rust and git:

```sh
cargo install --locked --git https://github.com/ndbeals/vscode-worktrees
```

## Use

Run it from the top folder of a checkout:

```sh
vscode-worktrees          # sync once
vscode-worktrees watch    # keep syncing until Ctrl+C
```

```
created my-app.code-workspace (none found here)
open    /home/me/code/my-app/my-app.code-workspace in VS Code to see worktrees
added   /home/me/code/my-app-feature [feature] (wasn't listed)
success 1 added, exiting
```

Each line also starts with a timestamp, left out here. Open the workspace file in VS Code
(**File > Open Workspace from File**), and it will show every worktree.

Run it again after adding or removing worktrees, or leave `watch` running. It syncs as soon as git
adds, moves or removes a worktree. It also syncs every 30 seconds, to catch worktree folders
deleted by hand. Use `watch --interval <SECONDS>` to change that.

## Which workspace file it uses

- **One in the top folder:** it uses that one.
- **None:** it creates one, named after `package.name` in `Cargo.toml` or else the folder. It adds
  the new file to `.git/info/exclude`, so git ignores it without touching `.gitignore`.
- **Several:** it stops with an error. Pick one with `-w <name>`.

`-w <name>` uses `<name>.code-workspace` in the top folder, and creates it if it doesn't exist.
Give it a path, such as `-w ../shared.code-workspace`, to use an existing file somewhere else.

## What it changes

- Only the workspace file's `folders` list. Comments, formatting and settings are kept.
- Entries it adds are marked `"vscode-worktrees-managed": true`, and removed once their worktree
  is gone. Folders you added yourself are left alone, unless git still lists them as a gone
  worktree, or they're directly under `.claude/worktrees/` (Claude Code's worktrees) and gone.
- It never creates or removes worktrees, and never changes `.gitignore`.

## Options

| Flag | Does |
|---|---|
| `-w`, `--workspace <FILE>` | Workspace file to use, or to create |
| `--json` | Write events, warnings, errors and logs as JSON lines, for scripts |
| `-q`, `--quiet` | Hide normal output, but not errors and warnings |
| `-v`, `-vv` | Log why it does things. `RUST_LOG` also works. |
| `--color`, `--no-color` | Override the automatic choice. `NO_COLOR` is respected. |

Flags can go before or after `sync` or `watch`. It exits with 0 on success, 2 for bad arguments,
and another non-zero code for any other error.

For shell completions, run `vscode-worktrees completion <shell>` to print the script, or add
`--install` to put it where the shell looks for it. It supports bash, zsh, fish, PowerShell, elvish
and nushell.

## License

[GPL-3.0](LICENSE)
