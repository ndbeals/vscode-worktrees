# Output, errors and logging

Status: approved on 2026-11-30, with the changes the user asked for when approving it: reports for
panics, the quiet and colour flags, and using `serde_json` anywhere. The details of those that are
marked **(call)** were filled in afterwards.

Points marked **(call)** were filled in while writing this up. Everything else was asked for, or
proposed and agreed, in the conversation.

This replaces the **Messages** section of
[the workspace discovery design](2026-11-30-workspace-discovery-and-watch-design.md). Apart from the
new closing lines and flags, what `vscode-worktrees` does to files, and when it syncs or exits, stays the same.

## Intent

Make `vscode-worktrees`' output clearer for people, and make `vscode-worktrees` usable by other programs:

- People get coloured output, errors that say what went wrong, why, and what to do, and a verbose
  flag.
- Programs that call `vscode-worktrees` get the same messages as JSON, through `--json`.

## Goals

- Coloured stdout messages, and a clear last line when `vscode-worktrees` succeeds.
- Errors and warnings as miette reports, with a code, causes, and help where there's a known fix.
  Parse errors point to the mistake in the file.
- Chained `.context()`, `.code()`, `.suggestion()` and `.note()` calls that don't lose details.
- `--json`, `-v`/`--verbose`, `-q`/`--quiet`, `--color`/`--no-color` and `--log-format`, which work
  before or after `watch`.
- Panics shown as reports, so they match all other output, including with `--json`.
- Logs, through `tracing`, that explain why `vscode-worktrees` did something.

## Non-goals

- A KDL usage spec. The command line stays in the `usage-rs` derive.
- `eyre` and `color-eyre`. They were the first idea, and miette replaced them.
- **(call)** Log files, spans and timings.
- **(call)** `--help` and `--version` as JSON. They stay as plain text on stdout.
- **(call)** Links to online help for each code.

## Anti-goals

- Logs, errors or warnings on stdout.
- Losing an error's code, help, source highlights or causes when another message is added to it.
- The same problem shown as both a report and a log.
- Colour codes in JSON.

## Constraints

- Rust stays pinned at 1.100.0. Versions checked on 2026-11-30: `miette` 7.6.0 (`fancy`),
  `thiserror` 2.0.21, `tracing` 0.1.44, and `tracing-subscriber` 0.3.23 (`env-filter` and `json`).
  All of them support it.
- miette's `JSONReportHandler` must create every JSON report: errors, warnings and panics.
  `serde_json`, which is already a dependency, can be used anywhere, including on the handler's
  output. It writes the stdout events.
- Everything in `CLAUDE.md` still applies, including Windows, Linux and macOS support, and failed
  reads never removing entries. **Changed by the user:** this also listed running blocking work
  through `smol::unblock`, but that rule was removed.

These were checked in the crates' source:

- miette's derive only accepts a fixed `code`, so a code stored in a field needs a handwritten
  `Diagnostic` impl.
- `JSONReportHandler` writes causes as plain strings. A cause's own code, help and labels aren't
  included.
- A miette diagnostic has one `help` and no notes.
- `GraphicalReportHandler::new()` drops its colours if *either* stdout or stderr is redirected.
  `MietteHandlerOpts` only looks at stderr.
- `tracing-subscriber` follows `NO_COLOR`, but doesn't check for a terminal.
- miette's `set_panic_hook` always prints `Error: ` before the report, so its output can't be JSON.
- `smol::unblock` passes a panic on to the code that awaits it (`propagate_panic(true)`).
- `Cli::parse()` prints bad arguments and exits by itself. `parse_from` returns an error instead, and
  also returns `--help` and `--version` as errors. `embedded_outcome` returns what to print and the
  exit status, for both. `vscode-worktrees` uses `parse()`, so there's no need to check the raw arguments.

## Approaches

### The error library

- **`eyre` and `color-eyre`.** They have separate suggestions, notes and warnings, but no JSON
  reports or source highlights, and they add source locations to every error by default. This was
  the first request.
