//! Comparing paths, and writing them for the workspace file.

use std::path::{Component, Path, PathBuf};
use std::sync::Arc;
use std::{fs, io};

/// Whether `error` means that something doesn't exist. Any other error is a failed read, which
/// says nothing about whether it exists.
pub fn is_missing(error: &io::Error) -> bool {
    matches!(
        error.kind(),
        io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
    )
}

/// A path that can be compared with other paths, however they're written. It remembers what was
/// on disk when it was made.
#[derive(Debug)]
pub struct Place {
    full: PathBuf,
    /// `full`, but lowercase on Windows.
    key: PathBuf,
    disk: Disk,
}

#[derive(Debug)]
enum Disk {
    /// Holds the canonical path, which is only for comparing. Never write it anywhere.
    Exists(PathBuf),
    /// Holds the canonical path of the nearest folder above it that exists, followed by the rest
    /// of the path, so another spelling of that folder still matches. Only for comparing.
    Missing(Option<PathBuf>),
    /// Shared, because the same place can be reported more than once.
    Failed(Arc<io::Error>),
}

impl Place {
    /// `path` can be relative to `base`.
    pub fn new(base: &Path, path: &Path) -> Place {
        Place::at(&base.join(path))
    }

    fn at(path: &Path) -> Place {
        // This uses the path as given: resolving `..` by text first could skip a link.
        let full = resolve(&without_verbatim_prefix(path));
        let disk = match fs::canonicalize(path) {
            Ok(canonical) => Disk::Exists(canonical),
            Err(e) if is_missing(&e) => Disk::Missing(through_existing(&full).map(comparable)),
            Err(e) => Disk::Failed(Arc::new(e)),
        };
        let key = comparable(full.clone());
        Place { full, key, disk }
    }

    /// The full path, with its original case.
    pub fn path(&self) -> &Path {
        &self.full
    }

    pub fn same(&self, other: &Place) -> bool {
        if self.key == other.key {
            return true;
        }
        match (&self.disk, &other.disk) {
            (Disk::Exists(a), Disk::Exists(b)) => a == b,
            (Disk::Missing(Some(a)), Disk::Missing(Some(b))) => a == b,
            _ => false,
        }
    }

    pub fn is_missing(&self) -> bool {
        matches!(self.disk, Disk::Missing(_))
    }

    /// Why this path couldn't be checked; `None` if it exists or is missing.
    pub fn error(&self) -> Option<Arc<io::Error>> {
        match &self.disk {
            Disk::Failed(error) => Some(error.clone()),
            _ => None,
        }
    }

    pub fn parent(&self) -> Option<Place> {
        self.full.parent().map(Place::at)
    }

    /// The text to write for this path when the workspace file is in `folder`: relative if it's
    /// inside `folder`, and full if not. `None` if it isn't valid UTF-8.
    pub fn entry_path(&self, folder: &Place) -> Option<String> {
        if self.same(folder) {
            return Some(".".to_owned());
        }
        let mut ancestor = self.parent();
        while let Some(place) = ancestor {
            if place.same(folder) {
                let inside = self.full.strip_prefix(&place.full).ok()?;
                let parts: Option<Vec<_>> = inside.iter().map(|part| part.to_str()).collect();
                return Some(parts?.join("/"));
            }
            ancestor = place.parent();
        }
        let full = self.full.to_str()?;
        Some(if cfg!(windows) {
            full.replace('\\', "/")
        } else {
            full.to_owned()
        })
    }
}

/// `path`, lowercase on Windows, where case doesn't matter.
fn comparable(path: PathBuf) -> PathBuf {
    match path.to_str() {
        Some(text) if cfg!(windows) => text.to_lowercase().into(),
        _ => path,
    }
}

/// The canonical path of the nearest folder above `full` that exists, followed by the rest of
/// `full`. `None` if none of them can be checked.
fn through_existing(full: &Path) -> Option<PathBuf> {
    let parts: Vec<_> = full.components().collect();
    (1..parts.len()).rev().find_map(|end| {
        let canonical = fs::canonicalize(parts[..end].iter().collect::<PathBuf>()).ok()?;
        Some(
            parts[end..]
                .iter()
                .fold(canonical, |path, part| path.join(part)),
        )
    })
}

/// Resolves `.` and `..` without touching the disk, because stale entries no longer exist there.
fn resolve(path: &Path) -> PathBuf {
    let mut full = PathBuf::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                full.pop();
            }
            other => full.push(other),
        }
    }
    full
}

