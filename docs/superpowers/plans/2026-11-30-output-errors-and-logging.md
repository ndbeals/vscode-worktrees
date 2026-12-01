# Output, Errors and Logging Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** `vscode-worktrees` gives people clear coloured messages and useful error reports, gives programs the same output as JSON, and can log why it did something.

**Architecture:** `AppError` (`src/error.rs`) carries every error and warning, and keeps all of a miette diagnostic's details. `src/report.rs` renders it. stdout messages are typed `Event`s, and `src/output.rs` prints both. New modules handle the command line, logging and panics. Modules still send `Line`s to callbacks, so tests don't need to capture output.

**Tech Stack:** Rust 1.100.0 (edition 2024), `miette`, `thiserror`, `tracing`, `tracing-subscriber`, `anstream`, `serde_json`, `usage-rs`, `smol`; cargo-nextest through mise.

**Spec:** `docs/superpowers/specs/2026-11-30-output-errors-and-logging-design.md`. Read it with this plan. It has the full rules; this plan has the names, signatures and tests.

## Global Constraints

- Add exactly these dependencies: `miette = { version = "7.6.0", features = ["fancy"] }`, `thiserror = "2.0.21"`, `tracing = { version = "0.1.44", default-features = false, features = ["std"] }`, and `tracing-subscriber = { version = "0.3.23", default-features = false, features = ["ansi", "env-filter", "fmt", "json", "std"] }`. Add each one in the task that first uses it, and commit `Cargo.lock` with it. This feature set was built.
- stdout only has events, `--help` and `--version`. Everything else goes to stderr. Never show one problem as both a report and a log.
- miette's `JSONReportHandler` creates every JSON report. `serde_json` can be used anywhere else, including on its output.
- Exit codes: 0 success, 1 failure, 2 bad arguments, 101 panic.
- Codes look like `vscode_worktrees::<area>::<problem>`. Use the exact codes and event fields here and in the spec, because callers rely on them.
- Only add help when the fix is known. Don't repeat a cause in a message. Keep all the information in today's messages.
- In `vscode-worktrees`' code, never use `miette!` or `#[diagnostic_source]`, and never call `.context()` directly on an enum diagnostic. Use `diagnostic!`, and call `.diagnostic()` first.
- What `vscode-worktrees` does to files, and when it syncs or exits, doesn't change. A failed read never removes an entry.
- Everything in `CLAUDE.md` applies. Tests never use real VS Code data or real workspace files. Only run `vscode-worktrees` in temporary repos.
- Run tests with `mise exec -- cargo nextest run <filter>`. Before each commit, run `mise run fmt`, `mise run lint` and `mise run test`. Tests must pass. Unused-code warnings are fine until the task that uses the code, and there should be none after Task 7.
- Implement in a worktree (it may need `mise trust`), commit locally, and never push. When this plan was written, `CLAUDE.md`, `Cargo.toml` and `mise.toml` had other uncommitted changes in the main checkout. Don't copy, change, stash or commit them. This work also changes `CLAUDE.md` and `Cargo.toml`, so ask the user what to do with those changes before merging.

## Review Focus

1. **A caller closes stdout early, as with `vscode-worktrees --json | head -1`:** the sync still finishes, with exit code 0 and no panic report. (Task 5)
2. **The mistake is at the very end of a file, such as `{` or `[package`:** the report still shows its source and label. (Task 3)
3. **A workspace file that isn't UTF-8:** report `vscode_worktrees::workspace::unreadable` with the cause, and leave the file's bytes alone. (Task 2)
4. **An empty or comment-only workspace file:** report `vscode_worktrees::workspace::no_folders`, without a label. (Task 3)
5. **A `RUST_LOG` that isn't valid Unicode (Unix):** warn and use the default, as for any other invalid value. (Task 6)

## Verified library facts

Checked on 2026-11-30 with throwaway code on Windows. Rely on these over a guess.

- **Conversions:** `AppError` must not implement `Error` or `Diagnostic`. Then the blanket `From<D: Diagnostic>`, both `ContextExt` impls and `From<SyncError> for AppError` all compile. With its source and kept diagnostic in `Arc`s, it's `Clone + Send + Sync`.
- **miette:** with `wrap_lines(false)`, long paths stay whole and multi-line help is indented. `color(true)` adds colour even when piped. Byte offsets give the right label after non-ASCII text. `JSONReportHandler` writes raw NUL and ESC, which makes the JSON invalid until they're escaped.
- **Positions:** `jsonc_parser`'s `ParseError` has `range()` (`.start` and `.end`, in bytes) and `kind()`, its short message. `toml::de::Error` has `span()` and `message()`. For `[package`, the span is `8..8`, at the end of the text.
- **`gix`:** `error.downcast_any_ref::<gix::discover::upwards::Error>()` finds "no repo" errors; going through `source()` doesn't. `source()` also includes a `NotFound` marker, so get causes from `error.iter_errors()`, which leaves markers out.
- **`usage-rs`:** `Cli::embedded_outcome(&args)` (without the program name) gives `usage_rs::embedded::Outcome::Parsed` or `Exit { text, stderr, code }`. `global`, `count`, `conflicts = "--x"` and `value_enum` all work before and after `watch`. Conflicts are found even when one flag is on each side, with code 2. `-v watch -v` counts as 2.
- **`anstream`:** `ColorChoice::write_global` overrides the automatic choice. `AutoStream::choice(&io::stderr())` follows it. In the test program, `anstream::println!` to a closed stdout didn't panic.
- **`tracing-subscriber`:** `.with_writer(anstream::stderr)` works with both formats. JSON logs escape control characters and have `level` at the top level. Events inside `smol::unblock` are logged. `EnvFilter::try_new("!!!")` fails.
- **Panics:** the hook runs once for a panic inside `smol::unblock`, and the program exits with 101.