- **`miette` and `thiserror`. Picked by the user.** They have codes, help, source highlights and
  JSON reports. Notes have to share `help`.

### The error type

- **A. `AppError` with only a message, code, help and source.** It's the smallest, but enum and
  one-off errors lose their details when converted to it, and it can't highlight parse errors.
- **B. The same API, but `AppError` can also hold any miette diagnostic. Picked by the user, and the
  recommendation.** All three ways of making errors keep their details. It needs more handwritten
  code in `src/error.rs`.
- **C. One derived enum for every failure.** Each case is explicit, but codes can't be dynamic, and
  it doesn't fit the chained calls.

For B, `AppError` could have implemented `Error` and `Diagnostic`, as first planned. The automatic
conversions then don't compile, and `.context()` can't treat an `AppError` differently. So it
implements neither, like `anyhow::Error` and miette's `Report`. This was type-checked on the pinned
Rust version, using stand-ins for miette's types.

### JSON on stdout

- **One object per line, for each message. The recommendation, accepted by the user.** `vscode-worktrees` and
  `vscode-worktrees watch` work the same way, and JSON goes where the matching human message would.
- **One object for each run.** It's simpler to read for a single run, but `vscode-worktrees watch` never finishes,
  so it would need a different format.

### Notes

- **Add them to `help`. The recommendation, accepted by the user.** They appear in both report
  formats, next to the fix.
- **Related diagnostics.** They're separate in JSON, but each one is shown as another full error.

## Behaviour

### Where output goes

| | stdout | stderr |
|---|---|---|
| Default | Coloured messages | miette reports and readable logs |
| `--json` | Events, one JSON object per line | JSON reports and JSON logs, one object per line. Bad arguments are always text. |

- Every event has `event`, every report has `severity`, and every log has `level`, so callers can
  tell them apart. A log doesn't have a top-level `severity`.
- Exit codes don't change: 0 for success, 1 for failure, 2 for bad arguments and 101 for a panic. Running in a
  subfolder of the repo is still a *warning* with exit code 1.
- **(call)** Each message is printed as it happens, in the same order as today. A sync's warnings
  still come before its changes.
- **(call)** For programs that call `vscode-worktrees`, the event names, their fields and the codes are the
  interface. New ones can be added, but changing or removing one is a breaking change. `message`,
  `help` and log contents can change at any time.

### Normal output

```
2026-12-01T21:44:00.591718Z using   repo.code-workspace (open in VS Code)
2026-12-01T21:44:00.612012Z added   .claude/worktrees/feature-a [feature-a] (wasn't listed)
2026-12-01T21:44:00.612366Z success 1 added, exiting
```

- [The event messages design](2026-12-01-event-messages-design.md) has the wording of every
  message.
- A successful single run always ends with a `success` line, such as `success 1 added, exiting`. A
  failed one never prints it. If nothing changed, it's `success no changes, exiting`, and
  `checked <name> (no changes, 3 worktrees listed)` still comes first.
- In watch mode, Ctrl+C ends with `stopped watch ended, exiting` and exit code 0. **(call)** If
  watch mode stops because of an error, only the error is printed.
- `created`, `added`, `success` and `resumed` are green, `using`, `open`, `marked`, `checked` and
  `stopped` are cyan, and `removed` is yellow. Red is only for errors. Apart from the
  dimmed timestamp, only the type is coloured.
- Each line is `<timestamp> <type><padding> <message>`. The timestamp has the same format as in
  logs. The type is a word of up to 7 letters, padded so messages line up, and the message doesn't
  repeat it. Types are only for text: the one for `done` is `success`, for example.

**(call)** `anstream`'s rules decide colour for everything except what `usage-rs` prints itself,
separately for stdout and stderr.
By default, there's no colour if that stream is redirected, or if `NO_COLOR` is set. `--color` and
`--no-color` override this for both streams, by setting `anstream`'s global choice. Pass its choice for stderr
to `MietteHandlerOpts::color`, and write logs through `anstream::stderr`. Otherwise miette and
`tracing-subscriber` use their own, different rules. Redirecting only stdout must not change the
colours on stderr.

