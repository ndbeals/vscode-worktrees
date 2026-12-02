# `-w` Paths and Completion Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** `-w` takes a path to an existing workspace file in any folder, and `-w <Tab>` suggests only `*.code-workspace` files and folders.

**Architecture:** A new `parse_flag` in `src/workspace/name.rs` sorts the `-w` value into a plain name, which keeps today's `choose_named`, or a path. A new `choose_path` in `src/workspace/choose.rs` handles a path, and `prepare` in `src/app.rs` dispatches between them before any VS Code code runs. Completion is one `usage-rs` attribute on the `workspace` field.

**Tech Stack:** Rust, usage-rs 7.4.1 (`value_hint`, `extensions`), miette and thiserror, rstest, nextest through `mise run test`.

**Spec:** `docs/superpowers/specs/2026-12-01-workspace-flag-existing-files-design.md`

## Global Constraints

- `CLAUDE.md` rules apply. The most relevant ones are listed below.
- Every error has a type deriving `thiserror::Error` and `miette::Diagnostic`, with a `vscode_worktrees::<area>::<problem>` code.
- New error code: `vscode_worktrees::choose::no_file`, message `the -w file <path> doesn't exist`, help `a new file needs a plain name, without a folder`.
- Never write canonical paths. A chosen path is `root.join(value)`, as typed.
- `-w` is handled before any VS Code code, and never reads VS Code's windows.
- A failed check that isn't "not found" is `vscode_worktrees::choose::unreadable`, and never creates a file.
- New files still need a plain name. Only existing files can be in another folder.
- Layering: `workspace` may use `ui` and `system`. Nothing in them uses `app`.
- Run `mise run test` and `mise run lint` before each commit. Commit locally only, with conventional messages.

## Review Focus

- `-w sub/` or `-w sub\` (Windows), with a trailing separator: `vscode_worktrees::name::invalid`, never a lookup of `sub/.code-workspace`. Pinned in Task 1, `a_flag_with_a_folder_is_a_path`.
- A path with spaces, as PowerShell completes `'.\other dir\f.code-workspace'`: it's chosen. Pinned in Task 1, `a_path_uses_that_existing_file`.
- A path without the extension, `-w sub/x`: finds `sub/x.code-workspace`. Pinned in Task 1, CLI test.
- A path that names a folder: `vscode_worktrees::choose::no_file`, and nothing is created. Pinned in Task 1, `a_missing_path_or_a_folder_is_an_error`.
- `a\b` on Unix is still an invalid name, not a path, since `\` isn't a separator there. Pinned in Task 1, `a_flag_with_a_folder_is_a_path`.

---

### Task 1: `-w` accepts a path to an existing file

**Files:**
- Modify: `src/workspace/name.rs` (add `Flag`, `parse_flag` next to `flag_name`, and tests)
- Modify: `src/workspace/choose.rs` (add `ChooseError::NoFile`, `choose_path`, and tests)
- Modify: `src/app.rs` (`prepare`)
- Test: `tests/cli/once.rs`
- Docs: `CLAUDE.md` (the `-w` bullet at lines 68-71), `docs/superpowers/specs/2026-11-30-workspace-discovery-and-watch-design.md` (the `-w/--workspace` paragraph at line 108), and `docs/superpowers/specs/2026-12-01-integration-tests-design.md` (add one line under `## \`-w\``: a later change lets `-w` take a path to an existing file)

**Interfaces:**
- Produces, in `src/workspace/name.rs`:
  - `#[derive(Debug, PartialEq)] pub enum Flag<'a> { Name(&'a str), Path(PathBuf) }`
  - `pub fn parse_flag(flag: &str) -> Result<Flag<'_>>`
- Produces, in `src/workspace/choose.rs`: `pub fn choose_path(root: &Path, path: &Path) -> Result<Selection>`
- Unchanged: `flag_name`, `choose_named`, `generate`. `generate` is only reached through `Choice::Create`, which only a plain name or no `-w` can produce.

- [ ] **Step 1: Write the failing `parse_flag` test in `src/workspace/name.rs`**

```rust
#[test]
fn a_flag_with_a_folder_is_a_path() {
    let path = |p: &str| Flag::Path(PathBuf::from(p));
    let mut cases = vec![
        ("mine", Flag::Name("mine")),
        ("./mine.code-workspace", Flag::Name("mine")),
        ("sub/mine", path("sub/mine.code-workspace")),
        ("../x.code-workspace", path("../x.code-workspace")),
        ("./sub/mine", path("./sub/mine.code-workspace")),
        ("././mine", path("././mine.code-workspace")),
        ("my dir/x", path("my dir/x.code-workspace")),
    ];
    if cfg!(windows) {
        cases.push((r".\sub\mine", path(r".\sub\mine.code-workspace")));
    }
    for (flag, expected) in cases {
        assert_eq!(parse_flag(flag).unwrap(), expected, "{flag}");
    }
    let mut invalid = vec!["", "./", "sub/", "sub/..", "a\nb", "sub/a\nb"];
    if cfg!(windows) {
        invalid.push(r"sub\");
    } else {
        invalid.push(r"a\b");
    }
    for flag in invalid {
        let error = value(&*parse_flag(flag).expect_err(flag));
        assert_eq!(error["code"], "vscode_worktrees::name::invalid", "{flag}");
    }
}
```

