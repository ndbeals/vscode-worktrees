# Release Workflow Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** A manually started GitHub workflow that releases the tested tip of `main` as `v<version>`, with
binaries for six targets and notes from a committed `CHANGELOG.md`.

**Architecture:** Two new mise tasks (`dist`, `changelog`) do the work and run the same way locally.
`.github/workflows/release.yml` has three jobs: `check` (refuses untested commits, existing tags and
missing changelog sections), `build` (a six-entry matrix over Linux, Windows and macOS runners) and
`release` (`gh release create`, which also makes the tag).

**Tech Stack:** cargo with `rust-lld`, mise tasks with usage args and Tera templates, git-cliff, GitHub
Actions, `gh`.

**Spec:** `docs/superpowers/specs/2026-12-01-release-workflow-design.md`

## Global Constraints

- Every tool goes in `mise.toml` and is pinned in `mise.lock` (`mise lock`, then `mise lock --check`). Rust stays only in `rust-toolchain.toml`.
- Task bodies are plain commands that run on any OS and shell. No OS-specific committed config.
- Workflow style follows `.github/workflows/test.yml`: actions pinned to a full commit SHA with a `# vX.Y.Z` comment, `persist-credentials: false`, `jdx/mise-action`, least-privilege `permissions`.
- Targets: `x86_64-unknown-linux-musl`, `aarch64-unknown-linux-musl` on `ubuntu-latest`; `x86_64-pc-windows-msvc`, `aarch64-pc-windows-msvc` on `windows-2025`; `aarch64-apple-darwin`, `x86_64-apple-darwin` on `macos-latest`.
- Archive name: `vscode-worktrees-v<version>-<target>.tar.gz`, `.zip` for Windows. Top level, no folder: the binary, `README.md`, `LICENSE`.
- The workflow never commits. Never push; the maintainer runs the first real release.
- Changelog headings are exactly `## v<version> - <YYYY-MM-DD>`. The check and the notes extraction rely on this.

## Review Focus

1. Pre-release versions such as `0.2.0-rc.1`: the notes extraction must match the heading literally (dots and `-` are not regex), and the release gets `--prerelease`. Test: Task 3, Step 2.
2. A version whose section is the last one in the file, or sits between two others: extraction stops at the next `## ` and never returns empty for a present heading. Test: Task 3, Step 2.
3. CI's checkout folder is named `vscode-worktrees`, the package name, so `cargo pkgid` prints `…#0.0.1` there and `…#vscode-worktrees@0.0.1` locally. The `changelog` task must give `v0.0.1` for both. Test: Task 2, Step 4.
4. A binary that builds but won't start: the smoke step must fail the job, so it uses `set -o pipefail` with `grep -F`. Covered by the workflow's own run; review in Task 3.
5. A Windows binary that needs the Visual C++ runtime: `crt-static` must take effect. Test: Task 1, Step 3.

---

### Task 1: `dist` task and target linker settings

**Files:**
- Modify: `.cargo/config.toml` (append)
- Modify: `mise.toml` (`[tasks]`)
- Modify: `CLAUDE.md` (Tasks table)

**Interfaces:**
- Produces: `mise run dist -- <target>` builds `target/<target>/release/vscode-worktrees[.exe]`. Task 3 calls it.

- [ ] **Step 1: Add target settings to `.cargo/config.toml`**

```toml
# Release targets (mise run dist). The crate has no C code, so Linux links with Rust's own lld from
# any host.
[target.x86_64-unknown-linux-musl]
linker = "rust-lld"
[target.aarch64-unknown-linux-musl]
linker = "rust-lld"
```

Both musl targets use `rust-lld` (the spec names only arm64): it makes `dist` work for Linux from any host, which Step 3 relies on. The Windows `crt-static` flag goes in the `dist` task's `env` instead (Step 2), because `[target.x86_64-pc-windows-msvc]` rustflags would also change every local dev build on Windows.

- [ ] **Step 2: Add the `dist` task to `mise.toml`, after `[tasks.release]`**

```toml
[tasks.dist]
description = "Build a release binary for one target, for example x86_64-unknown-linux-musl"
usage = 'arg "<target>" help="Rust target triple"'
# Windows binaries carry the C runtime, so users don't need the Visual C++ runtime installed.
env = { CARGO_TARGET_X86_64_PC_WINDOWS_MSVC_RUSTFLAGS = "-C target-feature=+crt-static", CARGO_TARGET_AARCH64_PC_WINDOWS_MSVC_RUSTFLAGS = "-C target-feature=+crt-static" }
run = [
  "rustup target add {{usage.target}}",
  "cargo build --release --locked --target {{usage.target}}",
]
```

- [ ] **Step 3: Verify on this Windows machine**

Run: `mise run dist -- x86_64-pc-windows-msvc`, then `target/x86_64-pc-windows-msvc/release/vscode-worktrees.exe --version`
Expected: build succeeds; output contains `0.0.1`.

