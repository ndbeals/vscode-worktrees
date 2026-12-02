//! Running `vscode-worktrees` in the background, with time limits.

use std::io::{self, BufRead, BufReader, Read};
use std::mem;
#[cfg(windows)]
use std::os::windows::process::CommandExt;
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::thread;
use std::time::{Duration, Instant};

use serde_json::Value;
#[cfg(windows)]
use windows_sys::Win32::System::Threading::{CREATE_NEW_PROCESS_GROUP, CREATE_NO_WINDOW};

use crate::common::TestRepo;
use crate::ctrl_c;
use crate::program::{command, json_lines};

/// The longest that any wait can take.
pub const LIMIT: Duration = Duration::from_secs(60);

/// The log for the end of each sync, and the only one that tests wait for.
const SYNC_FINISHED: &str = "sync finished";

/// A program's stdout or stderr. It's read on its own thread, because reading a line can block
/// forever, and a full pipe can block the program.
struct Output {
    lines: Receiver<io::Result<String>>,
    /// Every line that has been read from `lines`.
    text: String,
}

impl Output {
    fn new(source: impl Read + Send + 'static) -> Output {
        let (send, lines) = mpsc::channel();
        let mut source = BufReader::new(source);
        thread::spawn(move || {
            loop {
                let mut line = String::new();
                // Sending only fails if nothing needs the output any more.
                match source.read_line(&mut line) {
                    Ok(0) => return,
                    Ok(_) => {
                        let _ = send.send(Ok(line));
                    }
                    Err(error) => {
                        let _ = send.send(Err(error));
                        return;
                    }
                }
            }
        });
        Output {
            lines,
            text: String::new(),
        }
    }

    /// The next unread line. Fails at the deadline, or if the output ends first.
    fn next(&mut self, deadline: Instant) -> Result<String, RecvTimeoutError> {
        let left = deadline.saturating_duration_since(Instant::now());
        let line = self.lines.recv_timeout(left)?.unwrap();
        self.text.push_str(&line);
        Ok(line)
    }

    /// Reads the rest, and returns why it stopped.
    fn read_rest(&mut self, deadline: Instant) -> RecvTimeoutError {
        loop {
            if let Err(error) = self.next(deadline) {
                return error;
            }
        }
    }
}

/// A running program. Dropping it kills it and waits for it to exit.
pub struct Running {
    child: Child,
    out: Output,
    err: Output,
}

impl Running {
    /// Calls `ctrl_c::prepare`, then reads stdout and stderr on their own threads.
    pub fn spawn(mut command: Command) -> Running {
        ctrl_c::prepare(&mut command);
        Running::spawn_prepared(command)
    }

    /// Like `spawn`, but the program ignores Ctrl+C.
    #[cfg(windows)]
    pub fn spawn_ignoring_ctrl_c(mut command: Command) -> Running {
        ctrl_c::prepare(&mut command);
        // A new process group starts with Ctrl+C ignored. This replaces the flags from `prepare`.
        command.creation_flags(CREATE_NO_WINDOW | CREATE_NEW_PROCESS_GROUP);
        Running::spawn_prepared(command)
    }

    fn spawn_prepared(mut command: Command) -> Running {
        let mut child = command
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        Running {
            out: Output::new(child.stdout.take().unwrap()),
            err: Output::new(child.stderr.take().unwrap()),
            child,
        }
    }

    pub fn next_out(&mut self) -> String {
        self.out_before(Instant::now() + LIMIT)
    }

    pub fn next_err(&mut self) -> String {
        self.err_before(Instant::now() + LIMIT)
    }

    fn out_before(&mut self, deadline: Instant) -> String {
        let line = self.out.next(deadline);
        line.unwrap_or_else(|error| self.fail(error))
    }

    fn err_before(&mut self, deadline: Instant) -> String {
        let line = self.err.next(deadline);
        line.unwrap_or_else(|error| self.fail(error))
    }

    #[cfg(windows)]
    pub fn is_running(&mut self) -> bool {
        self.child.try_wait().unwrap().is_none()
    }

    pub fn press_ctrl_c(&self) {
        ctrl_c::press_ctrl_c(&self.child);
    }

    /// Waits for it to exit. Returns its exit code and all of its stdout and stderr, including
    /// lines that were already read.
    pub fn finish(mut self) -> (Option<i32>, String, String) {
        let deadline = Instant::now() + LIMIT;
        for error in [self.out.read_rest(deadline), self.err.read_rest(deadline)] {
            if error == RecvTimeoutError::Timeout {
                self.fail(error);
            }
        }
        let status = loop {
            if let Some(status) = self.child.try_wait().unwrap() {
                break status;
            }
            if Instant::now() >= deadline {
                self.fail(RecvTimeoutError::Timeout);
            }
            thread::sleep(Duration::from_millis(10));
        };
        let out = mem::take(&mut self.out.text);
        let err = mem::take(&mut self.err.text);
        (status.code(), out, err)
    }