### JSON events

Every event has `timestamp`, `event` and `message`. `timestamp` has the same name and format as in
JSON logs. `message` is the same as in the normal output, without the timestamp, type or colours.
Both modes get it from the same event.

| `event` | When | Other fields |
|---|---|---|
| `using` | It uses an existing file | `file`; `reason`: `"open"`, `"only"` or `"named"` (chosen with `-w`) |
| `created` | It creates a file | `file` |
| `open` | The user needs to open the file | `file`; `folder_open`: whether the root is open without it |
| `added`, `marked`, `removed` | Each change | `path` |
| `up_to_date` | A single run changed nothing | `file` |
| `recovered` | Syncing works again in watch mode | |
| `done` | A single run succeeded | `changed`: whether the sync changed the file |
| `stopped` | Ctrl+C stopped watch mode | |

```json
{"timestamp":"2026-12-01T21:44:00.591718Z","event":"using","message":"repo.code-workspace (open in VS Code)","file":"repo.code-workspace","reason":"open"}
{"timestamp":"2026-12-01T21:44:00.612012Z","event":"added","message":".claude/worktrees/feature-a [feature-a] (wasn't listed)","path":".claude/worktrees/feature-a"}
{"timestamp":"2026-12-01T21:44:00.612366Z","event":"done","message":"1 added, exiting","changed":true}
```

- Without `-q`, `done` is always the last stdout line of a successful single run, and `stopped` is
  the last one when Ctrl+C stops watch mode.
- **(call)** Event names, other than the ones in the example and `stopped`, and most fields were
  filled in here.
- **(call)** `file` is the full path that `vscode-worktrees` uses, with the system's own slashes. It's never a
  canonical path. `path` is exactly what the workspace file's entry says.
- **(call)** `changed` only covers the sync. If `vscode-worktrees` creates a file that then needs no changes,
  there's a `created` event and `changed` is `false`.
- **(call)** Replace invalid UTF-8 in `file` with replacement characters. `serde` refuses to write
  those paths, and an output problem shouldn't fail a sync.

### Reports

Errors and warnings are both miette reports on stderr. Warnings have severity `warning`. For example:

```
vscode_worktrees::choose::several_open

  × can't tell which workspace file to use
  help: choose one in this folder with -w <name>, or keep only one of these open in VS Code:
        a.code-workspace
        ..\all.code-workspace
        note: if that's already true, click into VS Code, then run vscode-worktrees from a terminal outside it
```

```json
{"message": "can't tell which workspace file to use","code": "vscode_worktrees::choose::several_open","severity": "error","causes": [],"help": "choose one in this folder with -w <name>, or keep only one of…","labels": [],"related": []}
```

- The wording and layout are examples. Each report must include the information today's message
  has.
- **(call)** Turn off line wrapping in miette (`wrap_lines(false)`). By default, it can split a path
  across lines, which makes the path hard to copy.
- A cause is never also written into the message. Each one is listed under the message, including
  each level that the underlying error gives.
- **(call)** Workspace file and `Cargo.toml` parse errors use `NamedSource` with the file's full path,
  and a label at the mistake. Use the parser's short message, not its own text snippet. If the
  parser gives no position, leave out the label.
- **(call)** `parse` in `src/folders.rs` removes a byte order mark before parsing, so positions start
  after it. Use that same text as the report's source. JSON label offsets also start after it.
- `vscode-worktrees` never puts colour codes in report text. **(call)** Other text can still contain control
  characters that `JSONReportHandler` doesn't escape, on any system. For example, a workspace entry
  of `"bad\u0000path"` puts a real NUL in a warning. So after the handler has made the JSON, and
  before adding the line's final newline, replace each remaining character below U+0020 with its
  `\u00XX` form. The handler never writes these characters between fields, so this only changes
  text inside strings. `serde_json` rejects these raw characters too, so this has to happen before
  it reads the handler's output.