/// Removes a `\\?\` or `\\?\UNC\` prefix.
#[cfg(windows)]
fn without_verbatim_prefix(path: &Path) -> PathBuf {
    use std::ffi::OsString;
    use std::path::Prefix;

    let mut components = path.components();
    let Some(Component::Prefix(prefix)) = components.next() else {
        return path.to_owned();
    };
    let mut plain = OsString::new();
    match prefix.kind() {
        Prefix::VerbatimDisk(_) => {
            // `VerbatimDisk` holds an uppercase letter, so take the drive from the text.
            let text = prefix.as_os_str().to_string_lossy();
            plain.push(text.trim_start_matches(r"\\?\"));
        }
        Prefix::VerbatimUNC(server, share) => {
            plain.push(r"\\");
            plain.push(server);
            plain.push(r"\");
            plain.push(share);
        }
        _ => return path.to_owned(),
    }
    plain.push(components.as_path());
    plain.into()
}

/// Only Windows has these prefixes.
#[cfg(not(windows))]
fn without_verbatim_prefix(path: &Path) -> PathBuf {
    path.to_owned()
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;
    use crate::test_support::link_dir;

    #[test]
    fn missing_paths_are_compared_by_their_text() {
        let base = Path::new("/vscode-worktrees-nowhere");
        let b = Place::new(base, Path::new("x/../b/"));
        assert!(b.is_missing() && b.error().is_none());
        assert!(b.same(&Place::new(base, Path::new("./b"))));
        assert!(!b.same(&Place::new(base, Path::new("c"))));
        assert!(b.parent().unwrap().same(&Place::new(base, Path::new("."))));
    }

    #[test]
    fn a_link_matches_its_target_but_keeps_its_own_path() {
        let tmp = tempfile::tempdir().unwrap();
        let (real, link) = (tmp.path().join("real"), tmp.path().join("link"));
        fs::create_dir_all(real.join("child")).unwrap();
        link_dir(&real, &link);
        let linked = Place::new(tmp.path(), Path::new("link"));
        assert!(linked.same(&Place::new(tmp.path(), &real)));
        assert_eq!(linked.path(), link);
        let child = Place::new(&link, Path::new("child"));
        assert_eq!(
            child.entry_path(&Place::new(tmp.path(), &real)).as_deref(),
            Some("child")
        );
    }

    #[test]
    fn a_missing_path_matches_through_a_link_in_its_parents() {
        // A deleted worktree can be written through another spelling of a folder that still
        // exists, such as `/var` and `/private/var` on macOS, or short names on Windows.
        let tmp = tempfile::tempdir().unwrap();
        let (real, link) = (tmp.path().join("real"), tmp.path().join("link"));
        fs::create_dir(&real).unwrap();
        link_dir(&real, &link);
        let gone = Place::new(&link, Path::new("gone/deeper"));
        assert!(gone.is_missing());
        assert!(gone.same(&Place::new(&real, Path::new("gone/deeper"))));
        assert!(!gone.same(&Place::new(&real, Path::new("other/deeper"))));
        assert_eq!(gone.path(), link.join("gone").join("deeper"));
    }

    #[test]
    fn a_failed_check_is_not_missing() {
        let tmp = tempfile::tempdir().unwrap();
        let bad = Place::new(tmp.path(), Path::new("bad\0path"));
        assert!(!bad.is_missing() && bad.error().is_some());
        assert!(bad.same(&bad));
        assert!(!bad.same(&Place::new(tmp.path(), Path::new("."))));
    }

    #[test]
    fn writes_relative_paths_inside_the_folder_and_full_paths_outside() {
        let folder = Place::new(Path::new("/repo"), Path::new("."));
        let entry =
            |path: &str| Place::new(Path::new("/repo"), Path::new(path)).entry_path(&folder);
        assert_eq!(entry("a/x/../b").as_deref(), Some("a/b"));
        assert_eq!(entry(".").as_deref(), Some("."));
        assert_eq!(entry("/repository/a").as_deref(), Some("/repository/a"));
    }

    #[cfg(windows)]
    #[test]
    fn windows_ignores_case_slashes_and_verbatim_prefixes() {
        let place = |path: &str| Place::new(Path::new(r"C:\"), Path::new(path));
        assert!(place(r"Q:\Repo\Wt").same(&place("q:/repo/wt")));
        assert!(place(r"\\?\Q:\Repo").same(&place("q:/repo")));
        assert_eq!(
            place(r"Q:\Repo\Wt\A")
                .entry_path(&place("q:/repo"))
                .as_deref(),
            Some("Wt/A")
        );
        assert_eq!(
            place(r"\\?\Q:\Wt\A")
                .entry_path(&place("q:/repo"))
                .as_deref(),
            Some("Q:/Wt/A")
        );
        assert_eq!(
            place(r"\\?\UNC\server\share\a")
                .entry_path(&place("q:/repo"))
                .as_deref(),
            Some("//server/share/a")
        );
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_path_that_is_not_utf8_has_no_entry_path() {
        use std::{ffi::OsStr, os::unix::ffi::OsStrExt};
        let root = Place::new(Path::new("/repo"), Path::new("."));
        let odd = Place::new(root.path(), Path::new(OsStr::from_bytes(b"bad\xff")));
        assert_eq!(odd.entry_path(&root), None);
    }
}
