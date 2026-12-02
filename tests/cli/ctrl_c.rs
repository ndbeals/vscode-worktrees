//! Pressing Ctrl+C in a running program. On Windows, the program needs its own console, so that
//! nothing else gets the Ctrl+C.

#![allow(unsafe_code)]

use std::process::{Child, Command};
#[cfg(windows)]
use std::{env, io, os::windows::process::CommandExt, time::Duration};

#[cfg(windows)]
use windows_sys::Win32::System::Console::{
    AttachConsole, CTRL_C_EVENT, FreeConsole, GenerateConsoleCtrlEvent, SetConsoleCtrlHandler,
};
#[cfg(windows)]
use windows_sys::Win32::System::Threading::CREATE_NO_WINDOW;
#[cfg(windows)]
use windows_sys::core::BOOL;

use crate::common::TestRepo;
use crate::program::{command, without_times};
use crate::watching::Running;

/// Call this before starting a program that `press_ctrl_c` will be used on.
#[cfg(unix)]
pub fn prepare(_command: &mut Command) {}

/// Call this before starting a program that `press_ctrl_c` will be used on. It gets its own
/// hidden console.
#[cfg(windows)]
pub fn prepare(command: &mut Command) {
    // New processes inherit whether Ctrl+C is ignored, so stop ignoring it here.
    // SAFETY: there's no handler, so this only changes whether this process ignores Ctrl+C.
    let result = unsafe { SetConsoleCtrlHandler(None, 0) };
    check("SetConsoleCtrlHandler", result);
    command.creation_flags(CREATE_NO_WINDOW);
}

/// Only use this on a program that was started after `prepare`.
#[cfg(unix)]
pub fn press_ctrl_c(child: &Child) {
    let status = Command::new("kill")
        .args(["-INT", &child.id().to_string()])
        .status()
        .unwrap();
    assert!(status.success(), "{status}");
}

/// Only use this on a program that was started after `prepare`. A process can only send Ctrl+C to
/// its own console, so another process does it, and this one never leaves its console.
#[cfg(windows)]
pub fn press_ctrl_c(child: &Child) {
    let mut helper = Command::new(env::current_exe().unwrap());
    helper
        .args(["--exact", "ctrl_c::send_ctrl_c_in_child"])
        .args(["--ignored", "--nocapture"])
        .env("VSCODE_WORKTREES_TEST_CTRL_C", child.id().to_string());
    // This sets `CREATE_NO_WINDOW`, and kills the helper if it takes too long.
    let (code, out, err) = Running::spawn(helper).finish();
    // The test runner also succeeds if the name doesn't match any test.
    assert!(
        code == Some(0) && out.contains("sent Ctrl+C"),
        "{code:?}\n{out}\n{err}"
    );
}

/// Sends Ctrl+C, but only when `press_ctrl_c` runs it.
#[cfg(windows)]
#[test]
#[ignore = "only for press_ctrl_c"]
fn send_ctrl_c_in_child() {
    let Ok(pid) = env::var("VSCODE_WORKTREES_TEST_CTRL_C") else {
        return;
    };
    let pid = pid.parse().unwrap();
    // If any of these fails, the rest must not run, or the wrong console could get the Ctrl+C.
    // SAFETY: nothing here uses this process's console, because its output goes to pipes.
    let result = unsafe { FreeConsole() };
    check("FreeConsole", result);
    // SAFETY: this only takes a process ID, and fails if it can't use that process's console.
    let result = unsafe { AttachConsole(pid) };
    check("AttachConsole", result);
    // SAFETY: there's no handler, so this only makes this process ignore Ctrl+C.
    let result = unsafe { SetConsoleCtrlHandler(None, 1) };
    check("SetConsoleCtrlHandler", result);
    // SAFETY: this only takes numbers. 0 is every process in this console, which is now the one
    // that `prepare` gave the program.
    let result = unsafe { GenerateConsoleCtrlEvent(CTRL_C_EVENT, 0) };
    check("GenerateConsoleCtrlEvent", result);
    println!("sent Ctrl+C");
}

/// Call this straight after the Windows function called `name`, with its result.
#[cfg(windows)]
fn check(name: &str, result: BOOL) {
    assert!(result != 0, "{name}: {}", io::Error::last_os_error());
}

#[test]
fn ctrl_c_stops_watch_mode_successfully() {
    let repo = TestRepo::new();
    repo.add_worktree("wt", "wt");
    let mut program = Running::spawn(command(&repo, &repo.root, &["watch"]));
    while !without_times(&program.next_out()).starts_with("added ") {}
    program.press_ctrl_c();
    let (code, out, err) = program.finish();
    assert_eq!((code, err.as_str()), (Some(0), ""));
    assert!(
        without_times(&out).ends_with("stopped watch ended, exiting\n"),
        "{out}"
    );
}

/// Shows that `press_ctrl_c` sends a real Ctrl+C. Ctrl+Break would still stop this.
#[cfg(windows)]
#[test]
fn an_ignored_ctrl_c_does_not_stop_the_program() {
    let repo = TestRepo::new();
    repo.add_worktree("wt", "wt");
    let mut program = Running::spawn_ignoring_ctrl_c(command(&repo, &repo.root, &["watch"]));
    while !without_times(&program.next_out()).starts_with("added ") {}
    program.press_ctrl_c();
    std::thread::sleep(Duration::from_secs(2));
    assert!(program.is_running());
}
