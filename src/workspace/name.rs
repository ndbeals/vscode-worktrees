//! Generating the workspace file's name. Each provider can suggest one.

use std::path::{Path, PathBuf};
use std::{fs, io};

use miette::{Diagnostic, Result};
use serde::Deserialize;
use thiserror::Error;
use tracing::{debug, trace};

use crate::system::paths::is_missing;
use crate::ui::output;
use crate::ui::report::ParseError;

#[derive(Debug, Error, Diagnostic)]
enum NameError {
    #[error("the -w name {0:?} isn't a valid filename")]
    #[diagnostic(
        code(vscode_worktrees::name::invalid),
        help("choose a different -w name")
    )]
    InvalidFlag(String),
    #[error("couldn't find a name for the new workspace file")]
    #[diagnostic(code(vscode_worktrees::name::none), help("choose one with -w <name>"))]
    NotFound,
    #[error("couldn't read {}", .file.display())]
    #[diagnostic(
        code(vscode_worktrees::name::cargo),
        help("note: vscode-worktrees tries the next way to find a name")
    )]
    UnreadableManifest { file: PathBuf, source: io::Error },
    #[error(transparent)]
    #[diagnostic(
        forward(error),
        code(vscode_worktrees::name::cargo),
        help("note: vscode-worktrees tries the next way to find a name")
    )]
    InvalidManifest { error: ParseError },
    #[error("the package name {name:?} in {} isn't a valid filename", .file.display())]
    #[diagnostic(
        code(vscode_worktrees::name::cargo),
        help("note: vscode-worktrees tries the next way to find a name")
    )]
    InvalidPackage { name: String, file: PathBuf },
}

pub struct Status {
    pub enabled: bool,
    /// Lower numbers are tried first.
    pub priority: u8,
}

pub trait NameProvider {
    /// The file's name without its extension, or `None` if this has no name to suggest. An error is
    /// only a warning, and the next provider is tried.
    fn name(&self) -> Result<Option<String>>;

    /// What logs call it.
    fn label(&self) -> &'static str;

    fn status(&self) -> Status {
        Status {
            enabled: true,
            priority: 99,
        }
    }
}

/// The `-w` value. `flag_name` checks that it's valid.
pub struct CliFlag {
    pub name: Option<String>,
}

impl NameProvider for CliFlag {
    fn name(&self) -> Result<Option<String>> {
        Ok(self.name.clone())
    }

    fn label(&self) -> &'static str {
        "flag"
    }

    fn status(&self) -> Status {
        Status {
            enabled: self.name.is_some(),
            priority: 0,
        }
    }
}

/// `package.name` from the root's `Cargo.toml`.
pub struct Cargo {
    pub root: PathBuf,
}

#[derive(Deserialize)]
struct Manifest {
    package: Option<Package>,
}

#[derive(Deserialize)]
struct Package {
    name: Option<String>,
}

impl NameProvider for Cargo {
    fn name(&self) -> Result<Option<String>> {
        let file = self.root.join("Cargo.toml");
        let text = match fs::read_to_string(&file) {
            Err(e) if is_missing(&e) => return Ok(None),
            Err(source) => return Err(NameError::UnreadableManifest { file, source }.into()),
            Ok(text) => text,
        };
        let manifest: Manifest = toml::from_str(&text).map_err(|e| {
            let error = ParseError::new(&file, &text, e.message().to_owned(), e.span());
            NameError::InvalidManifest { error }
        })?;
        match manifest.package.and_then(|package| package.name) {
            Some(name) if !is_valid(&name) => Err(NameError::InvalidPackage { name, file }.into()),
            name => Ok(name),
        }
    }

    fn label(&self) -> &'static str {
        "cargo"
    }

    fn status(&self) -> Status {
        Status {
            enabled: true,
            priority: 50,
        }
    }
}

/// The root folder's own name.
pub struct RootFolder {
    pub root: PathBuf,
}

impl NameProvider for RootFolder {
    fn name(&self) -> Result<Option<String>> {
        let name = self.root.file_name().and_then(|name| name.to_str());
        // On Unix, this can have a line break, which would add a second line to the ignore rule.
        let name = name.filter(|name| !name.contains(char::is_control));
        Ok(name.map(str::to_owned))
    }

    fn label(&self) -> &'static str {
        "folder"
    }
}

/// The first name from the enabled providers, in order of priority. If one fails, this warns and
/// tries the next.
pub fn first_name(providers: &[&dyn NameProvider]) -> Option<String> {
    let mut enabled: Vec<_> = providers
        .iter()
        .map(|provider| (provider.status(), provider))
        .filter(|(status, _)| status.enabled)
        .collect();
    enabled.sort_by_key(|(status, _)| status.priority);
    enabled.into_iter().find_map(|(_, provider)| {
        let name = provider.name().unwrap_or_else(|warning| {
            output::warn(warning);
            None
        });
        let provider = provider.label();
        match &name {
            Some(name) => debug!(provider, name, "chose name"),
            None => trace!(provider, "skipped name provider"),
        }
        name
    })
}