Run (Git Bash): `grep -c -i vcruntime140 target/x86_64-pc-windows-msvc/release/vscode-worktrees.exe`
Expected: `0`.

Run: `mise run dist -- x86_64-unknown-linux-musl` and `mise run dist -- aarch64-unknown-linux-musl`
Expected: both build. This proves the `rust-lld` setting before CI sees it.

Run: `mise run dist -- aarch64-pc-windows-msvc`
Expected: builds if this machine's Visual Studio has the ARM64 tools. If it fails for missing ARM64 libraries, note it and move on; the `windows-2025` runner has them.

- [ ] **Step 4: Add `dist` to the Tasks table in `CLAUDE.md`**

Row: `| \`dist -- <target>\` | build a release binary for one target (used by the release workflow) |`

- [ ] **Step 5: Commit**

```bash
git add .cargo/config.toml mise.toml CLAUDE.md
git commit -m "build: add mise run dist for release targets"
```

---

### Task 2: `changelog` task, `cliff.toml` and the first `CHANGELOG.md`

**Files:**
- Create: `cliff.toml`, `CHANGELOG.md` (generated)
- Modify: `mise.toml` (`[tools]`, `[tasks]`), `mise.lock` (via `mise lock`), `CLAUDE.md` (Tasks table)

**Interfaces:**
- Produces: `mise run changelog` rewrites `CHANGELOG.md`. Headings are `## v<version> - <YYYY-MM-DD>`, newest first, one per tag plus one for the current `Cargo.toml` version. Task 3 extracts sections by that heading.

- [ ] **Step 1: Add the tool and lock it**

In `[tools]`: `"aqua:orhun/git-cliff" = "2.14.2"`. Run `mise install`, `mise lock`, `mise lock --check`.
Expected: `mise.lock` gains git-cliff for every platform; the check passes.

- [ ] **Step 2: Write `cliff.toml`**

Decisions the implementer can't make alone:
- `[changelog] header`: `# Changelog\n` plus one line saying the file is generated by `mise run changelog` and not edited by hand.
- `body` heading line: `## {{ version }} - {{ timestamp | date(format="%Y-%m-%d") }}` (versions carry the `v`, as tags do). Then one `### <group>` per group and `- <message>` per commit (first line, scope in bold if present).
- `[git]`: `conventional_commits = true`, `filter_unconventional = false`, `filter_commits = false`, `tag_pattern = "v[0-9].*"`, `sort_commits = "oldest"`.
- `protect_breaking_commits = true`, and groups in this order (prefix each with an HTML comment number so they sort): **Breaking changes** (`commit.breaking`), **Features** (`feat`), **Fixes** (`fix`), **Docs** (`docs`), **Refactoring** (`refactor`), **Other** (everything else, including `build`, `ci`, `chore`, `test`, `init`).

- [ ] **Step 3: Add the task to `mise.toml`**

```toml
[tasks.changelog]
description = "Rebuild CHANGELOG.md from git history, with new commits under Cargo.toml's version"
# cargo pkgid prints "...#name@1.2.3", or "...#1.2.3" when the folder has the package's name.
run = "git-cliff --tag v{{ exec(command='cargo pkgid') | split(pat='#') | last | split(pat='@') | last }} -o CHANGELOG.md"
```

- [ ] **Step 4: Verify**

Run: `mise run changelog` twice, `git diff --stat CHANGELOG.md` between them.
Expected: second run changes nothing. File starts with `# Changelog`, has `## v0.0.1 - <today>`, and `feat!: stop reading VS Code's windows` is under **Breaking changes**.

Run: `git clone . <scratchpad>/vscode-worktrees && cd <scratchpad>/vscode-worktrees && mise trust && mise run changelog`
Expected: also `## v0.0.1 - …` (the `#0.0.1` form of `cargo pkgid`). Delete the clone after.

- [ ] **Step 5: Add `changelog` to the Tasks table in `CLAUDE.md`**

Row: `| \`changelog\` | rebuild \`CHANGELOG.md\` from git history (never edit it by hand) |`

- [ ] **Step 6: Commit**

```bash
git add cliff.toml CHANGELOG.md mise.toml mise.lock CLAUDE.md
git commit -m "build: generate CHANGELOG.md with git-cliff"
```

---

### Task 3: `release.yml`, README and release steps

**Files:**
- Create: `.github/workflows/release.yml`
- Modify: `README.md` (Install), `CLAUDE.md` (file list + a short Releases section)

**Interfaces:**
- Consumes: `mise run dist -- <target>` (Task 1); the `## v<version> - ` heading (Task 2).

- [ ] **Step 1: Write the notes extraction as one awk line, used verbatim in the workflow**

```bash
awk -v h="## v$VERSION - " 'index($0, h) == 1 {p = 1; next} /^## / {p = 0} p' CHANGELOG.md > notes.md
```

`index` compares literally, so `0.2.0-rc.1` needs no escaping. An empty `notes.md` (`! -s notes.md`) means the section is missing.