## File Structure

| File | Responsibility |
|---|---|
| `src/error.rs` (new) | `AppError`, `Result`, the extension traits, and the private type that makes it a diagnostic |
| `src/report.rs` (new) | Rendering any diagnostic, graphically or as JSON |
| `src/output.rs` | `Event`, `Line`, output settings, printing |
| `src/cli.rs` (new) | Command-line types, the raw argument check, bad arguments |
| `src/logging.rs` (new) | The log filter, format and setup |
| `src/panics.rs` (new) | The panic hook and its report |
| `src/main.rs` | Setup order, the final error, exit code |
| the other modules | The same jobs, with `AppError`, events and logs |
| `tests/cli.rs` | The built program's streams, flags and exit codes |

---

### Task 1: `AppError` and reports

**Files:**
- Create: `src/error.rs`, `src/report.rs` (tests go in each file)
- Modify: `src/main.rs` (`mod` lines), `Cargo.toml`, `Cargo.lock` (`miette`, `thiserror`)

**Interfaces:**
- Produces, in `report.rs`:
  - `pub fn json(diagnostic: &dyn Diagnostic) -> String`: one line, without the final newline
  - `pub fn graphical(diagnostic: &dyn Diagnostic, color: bool) -> String`
- Produces, in `error.rs`:
  - `pub struct AppError` (`Clone`; `Debug` writes its JSON report; `PartialEq` compares JSON reports) and `pub type Result<T>`
  - `AppError::new(message: impl Into<String>) -> AppError`
  - `AppError::from_error(error: impl Error + Send + Sync + 'static) -> AppError`: its text is the message, and its sources are the causes
  - Each takes and returns `self`: `context(impl Into<String>)`, `code(impl Into<String>)`, `suggestion(impl Into<String>)`, `note(impl Display)`, `severity(Severity)`, and `with_source(impl Error + Send + Sync + 'static)`, which is only for errors made with `new`
  - `into_report(self) -> miette::Report` and `to_json(&self) -> String`
  - `impl<D: Diagnostic + Send + Sync + 'static> From<D> for AppError`
  - `ContextExt<T>`: `context(self, impl Into<String>) -> Result<T>` and `with_context<M: Into<String>>(self, impl FnOnce() -> M) -> Result<T>`, with one impl for `Result<T, E: Error + Send + Sync + 'static>` and one for `Result<T, AppError>`
  - `AppResultExt<T>` for `Result<T, AppError>`: `code`, `suggestion`, `note`, with the same argument types as on `AppError`
  - `DiagnosticExt<T>`: `diagnostic(self) -> Result<T>`

- [ ] **Step 1: Write the failing tests.** Add the dependencies and `mod` lines. In `error.rs`, define a test diagnostic, returned by `parse_error()`, with `code(test::parse)`, `help("fix it")`, `severity(Warning)`, a URL, a `NamedSource` called `f` containing `{ ]`, a label `bad` at `2..3`, one `#[related]` diagnostic, the message `f isn't valid`, and a `#[source]` of `io::Error::other("inner")`.

```rust
fn value(error: &AppError) -> serde_json::Value { serde_json::from_str(&error.to_json()).unwrap() }

#[test]
fn context_keeps_everything_a_diagnostic_has() {
    let error = Err::<(), _>(parse_error()).diagnostic()
        .context("middle").with_context(|| "top").suggestion("tip").note("n").unwrap_err();
    let json = value(&error);
    assert_eq!(json["message"], "top");
    assert_eq!(json["causes"], json!(["middle", "f isn't valid", "inner"]));
    assert_eq!(json["code"], "test::parse");
    assert_eq!(json["severity"], "warning");
    assert_eq!(json["help"], "fix it\ntip\nnote: n");
    assert_eq!(json["labels"][0]["span"], json!({"offset": 2, "length": 1}));
    assert_eq!(json["related"].as_array().unwrap().len(), 1);
    assert!(json["url"].is_string());
    let text = report::graphical(&*error.into_report(), false);
    for part in ["top", "middle", "f isn't valid", "inner", "test::parse", "fix it", "note: n", "bad"] {
        assert!(text.contains(part), "lost {part}:\n{text}");
    }
}
```

  Also test, through `value`:
  - `every_kind_of_error_can_be_added_to`: build errors with `new("m")`, `new("m").with_source(io::Error::other("inner"))`, `parse_error()`, and `diagnostic!(code = "x::y", help = "h", severity = Severity::Warning, "m")`. On each, call `.context("top").code("new::code").suggestion("tip").note("n")`. The message is `top`, the old message is the first cause, any `inner` comes after it, and the code is `new::code`. Any original help comes first, and `tip\nnote: n` comes last. Both diagnostics are still warnings, and the other two are errors. `graphical` contains all of it too.
  - `question_mark_keeps_a_diagnostic`: a function that uses `Err(parse_error())?` gives the same JSON as `AppError::from(parse_error())`.
  - `plain_errors_become_causes`: `Err::<(), _>(io::Error::other("inner")).context("top")` has the causes `["inner"]`. `AppError::from_error(io::Error::other("inner")).context("top")` gives the same.
  - `severity_can_be_changed`: `.severity(Severity::Warning)` on a `new` error gives `warning`.
  - `errors_compare_by_report`: a clone is equal. The same message with a different cause isn't.

  In `report.rs`:
  - `json_is_always_one_valid_line`: for a `diagnostic!` whose message is `format!("a{}b{}c\nd", '\0', '\x1b')`, `json` has no character below `' '`, and `serde_json` reads back the same message.
  - `colour_is_only_added_when_asked`: `graphical` contains `'\x1b'` with `true`, but not with `false`.
  - `long_paths_stay_whole`: a 200-character path with hyphens, in the message and the help, appears whole both times.