**Codes (call).** They're all `vscode_worktrees::<area>::<problem>`. Bad arguments don't have one. These are the ones callers are most likely to
need. The builder adds one for every other error and warning, in the same style:

| Code | When | Help |
|---|---|---|
| `vscode_worktrees::repo::not_found` | Not in a git repo | Run it from the top of a git checkout |
| `vscode_worktrees::repo::bare` | A bare repo | Run it from one of the repo's worktrees |
| `vscode_worktrees::repo::not_top` | In a subfolder (a warning) | Run it from the repo root, with its path |
| `vscode_worktrees::repo::unreadable` | Git data can't be read | |
| `vscode_worktrees::choose::several_open` | Several matching files are open | Choose one with `-w <name>`, or keep only one open |
| `vscode_worktrees::choose::several_found` | Several files in the root, none open | Choose one with `-w <name>`, open one, or keep only one; lists them |
| `vscode_worktrees::choose::windows_unknown` | VS Code's windows can't be checked (a warning) | Note: it continues as if none were open |
| `vscode_worktrees::name::invalid` | The `-w` name isn't valid | Choose a different `-w` name |
| `vscode_worktrees::name::none` | No name was found | Choose one with `-w <name>` |
| `vscode_worktrees::name::cargo` | `Cargo.toml` can't be used (a warning) | Note: it tries the next way to find a name |
| `vscode_worktrees::workspace::deleted` | The workspace file was deleted | Run `vscode-worktrees` again to choose or create one |
| `vscode_worktrees::workspace::invalid` | It can't be parsed | Fix the mistake that's highlighted |
| `vscode_worktrees::workspace::no_folders` | It has no `folders` list | Add `"folders": []` |
| `vscode_worktrees::sync::root_deleted` | The root was deleted | |
| `vscode_worktrees::log::filter` | `RUST_LOG` isn't valid (a warning) | Note: it uses the default |
| `vscode_worktrees::internal::panic` | `vscode-worktrees` panicked | See [Panics](#panics) |

Only use `vscode_worktrees::repo::not_found` when `gix` says there's no repo. Any other discovery failure is
`vscode_worktrees::repo::unreadable`. Don't add help unless the fix is known. In particular, don't guess why a
read failed. `vscode_worktrees::workspace::invalid` also applies when an open file is ignored because it can't be
parsed, but as a warning. When watch mode will retry a failed sync, the warning keeps the original
error's code, help and labels, and adds "sync failed, will try again" on top.

### Panics

A panic is shown as an error report on stderr, in the same format as any other error. It's graphical
by default and one JSON line with `--json`, and follows the same colour rules. **(call)** Details:

- The code is `vscode_worktrees::internal::panic`, and the message is `vscode-worktrees crashed`. The panic's own message is
  the cause, and a note says where it happened (file, line and column).
- If `RUST_BACKTRACE` is set to anything but `0`, the backtrace is in a note in the same report, so
  JSON stays on one line. Otherwise, a note says to set `RUST_BACKTRACE=1` to see one. The release
  profile's `strip = true` removes most function names and line numbers from it.
- `vscode-worktrees` sets its own panic hook, because miette's can't write JSON. Set it before parsing the
  arguments. It uses the default settings until they're parsed, then the parsed flags.
- The hook ignores a failed write to stderr, because a second panic there would stop it reporting
  the first.
- Each panic gives exactly one report, including one inside `smol::unblock`. `vscode-worktrees` doesn't catch
  panics. It still exits with code 101, without `done` or `stopped`.

### Flags

All of these are global, like `-w`.

| Flag | Does |
|---|---|
| `--json` | Writes events, reports and logs as JSON, but not bad arguments |
| `-v`, `--verbose` | Debug logs; `-vv`, or using it twice, adds trace logs. **(call)** More than two is the same as two. |
| `-q`, `--quiet` | **(call)** Hides everything `vscode-worktrees` normally writes to stdout, including JSON events. Errors, warnings and panics still go to stderr, and logs don't change. |
| `--color`, `--no-color` | Turns colour on or off for both streams. **(call)** They override `NO_COLOR` and similar variables. JSON never has colour, even with `--color`. |
| `--log-format <pretty\|json>` | The format for logs only. The default is `json` with `--json`, and `pretty` without it. |

**(call)** `-q` with `-v`, and `--color` with `--no-color`, are bad arguments, because they ask for
opposite things. `-q` doesn't change exit codes or what `vscode-worktrees` does to files, and doesn't hide
`--help` or `--version`. `--color` and `--no-color` don't affect `usage-rs`'s own help and errors.
It chooses when to use its own colours, and follows `NO_COLOR`.

`-V` still shows the version. Apart from setting the panic hook, parsing the arguments and then
setting up logging come before anything else.

**(call) Bad arguments:**

- `usage-rs` shows its own error on stderr, even with `--json`. It already points to the mistake.
  **Changed by the user:** this was a JSON report with `--json`, with the code `vscode_worktrees::cli::usage`.
  That needed a check of the raw arguments, because a failed parse doesn't return any flags. Programs
  can use the exit code instead.
- The exit code is 2, as today. `--help` and `--version` still work and exit with 0.

### Logs

- They always go to stderr, and explain why `vscode-worktrees` did something.
- By default, only warnings and above are shown, from `vscode-worktrees` itself. **(call)** Problems the user
  should know about are reports, not logs, so a normal run usually has no logs.
- `-v` and `-vv` only show `vscode-worktrees`' own logs (`vscode_worktrees=debug` and `vscode_worktrees=trace`).
- `RUST_LOG` only applies without `-v`, and can also show other crates' logs. **(call)** If it's
  empty, it's ignored. If it isn't valid, `vscode-worktrees` prints a warning report and uses the default.
- JSON logs never have colour. Pretty logs follow the colour rule above.
- **(call)** Use events, not spans. When this was decided, work moved between threads through
  `smol::unblock`, and spans don't follow it by themselves. Put paths and other values in fields,
  not in the message.
- **(call)** Pure code can log too, but log calls must never affect what it returns.

What to log **(call)**:

| Level | What |
|---|---|
| debug | The root, the version and the mode |
| debug | Whether VS Code is running, each saved window, and whether and why it matched |
| debug | The files found in the root, and why one was chosen |
| debug | Which provider gave the name, and whether an ignore rule was needed |
| debug | Each worktree git lists and its state; why each entry was added, marked or removed |
| debug | Whether the file was written; in watch mode, when each sync starts and how it ended |
| trace | Why each other entry was kept, name providers that gave nothing, and watch mode's one-second recheck |

In watch mode, `-v` logs every check, including ones that change nothing. Repeated failures and
warnings are still only reported once.

### Watch mode

It still hides repeated failures and warnings, under today's rules:

- It only reports a failed sync if it's different from the last failure since syncing last worked.
- It only reports a warning if the last successful sync didn't have it.

Errors can't be compared directly, so it compares their `JSONReportHandler` output. This is the same
with and without `--json`. A different cause or position counts as a new error. **(call)** Compare
failures before adding "sync failed, will try again".

## Errors in the code

### `AppError`

`src/error.rs` has `AppError` and `pub type Result<T> = std::result::Result<T, AppError>`.

- An `AppError` has a message, an optional code, help, and an optional source. It can also be built
  from any miette diagnostic, which it keeps. **(call)** It can have a severity too, so that any
  `AppError` can be reported as a warning.
- It has `new`, `code`, `suggestion`, `note` and `with_source`. **(call)** It implements `Debug`, so
  that tests can use `unwrap`, but not `Display`, `Error` or `Diagnostic`.
- `impl<D: Diagnostic + Send + Sync + 'static> From<D> for AppError` lets `?` convert any
  diagnostic.
- A private type in `src/error.rs` wraps an `AppError` and implements `Error` and `Diagnostic` by
  hand. An `AppError` becomes a `miette::Report`, through this type, only when it's printed.
  **(call)** So `main` does this for the error that ends the program, and `src/output.rs` does it
  for warnings. Comparing in watch mode uses the private type without creating a `Report`.

Adding to an `AppError` never hides what it already has:

| Call | Effect |
|---|---|
| `.context(msg)`, `.with_context(\|\| msg)` | `msg` becomes the message. The old message becomes the first cause, before its own causes. Everything else stays at the top level. |
| `.code(code)` | Replaces the code |
| `.suggestion(tip)` | Adds a line to the help, after any that's there, including a kept diagnostic's own |
| `.note(text)` | The same, but the line starts with `note: ` |

The code, help, severity, labels, source code, URL and related diagnostics come from the kept
diagnostic, unless `AppError` has its own value or has added to them.

**(call)** Don't use `#[diagnostic_source]` in `vscode-worktrees`' own enums. A diagnostic used as a cause loses
its details in JSON, which is what this design avoids. Put the details on the main error instead.

### The extension traits

| Trait | For | Adds |
|---|---|---|
| `ContextExt` | `Result<T, E>`, where `E: Error + Send + Sync + 'static` | `context`, `with_context`; keeps `E` as the source |
| `ContextExt` | `Result<T, AppError>` | The same methods, with the effect in the table above |
| `AppResultExt` | `Result<T, AppError>` | `code`, `suggestion`, `note` |
| `DiagnosticExt` | `Result<T, D>`, where `D: Diagnostic + Send + Sync + 'static` | `diagnostic()`, which converts to `Result<T, AppError>` and keeps everything |

```rust
fs::read_to_string(&file)
    .with_context(|| format!("couldn't read {}", file.display()))
    .code("vscode_worktrees::workspace::unreadable")?;
```

### Which to use

- **I/O and other plain errors:** `.context(…)`, then `.code(…)`, `.suggestion(…)` or `.note(…)`.
- **Distinct or reusable errors:** an enum with `thiserror::Error` and `miette::Diagnostic`. Use `?`
  to convert it, or `.diagnostic()` before `.context(…)`.
- **One-off errors:** `miette::diagnostic!(code = "…", help = "…", "…")` or `MietteDiagnostic`, which
  `?` and `.into()` can convert. Don't use `miette!`. It returns a `Report`, and neither `?` nor
  `.context()` compiles for those.

**Known limit:** calling `.context()` directly on an enum error compiles, but hides the enum's
details, because the enum is also an `Error`. Stable Rust can't give diagnostics separate handling
there. So functions return `AppError`, unless their caller needs to match on the error. In that
case, call `.diagnostic()` first. Add this rule to `CLAUDE.md`.

### Changes to the current code

- **Strings:** `AppError` replaces the `String` errors, and the text passed to `warn` callbacks.
  `Stop` goes away, because severity now says whether the final report is an error or a warning.
- **`Line`:** it becomes either a typed event or a warning. The code that chooses and syncs still
  sends these to a callback, so tests can check them without capturing output.
- **(call) `SyncError`:** watch mode matches on it, so it stays an enum. It can't derive
  `Diagnostic` while it holds an `AppError`, because `AppError` isn't one. So put the
  deleted-file and deleted-root cases in their own enum, which derives `Diagnostic`. `SyncError`
  then holds either that enum or an `AppError`. It doesn't implement `Error`, and converts to
  `AppError` through its own `From` impl, which keeps everything.
- **(call) `Place`, `State::Unknown` and other stored failures:** these are cloned and compared, and
  errors can't be. They can keep text or use something like `Arc`, but when one is reported, the
  original error must still be listed as a cause.
- **(call) `gix`:** if one of its errors doesn't implement `Error`, convert it in `src/repo.rs` in a
  way that keeps its causes.

## Testing

Use test-driven development, and keep the existing tests whose rules still apply. Update the ones
that check `error:` or `warning:` labels, or exact text. Prefer checking codes and events to
checking miette's layout. As before, never use real VS Code data or real workspace files. The
program's tests must also clear `RUST_LOG`, `RUST_BACKTRACE`, `RUST_LIB_BACKTRACE`, and any
variables that change colours.

Cover at least:

- **`AppError`:** every row of the "Adding to an `AppError`" table, for an error made with `new`, one
  with a source, an enum, and a `diagnostic!` error. Check that the code, help, labels, severity and
  every cause are kept after `.context()`, in both graphical and JSON reports.
- **`SyncError`:** every case keeps its details when it's converted.
- **Events:** the normal and JSON forms of each event, column padding, Windows paths, and, on Unix,
  a path that isn't valid UTF-8.
- **Closing lines:** `done` is last, with and without changes, and missing after a failure.
  `stopped` is last after Ctrl+C (tested on Unix, like today's Ctrl+C test).
- **Streams:** with `--json`, every line on both streams is one JSON object of the right kind.
  This includes runs with warnings, errors and `-vv`, and a warning about an entry whose path has
  a NUL (`"bad\u0000path"`). Without `--json`, stdout has no reports or logs.
- **Parse errors:** a broken workspace file, with and without a byte order mark, and with non-ASCII
  text before the mistake. Also a broken `Cargo.toml`. Check each label's position.
- **Flags:** each one before and after `watch`, `-v` and `-vv`, every `--json` and `--log-format`
  combination, and `RUST_LOG` with and without `-v`, empty, and not valid.
- **Bad arguments:** text and exit code 2, with and without `--json`. Also `--help` and `--version`
  with `--json`.
- **Quiet:** with `-q`, stdout is empty in both formats and both modes, files still change, and
  warnings and errors still appear. `-q` with `-v` exits with code 2.
- **Panics:** exactly one report in each format, including from `smol::unblock` and with `-q`, with
  exit code 101. With `--json`, it's one valid line, with and without a backtrace. Use a separate
  test process, and don't add a hidden way to crash the real program.
- **Colour:** none when piped, and none in JSON. `--color` adds it when piped, even with `NO_COLOR`
  set, but never in JSON. `--no-color` removes it. Using both exits with code 2. Test the colour choice directly, to show that
  stderr's colours don't depend on stdout, since the tests have no terminal.
- **Watch mode:** the existing repeat rules, plus a failure with the same message but a different
  cause, which is reported again.

Also look at the real output once in a terminal, using a temporary repo: a normal run, `-v`, a
parse error, a warning, and Ctrl+C in watch mode.

## Docs to update

In `CLAUDE.md`:

- **What this is / How it works:** the new flags, and the new modules and what each one does.
- **Output rules:** what goes to each stream, that reports aren't also logged, and that event names,
  fields and codes are an interface.
- **Error rules:** which kind of error to use, `diagnostic!` instead of `miette!`, and calling
  `.diagnostic()` before `.context()` on an enum.

`CLAUDE.md`, `mise.toml` and `Cargo.toml` had other uncommitted changes when this was written: a
`release` task and release build settings. They aren't part of this work. Keep them, and don't
commit them with it unless the user asks.

## Left to the builder

- How the code is split into modules, apart from `src/error.rs`, and the names of types other than
  the ones given here.
- How `AppError` stores its data, as long as it behaves as described.
- Which dependency features to use beyond the ones listed. Keep them small.
- Whether miette's handler is set with its global hook or called directly, and which `usage-rs`
  call parses the arguments.
- The remaining codes, and exact wording, other than the closing lines.
- The layout of readable logs, including timestamps, and the names of log fields.
- How `-v` is counted if it's given both before and after `watch`. This depends on `usage-rs`, and
  wasn't checked.