- [ ] **Step 2: Test it locally (Git Bash) against a sample file in the scratchpad**

Sample with headings `## v0.2.0-rc.1 - 2026-12-03`, `## v0.1.0 - 2026-12-02`, `## v0.0.1 - 2026-12-01`, each with one bullet.
Expected: `VERSION=0.1.0` gives only v0.1.0's bullet; `0.0.1` (last section) gives its bullet; `0.2.0-rc.1` gives its bullet; `0.2.0` gives an empty file; `0.1.0` doesn't match a heading `## v0.1.0.1 - …` (the trailing ` - ` in `h` ensures it). Also run it against the real `CHANGELOG.md` with `0.0.1`.

- [ ] **Step 3: Look up pinned SHAs**

For `actions/checkout` and `jdx/mise-action`, reuse `test.yml`'s pins. For `actions/upload-artifact`, `actions/download-artifact` and `actions/attest-build-provenance`: `gh release view --repo <action> --json tagName`, then `git ls-remote https://github.com/<action> refs/tags/<tag>` (use the peeled `^{}` SHA if there is one).

- [ ] **Step 4: Write `.github/workflows/release.yml`**

- `name: Release`, `on: workflow_dispatch`, top-level `permissions: {}`, `concurrency: {group: release, cancel-in-progress: false}`. Every checkout uses `ref: ${{ github.sha }}`.
- **`check`** (`ubuntu-latest`; `contents: read`, `actions: read`). Output `version`. Bash steps, `GH_TOKEN: ${{ github.token }}`:
  - fail unless `github.ref == refs/heads/main`;
  - `VERSION` from `cargo metadata --no-deps --format-version 1 | jq -r '.packages[0].version'`;
  - `gh api "repos/$GITHUB_REPOSITORY/actions/workflows/test.yml/runs?head_sha=$GITHUB_SHA&event=push&branch=main&status=success" --jq .total_count` must be > 0, else fail with "Test hasn't passed for <sha> on main";
  - fail if `git ls-remote --tags origin "refs/tags/v$VERSION"` prints anything;
  - Step 1's extraction must give a non-empty `notes.md`, else fail with "CHANGELOG.md has no section for v<version>; run mise run changelog".
- **`build`** (`needs: check`; `contents: read`, `id-token: write`, `attestations: write`; `fail-fast: true`). Matrix `include` with `target`, `os`, `run` (true for both Macs and both x86_64 non-Mac targets; false for `aarch64-unknown-linux-musl`, `aarch64-pc-windows-msvc`). Steps, `shell: bash` everywhere:
  - checkout, mise-action, `mise run dist -- ${{ matrix.target }}`;
  - if `matrix.run`: `set -o pipefail; <binary> --version | grep -F "$VERSION"`;
  - stage the binary (`.exe` on Windows), `README.md` and `LICENSE` into one folder, then from inside it `tar -czf` (non-Windows) or `7z a -tzip` (Windows) into the archive name from Global Constraints;
  - `actions/attest-build-provenance` with `subject-path` = the archive;
  - `actions/upload-artifact`, name = the target.
- **`release`** (`needs: [check, build]`; `contents: write`):
  - checkout, then Step 1's extraction again into `notes.md`;
  - fail if `git ls-remote` finds the tag, or `gh api "repos/$GITHUB_REPOSITORY/releases" --paginate --jq '.[].tag_name' | grep -qxF "v$VERSION"` (this sees drafts too);
  - `actions/download-artifact` with `merge-multiple: true` into `dist/`;
  - `gh release create "v$VERSION" --target "$GITHUB_SHA" --title "v$VERSION" --notes-file notes.md`, plus `--prerelease` when `$VERSION` contains `-`, plus `dist/*`.

- [ ] **Step 5: Lint the workflow**

Run: `mise x aqua:rhysd/actionlint -- actionlint .github/workflows/release.yml` (a one-off check, not added to `mise.toml`).
Expected: no findings.

- [ ] **Step 6: Update the docs**

- `README.md` Install: first, download an archive from the Releases page; second, `mise use github:ndbeals/vscode-worktrees`; third, keep `cargo install --locked --git …` (needs Rust and git).
- `CLAUDE.md`: add `.github/workflows/release.yml` and `cliff.toml` where config files are mentioned, and a **Releases** section with the spec's four maintainer steps (bump `Cargo.toml`; `git fetch --tags` then `mise run changelog`; commit and push to `main`, wait for `Test`; run **Release**), plus: never edit `CHANGELOG.md` by hand; the workflow never commits; a failed release job leaves at most a draft, which you delete before running again.

- [ ] **Step 7: Commit**

```bash
git add .github/workflows/release.yml README.md CLAUDE.md
git commit -m "ci: add a manually started release workflow"
```

### After the plan (maintainer)

Push, then run **Release** once and check: all six jobs pass; `mise use github:ndbeals/vscode-worktrees` installs on Windows and on a glibc Linux machine; the release notes match `CHANGELOG.md`.
