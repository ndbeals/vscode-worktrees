//! Generating the workspace file's name. Each provider can suggest one.

use std::fs;
use std::path::{Path, PathBuf};

use miette::diagnostic;
use serde::Deserialize;
use tracing::{debug, trace};

use crate::error::{AppError, Result};
use crate::paths::is_missing;
use crate::report::ParseError;

pub struct Status {
    pub enabled: bool,
    /// Lower numbers are tried first.
    pub priority: u8,
}

pub trait NameProvider {
    /// The file's name, without its extension.
    fn name(&self, warn: &mut dyn FnMut(AppError)) -> Option<String>;

    /// What logs call it.
    fn label(&self) -> &'static str;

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
    fn name(&self, _: &mut dyn FnMut(AppError)) -> Option<String> {
        self.name.clone()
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
    fn name(&self, warn: &mut dyn FnMut(AppError)) -> Option<String> {
        let file = self.root.join("Cargo.toml");
        let mut warn = |error: AppError| {
            let note = "vscode-worktrees tries the next way to find a name";
            warn(error.code("vscode_worktrees::name::cargo").note(note));
        };
        let text = match fs::read_to_string(&file) {
            Ok(text) => text,
            Err(e) if is_missing(&e) => return None,
            Err(e) => {
                let message = format!("couldn't read {}", file.display());
                warn(AppError::from_error(e).context(message));
                return None;
            }
        };
        let manifest: Manifest = match toml::from_str(&text) {
            Ok(manifest) => manifest,
            Err(e) => {
                let problem = e.message().to_owned();
                warn(ParseError::new(&file, &text, problem, e.span()).into());
                return None;
            }
        };
        let name = manifest.package?.name?;
        if !is_valid(&name) {
            warn(AppError::new(format!(
                "the package name {name:?} in {} isn't a valid filename",
                file.display()
            )));
            return None;
        }
        Some(name)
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
    fn name(&self, _: &mut dyn FnMut(AppError)) -> Option<String> {
        let name = self.root.file_name()?.to_str()?;
        // On Unix, this can have a line break, which would add a second line to the ignore rule.
        (!name.contains(char::is_control)).then(|| name.to_owned())
    }

    fn label(&self) -> &'static str {
        "folder"
    }
}

/// The first name from the enabled providers, in order of priority.
pub fn first_name(
    providers: &[&dyn NameProvider],
    warn: &mut dyn FnMut(AppError),
) -> Option<String> {
    let mut enabled: Vec<_> = providers
        .iter()
        .map(|provider| (provider.status(), provider))
        .filter(|(status, _)| status.enabled)
        .collect();
    enabled.sort_by_key(|(status, _)| status.priority);
    enabled.into_iter().find_map(|(_, provider)| {
        let name = provider.name(warn);
        let provider = provider.label();
        match &name {
            Some(name) => debug!(provider, name, "chose name"),
            None => trace!(provider, "skipped name provider"),
        }
        name
    })
}

/// Generates the new workspace file's name, without its extension. `flag` is the `-w` value.
pub fn generate(root: &Path, flag: Option<&str>, warn: &mut dyn FnMut(AppError)) -> Result<String> {
    // Check this first, so an invalid name is an error instead of moving on to the next provider.
    let flag = flag.map(without_extension);
    if let Some(name) = flag.filter(|name| !is_valid(name)) {
        return Err(diagnostic!(
            code = "vscode_worktrees::name::invalid",
            help = "choose a different -w name",
            "the -w name {name:?} isn't a valid filename"
        )
        .into());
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
        diagnostic!(
            code = "vscode_worktrees::name::none",
            help = "choose one with -w <name>",
            "couldn't find a name for the new workspace file"
        )
        .into()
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
    use crate::error::value;
    use crate::report;

    struct Fake(Option<&'static str>, bool, u8);

    impl NameProvider for Fake {
        fn name(&self, _: &mut dyn FnMut(AppError)) -> Option<String> {
            self.0.map(str::to_owned)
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
    fn generated(manifest: Option<&str>, flag: Option<&str>) -> (Result<String>, Vec<AppError>) {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("my-repo");
        fs::create_dir(&root).unwrap();
        if let Some(text) = manifest {
            fs::write(root.join("Cargo.toml"), text).unwrap();
        }
        let mut warnings = vec![];
        let name = generate(&root, flag, &mut |error| warnings.push(error));
        (name, warnings)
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
    fn uses_the_flag_then_the_package_then_the_folder() {
        let package = Some("[package]\nname = \"pkg\"\nversion.workspace = true\n[workspace]");
        let name = |text: &str| (Ok(text.to_owned()), vec![]);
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
            assert_eq!(name, Ok("my-repo".into()), "{manifest}");
            assert_eq!(warnings.len(), 1, "{manifest}");
            let warning = value(&warnings[0]);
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
            let warning = generated(Some(manifest), None).1.remove(0);
            let json = value(&warning);
            assert_eq!(json["code"], "vscode_worktrees::name::cargo");
            assert!(json["help"].as_str().unwrap().contains("note: "));
            assert_eq!(json["labels"].as_array().unwrap().len(), 1);
            assert_eq!(
                json["labels"][0]["span"],
                serde_json::json!({ "offset": offset, "length": length })
            );
            if length == 0 {
                let text = report::graphical(&*warning.into_report(), false);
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
            let error = value(&generated(None, Some(flag)).0.expect_err(flag));
            assert_eq!(error["code"], "vscode_worktrees::name::invalid");
            assert!(error["message"].as_str().unwrap().contains("-w"));
            assert!(error["help"].as_str().unwrap().contains("-w"));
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
        let error = value(&generate(Path::new("/"), None, &mut |_| {}).unwrap_err());
        assert_eq!(error["code"], "vscode_worktrees::name::none");
        assert!(error["help"].as_str().unwrap().contains("-w <name>"));
    }
}
