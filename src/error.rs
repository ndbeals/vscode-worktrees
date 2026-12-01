//! Errors and warnings that keep all their details.

use std::borrow::Borrow;
use std::error::Error;
use std::fmt::{self, Debug, Display};
use std::sync::Arc;

use miette::{Diagnostic, LabeledSpan, Report, Severity, SourceCode};

use crate::report;

pub type Result<T> = std::result::Result<T, AppError>;

type Source = Arc<dyn Error + Send + Sync>;

/// An error or a warning. Adding to it never hides what it already has.
///
/// It doesn't implement `Error` or `Diagnostic`, because then the conversion from any diagnostic
/// wouldn't compile, and `context` would treat it like any other error.
#[derive(Clone)]
pub struct AppError {
    message: String,
    source: Option<Source>,
    code: Option<String>,
    /// Only what was added. A kept diagnostic has its own.
    help: Vec<String>,
    severity: Option<Severity>,
    /// The diagnostic this was made from, for everything that isn't set here.
    kept: Option<Arc<dyn Diagnostic + Send + Sync>>,
}

impl AppError {
    pub fn new(message: impl Into<String>) -> AppError {
        AppError {
            message: message.into(),
            source: None,
            code: None,
            help: Vec::new(),
            severity: None,
            kept: None,
        }
    }

    /// Uses the error's text as the message, and its sources as the causes.
    pub fn from_error(error: impl Error + Send + Sync + 'static) -> AppError {
        let error = Arc::new(error);
        AppError {
            source: source_of(&error),
            ..AppError::new(error.to_string())
        }
    }

    /// Adds a cause. This is only for errors made with `new`, because it replaces any others.
    pub fn with_source(mut self, source: impl Error + Send + Sync + 'static) -> AppError {
        self.source = Some(Arc::new(source));
        self
    }

    /// Replaces the message. The old one becomes the first cause.
    pub fn context(mut self, message: impl Into<String>) -> AppError {
        let layer = Layer {
            message: std::mem::replace(&mut self.message, message.into()),
            source: self.source.take(),
        };
        self.source = Some(Arc::new(layer));
        self
    }

    pub fn code(mut self, code: impl Into<String>) -> AppError {
        self.code = Some(code.into());
        self
    }

    /// Adds a line to the help.
    pub fn suggestion(mut self, tip: impl Into<String>) -> AppError {
        self.help.push(tip.into());
        self
    }

    /// Adds a line to the help that starts with `note: `.
    pub fn note(self, text: impl Display) -> AppError {
        self.suggestion(format!("note: {text}"))
    }

    pub fn severity(mut self, severity: Severity) -> AppError {
        self.severity = Some(severity);
        self
    }

    pub fn into_report(self) -> Report {
        Report::new(View(self))
    }

    /// Its JSON report, on one line.
    pub fn to_json(&self) -> String {
        report::json(&View(self))
    }
}

/// Writes its JSON report, which has all its details.
impl Debug for AppError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.to_json())
    }
}

/// Compares JSON reports, because most errors can't be compared.
impl PartialEq for AppError {
    fn eq(&self, other: &AppError) -> bool {
        self.to_json() == other.to_json()
    }
}

impl<D: Diagnostic + Send + Sync + 'static> From<D> for AppError {
    fn from(diagnostic: D) -> AppError {
        let diagnostic = Arc::new(diagnostic);
        AppError {
            source: source_of(&diagnostic),
            kept: Some(diagnostic.clone()),
            ..AppError::new(diagnostic.to_string())
        }
    }
}

/// An older message, moved down by `context`.
#[derive(Debug)]
struct Layer {
    message: String,
    source: Option<Source>,
}

impl Display for Layer {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl Error for Layer {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        as_error(self.source.as_ref())
    }
}

/// Stands for the source of the error it holds, because the source itself can only be borrowed.
#[derive(Debug)]
struct SourceOf<E>(Arc<E>);

impl<E: Error> Display for SourceOf<E> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0
            .source()
            .map_or(Ok(()), |source| write!(f, "{source}"))
    }
}

impl<E: Error> Error for SourceOf<E> {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        self.0.source()?.source()
    }
}

