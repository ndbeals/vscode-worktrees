# Release workflow design

## Intent

Users should be able to install `vscode-worktrees` without Rust: download a binary from a GitHub
release, or run `mise use github:ndbeals/vscode-worktrees`. Today the README only offers
`cargo install --git`. The maintainer starts each release by hand, and only a commit that CI has
already tested on `main` can be released.

## Goals

- A manually started GitHub Actions workflow, `.github/workflows/release.yml`, that releases the
  commit at the tip of `main` when it's started.
- It refuses to run unless the `Test` workflow succeeded for that exact commit, on a push to
  `main`.
- It builds release binaries for six targets: Linux, macOS and Windows, each on x86_64 and arm64.
- It tags the commit `v<version>`, with the version taken from `Cargo.toml`.
- It creates a GitHub release whose notes are this version's section of the committed
  `CHANGELOG.md`, with the archives attached.
- The archives install with `mise use github:ndbeals/vscode-worktrees` on all six targets.
- The builds and the changelog run as mise tasks, so they work the same way locally.

## Non-goals

- Automatic releases on push, or on a schedule.
- Version bumps by the workflow. The maintainer bumps `Cargo.toml` in a normal commit.
- Commits by the workflow. It only creates the tag and the release.
- Installers, package managers other than mise (Homebrew, Scoop, winget), and crates.io.
  `Cargo.toml` has `publish = false`.
- Signing or notarising binaries.

## Anti-goals

- Releasing a commit that CI didn't test, including a commit the workflow made itself.
- Releasing over an existing tag or release.
- A tag or release that exists while its binaries are missing or incomplete. Every build must
  succeed before anything is tagged.

## Constraints

- `CLAUDE.md` applies: every tool goes in `mise.toml` and is pinned in `mise.lock` (run
  `mise lock` after adding one). Rust stays pinned in `rust-toolchain.toml` only. Task bodies are
  plain commands that run on any OS and in any shell. No OS-specific committed config.
- The crate has no C dependencies (`Cargo.lock` has no `cc` or `-sys` build crates), so every
  target links with Rust's own tools, or the platform's usual linker.
- The macOS SDK may only be used on Apple hardware, and `notify` links `CoreServices`, so macOS
  builds need a macOS runner.
- Workflow style follows `test.yml`: actions pinned to a full commit SHA with a version comment,
  `persist-credentials: false`, `jdx/mise-action` to install tools, and least-privilege
  `permissions`.

## Approaches considered

1. **A hand-written workflow that calls mise tasks, with `git-cliff` and `gh release create`.**
   Chosen. It uses the repo's existing tools and keeps every step visible.
2. **`cargo-dist`.** Rejected. It generates and owns its own workflow and build steps, which would
   replace the mise tasks instead of using them.
3. **`release-please` or `release-plz`.** Rejected. They bump the version and commit it (often
   through a PR). That clashes with the manual trigger and with releasing only tested commits.
4. **`semantic-release`.** Rejected. It works out the version from commits, while the version
   here comes from `Cargo.toml`. It would also add Node.

For the builds, cross-compiling everything from Linux was the starting idea, and was narrowed:

- **macOS** builds on a macOS runner, because of Apple's SDK license (above).
- **Windows** builds on a Windows runner. The maintainer chose this over cross-compiling with
  `cargo-xwin`, which needs an extra tool and downloads Microsoft's SDK on every run.
- **Linux** arm64 cross-compiles on the x86_64 Linux runner with `rust-lld`, which ships with Rust.
  `cargo-zigbuild` was dropped because nothing needs a C toolchain.

## Decided

### Release steps, as the maintainer does them

1. Bump `version` in `Cargo.toml`, so `Cargo.lock` updates.
2. Run `git fetch --tags`, because the workflow creates tags on GitHub, not locally, and git-cliff
   splits history at tags. Then run `mise run changelog`, which rebuilds the whole of
   `CHANGELOG.md` from git history, with the new commits under the new version.
3. Commit the three files together, and push to `main`. `CHANGELOG.md` isn't edited by hand: the
   next run would undo the edit. A wording fix goes into the commit message instead, before it's
   pushed.
4. Wait for `Test` to pass on that commit.
5. Open Actions, choose **Release**, and run it on `main`.

### Trigger and checks (one job, on Linux)

- Trigger: `workflow_dispatch` with no inputs.
- Every job builds and releases `github.sha`, the commit `main` pointed to at dispatch, and checks
  out that SHA explicitly. Commits pushed after dispatch don't change what's released.
- The checks job fails, and nothing else runs, when any of these is true:
  - `github.ref` isn't `refs/heads/main`.
  - The GitHub API lists no `Test` run (`test.yml`) for that SHA with event `push`, branch
    `main` and conclusion `success`. A failed, running or missing run all count as no.
  - Tag `v<version>` already exists on the remote.
  - `CHANGELOG.md` has no section for `<version>`.
