//! Whether VS Code is running, and its open windows.
//!
//! VS Code only saves its window list when a window loses focus or VS Code quits, so the list can
//! be out of date.

use std::ffi::{OsStr, OsString};
use std::num::ParseIntError;
use std::path::{Path, PathBuf};
use std::{fs, io};

use serde_json::Value;
use sysinfo::{Pid, ProcessRefreshKind, ProcessesToUpdate, System, UpdateKind};
use thiserror::Error;
use tracing::debug;
use url::Url;

use crate::system::paths::{Place, is_missing};

/// What an open window shows. Windows that show neither, and remote ones, are left out.
#[derive(Clone, Debug, PartialEq)]
pub enum Window {
    Folder(PathBuf),
    /// A saved or "Untitled" workspace file.
    Workspace(PathBuf),
}

/// Why it can't tell which windows are open.
#[derive(Debug, Error)]
#[error("couldn't read {}", .path.display())]
pub struct WindowsError {
    path: PathBuf,
    source: DataError,
}

/// What's wrong with one of VS Code's files.
#[derive(Debug, Error)]
enum DataError {
    #[error(transparent)]
    Disk(#[from] io::Error),
    #[error(transparent)]
    Json(#[from] serde_json::Error),
    #[error(transparent)]
    ProcessId(#[from] ParseIntError),
    #[error("{0}")]
    Unexpected(&'static str),
}

/// Where to find VS Code. Tests pass in their own values, so they never read the real data.
#[derive(Clone, Debug)]
pub struct VsCode {
    /// `None` if it can't be worked out, which counts as VS Code not running.
    pub user_data: Option<PathBuf>,
    /// Whether the process with this ID is VS Code.
    pub is_vscode: fn(u32) -> bool,
}

impl VsCode {
    /// Stable VS Code with its default user data folder.
    pub fn detect() -> VsCode {
        VsCode {
            user_data: user_data_dir(&|name| std::env::var_os(name)),
            is_vscode: process_is_vscode,
        }
    }

    /// The open windows; none if VS Code isn't running. Fails if it can't tell.
    pub fn windows(&self) -> Result<Vec<Window>, WindowsError> {
        let Some(user_data) = &self.user_data else {
            debug!(running = false, "checked VS Code");
            return Ok(Vec::new());
        };
        let lock = user_data.join("code.lock");
        let running = self
            .is_running(&lock)
            .map_err(|source| WindowsError { path: lock, source })?;
        debug!(running, "checked VS Code");
        if !running {
            return Ok(Vec::new());
        }
        let file = user_data.join("User/globalStorage/storage.json");
        read_windows(&file).map_err(|source| WindowsError { path: file, source })
    }

    /// Whether `file` is an unsaved "Untitled" workspace. Like VS Code, this goes by its location.
    pub fn is_untitled(&self, file: &Path) -> bool {
        let Some(user_data) = &self.user_data else {
            return false;
        };
        let untitled = Place::new(user_data, Path::new("Workspaces"));
        let mut folder = Place::new(user_data, file).parent();
        while let Some(place) = folder {
            if place.same(&untitled) {
                return true;
            }
            folder = place.parent();
        }
        false
    }

    /// `lock` holds the main process's ID. A crash can leave it behind, and the ID can be reused.
    fn is_running(&self, lock: &Path) -> Result<bool, DataError> {
        let text = match fs::read_to_string(lock) {
            Err(e) if is_missing(&e) => return Ok(false),
            text => text?,
        };
        let id = text.trim().parse::<u32>()?;
        Ok((self.is_vscode)(id))
    }
}

fn read_windows(file: &Path) -> Result<Vec<Window>, DataError> {
    let json = fs::read(file)?;
    saved_windows(&serde_json::from_slice(&json)?)
}

fn saved_windows(storage: &Value) -> Result<Vec<Window>, DataError> {
    let storage = storage
        .as_object()
        .ok_or(DataError::Unexpected("it isn't an object"))?;
    let state = match storage.get("windowsState") {
        None | Some(Value::Null) => return Ok(Vec::new()),
        Some(Value::Object(state)) => state,
        Some(_) => return Err(DataError::Unexpected("`windowsState` isn't an object")),
    };
    let opened = match state.get("openedWindows") {
        None | Some(Value::Null) => &[],
        Some(Value::Array(opened)) => opened.as_slice(),
        Some(_) => return Err(DataError::Unexpected("`openedWindows` isn't a list")),
    };
    // With only one window open, `openedWindows` is empty.
    let last_active = match state.get("lastActiveWindow") {
        None | Some(Value::Null) => None,
        Some(window @ Value::Object(_)) => Some(window),
        Some(_) => return Err(DataError::Unexpected("`lastActiveWindow` isn't an object")),
    };

    let mut windows = Vec::new();
    for window in opened.iter().chain(last_active) {
        if let Some(window) = saved_window(window)
            && !windows.contains(&window)
        {
            windows.push(window);
        }
    }
    Ok(windows)
}

fn saved_window(window: &Value) -> Option<Window> {
    if window.get("remoteAuthority").is_some_and(|v| !v.is_null()) {
        return None;
    }
    let path = |uri: &Value| {
        let uri = Url::parse(uri.as_str()?).ok()?;
        (uri.scheme() == "file").then(|| uri.to_file_path().ok())?
    };
    if let Some(workspace) = window.pointer("/workspaceIdentifier/configURIPath") {
        return path(workspace).map(Window::Workspace);
    }
    window.get("folder").and_then(path).map(Window::Folder)
}

fn user_data_dir(env: &dyn Fn(&str) -> Option<OsString>) -> Option<PathBuf> {
    let dir = |name| {
        env(name)
            .filter(|value| !value.is_empty())
            .map(PathBuf::from)
    };
    let parent = if cfg!(windows) {
        dir("APPDATA")?
    } else if cfg!(target_os = "macos") {
        dir("HOME")?.join("Library/Application Support")
    } else {
        dir("XDG_CONFIG_HOME").or_else(|| Some(dir("HOME")?.join(".config")))?
    };
    Some(parent.join("Code"))
}

fn process_is_vscode(id: u32) -> bool {
    let Ok(mut system) = System::new() else {
        // `code.lock` exists, so VS Code is most likely running.
        return true;
    };
    let id = Pid::from_u32(id);
    system.refresh_processes_specifics(
        ProcessesToUpdate::Some(&[id]),
        true,
        ProcessRefreshKind::nothing().with_exe(UpdateKind::Always),
    );
    let Some(process) = system.process(id) else {
        return false;
    };
    match process.exe().filter(|exe| !exe.as_os_str().is_empty()) {
        Some(exe) if cfg!(target_os = "macos") => {
            exe.to_string_lossy().contains("Visual Studio Code.app")
        }
        Some(exe) => exe.file_name().is_some_and(is_program_name),
        None if cfg!(target_os = "macos") => {
            process.name() == "Code" || process.name() == "Electron"
        }
        None => is_program_name(process.name()),
    }
}

/// Only for Windows and Linux. On macOS, the program's own name is too general.
fn is_program_name(name: &OsStr) -> bool {
    if cfg!(windows) {
        name.eq_ignore_ascii_case("Code.exe")
    } else {
        name == "code"
    }
}

/// VS Code, running with these windows open.
#[cfg(test)]
pub fn fake(user_data: &Path, windows: &[Window]) -> VsCode {
    use serde_json::json;

    let uri = |path: &Path| Url::from_file_path(path).unwrap().to_string();
    let mut saved: Vec<_> = windows
        .iter()
        .map(|window| match window {
            Window::Folder(path) => json!({ "folder": uri(path) }),
            Window::Workspace(path) => {
                json!({ "workspaceIdentifier": { "id": "1", "configURIPath": uri(path) } })
            }
        })
        .collect();
    let last = saved.last().cloned();
    if saved.len() == 1 {
        saved.clear();
    }
    let storage = json!({
        "windowsState": { "openedWindows": saved, "lastActiveWindow": last }
    });

    let dir = user_data.join("User/globalStorage");
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("storage.json"), storage.to_string()).unwrap();
    fs::write(user_data.join("code.lock"), "1234").unwrap();
    VsCode {
        user_data: Some(user_data.to_owned()),
        is_vscode: |_| true,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write_state(user_data: &Path, state: &str) {
        let dir = user_data.join("User/globalStorage");
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("storage.json"), state).unwrap();
    }

    #[test]
    fn reads_one_or_several_windows_without_duplicates() {
        let tmp = tempfile::tempdir().unwrap();
        let folder = Window::Folder(tmp.path().join("my repo"));
        let workspace = Window::Workspace(tmp.path().join("b/b.code-workspace"));
        for windows in [vec![folder.clone()], vec![workspace, folder]] {
            assert_eq!(fake(tmp.path(), &windows).windows().unwrap(), windows);
        }
    }

    #[test]
    fn ignores_remote_and_empty_windows() {
        let tmp = tempfile::tempdir().unwrap();
        let vscode = fake(tmp.path(), &[]);
        let local = Url::from_file_path(tmp.path()).unwrap();
        write_state(
            tmp.path(),
            &format!(
                r#"{{"windowsState": {{"openedWindows": [
            {{"folder": "{local}", "remoteAuthority": "wsl+x"}},
            {{"folder": "vscode-remote://ssh-remote%2Bx/y"}},
            {{"backupPath": "x"}}
        ]}}}}"#
            ),
        );
        assert_eq!(vscode.windows().unwrap(), []);
    }

    #[cfg(windows)]
    #[test]
    fn decodes_windows_paths() {
        let tmp = tempfile::tempdir().unwrap();
        let vscode = fake(tmp.path(), &[]);
        write_state(
            tmp.path(),
            r#"{"windowsState": {"lastActiveWindow": {"folder": "file:///c%3A/my%20repo"}}}"#,
        );
        assert_eq!(
            vscode.windows().unwrap(),
            [Window::Folder(r"c:\my repo".into())]
        );
    }

    #[test]
    fn a_saved_window_is_not_open_if_vscode_is_not_running() {
        let tmp = tempfile::tempdir().unwrap();
        let vscode = fake(tmp.path(), &[Window::Folder(tmp.path().to_owned())]);
        let reused_id = VsCode {
            is_vscode: |_| false,
            ..vscode.clone()
        };
        assert_eq!(reused_id.windows().unwrap(), []);
        fs::remove_file(tmp.path().join("code.lock")).unwrap();
        assert_eq!(vscode.windows().unwrap(), []);
        assert_eq!(
            VsCode {
                user_data: None,
                ..vscode
            }
            .windows()
            .unwrap(),
            []
        );
    }

    #[test]
    fn tells_no_windows_from_unreadable_data() {
        let tmp = tempfile::tempdir().unwrap();
        let vscode = fake(tmp.path(), &[]);
        write_state(tmp.path(), "{}");
        assert_eq!(vscode.windows().unwrap(), []);
        for bad in [
            "{",
            "[]",
            r#"{"windowsState": 1}"#,
            r#"{"windowsState": {"openedWindows": 1}}"#,
        ] {
            write_state(tmp.path(), bad);
            assert!(vscode.windows().is_err(), "{bad}");
        }
        fs::remove_file(tmp.path().join("User/globalStorage/storage.json")).unwrap();
        assert!(vscode.windows().is_err());
        fs::write(tmp.path().join("code.lock"), "not a number").unwrap();
        assert!(vscode.windows().is_err());
    }

    #[test]
    fn untitled_workspaces_are_recognized_by_location() {
        let tmp = tempfile::tempdir().unwrap();
        let vscode = fake(tmp.path(), &[]);
        assert!(vscode.is_untitled(&tmp.path().join("Workspaces/123/workspace.json")));
        assert!(!vscode.is_untitled(&tmp.path().join("a/workspace.json")));
    }

    #[test]
    fn another_program_is_not_vscode() {
        assert!(!process_is_vscode(std::process::id()));
    }

    #[test]
    fn finds_the_user_data_folder() {
        let env = |name: &str| -> Option<OsString> {
            match name {
                "APPDATA" => Some("/appdata".into()),
                "HOME" => Some("/home/me".into()),
                _ => None,
            }
        };
        let expected = if cfg!(windows) {
            "/appdata/Code"
        } else if cfg!(target_os = "macos") {
            "/home/me/Library/Application Support/Code"
        } else {
            "/home/me/.config/Code"
        };
        assert_eq!(user_data_dir(&env), Some(expected.into()));
        assert_eq!(user_data_dir(&|_| None), None);
    }

    #[cfg(all(unix, not(target_os = "macos")))]
    #[test]
    fn linux_uses_xdg_config_home_if_set() {
        let env =
            |name: &str| -> Option<OsString> { (name == "XDG_CONFIG_HOME").then(|| "/xdg".into()) };
        assert_eq!(user_data_dir(&env), Some("/xdg/Code".into()));
    }
}