fn source_of<E: Error + Send + Sync + 'static>(error: &Arc<E>) -> Option<Source> {
    error.source()?;
    Some(Arc::new(SourceOf(error.clone())))
}

fn as_error(source: Option<&Source>) -> Option<&(dyn Error + 'static)> {
    source.map(|source| &**source as &(dyn Error + 'static))
}

/// Implements `Error` and `Diagnostic` for an owned or borrowed `AppError`.
struct View<E>(E);

impl<E: Borrow<AppError>> View<E> {
    fn kept(&self) -> Option<&(dyn Diagnostic + Send + Sync)> {
        self.0.borrow().kept.as_deref()
    }
}

impl<E: Borrow<AppError>> Debug for View<E> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        Debug::fmt(self.0.borrow(), f)
    }
}

impl<E: Borrow<AppError>> Display for View<E> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0.borrow().message)
    }
}

impl<E: Borrow<AppError>> Error for View<E> {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        as_error(self.0.borrow().source.as_ref())
    }
}

impl<E: Borrow<AppError>> Diagnostic for View<E> {
    fn code<'a>(&'a self) -> Option<Box<dyn Display + 'a>> {
        match &self.0.borrow().code {
            Some(code) => Some(Box::new(code)),
            None => self.kept()?.code(),
        }
    }

    fn severity(&self) -> Option<Severity> {
        let own = self.0.borrow().severity;
        own.or_else(|| self.kept()?.severity())
    }

    fn help<'a>(&'a self) -> Option<Box<dyn Display + 'a>> {
        let kept = self.kept().and_then(|kept| kept.help());
        let mut lines: Vec<_> = kept.iter().map(ToString::to_string).collect();
        lines.extend_from_slice(&self.0.borrow().help);
        (!lines.is_empty()).then(|| Box::new(lines.join("\n")) as Box<dyn Display>)
    }

    fn url<'a>(&'a self) -> Option<Box<dyn Display + 'a>> {
        self.kept()?.url()
    }

    fn source_code(&self) -> Option<&dyn SourceCode> {
        self.kept()?.source_code()
    }

    fn labels(&self) -> Option<Box<dyn Iterator<Item = LabeledSpan> + '_>> {
        self.kept()?.labels()
    }

    fn related<'a>(&'a self) -> Option<Box<dyn Iterator<Item = &'a dyn Diagnostic> + 'a>> {
        self.kept()?.related()
    }
}

/// Adds context to errors. On an enum diagnostic, call `diagnostic` first. Otherwise, this
/// compiles, but hides the diagnostic's details.
pub trait ContextExt<T> {
    fn context(self, message: impl Into<String>) -> Result<T>;
    fn with_context<M: Into<String>>(self, message: impl FnOnce() -> M) -> Result<T>;
}

impl<T, E: Error + Send + Sync + 'static> ContextExt<T> for std::result::Result<T, E> {
    fn context(self, message: impl Into<String>) -> Result<T> {
        self.with_context(|| message)
    }

    fn with_context<M: Into<String>>(self, message: impl FnOnce() -> M) -> Result<T> {
        self.map_err(|error| AppError::new(message()).with_source(error))
    }
}

impl<T> ContextExt<T> for Result<T> {
    fn context(self, message: impl Into<String>) -> Result<T> {
        self.with_context(|| message)
    }

    fn with_context<M: Into<String>>(self, message: impl FnOnce() -> M) -> Result<T> {
        self.map_err(|error| error.context(message()))
    }
}

/// `AppError`'s own methods, for results.
pub trait AppResultExt<T> {
    fn code(self, code: impl Into<String>) -> Result<T>;
    fn suggestion(self, tip: impl Into<String>) -> Result<T>;
    fn note(self, text: impl Display) -> Result<T>;
}

impl<T> AppResultExt<T> for Result<T> {
    fn code(self, code: impl Into<String>) -> Result<T> {
        self.map_err(|error| error.code(code))
    }

    fn suggestion(self, tip: impl Into<String>) -> Result<T> {
        self.map_err(|error| error.suggestion(tip))
    }

    fn note(self, text: impl Display) -> Result<T> {
        self.map_err(|error| error.note(text))
    }
}

/// Converts diagnostics, keeping everything.
pub trait DiagnosticExt<T> {
    fn diagnostic(self) -> Result<T>;
}

