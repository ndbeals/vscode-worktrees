//! Generating the workspace file's name. Each provider can suggest one.

use std::fs;
use std::path::{Path, PathBuf};

use serde::Deserialize;

use crate::paths::is_missing;

#[derive(Debug, PartialEq)]
pub struct Status {
    pub enabled: bool,
    /// Lower numbers are tried first.
    pub priority: u8,
}

pub trait NameProvider {
    /// The file's name, without its extension.
    fn name(&self, warn: &mut dyn FnMut(String)) -> Option<String>;

    fn status(&self) -> Status {
        Status {
            enabled: true,
            priority: 99,
        }
    }
}

/// The `-w` value. `generate` checks that it's valid.
pub struct CliFlag {
    pub name: Option<String>,
}

impl NameProvider for CliFlag {
    fn name(&self, _: &mut dyn FnMut(String)) -> Option<String> {
        self.name.clone()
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
    fn name(&self, warn: &mut dyn FnMut(String)) -> Option<String> {
        let file = self.root.join("Cargo.toml");
        let mut warn = |text: String| warn(format!("{}: {text}", file.display()));
        let text = match fs::read_to_string(&file) {
            Ok(text) => text,
            Err(e) if is_missing(&e) => return None,
            Err(e) => {
                warn(e.to_string());
                return None;
            }
        };
        let manifest: Manifest = match toml::from_str(&text) {
            Ok(manifest) => manifest,
            Err(e) => {
                warn(e.to_string().trim_end().to_owned());
                return None;
            }
        };
        let name = manifest.package?.name?;
        if !is_valid(&name) {
            warn(format!("the package name {name:?} isn't a valid filename"));
            return None;
        }
        Some(name)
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
    fn name(&self, _: &mut dyn FnMut(String)) -> Option<String> {
        let name = self.root.file_name()?.to_str()?;
        // On Unix, this can have a line break, which would add a second line to the ignore rule.
        (!name.contains(char::is_control)).then(|| name.to_owned())
    }
}

/// The first name from the enabled providers, in order of priority.
pub fn first_name(providers: &[&dyn NameProvider], warn: &mut dyn FnMut(String)) -> Option<String> {
    let mut enabled: Vec<_> = providers
        .iter()
        .map(|provider| (provider.status(), provider))
        .filter(|(status, _)| status.enabled)
        .collect();
    enabled.sort_by_key(|(status, _)| status.priority);
    enabled
        .into_iter()
        .find_map(|(_, provider)| provider.name(warn))
}

/// Generates the new workspace file's name, without its extension. `flag` is the `-w` value.
pub fn generate(
    root: &Path,
    flag: Option<&str>,
    warn: &mut dyn FnMut(String),
) -> Result<String, String> {
    // Check this first, so an invalid name is an error instead of moving on to the next provider.
    let flag = flag.map(without_extension);
    if let Some(name) = flag.filter(|name| !is_valid(name)) {
        return Err(format!("the -w name {name:?} isn't a valid filename"));
    }
    let flag = CliFlag {
        name: flag.map(str::to_owned),
    };
    let cargo = Cargo {
        root: root.to_owned(),
    };
    let folder = RootFolder {
        root: root.to_owned(),
    };
    first_name(&[&flag, &cargo, &folder], warn).ok_or_else(|| {
        "couldn't find a name for the new workspace file; choose one with -w <name>".to_owned()
    })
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
    use super::*;

    struct Fake(Option<&'static str>, bool, u8);

    impl NameProvider for Fake {
        fn name(&self, _: &mut dyn FnMut(String)) -> Option<String> {
            self.0.map(str::to_owned)
        }
        fn status(&self) -> Status {
            Status {
                enabled: self.1,
                priority: self.2,
            }
        }
    }

    /// Generates a name in a folder called `my-repo`, with `manifest` as its Cargo.toml.
    fn generated(manifest: Option<&str>, flag: Option<&str>) -> (Result<String, String>, usize) {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("my-repo");
        fs::create_dir(&root).unwrap();
        if let Some(text) = manifest {
            fs::write(root.join("Cargo.toml"), text).unwrap();
        }
        let mut warnings = 0;
        (generate(&root, flag, &mut |_| warnings += 1), warnings)
    }

    #[test]
    fn the_lowest_enabled_priority_with_a_name_wins() {
        let providers: [&dyn NameProvider; 4] = [
            &Fake(Some("late"), true, 99),
            &Fake(Some("disabled"), false, 0),
            &Fake(None, true, 1),
            &Fake(Some("early"), true, 50),
        ];
        assert_eq!(
            first_name(&providers, &mut |_| {}).as_deref(),
            Some("early")
        );
        assert_eq!(first_name(&providers[1..3], &mut |_| {}), None);
    }

    #[test]
    fn providers_have_the_agreed_status() {
        let root = PathBuf::from("x");
        assert_eq!(
            CliFlag {
                name: Some("a".into())
            }
            .status(),
            Status {
                enabled: true,
                priority: 0
            }
        );
        assert!(!CliFlag { name: None }.status().enabled);
        assert_eq!(
            Cargo { root: root.clone() }.status(),
            Status {
                enabled: true,
                priority: 50
            }
        );
        assert_eq!(
            RootFolder { root }.status(),
            Status {
                enabled: true,
                priority: 99
            }
        );
    }

    #[test]
    fn uses_the_flag_then_the_package_then_the_folder() {
        let package = Some("[package]\nname = \"pkg\"\nversion.workspace = true\n[workspace]");
        let name = |text: &str| Ok(text.to_owned());
        assert_eq!(generated(package, Some("mine")), (name("mine"), 0));
        assert_eq!(
            generated(package, Some("mine.code-workspace")),
            (name("mine"), 0)
        );
        assert_eq!(generated(package, None), (name("pkg"), 0));
        assert_eq!(
            generated(Some("[workspace]\nmembers = []"), None),
            (name("my-repo"), 0)
        );
        assert_eq!(generated(None, None), (name("my-repo"), 0));
    }

    #[test]
    fn a_broken_manifest_or_unsafe_package_name_warns_and_moves_on() {
        for manifest in [
            "[package",
            "[package]\nname = 1",
            "[package]\nname = \"../x\"",
        ] {
            assert_eq!(
                generated(Some(manifest), None),
                (Ok("my-repo".into()), 1),
                "{manifest}"
            );
        }
    }

    #[test]
    fn an_invalid_flag_is_an_error_about_the_flag() {
        let mut invalid = vec!["", " ", ".", "..", "a/b", r"a\b", "a\nb", ".code-workspace"];
        if cfg!(windows) {
            invalid.extend(["a:b", "a?", "NUL", "com1.x"]);
        }
        for flag in invalid {
            let error = generated(None, Some(flag)).0.expect_err(flag);
            assert!(error.contains("-w"), "{error}");
        }
    }

    #[test]
    fn a_folder_name_with_a_line_break_is_not_used() {
        // It would add a second line to git's ignore rules.
        let root = PathBuf::from("/repos/a\n*");
        assert_eq!(RootFolder { root }.name(&mut |_| {}), None);
    }

    #[test]
    fn no_name_is_an_error_that_suggests_the_flag() {
        assert!(
            generate(Path::new("/"), None, &mut |_| {})
                .unwrap_err()
                .contains("-w")
        );
    }
}