    /// Panics with everything read so far.
    fn fail(&mut self, error: RecvTimeoutError) -> ! {
        let problem = match error {
            RecvTimeoutError::Timeout => "reached the time limit",
            RecvTimeoutError::Disconnected => "the output ended too soon",
        };
        // If it's exiting, give its last lines time to arrive.
        let deadline = Instant::now() + Duration::from_secs(1);
        self.out.read_rest(deadline);
        self.err.read_rest(deadline);
        let (out, err) = (&self.out.text, &self.err.text);
        panic!("{problem}\nstdout:\n{out}\nstderr:\n{err}");
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        if thread::panicking() {
            // The test failed, so show what vscode-worktrees printed.
            let (out, err) = (&self.out.text, &self.err.text);
            eprintln!("vscode-worktrees' output:\nstdout:\n{out}\nstderr:\n{err}");
        }
        // Killing it can fail if it has already exited.
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// `vscode-worktrees watch --json -v --interval <interval> <args>`, run in the repo's root.
pub struct Watching(Running);

impl Watching {
    /// Also waits for the first sync to finish.
    pub fn start(repo: &TestRepo, args: &[&str], interval: u32) -> Watching {
        let interval = interval.to_string();
        let args = [&["watch", "--json", "-v", "--interval", &interval], args].concat();
        let mut watching = Watching(Running::spawn(command(repo, &repo.root, &args)));
        watching.wait_for_sync();
        watching
    }

    /// Waits for the next unread `sync finished` log.
    pub fn wait_for_sync(&mut self) {
        find(|deadline| self.0.err_before(deadline), is_sync_finished);
    }

    /// Returns the next unread event with this name, skipping others.
    pub fn wait_for(&mut self, event: &str) -> Value {
        self.wait_until(|line| line["event"] == event)
    }

    /// Returns the next unread event that `matches` accepts, skipping others. Use this instead of
    /// a loop around `wait_for`, which would start a new time limit each time.
    pub fn wait_until(&mut self, matches: impl FnMut(&Value) -> bool) -> Value {
        find(|deadline| self.0.out_before(deadline), matches)
    }

    /// Returns the next unread report with this code, skipping others.
    pub fn wait_for_report(&mut self, code: &str) -> Value {
        find(
            |deadline| self.0.err_before(deadline),
            |line| line["code"] == code,
        )
    }

    /// Waits for it to exit by itself.
    pub fn finish(self) -> Ended {
        let (code, out, err) = self.0.finish();
        // Anything that isn't a log counts as a report, so that tests notice it.
        let (logs, reports): (Vec<_>, Vec<_>) = json_lines(&err)
            .into_iter()
            .partition(|line| line.get("level").is_some());
        Ended {
            code,
            events: json_lines(&out),
            reports,
            syncs: logs.iter().filter(|log| is_sync_finished(log)).count(),
        }
    }

    /// Presses Ctrl+C. Checks for exit code 0, and that `stopped` is the last event.
    pub fn stop(self) -> Ended {
        self.0.press_ctrl_c();
        let ended = self.finish();
        let last = ended.events.last().map(|event| &event["event"]);
        assert!(
            ended.code == Some(0) && last.is_some_and(|name| name == "stopped"),
            "{ended:#?}"
        );
        ended
    }
}

/// Returns the first line that's `wanted`. All of its reads share one time limit, so lines that
/// keep coming can't make it wait forever.
fn find(mut next: impl FnMut(Instant) -> String, mut wanted: impl FnMut(&Value) -> bool) -> Value {
    let deadline = Instant::now() + LIMIT;
    loop {
        let line = json_lines(&next(deadline)).remove(0);
        if wanted(&line) {
            return line;
        }
    }
}

fn is_sync_finished(line: &Value) -> bool {
    line["fields"]["message"] == SYNC_FINISHED
}

/// Everything from the whole run, including what was already read.
#[derive(Debug)]
pub struct Ended {
    pub code: Option<i32>,
    pub events: Vec<Value>,
    pub reports: Vec<Value>,
    /// How many `sync finished` logs there were.
    pub syncs: usize,
}

impl Ended {
    pub fn assert_no_reports(&self) {
        assert!(self.reports.is_empty(), "{self:#?}");
    }

    /// Only allows the warnings `vscode_worktrees::repo::unreadable`, if there's also a `recovered`
    /// event, and `vscode_worktrees::sync::worktree_unknown`, only on Windows.
    pub fn assert_only_brief_failures(&self) {
        let recovered = self
            .events
            .iter()
            .any(|event| event["event"] == "recovered");
        for report in &self.reports {
            let allowed = match report["code"].as_str() {
                Some("vscode_worktrees::repo::unreadable") => recovered,
                Some("vscode_worktrees::sync::worktree_unknown") => cfg!(windows),
                _ => false,
            };
            assert!(allowed && report["severity"] == "warning", "{self:#?}");
        }
    }
}