impl<T, D: Diagnostic + Send + Sync + 'static> DiagnosticExt<T> for std::result::Result<T, D> {
    fn diagnostic(self) -> Result<T> {
        self.map_err(AppError::from)
    }
}

/// An error's JSON report, for tests.
#[cfg(test)]
pub fn value(error: &AppError) -> serde_json::Value {
    serde_json::from_str(&error.to_json()).unwrap()
}

#[cfg(test)]
mod tests {
    use std::io;

    use miette::{Diagnostic, NamedSource, Severity, SourceSpan, diagnostic};
    use serde_json::json;

    use super::*;
    use crate::report;

    #[derive(Debug, thiserror::Error, Diagnostic)]
    #[error("f isn't valid")]
    #[diagnostic(
        code(test::parse),
        help("fix it"),
        severity(Warning),
        url("https://example.com")
    )]
    struct ParseFailed {
        #[source_code]
        text: NamedSource<String>,
        #[label("bad")]
        at: SourceSpan,
        #[related]
        related: Vec<miette::MietteDiagnostic>,
        #[source]
        source: io::Error,
    }

    fn parse_error() -> ParseFailed {
        ParseFailed {
            text: NamedSource::new("f", "{ ]".to_owned()),
            at: (2..3).into(),
            related: vec![diagnostic!("related")],
            source: inner(),
        }
    }

    fn inner() -> io::Error {
        io::Error::other("inner")
    }

    #[test]
    fn context_keeps_everything_a_diagnostic_has() {
        let error = Err::<(), _>(parse_error())
            .diagnostic()
            .context("middle")
            .with_context(|| "top")
            .suggestion("tip")
            .note("n")
            .unwrap_err();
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
        for part in [
            "top",
            "middle",
            "f isn't valid",
            "inner",
            "test::parse",
            "fix it",
            "note: n",
            "bad",
        ] {
            assert!(text.contains(part), "lost {part}:\n{text}");
        }
    }

    #[test]
    fn every_kind_of_error_can_be_added_to() {
        let one_off = diagnostic!(code = "x::y", help = "h", severity = Severity::Warning, "m");
        for (error, causes, help, severity) in [
            (AppError::new("m"), &["m"][..], "", "error"),
            (
                AppError::new("m").with_source(inner()),
                &["m", "inner"],
                "",
                "error",
            ),
            (
                parse_error().into(),
                &["f isn't valid", "inner"],
                "fix it\n",
                "warning",
            ),
            (one_off.into(), &["m"], "h\n", "warning"),
        ] {
            let error = error
                .context("top")
                .code("new::code")
                .suggestion("tip")
                .note("n");
            let json = value(&error);
            assert_eq!(json["message"], "top");
            assert_eq!(json["causes"], json!(causes));
            assert_eq!(json["code"], "new::code");
            assert_eq!(json["help"], format!("{help}tip\nnote: n"));
            assert_eq!(json["severity"], severity);

            let text = report::graphical(&*error.into_report(), false);
            let added = ["top", "new::code", "tip", "note: n"];
            for part in causes.iter().chain(&added).copied().chain(help.lines()) {
                assert!(text.contains(part), "lost {part}:\n{text}");
            }
        }
    }

    #[test]
    fn question_mark_keeps_a_diagnostic() {
        fn fails() -> Result<()> {
            Err(parse_error())?
        }
        assert_eq!(value(&fails().unwrap_err()), value(&parse_error().into()));
    }

    #[test]
    fn plain_errors_become_causes() {
        let added = Err::<(), _>(inner()).context("top").unwrap_err();
        let converted = AppError::from_error(inner()).context("top");
        assert_eq!(value(&added)["causes"], json!(["inner"]));
        assert_eq!(value(&added), value(&converted));
    }

    #[test]
    fn severity_can_be_changed() {
        let warning = AppError::new("m").severity(Severity::Warning);
        assert_eq!(value(&warning)["severity"], "warning");
    }

    #[test]
    fn errors_compare_by_report() {
        let error = |cause: &str| AppError::new(cause).context("m");
        assert_eq!(error("a"), error("a").clone());
        assert_ne!(error("a"), error("b"));
    }
}
