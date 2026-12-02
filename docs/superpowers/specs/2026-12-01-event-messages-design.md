# Event messages

Approved.

## Why

Event messages are too sparse. They should say why something happened, how much changed and which
branch is involved, in short phrases rather than sentences.

## Messages

Each line still starts with `<timestamp> <type><padding>`. Timestamps are left out here.

```
using   repo.code-workspace (open in VS Code)
using   repo.code-workspace (only one here, none found open)
created repo.code-workspace (none found here or open)
open    repo.code-workspace in VS Code to see worktrees
using   repo.code-workspace (chosen with -w)
created repo.code-workspace (named with -w)

added   ../fix-login [fix/login] (wasn't listed)
marked  ../old-ui [old-ui] (managed until worktree is gone)
removed ../fix-login [fix/login] from workspace (worktree gone)
removed .claude/worktrees/tmp from workspace (not a live worktree)

checked repo.code-workspace (no changes, 3 worktrees listed)
success 2 added, 1 removed, exiting
success no changes, exiting
resumed syncing after 3 failures
stopped watch ended, exiting
```

- A later change made `-w` choose or create a file, so it's never ignored. It removed the `ignored`
  message and the `flag_ignored` event (a breaking change), and added the `named` value to `reason`.
- `open` adds `(folder open without it)` if the folder is already open without the workspace file.
- `removed` says "from workspace", because `vscode-worktrees` never deletes the worktree itself.
  "Not a live worktree" is for unlisted leftovers directly in `.claude/worktrees/`. Every other
  removal is "worktree gone".
- `checked` counts this repo's live worktrees that have an entry in the file. It counts each one
  once, and doesn't count other folders or other repos' worktrees.
- `success` gives the number of entries added, marked and removed, in that order, without zeros.
- `resumed` counts the failed syncs in a row. Counts use the right singular or plural.

## Branches

- `[branch]` looks the same as in `git worktree list`, and is the short name, without
  `refs/heads/`.
- Read it through `gix`, from the worktree's own `HEAD`, when reading this repo's worktrees. That's
  one more read for each worktree on every sync. Don't do it when checking another repo's
  worktrees. This still works if the folder is gone but git lists the worktree.
- Leave it out if `HEAD` is detached or can't be read, or git no longer lists the worktree.
  **`git worktree remove` deletes that data, so `removed` usually won't have a branch after it.**
- A failed read is only logged. It never gives a warning, fails a sync or changes an entry.

## JSON

Messages are the same as in text. Event names and fields don't change. Branches, reasons and counts
are only in `message` for now, because a new field can't be removed later without a breaking change.

## Approaches

- **Reword only:** the smallest change, but it can't add removal reasons or counts.
- **Reword, and show what `vscode-worktrees` already knows:** adds those without any new reads, but
  no branches.
- **Also show branches (the user's choice):** the most useful, but needs the new reads above.

## Not included

- New events, such as one for when watch mode starts.
- Remembering branches between syncs, so that `removed` could always show one.

## Left to the builder

How to pass the new details to the events, and which `gix` call to use. Test each message, a
branch for live and gone worktrees, a detached or unreadable `HEAD`, both removal reasons, and the
counts. Update the tests and the older output design doc where they use the old wording.