- [ ] **Step 2: Run it and check that it fails**

Run: `mise run test -- a_flag_with_a_folder_is_a_path`
Expected: compile error, because `parse_flag` and `Flag` aren't defined yet.

- [ ] **Step 3: Implement `parse_flag`**

The rules, in order:
1. If `flag_name(flag)` is `Ok(name)`, return `Flag::Name(name)`.
2. If `flag` ends with `/`, or `\` on Windows, it's `NameError::InvalidFlag`.
3. If `Path::new(flag)` has a non-empty `parent()` and a `file_name()` whose `without_extension` passes `is_valid`, return `Flag::Path` of `flag`, adding `.code-workspace` unless it already ends with it.
4. Otherwise, it's `NameError::InvalidFlag` with `flag_name`'s error.

Rule 3 makes `sub/..` invalid, because its `file_name()` is `None`. `a\b` on Unix has an empty parent, so it stays invalid.

- [ ] **Step 4: Run it and check that it passes**

Run: `mise run test -- a_flag_with_a_folder_is_a_path a_flag_can_start_with_the_current_folder`
Expected: both PASS.

- [ ] **Step 5: Write the failing `choose_path` tests in `src/workspace/choose.rs`, using `Setup`**

```rust
#[test]
fn a_path_uses_that_existing_file() {
    let s = Setup::new();
    s.file("root/sub/x.code-workspace", "..");
    s.file("root/other dir/f.code-workspace", "..");
    let elsewhere = s.file("elsewhere/y.code-workspace", "../root");
    for path in ["sub/x.code-workspace", "other dir/f.code-workspace", "../elsewhere/y.code-workspace"] {
        let selection = choose_path(&s.root, Path::new(path)).unwrap();
        assert_eq!(selection.choice, Choice::Named(s.root.join(path)), "{path}");
        assert!(!selection.folder_open);
    }
    let selection = choose_path(&s.root, &elsewhere).unwrap();
    assert_eq!(selection.choice, Choice::Named(elsewhere));
}

#[test]
fn a_missing_path_or_a_folder_is_an_error() {
    let s = Setup::new();
    fs::create_dir_all(s.root.join("sub/d.code-workspace")).unwrap();
    for path in ["sub/none.code-workspace", "sub/d.code-workspace"] {
        let error = value(&*choose_path(&s.root, Path::new(path)).unwrap_err());
        assert_eq!(error["code"], "vscode_worktrees::choose::no_file", "{path}");
        let name = Path::new(path).file_name().unwrap().to_str().unwrap();
        assert!(error["message"].as_str().unwrap().contains(name), "{path}");
        assert!(error["help"].as_str().unwrap().contains("plain name"), "{path}");
    }
    assert!(!s.root.join("sub/none.code-workspace").exists());
}
```

- [ ] **Step 6: Run them and check that they fail**

Run: `mise run test -- a_path_uses_that_existing_file a_missing_path_or_a_folder_is_an_error`
Expected: compile error, because `choose_path` isn't defined yet.

- [ ] **Step 7: Implement `choose_path` and `ChooseError::NoFile`**

- Add the variant `NoFile { path: PathBuf }` with `#[error("the -w file {} doesn't exist", .path.display())]` and `#[diagnostic(code(vscode_worktrees::choose::no_file), help("a new file needs a plain name, without a folder"))]`.
- Let `file = root.join(path)`, then match `fs::metadata(&file)`:
  - a file: `Choice::Named(file)`
  - a folder, or `is_missing`: `NoFile { path: file }`
  - any other error: `Unreadable`
- Return `Selection { choice, folder_open: false }`, with a `debug!` like `choose_named`'s.

- [ ] **Step 8: Run them and check that they pass**

Run: `mise run test -- choose::`
Expected: PASS.

- [ ] **Step 9: Write the failing CLI test in `tests/cli/once.rs`**