- [ ] **Step 2: Run** `mise exec -- cargo nextest run error:: report::`. Expected: it doesn't compile, because `AppError` and the rendering functions don't exist.

- [ ] **Step 3: Implement `report.rs`.** For `json`, render with `JSONReportHandler::new().render_report`, then replace each character below `' '` with a backslash, `u` and four hex digits. For `graphical`, use `MietteHandlerOpts::new().force_graphical(true).color(color).wrap_lines(false).terminal_links(false).build()`, and call the handler's `debug` from a small `Display` type.

- [ ] **Step 4: Implement `error.rs`,** storing the data this way:

```rust
type Source = Arc<dyn Error + Send + Sync>;
pub struct AppError {
    message: String,
    source: Option<Source>,
    code: Option<String>,
    help: Vec<String>,              // only what was added
    severity: Option<Severity>,
    kept: Option<Arc<dyn Diagnostic + Send + Sync>>,
}
/// An older message, moved down by `context`.
struct Layer { message: String, source: Option<Source> }
/// Stands for the source of the error it holds: its text is `self.0.source()`'s text, and its
/// own source is `self.0.source()?.source()`.
struct SourceOf<E>(Arc<E>);
/// Implements `Error` and `Diagnostic` for an owned or borrowed `AppError`.
struct View<E>(E);                  // where E: Borrow<AppError>
```

  `context` moves the old message and source into a `Layer`. `From<D>` and `from_error` copy the message, and use `SourceOf` only if there's a source. `From<D>` also sets `kept`. `View` uses `AppError`'s own code or severity first, and gets everything else from `kept`. Its help is `kept`'s help, then `help`, joined with `\n`.

- [ ] **Step 5: Run the Step 2 command.** Expected: PASS.
- [ ] **Step 6: Commit** these files as `feat: add an error type that keeps miette details`.

---

### Task 2: Use `AppError` everywhere

This is one task because the modules share these types, so they have to change together to compile.

**Files:**
- Modify: `src/{paths,repo,folders,sync,vscode,choose,name,create,watch,app,output,main}.rs`, `tests/cli.rs`

**Interfaces:**
- Consumes: Task 1.
- Produces:
  - `Place::error(&self) -> Option<&AppError>`, `State::Unknown(AppError)`, and `Synced.warnings: Vec<AppError>`
  - Every product function that returned `Result<_, String>` or `Result<_, Stop>` returns `error::Result<_>`. Every `warn` callback is `&mut dyn FnMut(AppError)`.
  - In `sync.rs`:
    - `pub enum Gone { File(PathBuf), Root(PathBuf) }` (`Clone, Debug, PartialEq, thiserror::Error, Diagnostic`)
    - `pub enum SyncError { Gone(Gone), Failed(AppError) }` (`Clone, Debug, PartialEq`), with `From<Gone>` and `From<AppError>`
    - `impl From<SyncError> for AppError`
  - `sync` and `watch` still return `SyncError`.
  - In `output.rs`:
    - `pub enum Line { Info(String), Warning(AppError) }` (`Clone, Debug, PartialEq`); `Stop` is removed
    - `pub fn print(line: Line)`, which always gives warnings the severity `Warning`
    - `pub fn print_error(error: AppError)`
    - `fn uses_color(choice: anstream::ColorChoice) -> bool`

**Codes.** Help and notes are in the spec's table. Messages include the same paths and details as today. "Context" means `.context()` on the original error.

| Where | Code |
|---|---|
| `main`: current folder / `run_watch`: Ctrl+C setup | `vscode_worktrees::cli::folder` / `vscode_worktrees::cli::ctrl_c` |
| `check_root` | `vscode_worktrees::repo::not_found`, `bare`, `not_top` (severity `Warning`), otherwise `unreadable` |
| Other failures in `repo.rs` / `is_ignored` | `vscode_worktrees::repo::unreadable` / `vscode_worktrees::repo::ignore_check` |
| `choose`: the windows can't be checked (context) | `vscode_worktrees::choose::windows_unknown` |
| `choose`: a window is ignored (context) | `vscode_worktrees::choose::window_ignored`, set where a path check or file read fails. A parse error keeps its own code. |
| `choose_in_root` / `files_in_root` | `vscode_worktrees::choose::several_found` / `vscode_worktrees::choose::unreadable` |
| `choose`: several files are open | `vscode_worktrees::choose::several_open` |
| `name.rs`: the flag / no name / any `Cargo.toml` warning | `vscode_worktrees::name::invalid` / `none` / `cargo` |
| `create.rs`: still not ignored (a warning) / `info/exclude` / the new file | `vscode_worktrees::create::not_ignored` / `exclude` / `file` |
| `Gone::File` / `Gone::Root` | `vscode_worktrees::workspace::deleted` / `vscode_worktrees::sync::root_deleted` |
| `sync`: checking the root / reading the file / writing it | `vscode_worktrees::sync::root_unreadable` / `vscode_worktrees::workspace::unreadable` / `vscode_worktrees::workspace::write` |
| `parse` in `folders.rs` | `vscode_worktrees::workspace::invalid` or `no_folders` (Task 3 adds the path and labels; until then, `sync` and `choose` add the path as context) |
| `sync_folders` warnings: worktree / folder / other repo (all context) / not UTF-8 | `vscode_worktrees::sync::worktree_unknown` / `folder_unknown` / `owner_unknown` / `not_utf8` |