/// The `-w` value without its extension, or an error if it can't be a filename. One leading `./`,
/// or `.\` on Windows, is allowed, because tab completion adds it.
pub fn flag_name(flag: &str) -> Result<&str> {
    let here = flag.strip_prefix("./");
    let here = here.or_else(|| flag.strip_prefix(r".\").filter(|_| cfg!(windows)));
    let name = without_extension(here.unwrap_or(flag));
    if is_valid(name) {
        Ok(name)
    } else {
        Err(NameError::InvalidFlag(name.to_owned()).into())
    }
}

/// What the `-w` value names.
#[derive(Debug, PartialEq)]
pub enum Flag<'a> {
    /// A file directly in the root, without its extension. It's created if it's missing.
    Name(&'a str),
    /// An existing file, named by a path, as typed, with its extension.
    Path(PathBuf),
}

/// Whether the `-w` value is a name or a path. A value with a folder, or an absolute path, names an
/// existing file, because a new file needs a plain name.
pub fn parse_flag(flag: &str) -> Result<Flag<'_>> {
    let error = match flag_name(flag) {
        Ok(name) => return Ok(Flag::Name(name)),
        Err(error) => error,
    };
    // The text after the last separator must be the name, because `Path` hides a trailing `/` or
    // `/.`, and then `sub/` or `sub/x/.` would name the wrong file.
    let separator = |c: char| c == '/' || (cfg!(windows) && c == '\\');
    let name = flag.rsplit(separator).next().unwrap_or_default();
    let has_folder = Path::new(flag)
        .parent()
        .is_some_and(|parent| !parent.as_os_str().is_empty());
    if !has_folder || !is_valid(without_extension(name)) {
        return Err(error);
    }
    let file = if flag.ends_with(".code-workspace") {
        flag.to_owned()
    } else {
        format!("{flag}.code-workspace")
    };
    Ok(Flag::Path(file.into()))
}

/// Generates the new workspace file's name, without its extension. `flag` is the `-w` value.
pub fn generate(root: &Path, flag: Option<&str>) -> Result<String> {
    // Check this first, so an invalid name is an error instead of moving on to the next provider.
    let flag = flag.map(flag_name).transpose()?;
    let flag = CliFlag {
        name: flag.map(str::to_owned),
    };
    let cargo = Cargo {
        root: root.to_owned(),
    };
    let folder = RootFolder {
        root: root.to_owned(),
    };
    first_name(&[&flag, &cargo, &folder]).ok_or_else(|| NameError::NotFound.into())
}

/// Removes one `.code-workspace` from the end.
pub fn without_extension(flag: &str) -> &str {
    flag.strip_suffix(".code-workspace").unwrap_or(flag)
}

/// Whether `name` is safe to use as a filename, once it has the extension.
fn is_valid(name: &str) -> bool {
    let is_bad = |c: char| {
        matches!(c, '/' | '\\') || c.is_control() || (cfg!(windows) && r#"<>:"|?*"#.contains(c))
    };
    !(name.trim().is_empty()
        || name == "."
        || name == ".."
        || name.contains(is_bad)
        || (cfg!(windows) && is_device_name(name)))
}

/// Windows uses these names for devices, whatever their extension or case.
fn is_device_name(name: &str) -> bool {
    let stem = name.split('.').next().unwrap_or(name);
    let stem = stem.trim_end_matches(' ').to_ascii_uppercase();
    match stem.as_str() {
        "CON" | "PRN" | "AUX" | "NUL" => true,
        stem => ["COM", "LPT"].iter().any(|port| {
            stem.strip_prefix(port)
                .is_some_and(|number| matches!(number.as_bytes(), [b'1'..=b'9']))
        }),
    }
}

#[cfg(test)]
mod tests {
    use serde_json::Value;

    use super::*;
    use crate::ui::output::warnings;
    use crate::ui::report::{self, value};

    struct Fake(Option<&'static str>, bool, u8);

    impl NameProvider for Fake {
        fn name(&self) -> Result<Option<String>> {
            Ok(self.0.map(str::to_owned))
        }
        fn label(&self) -> &'static str {
            "fake"
        }
        fn status(&self) -> Status {
            Status {
                enabled: self.1,
                priority: self.2,
            }
        }
    }

    /// Generates a name in a folder called `my-repo`, with `manifest` as its Cargo.toml.
    fn generated(manifest: Option<&str>, flag: Option<&str>) -> (Result<String>, Vec<Value>) {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("my-repo");
        fs::create_dir(&root).unwrap();
        if let Some(text) = manifest {
            fs::write(root.join("Cargo.toml"), text).unwrap();
        }
        let (name, lines) = output::capture(|| generate(&root, flag));
        (name, warnings(lines))
    }

    #[test]
    fn the_lowest_enabled_priority_with_a_name_wins() {
        let providers: [&dyn NameProvider; 4] = [
            &Fake(Some("late"), true, 99),
            &Fake(Some("disabled"), false, 0),
            &Fake(None, true, 1),
            &Fake(Some("early"), true, 50),
        ];
        assert_eq!(first_name(&providers).as_deref(), Some("early"));
        let none = first_name(&providers[1..3]);
        assert_eq!(none, None);
    }

    #[test]
    fn uses_the_flag_then_the_package_then_the_folder() {
        let package = Some("[package]\nname = \"pkg\"\nversion.workspace = true\n[workspace]");
        let generated = |manifest, flag| {
            let (name, warnings) = generated(manifest, flag);
            (name.unwrap(), warnings)
        };
        let name = |text: &str| (text.to_owned(), vec![]);
        assert_eq!(generated(package, Some("mine")), name("mine"));
        assert_eq!(
            generated(package, Some("mine.code-workspace")),
            name("mine")
        );
        assert_eq!(generated(package, None), name("pkg"));
        assert_eq!(
            generated(Some("[workspace]\nmembers = []"), None),
            name("my-repo")
        );
        assert_eq!(generated(None, None), name("my-repo"));
    }

    #[test]
    fn a_broken_manifest_or_unsafe_package_name_warns_and_moves_on() {
        for (manifest, part) in [
            ("[package", "Cargo.toml"),
            ("[package]\nname = 1", "Cargo.toml"),
            ("[package]\nname = \"../x\"", "../x"),
        ] {
            let (name, warnings) = generated(Some(manifest), None);
            assert_eq!(name.unwrap(), "my-repo", "{manifest}");
            assert_eq!(warnings.len(), 1, "{manifest}");
            let warning = &warnings[0];
            assert_eq!(warning["code"], "vscode_worktrees::name::cargo");
            let message = warning["message"].as_str().unwrap();
            assert!(message.contains(part), "{message}");
            assert!(warning["help"].as_str().unwrap().contains("note: "));
        }
    }

    #[test]
    fn points_to_the_mistake_in_cargo_toml() {
        let wrong_type = "# é\n[package]\nname = 1";
        for (manifest, offset, length) in
            [(wrong_type, wrong_type.len() - 1, 1), ("[package", 8, 0)]
        {
            let tmp = tempfile::tempdir().unwrap();
            let root = tmp.path().to_owned();
            fs::write(root.join("Cargo.toml"), manifest).unwrap();
            let error = Cargo { root }.name().unwrap_err();
            let json = value(&*error);
            assert_eq!(json["code"], "vscode_worktrees::name::cargo");
            assert!(json["help"].as_str().unwrap().contains("note: "));
            assert_eq!(json["labels"].as_array().unwrap().len(), 1);
            assert_eq!(
                json["labels"][0]["span"],
                serde_json::json!({ "offset": offset, "length": length })
            );
            if length == 0 {
                let text = report::graphical(&*error, false);
                assert!(text.contains("unclosed table"), "{text}");
            }
        }
    }

    #[test]
    fn an_invalid_flag_is_an_error_about_the_flag() {
        let mut invalid = vec!["", " ", ".", "..", "a/b", r"a\b", "a\nb", ".code-workspace"];
        if cfg!(windows) {
            invalid.extend(["a:b", "a?", "NUL", "com1.x"]);
        }
        for flag in invalid {
            let error = value(&*generated(None, Some(flag)).0.expect_err(flag));
            assert_eq!(error["code"], "vscode_worktrees::name::invalid");
            assert!(error["message"].as_str().unwrap().contains("-w"));
            assert!(error["help"].as_str().unwrap().contains("-w"));
        }
    }

    #[test]
    fn a_flag_can_start_with_the_current_folder() {
        let mut valid = vec!["./mine", "./mine.code-workspace"];
        if cfg!(windows) {
            valid.extend([r".\mine", r".\mine.code-workspace"]);
        }
        for flag in valid {
            assert_eq!(flag_name(flag).unwrap(), "mine", "{flag}");
        }
        // Only one leading folder, and only the current one.
        for flag in ["././mine", "../mine", "./", "./sub/mine", r".\sub\mine"] {
            let error = value(&*flag_name(flag).expect_err(flag));
            assert_eq!(error["code"], "vscode_worktrees::name::invalid", "{flag}");
        }
        if !cfg!(windows) {
            assert!(flag_name(r".\mine").is_err());
        }
    }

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
        let mut invalid = vec!["", "./", "sub/", "sub/..", "sub/x/.", "a\nb", "sub/a\nb"];
        if cfg!(windows) {
            invalid.extend([r"sub\", r"sub\x\."]);
        } else {
            invalid.push(r"a\b");
        }
        for flag in invalid {
            let error = value(&*parse_flag(flag).expect_err(flag));
            assert_eq!(error["code"], "vscode_worktrees::name::invalid", "{flag}");
        }
    }

    #[test]
    fn a_folder_name_with_a_line_break_is_not_used() {
        // It would add a second line to git's ignore rules.
        let root = PathBuf::from("/repos/a\n*");
        assert_eq!(RootFolder { root }.name().unwrap(), None);
    }

    #[test]
    fn no_name_is_an_error_that_suggests_the_flag() {
        let error = value(&*generate(Path::new("/"), None).unwrap_err());
        assert_eq!(error["code"], "vscode_worktrees::name::none");
        assert!(error["help"].as_str().unwrap().contains("-w <name>"));
    }
}
