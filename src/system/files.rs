//! Safely replacing and creating files. A write never leaves a file partly written.

use std::io::{self, Write};
use std::time::{Duration, Instant};
use std::{fs, path::Path, thread};

use tempfile::{Builder, NamedTempFile};
use tracing::trace;

/// How long `replace` keeps trying while another program has the file open. Windows won't replace an
/// open file, even one that's only being read, and editors and virus scanners often open files for a
/// moment.
const IN_USE_WAIT: Duration = Duration::from_secs(1);
const IN_USE_RETRY: Duration = Duration::from_millis(50);

/// Replaces an existing file's contents. If `file` is a symlink, this updates the file it points to.
///
/// On Unix, it keeps the file's permission bits. On Windows, the file gets its folder's access rules
/// (its ACL), and loses any of its own and attributes such as Hidden. Keeping them needs either
/// `unsafe` code or `ReplaceFile`, which can fail with the file missing.
///
/// If another program has the file open, this tries again for up to `IN_USE_WAIT`.
pub fn replace(file: &Path, contents: &[u8]) -> io::Result<()> {
    let file = fs::canonicalize(file)?;
    let mut temp = write_beside(&file, contents, &mut Builder::new())?;
    temp.as_file()
        .set_permissions(fs::metadata(&file)?.permissions())?;
    let deadline = Instant::now() + IN_USE_WAIT;
    loop {
        match temp.persist(&file) {
            Ok(_) => return Ok(()),
            Err(failed) if is_in_use(&failed.error) && Instant::now() < deadline => {
                trace!(file = %file.display(), "file is in use, trying again");
                temp = failed.file;
                thread::sleep(IN_USE_RETRY);
            }
            // Dropping the temporary file deletes it.
            Err(failed) => return Err(failed.error),
        }
    }
}

/// Whether `error` can mean that another program has the file open: Windows' access denied, sharing
/// violation and lock violation errors.
fn is_in_use(error: &io::Error) -> bool {
    cfg!(windows) && matches!(error.raw_os_error(), Some(5 | 32 | 33))
}

/// Creates a file. Gives `AlreadyExists` instead of overwriting one.
pub fn create_new(file: &Path, contents: &[u8]) -> io::Result<()> {
    let mut builder = Builder::new();
    allow_default_permissions(&mut builder);
    write_beside(file, contents, &mut builder)?.persist_noclobber(file)?;
    Ok(())
}

/// Writes a temporary file in `file`'s folder, so it can be moved into place in one step.
fn write_beside(
    file: &Path,
    contents: &[u8],
    builder: &mut Builder<'_, '_>,
) -> io::Result<NamedTempFile> {
    let folder = file.parent().ok_or(io::ErrorKind::InvalidInput)?;
    let mut temp = builder.prefix(".vscode-worktrees-").tempfile_in(folder)?;
    temp.write_all(contents)?;
    temp.as_file().sync_all()?;
    Ok(temp)
}

/// Temporary files are private by default. This lets the umask decide, as for any new file.
#[cfg(unix)]
fn allow_default_permissions(builder: &mut Builder<'_, '_>) {
    use std::os::unix::fs::PermissionsExt;
    builder.permissions(fs::Permissions::from_mode(0o666));
}

/// Files get their folder's permissions by default.
#[cfg(not(unix))]
fn allow_default_permissions(_: &mut Builder<'_, '_>) {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn replaces_and_creates_files_without_leaving_extras() {
        let tmp = tempfile::tempdir().unwrap();
        let file = tmp.path().join("a.code-workspace");
        create_new(&file, b"one").unwrap();
        assert_eq!(
            create_new(&file, b"two").unwrap_err().kind(),
            io::ErrorKind::AlreadyExists
        );
        assert_eq!(fs::read(&file).unwrap(), b"one");
        replace(&file, b"three").unwrap();
        assert_eq!(fs::read(&file).unwrap(), b"three");
        assert_eq!(fs::read_dir(tmp.path()).unwrap().count(), 1);
    }

    #[cfg(unix)]
    #[test]
    fn replacing_keeps_symlinks_and_permissions() {
        use std::os::unix::fs::{PermissionsExt, symlink};
        let tmp = tempfile::tempdir().unwrap();
        let (file, link) = (tmp.path().join("real"), tmp.path().join("link"));
        fs::write(&file, "old").unwrap();
        fs::set_permissions(&file, fs::Permissions::from_mode(0o640)).unwrap();
        symlink(&file, &link).unwrap();
        replace(&link, b"new").unwrap();
        assert!(fs::symlink_metadata(&link).unwrap().is_symlink());
        assert_eq!(fs::read(&file).unwrap(), b"new");
        assert_eq!(
            fs::metadata(&file).unwrap().permissions().mode() & 0o777,
            0o640
        );
    }

    /// Another program reads the file for a moment, as VS Code does.
    #[cfg(windows)]
    #[test]
    fn replacing_waits_briefly_for_another_program_to_close_the_file() {
        let tmp = tempfile::tempdir().unwrap();
        let file = tmp.path().join("a.code-workspace");
        fs::write(&file, "old").unwrap();
        let reader = fs::File::open(&file).unwrap();
        let closer = std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(200));
            drop(reader);
        });
        let replaced = replace(&file, b"new");
        closer.join().unwrap();
        replaced.unwrap();
        assert_eq!(fs::read(&file).unwrap(), b"new");
        assert_eq!(fs::read_dir(tmp.path()).unwrap().count(), 1);
    }

    #[cfg(windows)]
    #[test]
    fn replacing_gives_up_after_a_second_if_the_file_stays_open() {
        let tmp = tempfile::tempdir().unwrap();
        let file = tmp.path().join("a.code-workspace");
        fs::write(&file, "old").unwrap();
        let _reader = fs::File::open(&file).unwrap();
        let started = std::time::Instant::now();
        assert!(replace(&file, b"new").is_err());
        let waited = started.elapsed();
        assert!(
            waited.as_millis() >= 900 && waited.as_secs() < 5,
            "{waited:?}"
        );
        assert_eq!(fs::read(&file).unwrap(), b"old");
        assert_eq!(fs::read_dir(tmp.path()).unwrap().count(), 1);
    }

    #[cfg(windows)]
    #[test]
    fn failing_to_replace_a_read_only_file_leaves_no_extras() {
        let tmp = tempfile::tempdir().unwrap();
        let file = tmp.path().join("a.code-workspace");
        fs::write(&file, "old").unwrap();
        let writable = fs::metadata(&file).unwrap().permissions();
        let mut read_only = writable.clone();
        read_only.set_readonly(true);
        fs::set_permissions(&file, read_only).unwrap();
        let replaced = replace(&file, b"new");
        fs::set_permissions(&file, writable).unwrap();
        assert!(replaced.is_err());
        assert_eq!(fs::read(&file).unwrap(), b"old");
        assert_eq!(fs::read_dir(tmp.path()).unwrap().count(), 1);
    }
}