- [ ] **Step 1: Update the tests.** Keep what each existing test checks. Use `AppError::new("denied")` in `State::Unknown`, and check text and codes through `to_json()`. Check that both `several_*` errors list every file in `help`. Use `SyncError::Gone(Gone::File(..))` and `Gone::Root(..)` for the missing cases. In `tests/cli.rs`, clear `RUST_LOG`, `RUST_BACKTRACE`, `RUST_LIB_BACKTRACE`, `NO_COLOR`, `CLICOLOR`, `CLICOLOR_FORCE`, `FORCE_COLOR` and `NO_GRAPHICS` in `command`. Check for codes instead of `error:` and `warning:`.

  Add:
  - `repo`: `root_errors_have_the_right_code` covers no repo, bare, a subfolder (also severity `warning`, with the root's path in `help`), and a repo whose `.git/config` is `[` (`vscode_worktrees::repo::unreadable`, with no help). `git_errors_list_their_causes`: `snapshot` of a missing folder has at least one cause, and none is `NotFound`.
  - `sync`: `converting_a_sync_error_keeps_its_details`: both `Gone` cases give their code, `Gone::File` also keeps its help, and `Failed(e)` converts to a value equal to `e`. `a_file_that_is_not_utf8_is_left_alone`: after writing `b"\xff"`, the code is `vscode_worktrees::workspace::unreadable`, `causes` isn't empty, and the bytes don't change.
  - `folders`: in the two existing unknown-state tests, `denied` is in `causes`, not `message`.
  - `create` and `name`: check the code in each existing failure and warning test. An unsafe package name's warning includes the name.
  - `choose`: `windows_unknown` has its note and a cause. In the ignored-window test, the broken file's code is `vscode_worktrees::workspace::invalid`, and the uncheckable one's is `vscode_worktrees::choose::window_ignored`.
  - `watch`: `a_different_cause_is_reported_again`:

```rust
let failed = |cause: &str| Err(SyncError::Failed(AppError::new(cause).context("bad file").code("a::b")));
let (_, lines, _) = run(vec![quiet(), failed("one"), failed("one"), failed("two"), quiet()]);
let expected = |cause: &str| Line::Warning(
    AppError::new(cause).context("bad file").code("a::b").context("sync failed, will try again"));
assert_eq!(lines, [expected("one"), expected("two"), Line::Info("syncing works again".into())]);
```

  - `output`: `colour_follows_the_choice_for_its_own_stream`: `uses_color` is false for `Never`, and true for `Always` and `AlwaysAnsi`.

- [ ] **Step 2: Run** `mise exec -- cargo nextest run`. Expected: it doesn't compile, because the new types are missing.

- [ ] **Step 3: Change the modules,** in this order: `paths`, `repo`, `folders`, `sync`, `vscode`, `choose`, `name`, `create`, `watch`, `output`, `app`, `main`.
  - Use `AppError::from_error` for stored I/O failures. When they're reported, clone them, then add context and the code.
  - In `repo.rs`, add `fn git_error(error: gix::Error) -> AppError`. Collect the text of each error in `iter_errors()`, start with the last one as `AppError::new`, and add the others from last to first with `context`. Use it for every `gix` error, including in `is_ignored` and `from_gitdir_file`, then add context with the path. If one isn't a `gix::Error`, convert it to one first.
  - In `watch`, compare failures before adding context. Remove the `map_err` calls that turn errors into text in `app.rs`, and use `AppError::from` for `SyncError`.
  - In `output.rs`, call `into_report()` and print `report::graphical` with `anstream::eprint!`. For colour, pass `AutoStream::choice(&io::stderr())` to `uses_color`.

- [ ] **Step 4: Run** `mise exec -- cargo nextest run`. Expected: PASS. `rg ", String>|\bStop\b" src` finds no product function that still uses a `String` error, and no `Stop`.
- [ ] **Step 5: Commit** these files as `feat: show errors and warnings as miette reports`.

---

### Task 3: Point to parse errors

**Files:** Modify `src/folders.rs`, `src/sync.rs`, `src/choose.rs`, `src/name.rs`, `src/report.rs`

**Interfaces:**
- Consumes: `AppError`; codes `vscode_worktrees::workspace::invalid`, `vscode_worktrees::workspace::no_folders` and `vscode_worktrees::name::cargo`.
- Produces:
  - `sync_folders(text: &str, file: &Path, folder: &Place, repo: &Snapshot, other_repo: &dyn Fn(&Place) -> State) -> Result<Synced>`
  - `folder_paths(text: &str, file: &Path) -> Result<Vec<String>>`
  - in `report.rs`, `#[derive(Debug, thiserror::Error, Diagnostic)] pub struct ParseError` with the message `couldn't parse {path}`, an optional `#[label("{problem}")]`, and `pub fn new(file: &Path, text: &str, problem: String, span: Option<Range<usize>>) -> ParseError`. Without a span, the problem is a cause instead, so it isn't lost. With one, the label shows it.

- [ ] **Step 1: Write the failing tests.** Update existing callers to pass a file path. Read labels from `to_json()`.
  - `folders::points_to_the_mistake`: for `{"folders": [}`, `// é😀\n{"folders": [}`, and the second one after a BOM, the label's offset is the byte offset of the last `}` in the text without its BOM, and its length is 1. The label is `Unexpected close brace`, `filename` is the file's full path, and the code is `vscode_worktrees::workspace::invalid`.
  - `folders::a_mistake_at_the_end_still_has_a_label`: `{` has one label, and `graphical` shows `Unterminated object`.
  - `folders::a_file_without_folders_says_so`: `""`, `// only a comment`, `[]`, `{}` and `{"folders": {}}` give `vscode_worktrees::workspace::no_folders`, the file's path, no labels, and help that contains `"folders": []`.
  - `name::points_to_the_mistake_in_cargo_toml`: `# é\n[package]\nname = 1` has a label on `1`. `[package` has one at offset 8 with length 0, and `graphical` contains `unclosed table`. Both have the code `vscode_worktrees::name::cargo` and the note.
  - `report::a_parse_error_without_a_position_keeps_its_problem`: with no span, there are no labels, and the problem is in `causes`.

- [ ] **Step 2: Run** `mise exec -- cargo nextest run folders:: name:: report::`. Expected: it doesn't compile, because `ParseError` and the `file` arguments are missing.
- [ ] **Step 3: Implement.** Create the `ParseError`, convert it to `AppError`, then add its code and its help or note. In `folders.rs`, pass it the text without the BOM. Use `kind()` for JSONC and `message()` for TOML, never either parser's full text. Pass the full file path from `sync` and `choose`, and remove the path context that Task 2 added there.
- [ ] **Step 4: Run** `mise exec -- cargo nextest run`. Expected: PASS.
- [ ] **Step 5: Commit** these files as `feat: point to parse errors in reports`.

---

### Task 4: Events and closing lines

**Files:** Modify `src/output.rs`, `src/app.rs`, `src/watch.rs`, `tests/cli.rs`

**Interfaces:**
- Produces, in `output.rs`:

```rust
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Reason { Open, Only }
#[derive(Clone, Debug, PartialEq)]
pub enum Event {
    Using { name: String, file: PathBuf, reason: Reason },
    Created { name: String, file: PathBuf },
    Open { file: PathBuf, folder_open: bool },
    FlagIgnored,
    Added { path: String }, Marked { path: String }, Removed { path: String },
    UpToDate { name: String, file: PathBuf },
    Recovered,
    Done { changed: bool },
    Stopped,
}
impl Event {
    pub fn message(&self) -> String;  // single spaces, no colour
    pub fn human(&self) -> String;    // padded columns, with colour codes
    pub fn json(&self) -> String;     // one line, without the final newline
}
```

  - `Line::Info(String)` becomes `Line::Event(Event)`.
  - `name` only appears in the message. It's the short display name used today.

- [ ] **Step 1: Write the failing tests.** Change the `app` and `watch` tests to expect events, including the one added in Task 2. In `output`:
  - `every_event_has_the_agreed_wording` checks `message()`, and checks `human()` after `anstream::adapter::strip_str`:

| Event | `message()` | `human()` without colour, if different |
|---|---|---|
| `Using`, `Reason::Open` | `using a.code-workspace (open in VS Code)` | `using   a.code-workspace (open in VS Code)` |
| `Using`, `Reason::Only` | `using a.code-workspace (the only workspace file here)` | `using   a.code-workspace (the only workspace file here)` |
| `Created` | `created a.code-workspace (none found here or open in VS Code)` | |
| `Open`, `folder_open: false` | `open <file> in VS Code to see your worktrees` | `open    <file> in VS Code to see your worktrees` |
| `Open`, `folder_open: true` | the same, plus ` (this folder is open without it)` | the same, plus ` (this folder is open without it)` |
| `FlagIgnored` | `ignored -w, because it only names new files` | |
| `Added` / `Marked` / `Removed` | `added x` / `marked x` / `removed x` | `added   x` / `marked  x` / `removed x` |
| `UpToDate` | `a.code-workspace is already up to date` | |
| `Recovered` | `syncing works again` | |
| `Done` / `Stopped` | `success. exiting` / `stopped. exiting` | |

  - `only_the_first_word_is_coloured`: `human()` starts with `\x1b[32m` (green) for `Created`, `Added` and `Done`, `\x1b[36m` (cyan) for `Using`, `Open`, `Marked` and `Stopped`, and `\x1b[33m` (yellow) for `Removed`. Each has `\x1b[0m` straight after its first word, before any padding or full stop. The other events have no `\x1b`.
  - `every_event_has_the_agreed_json`: parse `json()`, and compare the whole object with the spec's table for every event. The spec's `added` and `done` examples must match exactly, as text. `file` is tested with `..\a.code-workspace`, and `path` with a NUL.
  - `an_invalid_utf8_path_still_has_json` (Unix): a file named with the bytes `a\xff` has a `file` that ends in `a` and then U+FFFD.

  In `tests/cli.rs`: single runs with and without changes end with `success. exiting\n`. The second also has `mine.code-workspace is already up to date` just before it. Failed runs never print `success`. In the Unix Ctrl+C test, the last line is `stopped. exiting`.

- [ ] **Step 2: Run** `mise exec -- cargo nextest run`. Expected: it doesn't compile, because `Event` is missing.
- [ ] **Step 3: Implement.** For `json()`, serialize a private struct whose fields are in this order: `event`, `message`, then optional `file`, `reason`, `folder_open`, `path` and `changed`, left out when `None`. Use `to_string_lossy` for `file`. `run_once` sends `Done { changed: synced.changed() }` last. `run_watch` sends `Stopped` after `watch` returns `Ok`, not from inside `watch`.
- [ ] **Step 4: Run** `mise exec -- cargo nextest run`. Expected: PASS.
- [ ] **Step 5: Commit** these files as `feat: colour messages and say when vscode-worktrees finishes`.

---

### Task 5: `--json`, quiet and colour flags

**Files:**
- Create: `src/cli.rs`
- Modify: `src/main.rs`, `src/output.rs`, `tests/cli.rs`

**Interfaces:**
- Consumes: `Event::{human, json}`, `report::{graphical, json}`.
- Produces, in `output.rs`:
  - `#[derive(Clone, Copy, Debug, Default, PartialEq)] pub struct Settings { pub json: bool, pub quiet: bool, pub color: Option<bool> }`
  - `pub fn configure(settings: Settings)`, which can be called more than once. `json` and `quiet` are stored in atomics. Colour is `anstream`'s global choice: `Always`, `Never`, or `Auto` for `None`.
  - `pub fn render(error: AppError) -> String`: the report for the current settings, including its final newline. `print` and `print_error` use it, and so does Task 7.
- Produces, in `cli.rs`:
  - `Cli`, `Commands` and `Watch` move here from `main.rs` and become `pub`, as do their fields. `Cli` also gets `json`, `quiet` (`short = 'q'`), `color` and `no_color` (all `bool`). They're all `long` and `global`, with `color` using `conflicts = "--no-color"`.
  - `impl Cli { pub fn settings(&self) -> Settings }`
  - `pub fn raw_settings(args: &[OsString]) -> Settings`: only exact `--json`, `--color` and `--no-color` before any `--`. `--no-color` wins over `--color`, and `quiet` is always false.
  - `pub fn parse(args: &[OsString]) -> Result<Cli, ExitCode>` (`std::result::Result`), which prints anything needed before it returns an exit code

- [ ] **Step 1: Write the failing tests.**
  - `cli::raw_settings_only_uses_exact_flags_before_a_double_dash`: checks `["--json", "watch"]`, `["--", "--json"]`, `["--json=x"]`, `["--color"]`, `["--no-color"]`, and both colour flags in each order.
  - In `tests/cli.rs`, add `fn json_lines(text: &str) -> Vec<serde_json::Value>`, which fails on any line that isn't a JSON object. Then test:
    - `json_output_has_events_and_reports`: the workspace file has a `bad\u0000path` entry (a JSON escape in the file, not a raw NUL), and the repo has a worktree to add. With `--json`, every stdout line has `event`, and every stderr line has `severity`. There's a `vscode_worktrees::sync::folder_unknown` warning, and the last event is `done` with `changed: true`. The second run ends with `changed: false`.
    - `json_errors_go_to_stderr`: with two workspace files, `--json`, `--json watch` and `watch --json` have empty stdout, one `vscode_worktrees::choose::several_found` report with severity `error`, and exit code 1. In a subfolder, the code is `vscode_worktrees::repo::not_top`, the severity is `warning`, and the exit code is 1.
    - `bad_arguments_follow_the_output_format`: `--bad` isn't JSON. `--json --bad` and `--bad --json` give one `vscode_worktrees::cli::usage` report whose message contains `--bad` and no `\x1b`. `--bad -- --json` isn't JSON. They all exit with 2 and have empty stdout. `--json --help`, `--json --version` and `-V` exit with 0, and stdout is plain text.
    - `quiet_hides_only_stdout`: `-q` and `--quiet`, with and without `--json`, have empty stdout, still change the file, and still show the NUL warning. Two workspace files still give an error, in both modes and with `-q` on either side of `watch`. `-q --help` still prints help.
    - `colour_flags_override_the_environment`: piped output has no `\x1b` by default. `--color` adds it to stdout and to an error on stderr, even with `NO_COLOR=1`. `--no-color` removes it, even with `CLICOLOR_FORCE=1`, including from a bad argument. `--json --color` never has it. Each colour flag works on both sides of `watch`. Using both, on the same side or either side of `watch`, exits with 2.
    - `a_closed_stdout_does_not_stop_the_sync`: use `let (reader, writer) = std::io::pipe()`, drop `reader`, and pass `writer` as stdout. With and without `--json`, the exit code is 0, stderr is empty, and the worktree is in the file.
    - `quiet_watch_prints_nothing_to_stdout` (Unix): start `watch -q` and wait up to 10 seconds for the worktree to be added to the file. Send SIGINT, then check for exit code 0 and empty stdout. Add a `--json` case, and one with `--json` but not `-q` whose last event is `stopped`.

- [ ] **Step 2: Run** `mise exec -- cargo nextest run`. Expected: it doesn't compile, because `raw_settings` is missing.
- [ ] **Step 3: Implement.** `parse` uses `Cli::embedded_outcome`. For exit code 2 with raw `--json`, report the text without its colour (`anstream::adapter::strip_str`) or trailing newlines. Print anything else as it is, through `anstream` on the stream it belongs to. In `output.rs`, `print` and `print_error` follow the settings, and write each JSON object and its newline together. `main` collects `env::args_os().skip(1)`, then calls `configure(raw_settings(..))`, `parse`, `configure(args.settings())` and `run`, in that order. If a write to stdout fails because it's closed, ignore it.
- [ ] **Step 4: Run** `mise exec -- cargo nextest run`. Expected: PASS.
- [ ] **Step 5: Commit** these files as `feat: add JSON output and quiet and colour flags`.

---

### Task 6: Logs

**Files:**
- Create: `src/logging.rs`
- Modify: `src/{cli,main,app,vscode,choose,name,create,repo,folders,sync,watch}.rs`, `tests/cli.rs`, `Cargo.toml`, `Cargo.lock` (`tracing`, `tracing-subscriber`)

**Interfaces:**
- Consumes: `cli::Cli`, `output::print`.
- Produces, in `cli.rs`:
  - `#[derive(ValueEnum, Clone, Copy, Debug, PartialEq)] pub enum LogFormat { Pretty, Json }`
  - on `Cli`, both `global`: `verbose: u8` (`short = 'v'`, `long`, `count`, `conflicts = "--quiet"`) and `log_format: Option<LogFormat>` (`long`, `value_enum`)
- Produces, in `logging.rs`:
  - `fn filter(verbose: u8, rust_log: Option<&OsStr>) -> (String, Option<AppError>)`
  - `fn format(chosen: Option<LogFormat>, json: bool) -> LogFormat`
  - `pub fn init(args: &Cli) -> Option<AppError>`: `main` prints the warning it returns. Call it straight after the second `configure`.

**Log messages.** Use these exact messages, so that tests can find them. Paths, states, reasons and other values go in fields.

| Module | debug | trace |
|---|---|---|
| `app` | `starting` (root, version, mode) | |
| `vscode` | `checked VS Code` (whether it's running) | |
| `choose` | `checked window` (path, match, reason), `found workspace files`, `chose workspace file` (reason) | |
| `name` | `chose name` (provider, name) | `skipped name provider` |
| `create` | `checked ignore rule` (whether one is needed) | |
| `repo` | `found worktree` (path, state), only in `snapshot` | |
| `folders` | `added entry`, `marked entry`, `removed entry` (all with a reason) | `kept entry` (reason) |
| `sync` | `wrote workspace file` or `workspace file unchanged` | |
| `watch` | `sync started`, `sync finished` (result: `changed`, `unchanged`, `failed` or `missing`) | `checking again for the workspace file` |

  Add `fn label(&self) -> &'static str` to `NameProvider` for the provider field: `flag`, `cargo` or `folder`. Don't put an error's text in a log if it's also reported. The result or state is enough.

- [ ] **Step 1: Write the failing tests.**
  - `logging::filter_follows_the_flags_then_rust_log`: 0 gives `vscode_worktrees=warn`, 1 gives `vscode_worktrees=debug`, and 2 and 3 give `vscode_worktrees=trace`. With 0, `RUST_LOG=gix=info` gives `gix=info`, an empty one gives `vscode_worktrees=warn`, and `!!!` gives `vscode_worktrees=warn` and a `vscode_worktrees::log::filter` warning with its note. With 1, `RUST_LOG` is ignored without a warning, even if it's `!!!`. On Unix, the byte `\xff` gives `vscode_worktrees=warn` and the same code.
  - `logging::format_follows_json_unless_chosen`: all six combinations.
  - In `tests/cli.rs`:
    - `logs_only_appear_when_asked_for`: start with a repo that's already synced. A normal run has empty stderr. `-v` adds logs to stderr that include `chose workspace file` but not `kept entry`. `-vv` and `-v -v` include `kept entry`. stdout is the same each time. `-v watch` and `watch -v` with two workspace files both log `found workspace files` before the error. `-q -v` exits with 2, including when they're on either side of `watch`.
    - `verbose_logs_explain_a_run`: over several runs, create a file, add a worktree, remove another, add a user folder, and include a hand-added worktree entry. Together, the runs' `--json -vv` logs include every message in the table except `watch`'s and `checked window`.
    - `each_json_line_is_one_kind`: with `--json -vv` and the NUL entry, every stderr line has exactly one of `severity` and `level`, and both kinds appear.
    - `log_format_only_changes_logs`: with `-v`, test all six combinations of `--json` and `--log-format`. Check the logs' format, and that stdout's format only depends on `--json`. With `--json --log-format pretty`, an error report is still one line of JSON. With `--json --color --log-format pretty`, only log lines have `\x1b`. `--log-format x` exits with 2. With two workspace files, `--log-format json watch -v` and `watch -v --log-format json` both have JSON logs.
    - `rust_log_works_without_verbose`: `RUST_LOG=vscode_worktrees=debug` shows logs, and `!!!` gives a `vscode_worktrees::log::filter` warning, then the run succeeds.
  - In `choose` and `watch`, use `tracing::subscriber::with_default` with a `tracing-subscriber` writer that saves its output. Check that `checked window` includes a reason, and that `watch` logs both of its debug messages and its trace message. These are logged on the test's own thread, outside `unblock`.

- [ ] **Step 2: Run** `mise exec -- cargo nextest run`. Expected: it doesn't compile, because `logging` and its functions are missing.
- [ ] **Step 3: Implement.** `filter` checks `RUST_LOG` with `EnvFilter::try_new`. `init` uses `tracing_subscriber::fmt()` with `.with_writer(anstream::stderr)`. Pretty logs use `.with_ansi(true)`, because the writer removes colour when needed. JSON logs use `.json().with_ansi(false)`. Use events, not spans, and don't change any decision when adding logs.
- [ ] **Step 4: Run** `mise exec -- cargo nextest run`. Expected: PASS.
- [ ] **Step 5: Commit** these files as `feat: log why vscode-worktrees does things`.

---

### Task 7: Panic reports

**Files:**
- Create: `src/panics.rs`
- Modify: `src/main.rs`

**Interfaces:**
- Consumes: `output::{configure, render, Settings}`.
- Produces:
  - `pub fn install()`
  - `fn panic_error(message: &str, location: Option<&str>, backtrace: Option<&str>) -> AppError`
  - `fn wants_backtrace(value: Option<&OsStr>) -> bool`: true if it's set to anything but `0`

- [ ] **Step 1: Write the failing tests.**
  - `a_panic_has_the_agreed_report`: `panic_error("boom", Some("src/x.rs:1:2"), None)` has the code `vscode_worktrees::internal::panic`, severity `error`, message `vscode-worktrees crashed` and causes `["boom"]`. Its help has `note: ` lines with the location and `RUST_BACKTRACE=1`. With the backtrace `"a\nb"`, the help includes it instead of suggesting `RUST_BACKTRACE=1`, and `to_json()` is still one line.
  - `backtraces_follow_rust_backtrace`: `None` and `0` are false. `1`, `full` and an empty value are true.
  - `a_panic_gives_one_report`: an `#[ignore]` test, `crash_in_child`, reads `VSCODE_WORKTREES_TEST_PANIC` (`json` or `human`), and returns if it isn't set. Otherwise, it calls `configure` with `quiet: true` and that format, calls `install`, then panics with `boom` inside `smol::block_on(smol::unblock(..))`. The parent test runs `std::env::current_exe()` with `--exact panics::tests::crash_in_child --ignored --nocapture`, for both formats, with `RUST_BACKTRACE` removed and then set to `1`. Each time, it exits with 101, and stderr has `vscode_worktrees::internal::panic` exactly once and never has `Error: `. For `json`, all of stderr is one JSON object. (The test runner also exits with 101 when a test fails. The throwaway program confirmed 101 for a real crash.)

- [ ] **Step 2: Run** `mise exec -- cargo nextest run panics::`. Expected: it doesn't compile, because `panic_error` is missing.
- [ ] **Step 3: Implement.** The hook gets its text from `payload_as_str()`, or `unknown panic` if there isn't any. If `wants_backtrace(env::var_os("RUST_BACKTRACE").as_deref())`, it uses `Backtrace::force_capture()`. It writes the whole rendered report with one `write_all` to `anstream::stderr()`, and ignores any write error. It never uses a print macro. In `main`, call `panics::install()` straight after the first `configure`, before `parse`. Don't catch panics.
- [ ] **Step 4: Run** `mise exec -- cargo nextest run`, then `mise run lint`. Expected: PASS, with no unused-code warnings.
- [ ] **Step 5: Commit** these files as `feat: show panics as reports`.

---

### Task 8: Docs and a look at the real output

**Files:** Modify `CLAUDE.md`

- [ ] **Step 1: Update `CLAUDE.md`** as the spec's **Docs to update** section says. Update the module table and the description of `vscode-worktrees`, then add these rules:
  - stdout only has events, `--help` and `--version`. Reports, logs and panics go to stderr. A reported problem isn't also logged.
  - Event names, their fields and error codes are an interface for callers. Adding is fine, but changing or removing one is a breaking change.
  - Use `.context()` for plain errors, an enum for distinct or reusable ones, and `diagnostic!` for one-offs. Never use `miette!`. Return `AppError` unless the caller needs to match on the error.
  - Before adding context to an enum diagnostic, call `.diagnostic()`. Without it, the code compiles but hides the enum's details.
  - Never use `#[diagnostic_source]`, because JSON reports leave out that diagnostic's details.
- [ ] **Step 2: Run** `mise run fmt`, `mise run lint`, `mise run test` and `mise run build`. Expected: they all succeed, and all tests pass.
- [ ] **Step 3: Look at the output in a real terminal.** Use the built program in a temporary repo, with `APPDATA`, `HOME` and `XDG_CONFIG_HOME` set to an empty temporary folder. Check a normal run, `-v`, `--json`, a parse error, a warning (the NUL entry), an error with stdout redirected to a file (stderr keeps its colour), and Ctrl+C in watch mode. If there's no real terminal, ask the user to check these, and list them as not checked.
- [ ] **Step 4: Commit** `CLAUDE.md` as `docs: describe output, errors and logging`.