- It also fails when a release or draft release for `v<version>` already exists.
- It needs `actions: read` to list the `Test` runs.
- Its outputs are the version, and this version's section of `CHANGELOG.md`, which become the
  release notes.

### Builds

| Runner | Targets |
|---|---|
| `ubuntu-latest` | `x86_64-unknown-linux-musl`, `aarch64-unknown-linux-musl` |
| `windows-2025` | `x86_64-pc-windows-msvc`, `aarch64-pc-windows-msvc` |
| `macos-latest` (arm64) | `aarch64-apple-darwin`, `x86_64-apple-darwin` |

- Linux uses musl, so its binaries are static and run on any distro.
- Windows is pinned to `windows-2025` because its image lists the MSVC ARM64 build tools
  (`Microsoft.VisualStudio.Component.VC.Tools.ARM64`).
- Windows binaries link the C runtime statically (`-C target-feature=+crt-static` for the two
  `*-pc-windows-msvc` targets), so they run without the Visual C++ runtime installed (builder's
  call).
- `.cargo/config.toml` gets `[target.aarch64-unknown-linux-musl] linker = "rust-lld"`. This
  config is for the target, not the host OS, so it's allowed.
- A build matrix starts one job per target, so a failure names its target. All six must succeed
  before the release job starts.
- Each build job runs `mise run dist -- <target>`, then runs the binary with `--version` where the
  runner can run it: Linux x86_64, Windows x86_64, macOS arm64, and macOS x86_64 under Rosetta. The
  output must contain `<version>`. Linux arm64 and Windows arm64 aren't run before release
  (builder's call, below). Then it packs the archive (below), creates a GitHub
  build attestation for the archive (`actions/attest-build-provenance`), and uploads it as a
  workflow artifact.

### Archives

- Name: `vscode-worktrees-v<version>-<target>.tar.gz`, or `.zip` for Windows targets. mise's
  `github:` backend picks an asset by OS, CPU and C library in its name, and prefers names that
  start with the repo name.
- Contents, at the top level with no folder: the binary (`vscode-worktrees`, or
  `vscode-worktrees.exe`), `README.md` and `LICENSE`. mise finds an executable at the top of the
  archive.
- mise checks the file hash GitHub reports for each asset, and checks attestations when they exist.

### Release (one job, on Linux)

- Checks again that tag `v<version>` doesn't exist, in case one was created after the checks job.
- Downloads the six archives, then runs `gh release create v<version> --target <sha>`, with the
  title `v<version>`, the notes from the checks job, and the archives attached. This creates the
  tag on GitHub, on that exact commit, in the same step as the release.
- Only this job gets `contents: write`. Build jobs get `contents: read`, plus `id-token: write`
  and `attestations: write` for the attestations.
- `concurrency` stops two release runs from overlapping.
- A version with a pre-release part, such as `0.2.0-rc.1`, makes a `--prerelease` release, which
  GitHub leaves out of "latest" (builder's call).
- If this job fails partway, `gh release create` leaves at most a draft and no tag. Delete the
  draft, then run the workflow again.
- Release jobs add no build cache of their own (no `rust-cache`, no shared sccache storage), so a
  release never builds from a cache another run wrote (builder's call). sccache still runs because
  `mise.toml` turns it on, but its cache starts empty on each runner.

### mise

- New tool: `"aqua:orhun/git-cliff"`, pinned in `mise.lock`.
- New task `dist`: takes a target, runs `rustup target add <target>`, then
  `cargo build --release --locked --target <target>`. It works on any OS, for any target that OS
  can build.
- New task `changelog`: runs `git-cliff` to rebuild the whole of `CHANGELOG.md` from git history
  (`git-cliff --tag v<version> -o CHANGELOG.md`), with the unreleased commits under the version from
  `Cargo.toml`. Running it twice gives the same file. The maintainer chose this over adding only the
  new section, accepting that hand edits aren't kept.
- New file `cliff.toml`: groups conventional commits (`feat`, `fix`, breaking `!` changes and
  so on) into sections under one heading per version.

### Docs

- README: the install section offers the release downloads and `mise use
  github:ndbeals/vscode-worktrees` first, and keeps `cargo install --git`.
- `CLAUDE.md`: add the new tasks to the Tasks table, `release.yml` and `cliff.toml` where files
  are described, and the release steps above.

## Left to the builder

- Confirm that mise's `github:` backend installs the musl archive on a glibc Linux machine, and
  picks the right archive on each of the six targets, before the first real release.

- The exact `cliff.toml` template and heading format. The changelog check and the release notes
  must use the same heading format.
- How the `changelog` task reads the version from `Cargo.toml` while staying OS-neutral (for
  example, mise's template `exec` with `cargo pkgid`). If that turns out awkward, take the
  version as a task argument.
- How each build job packs its archive. This is a workflow step, not a mise task, because no one
  command makes both archive types on every OS.
- Whether to commit a first `CHANGELOG.md` as part of this work. It's the task's normal output,
  not a one-off.
