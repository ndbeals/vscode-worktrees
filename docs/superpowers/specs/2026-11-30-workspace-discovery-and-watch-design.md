# Workspace discovery and watch mode

Status: approved on 2026-11-30.

Points marked **(call)** were filled in while writing this up. Everything else was asked for, or
proposed and agreed, in the conversation.

## Intent

Today, seeing a new worktree's files in VS Code means adding the worktree by hand as a new root in
the `.code-workspace` file. `vscode-worktrees` should do that instead, in any repo, and keep it up to date while
it's left running.

The worktree that prompted this was worked on by Claude for many minutes before anyone wanted to
look at its files. A check every 30 seconds is soon enough.

`vscode-worktrees` can't do this in other repos yet: `src/worktrees.rs` hard-codes `PCPanel-rs.code-workspace`.

## Goals

- Find the right workspace file from the folder `vscode-worktrees` is run in, or create one.
- Add live worktrees to it, and remove entries **at any location** once their worktree is gone.
- Do this once (`vscode-worktrees`) or on a timer, every 30 seconds by default (`vscode-worktrees watch`, `--interval`).
- Parse the command line with `usage-rs`, read git data with gitoxide (`gix`) instead of the git
  CLI, and use `smol` where async makes sense.

## Non-goals

Later:

- Making an open VS Code window reopen with the workspace file.
- Launching VS Code with the workspace file.
- Special handling for running from the root of a linked worktree. It's deferred until it comes up.
  See [Where it runs](#where-it-runs) for what happens until then.

Not planned:

- Starting automatically, or running as a background service.
- **(call)** VS Code Insiders, VSCodium and other forks, portable mode, or a custom
  `--user-data-dir`. Only stable VS Code with its default user data folder is detected.
- **(call)** Detecting remote windows (WSL, SSH or containers). If `vscode-worktrees` runs inside a remote, VS
  Code's window list is on the local machine, so `vscode-worktrees` continues as if no windows were open. It
  still uses a single workspace file in the root.

## Anti-goals

- Editing a workspace file when `vscode-worktrees` knows it can't tell which one is right.
- Removing folders that were never worktrees. Those belong to the user.
- Losing comments, formatting or settings. All edits, including the new marker, go through
  `jsonc-parser`'s CST, as today.
- Creating, changing or removing worktrees.

## Constraints

- Developed and used on Windows. It should also work on Linux and macOS, with OS-specific code
  behind `cfg` and the same API everywhere.
- Rust stays pinned at 1.100.0. Versions checked on 2026-11-30: `usage-rs` 7.4.1 (needs Rust 1.91),
  `gix` 0.91.0 (needs Rust 1.95) and `smol` 2.0.2 (needs Rust 1.63).
- `unsafe` follows the existing rule in `Cargo.toml`.

## Approaches

### Knowing that an entry was a worktree

Once git forgets a worktree, its entry looks like any other folder.

- **A. A saved list inside `.git`.** It works across restarts and can't be committed, but it's an
  extra file to maintain. This was the recommendation.
- **B. A saved list in the workspace file's settings.** There's no extra file, but it adds clutter
  to a file the user edits, and the list doesn't carry over to another workspace file. The user
  first picked this, then replaced it with D when reviewing this doc.
- **C. A list in memory.** It's simplest, but single runs remember nothing, and watch mode misses
  removals that happen while it's stopped.
- **D. A `"vscode-worktrees-managed": true` key on each worktree's entry. Picked by the user.** There's no
  separate list, and the marker goes away with its entry. Like B, it's in a file the user edits and
  doesn't carry over to another workspace file. VS Code can drop the key when it recreates an entry,
  and the key doesn't say which repo the entry belongs to. [The marker](#the-marker) covers both.

Removing every entry with a missing folder was ruled out. It could remove the user's own entries,
such as one on an unplugged drive, and it misses worktrees that leave a folder behind.

### Finding VS Code's open windows

- **A. `storage.json`, plus a check that VS Code is running. Picked by the user, and the
  recommendation.** It's quick and has full paths, but can be out of date.
- **B. A, plus `code --status`.** It has live window titles, which could catch some outdated
  results. It took about 2.4 seconds here. Titles don't include full paths and can be customized,
  so it could raise false alarms.
- **C. A small VS Code extension.** It would be exact, and could help with reopening windows later,
  but it's a second project to build and install.

Two other sources were ruled out:

- **Process command lines.** All windows share one main process. With two windows open, its command
  line only named one workspace file.
- **Per-window databases VS Code has open.** They included PCPanel-rs as a plain folder, which
  matched neither open window. The cause wasn't confirmed.

## Behaviour

### Commands

| Command | Does |
|---|---|
| `vscode-worktrees` | Syncs once and exits. Replaces `vscode-worktrees worktrees`, which is removed. |
| `vscode-worktrees watch` | Syncs now, then keeps checking, in the terminal, until Ctrl+C. |

`-w/--workspace <name>` works with both. It chooses the file with that name directly in the root, or creates it
if there's none. It never reads VS Code's windows, so it decides whatever is open, and the choice
table below only applies without `-w`. Names follow the disk's case rules, so `MINE` finds
`mine.code-workspace` on Windows and macOS but not on most Linux disks. A folder with that name
makes creating fail, and nothing is overwritten. A value with a folder, or an absolute path, names
an existing file anywhere; it's an error if there's none, because new files need a plain name.

### Where it runs

The **root** is the folder `vscode-worktrees` is run in.

- The root must be the top of a git checkout. In a subfolder, `vscode-worktrees` exits with a warning that gives
  the repo root to run it from. Outside a git repo, it exits with an error. **(call)** Both exit
  with a failure code. So does a bare repo, which has no checkout to open.
- Git data is read with `gix`, and the git CLI is never called. `gix::discover` searches parent
  folders, so compare the checkout it finds with the root. See [Comparing paths](#comparing-paths).
- The root of a linked worktree passes this check and gets no special handling, so the normal rules
  apply. If an open workspace file lists that worktree, it's used. Otherwise, with no file in that
  worktree, `vscode-worktrees` creates one there. This replaces the current rule of always editing the main
  checkout's file.
- Until that case is handled, a file created there starts with `"."`. That entry is marked, because
  it's a live linked worktree. The repo's other live linked worktrees are added, but not the main
  checkout. The file is ignored through the repo's shared `.git/info/exclude`.

### Choosing the workspace file

`vscode-worktrees` first finds which VS Code windows are open on the root:

- **A plain-folder window** matches if its folder is the root.
- **A saved workspace-file window** matches if the file is directly in the root, or lists the root
  as a folder. Relative folders are resolved from the workspace file's own folder. The file can be
  stored anywhere.
- **An unsaved "Untitled" workspace** counts as a plain-folder window if it lists the root.
  VS Code keeps these at `Workspaces/<id>/workspace.json` in its user data folder, and recognizes
  them by that location (checked in its source).

Then it uses the first row that applies. "Files in the root" means `*.code-workspace` files directly
in it.

| # | Open on the root | Files in the root | What `vscode-worktrees` does |
|---|---|---|---|
| 1 | Two or more different workspace files | Any | Error and exit |
| 2 | One workspace file | Any | Uses the open file |
| 3 | No workspace file | Two or more | Error and exit |
| 4 | No workspace file | One | Uses it, and tells the user to open it |
| 5 | No workspace file | None | Creates one and adds it to `.git/info/exclude` |

Rows 3 to 5 apply whether the root is open as a plain folder or not open at all. In row 5, `vscode-worktrees`
tells the user to open the new file if the root is open as a plain folder. **(call)** It also says
so when VS Code isn't open on the root, since opening the new file is the next step either way.

**(call)** If an open workspace file no longer exists, it's ignored. If one outside the root can't
be read or parsed, `vscode-worktrees` can't tell whether it lists the root, so it warns and ignores that file. A
broken file in another project then doesn't block this one.

### Reading VS Code's open windows

In VS Code's user data folder (`%APPDATA%\Code` on Windows, `~/Library/Application Support/Code` on
macOS, `~/.config/Code` on Linux, or under `$XDG_CONFIG_HOME` if it's set):

- **Is VS Code running?** `code.lock` holds the main process ID as plain text. VS Code removes the
  file on shutdown, but a crash could leave it behind. **(call)** Check that the process is alive
  and is VS Code, because the ID could have been reused. If the check finds no running VS Code,
  treat no windows as open.
- **Which windows are open?** Read `windowsState` from `User/globalStorage/storage.json`. Use both
  `openedWindows` and `lastActiveWindow`, and drop duplicates: with only one window open,
  `openedWindows` is empty. A window has either `folder` or `workspaceIdentifier.configURIPath`,
  both percent-encoded URIs such as `file:///c%3A/code/repo`. **(call)** Ignore windows with a
  `remoteAuthority` and URIs that aren't `file:`.

**Known limit, accepted with this approach:** VS Code only saves `windowsState` when a window loses
focus or VS Code quits, so the list can be out of date, most likely in VS Code's own terminal. `vscode-worktrees`
could then give the wrong "open this file" message, choose the wrong file, or miss an open workspace
file stored elsewhere and use or create another. `vscode-worktrees` always prints which file it chose and why,
so a wrong choice can be spotted. That doesn't prevent one.

**(call)** If VS Code is running but `storage.json` can't be read or understood, `vscode-worktrees` warns that it
couldn't check the open windows, then continues as if none were open. If the file is readable but
has no `windowsState`, no windows are open, so it doesn't warn.

### Creating a workspace file

The new file is `<root>/<generated-name>.code-workspace`. It starts with one folder, `"."`, and is
then synced as usual.

- The new file is ignored through `.git/info/exclude`, not `.gitignore`. The user first asked for
  `.gitignore`, then chose this after the spec review. It leaves no uncommitted change, and it isn't
  shared with other clones.
- Find it at `info/exclude` in `gix`'s `common_dir()`, not at `<root>/.git`, which is a file in a
  linked worktree. All of a repo's checkouts share this one file. Checked with
  `git rev-parse --git-path info/exclude` in a linked worktree.
- **(call)** Update `info/exclude` first, then create the workspace file. If `info/exclude` can't be
  updated, exit with an error. In the other order, a failure would leave a file that the next run
  uses without ignoring it.
- **(call)** Add `/<generated-name>.code-workspace`, creating `info/exclude` and its folder if
  needed. Because the file is shared, this pattern applies at the top of every checkout of the repo.
  Escape special gitignore characters, and keep the rest of the file and its line endings as they
  are. Skip this if git already ignores the file. `gix` has an `excludes` feature for checking that;
  the exact call still needs to be found.
- **(call)** Never overwrite a file that appears in the meantime.
- Existing workspace files that `vscode-worktrees` uses are never added to `info/exclude`. `vscode-worktrees` never changes
  `.gitignore` or commits anything.

### Generating the name

Names come from providers that implement one trait with two methods:

- one returns the name, or nothing;
- `status` returns a small struct with whether the provider is enabled and its priority. The default
  priority is 99. **(call)** The default is also enabled.

Enabled providers are tried from the lowest priority number to the highest. The first name wins.

| Provider | Priority | Name |
|---|---|---|
| CLI flag | 0 **(call)** | The `-w` value. Disabled when `-w` isn't given. |
| Cargo | 50 **(call)** | `package.name` from `<root>/Cargo.toml`. Nothing if there's no `package.name`, as in a multi-crate workspace without a root package. |
| Root folder name | 99 (default) | The root folder's name, such as `my-repo`. |

In this repo, the Cargo provider would name the file `vscode-worktrees.code-workspace`.

**(call)** Details:

- If `Cargo.toml` exists but can't be read or parsed, warn and try the next provider.
- If the `-w` value ends in `.code-workspace`, don't add the extension again. If it's empty,
  contains a path separator, or isn't a valid filename, exit with an error about `-w` instead of
  trying the next provider. This is checked before anything else, so an invalid name never changes
  any files.
- If no provider returns a name, exit with an error that suggests `-w`.
- The trait isn't async. The providers do at most one small file read, which can run with the other
  blocking work.

### Syncing

**Live worktrees** are the repo's linked worktrees, except those that are prunable or whose folder
is gone. This is today's rule. `gix`'s `Repository::worktrees()` leaves out the main checkout, and
`Proxy` has `base()` and `is_prunable()`. As with git, a locked worktree is never prunable, so the
folder check is still needed.

Each sync re-reads git and the workspace file, then:

1. **Adds** live worktrees that aren't listed yet. See [Comparing paths](#comparing-paths).
2. **Marks** every live worktree's entry with `"vscode-worktrees-managed": true`, including ones the user added
   by hand. New entries are added with it. See [The marker](#the-marker).
3. **Removes** an entry if it isn't one of this repo's live worktrees and at least one of these is
   true:
   - it's marked, and isn't a live worktree of another repo;
   - git still lists it as one of this repo's worktrees, but it's prunable or its folder is gone;
   - it's directly under `.claude/worktrees/` in the main checkout, which is today's rule. A bare
     repo has no main checkout, so this doesn't apply there.
4. **Writes the file only if something changed,** including a marker. All changes are saved in one
   write.

The marker is removed with its entry. If the user adds that folder again later, it's theirs, unless
it's directly under `.claude/worktrees/` or becomes a live worktree again.

`vscode-worktrees` re-adds a live worktree if the user deletes its entry, as it does today. Entries without a
`path`, such as remote `uri` folders, are left alone.

**Known limit:** if a worktree outside `.claude/worktrees/` was removed and git forgot it before
`vscode-worktrees` marked its entry in this workspace file, its entry stays. It can't be told apart from the
user's own folders.

**Writing paths.** `vscode-worktrees` now resolves and writes paths relative to the workspace file's folder,
which may not be the root. **(call)** As today, paths inside that folder are written as relative
paths, and others as full paths. Both use forward slashes, and neither has a `\\?\` prefix. The
current code gets forward slashes from git, so don't assume `gix` gives them too. Use the same
comparison rules to decide whether a path is inside that folder; today's exact-text check isn't
enough.

**(call) Failed reads don't count as removals.** A folder is gone only if the OS says it doesn't
exist.

- **If one folder or entry can't be checked,** such as when access is denied, `vscode-worktrees` warns about it
  and syncs everything else. It doesn't add, mark or remove anything for that path, whichever
  removal rule would apply.
- **If this repo's git data or the workspace file can't be read,** the whole sync fails and changes
  nothing. This includes a worktree whose `gitdir` file exists but can't be read, even if `gix` calls
  it prunable. Its path is unknown, so `vscode-worktrees` can't tell which entry to keep.

**(call) Locked worktrees** whose folder is missing, such as on an unplugged drive, still count as
gone, as they do today. Because removal now works at any location, more entries are affected. The
entry is added back when the folder returns, but any custom `name` on it is lost.

### Comparing paths

**(call)** These rules apply everywhere `vscode-worktrees` compares paths: the root, the checkout `gix` finds, VS
Code's windows, worktrees and workspace file entries. The same folder can be written in different
ways, such as `h:` or `H:`, or through a symlink or junction. A missed match could reject a valid
root, create a second workspace file or remove a live entry.

- Two paths match if they're the same under today's rule: made absolute without touching the disk,
  and ignoring case and slash style on Windows.
- If they don't, and both exist, compare their canonical paths.
- If either is missing, only today's rule applies, because stale entries can't be canonicalized.
- If canonicalizing fails for another reason and today's rule doesn't match, it's a failed read. If
  that prevents the root check, exit with an error. For an open window, warn and ignore that window.
- Only use canonical paths for comparing. Never write them to the workspace file.

### The marker

```jsonc
{
	"folders": [
		{
			"path": "."
		},
		{
			"path": ".claude/worktrees/config-format-design",
			"vscode-worktrees-managed": true
		}
	],
	"settings": {}
}
```

The main checkout's entry isn't marked, because it isn't a linked worktree.

**(call)** Details:

- **Entries added by hand** are marked while their worktree is live. Otherwise `vscode-worktrees` couldn't remove
  them at any location later. If an entry is already there, only the key is added, so its `name`,
  comments and formatting stay. If several entries point to the same live worktree, all are marked.
- **Only `true` counts as marked.** If the user set the key to anything else, `vscode-worktrees` doesn't change
  it, and treats the entry as unmarked. The other two removal rules still apply.
- **Several repos in one workspace file:** `true` doesn't say which repo an entry belongs to, so
  running `vscode-worktrees` in one repo must not remove another repo's live worktrees. Before removing an entry
  only because it's marked, check its folder:
  - If it doesn't exist, remove the entry, whichever repo it belonged to. Keeping it would break
    removal at any location once git has forgotten a worktree.
  - If it does exist, open it with `gix` without searching parent folders. A leftover folder inside
    a repo would otherwise look like part of that repo. Keep the entry if it's the top of a linked
    worktree that's live in its own repo, by the same rules as above. That repo must list this
    folder as one of its worktrees.
  - Otherwise, its worktree is gone, so remove the entry. This includes a leftover folder that isn't
    a git checkout, one whose `.git` file points to git data that no longer exists, and a path that
    now has something else, such as a new clone. If the user adds that folder again, it's unmarked.
  - If any of this can't be read for another reason, keep the entry, warn, and sync everything else.
- **Known limit:** if another repo's worktree is on an unplugged drive, its folder looks missing, so
  its marked entry is removed. It's added back the next time `vscode-worktrees` syncs that repo to this file
  with the drive connected, but any custom `name` is lost. A `true` marker can't say which repo to
  check.

**VS Code and the key.** This is from VS Code's source, read on 2026-11-30. It hasn't been tested in
the app, and the code that does the final write wasn't checked:

- Extra keys don't make an entry invalid, and the workspace file's schema doesn't forbid them.
- Adding or removing other folders starts from the existing raw entries, so their keys are kept up
  to the final write.
- If an entry is removed and added again, which is how that code would handle a reorder, it's
  rebuilt without the key. Rewriting the workspace file for a new location does the same.

**(call)** If VS Code drops a key, the next sync puts it back while the worktree is live.

**Known limit:** if the key is lost and the worktree is gone before the next sync, the entry stays
unless another removal rule applies.

### Watch mode

- It chooses, or creates, the workspace file once at startup and keeps using it. If it can't settle
  on one, it exits with a noticeable error that explains the problem.
- It checks every 30 seconds, or every `--interval` seconds (1 or more, only after `watch`).
  **(call)** The wait starts after a sync finishes, so syncs never overlap. A timer is enough; there's no filesystem watching.
- **(call)** If the first sync fails, it exits with an error, since the user has just started it.
- If the workspace file is deleted later, it exits with an error and doesn't create another.
  **(call)** It does the same if the root is deleted. If the file is missing, it checks again after
  one second before exiting, because some programs briefly remove a file while saving it.
- If the file can't be parsed on a later check, perhaps because it's being edited, it warns and
  tries again at the next check. **(call)** Other failed syncs do the same. It doesn't repeat the
  same warning on every check, and says when syncing works again.
- **(call)** Ctrl+C lets a sync in progress finish, then exits successfully. A write must never
  leave the workspace file partly written.
- **(call)** It only prints when something changes or goes wrong, after the startup messages.
- **(call)** Nothing locks the file between `vscode-worktrees` and other programs. Each sync reads it just before
  editing to keep the gap short, but an edit saved between that read and the write could be lost.

### Messages

Single runs and watch mode use the same errors for choosing a file. Normal output goes to stdout,
and warnings and errors to stderr. **(call)** To make errors noticeable, `error:` is bold red when
stderr is a terminal and `NO_COLOR` isn't set. Failures use a nonzero exit code.

The wording below is an example, except that each message must include the same information.

One file in the root, and no workspace file open:

```
using   repo.code-workspace (the only workspace file here)
open    repo.code-workspace in VS Code to see your worktrees
added   .claude/worktrees/feature-a
```

**(call)** When `vscode-worktrees` marks an existing entry, it prints a line for that too:

```
marked  .claude/worktrees/feature-b
```

A new file, with no window open on the root:

```
created repo.code-workspace (none found here or open in VS Code)
open    repo.code-workspace in VS Code to see your worktrees
```

Several files in the root, none of them open:

```
error: can't tell which workspace file to use
  found: a.code-workspace, b.code-workspace
  fix:   choose one with -w <name>, open the one you want in VS Code, or keep only one here
```

Several workspace files open for this root. **(call)** The last line is there because VS Code's
saved list can be out of date:

```
error: can't tell which workspace file to use
  open:  a.code-workspace, ..\all.code-workspace
  fix:   choose one in this folder with -w <name>, or keep only one of these open in VS Code
  note:  if that's already true, click into VS Code, then run vscode-worktrees from a terminal outside it
```

## Async

`smol` runs the watch timer and Ctrl+C handling. `gix` calls and file work are blocking, and run
directly, because nothing else needs to run at the same time. **Changed by the user:** they ran on
`smol`'s blocking thread pool at first. The code that chooses the file, names it and edits its text
stays synchronous, so it can be tested without a runtime.

## Testing

Use test-driven development, and keep the existing tests whose rules still apply. The porcelain
parsing test goes away with the git CLI. Tests must not read the real VS Code data or edit real
workspace files: pass in the user data folder and the running check.

Cover at least:

- **Choosing a file:** every row of the table, plain-folder and untitled windows, a file stored
  elsewhere that lists the root, and a stale or broken open file.
- **VS Code's data:** one window, several windows, remote windows, encoded Windows paths, and VS Code
  not running even though `storage.json` still lists windows.
- **Names:** priority order, a disabled provider, `Cargo.toml` with and without `package.name`, and
  valid and invalid `-w` values.
- **Creating a file:** with and without `info/exclude` or its folder, from a linked worktree, when
  already ignored (including by `.gitignore`), `.gitignore` left unchanged, and when `info/exclude`
  can't be updated.
- **Syncing:** removal outside `.claude/worktrees/`, user folders kept, a folder added again after
  its worktree is gone, failed reads, comments kept, and no write when nothing changed.
- **The marker:** set on new and hand-added entries, put back if lost, not set on the main checkout,
  and values other than `true` left alone. With two repos sharing a file, the other repo's live
  worktrees are kept, and marked entries are removed when their folder is missing or is a leftover
  inside a repo.
- **Failed reads:** one path that can't be checked leaves its entry alone while the rest syncs, but
  unreadable git data changes nothing.
- **Comparing and writing paths:** different case and slash style on Windows, a symlink or junction
  to the root and to a live worktree, missing paths, forward slashes, and no `\\?\` prefix.
- **Git, using temporary repos:** a root, a subfolder, no repo, a linked worktree, and prunable and
  locked worktrees with missing folders. In particular, check that `worktrees()` includes worktrees
  whose folders are gone; the docs suggest this but don't promise it. If it doesn't, use
  `worktrees_including_main()`, whose docs say missing checkout folders are allowed.
- **Watch mode:** exiting at startup, retrying after a parse error, carrying on if the file
  is only briefly missing, exiting when it's deleted, and Ctrl+C. Tests shouldn't wait 30 real seconds.

With the setup seen on 2026-11-30, the expected file choices are:

- In this repo, open as a plain folder with no workspace file: create `vscode-worktrees.code-workspace`, ignore
  it, and say to open it.
- In PCPanel-rs, open with `PCPanel-rs.code-workspace`: use that file, with no message to open it.

Use made-up test data based on these two windows. Don't commit a copy of the real `storage.json`,
which has private data. Running `vscode-worktrees` in either real repo changes its files, so ask first.

## Docs to update

Update `CLAUDE.md` as part of this work:

- **What this is / How it works:** choosing or creating a file from the current folder, single runs
  and watch mode, `gix` as the source of worktrees, and the new source files.
- **Rules that change:** it no longer always edits the main checkout's file, it removes worktree
  entries at any location, and it can edit `.git/info/exclude` as well as the workspace file. Never
  scanning directories to find worktrees, never changing worktrees, and editing through the CST
  all stay.
- **The marker:** what `vscode-worktrees-managed` means, and the check that protects other repos' worktrees.
- **Tasks:** `mise run run` now syncs once by default.

## Left to the builder

- How the code is split into modules, and the names of types and functions.
- Exact crate features. Keep `gix` small by starting from `default-features = false` and adding what
  it needs. A build with no features wasn't tested, and `Repository` needs `parallel` to be `Send`.
- The libraries for TOML, process checks, Ctrl+C, URIs and terminal colour.
- How to write the workspace file safely.
- Exact message wording, within the rules above.