```rust
#[rstest]
fn a_path_flag_uses_that_existing_file(#[values("sub/x.code-workspace", "sub/x")] flag: &str) {
    let repo = TestRepo::new();
    let file = repo.root.join("sub/x.code-workspace");
    fs::create_dir(repo.root.join("sub")).unwrap();
    fs::write(&file, r#"{"folders": [{"path": ".."}]}"#).unwrap();
    let path = listed_path(&repo, &repo.add_worktree("wt", "wt"));

    let events = run_once(&repo, &["-w", flag]);
    let [using] = &named(&events, "using")[..] else { panic!("{events:#?}") };
    assert_eq!(using["reason"], "named", "{events:#?}");
    assert!(using["file"].as_str().unwrap().ends_with("x.code-workspace"), "{events:#?}");
    let [added] = &named(&events, "added")[..] else { panic!("{events:#?}") };
    assert_eq!(added["path"], path.as_str(), "{events:#?}");
    assert!(workspace_files(&repo.root).is_empty());
}
```

- [ ] **Step 10: Run it and check that it fails**

Run: `mise run test -- a_path_flag_uses_that_existing_file`
Expected: FAIL, because `run_once` sees exit code 1 with `vscode_worktrees::name::invalid`.

- [ ] **Step 11: Dispatch on `parse_flag` in `prepare` (`src/app.rs`)**

```rust
} = match flag.map(parse_flag).transpose()? {
    Some(Flag::Name(name)) => choose_named(root, name)?,
    Some(Flag::Path(path)) => choose_path(root, &path)?,
    None => choose(root, vscode)?,
};
```

Update the imports. `flag_name` is no longer used in `app.rs`.

- [ ] **Step 12: Run all the tests and the linter**

Run: `mise run test`, then `mise run lint`
Expected: all PASS, with no new warnings.

- [ ] **Step 13: Update the docs**

- **`CLAUDE.md` `-w` bullet:** add "A value with a folder, or an absolute path, names an existing file anywhere; it's an error if there's none, because new files need a plain name."
- **Flags line:** unchanged.
- **Discovery design:** add the same sentence to the `-w/--workspace` paragraph.
- **Integration tests design:** add a one-line note under `## \`-w\``.

- [ ] **Step 14: Commit**

```bash
git add src/workspace/name.rs src/workspace/choose.rs src/app.rs tests/cli/once.rs CLAUDE.md docs/superpowers/specs
git commit -m "feat: let -w take a path to an existing workspace file"
```

### Task 2: `-w` completes workspace files and folders

**Files:**
- Modify: `src/cli.rs` (the `workspace` field's attribute)
- Test: `tests/cli/main.rs` (`answers_completion_requests`)
- Docs: `CLAUDE.md` (the `-w` bullet)

**Interfaces:**
- Consumes: Task 1, so the folders that completion offers lead to values `-w` accepts.

- [ ] **Step 1: Change the end of `answers_completion_requests`**

```rust
// The marker that asks the shell for workspace files has to keep its control character.
for line in ["vscode-worktrees -w ", "vscode-worktrees --workspace ", "vscode-worktrees sync -w sub/"] {
    let args = ["__complete_word__", "--shell", "fish", "--line", line];
    let (code, out, _) = vscode_worktrees(&repo, &repo.base, &args);
    assert_eq!(code, Some(0), "{line}");
    assert!(out.contains("\x01extensions\tcode-workspace"), "{line}: {out:?}");
}
```

- [ ] **Step 2: Run it and check that it fails**

Run: `mise run test -- answers_completion_requests`
Expected: FAIL, because the output is `"\x01files"`.

- [ ] **Step 3: Add the attribute**

Change the field's attribute to `#[usage(short = 'w', long, global, value_hint = usage_rs::ValueHint::FilePath, extensions("code-workspace"))]`. The doc comment stays as it is.

- [ ] **Step 4: Run all the tests and the linter**

Run: `mise run test`, then `mise run lint`
Expected: all PASS.

- [ ] **Step 5: Check it in a real shell**

In pwsh 7, in a temporary folder with `a.code-workspace`, `b.txt` and `folder/c.code-workspace`, put `target/debug` first on `PATH`. Then run `vscode-worktrees completion powershell | Out-String | Invoke-Expression`, followed by `[System.Management.Automation.CommandCompletion]::CompleteInput('vscode-worktrees -w ', 7, $null).CompletionMatches.CompletionText`.
Expected: `.\a.code-workspace` and `.\folder`, but not `b.txt`. Run it the same way with `'vscode-worktrees -w folder/'`; the expected result is `.\folder\c.code-workspace`.

- [ ] **Step 6: Update `CLAUDE.md`**

In the `-w` bullet, add "Its completion suggests `*.code-workspace` files and folders (`value_hint` with `extensions`); the shell does the listing."

- [ ] **Step 7: Commit**

```bash
git add src/cli.rs tests/cli/main.rs CLAUDE.md
git commit -m "feat: complete -w with workspace files and folders"
```
