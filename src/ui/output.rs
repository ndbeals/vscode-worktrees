//! Output settings, and printing.

use std::error::Error;
use std::fmt::{self, Debug, Display};
use std::io::{self, Write};
use std::sync::atomic::{AtomicBool, Ordering};

use anstream::{AutoStream, ColorChoice};
use miette::{Diagnostic, LabeledSpan, Report, Severity, SourceCode};

use crate::ui::event::Event;
use crate::ui::{logging, report};

static JSON: AtomicBool = AtomicBool::new(false);
static QUIET: AtomicBool = AtomicBool::new(false);

/// How to print everything.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Settings {
    pub json: bool,
    /// Hides events.
    pub quiet: bool,
    /// `None` decides for each stream. JSON never has colour.
    pub color: Option<bool>,
}

/// Changes how everything is printed from now on.
pub fn configure(settings: Settings) {
    JSON.store(settings.json, Ordering::Relaxed);
    QUIET.store(settings.quiet, Ordering::Relaxed);
    let choice = match settings.color {
        Some(true) => ColorChoice::Always,
        Some(false) => ColorChoice::Never,
        None => ColorChoice::Auto,
    };
    choice.write_global();
}

/// Prints an event to stdout with a timestamp, unless output is quiet.
pub fn event(event: &Event) {
    #[cfg(test)]
    if captured(|| Line::Event(event.clone())) {
        return;
    }
    if QUIET.load(Ordering::Relaxed) {
        return;
    }
    let time = logging::timestamp();
    if JSON.load(Ordering::Relaxed) {
        write(io::stdout(), &format!("{}\n", event.json(&time)));
    } else {
        let event = event.human();
        write(
            anstream::stdout(),
            &format!("\x1b[2m{time}\x1b[0m {event}\n"),
        );
    }
}

/// Prints a warning to stderr.
pub fn warn(warning: Report) {
    let warning = Warning(warning);
    #[cfg(test)]
    if captured(|| Line::Warning(report::value(&warning))) {
        return;
    }
    print_error(&warning);
}

/// Changes a report's severity, and keeps everything else.
struct Warning(Report);

impl Debug for Warning {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        Debug::fmt(&self.0, f)
    }
}

impl Display for Warning {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        Display::fmt(&self.0, f)
    }
}

impl Error for Warning {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        self.0.source()
    }
}

impl Diagnostic for Warning {
    fn code<'a>(&'a self) -> Option<Box<dyn Display + 'a>> {
        self.0.code()
    }

    fn severity(&self) -> Option<Severity> {
        Some(Severity::Warning)
    }

    fn help<'a>(&'a self) -> Option<Box<dyn Display + 'a>> {
        self.0.help()
    }

    fn url<'a>(&'a self) -> Option<Box<dyn Display + 'a>> {
        self.0.url()
    }

    fn source_code(&self) -> Option<&dyn SourceCode> {
        self.0.source_code()
    }

    fn labels(&self) -> Option<Box<dyn Iterator<Item = LabeledSpan> + '_>> {
        self.0.labels()
    }

    fn related<'a>(&'a self) -> Option<Box<dyn Iterator<Item = &'a dyn Diagnostic> + 'a>> {
        self.0.related()
    }
}

/// What `capture` saves.
#[cfg(test)]
#[derive(Debug, PartialEq)]
pub enum Line {
    Event(Event),
    /// Its JSON report.
    Warning(serde_json::Value),
}

#[cfg(test)]
thread_local! {
    /// `None` outside `capture`.
    static CAPTURED: std::cell::RefCell<Option<Vec<Line>>> = const { std::cell::RefCell::new(None) };
}

/// Saves a line if this thread is in `capture`. Returns whether it did.
#[cfg(test)]
fn captured(line: impl FnOnce() -> Line) -> bool {
    CAPTURED.with_borrow_mut(|lines| lines.as_mut().map(|lines| lines.push(line())).is_some())
}

/// Runs something, and also returns its events and warnings from this thread, in order, instead
/// of printing them.
#[cfg(test)]
pub fn capture<T>(run: impl FnOnce() -> T) -> (T, Vec<Line>) {
    CAPTURED.set(Some(Vec::new()));
    let result = run();
    (result, CAPTURED.take().unwrap())
}

/// The JSON reports of the warnings in `lines`, for tests. Panics if there are any events.
#[cfg(test)]
pub fn warnings(lines: Vec<Line>) -> Vec<serde_json::Value> {
    let warning = |line| match line {
        Line::Warning(warning) => warning,
        Line::Event(event) => panic!("unexpected event: {event:?}"),
    };
    lines.into_iter().map(warning).collect()
}

/// Prints a report to stderr.
pub fn print_error(error: &dyn Diagnostic) {
    let report = render(error);
    if JSON.load(Ordering::Relaxed) {
        // `anstream` can remove characters, not just colour.
        write(io::stderr(), &report);
    } else {
        write(anstream::stderr(), &report);
    }
}

/// Writes all of `text` together. A failed write is ignored, because an output problem, such as a
/// closed stdout, shouldn't stop a sync.
fn write(mut stream: impl Write, text: &str) {
    let _ = stream
        .write_all(text.as_bytes())
        .and_then(|()| stream.flush());
}

/// The report for the current settings, including its final newline.
pub fn render(error: &dyn Diagnostic) -> String {
    let mut report = if JSON.load(Ordering::Relaxed) {
        report::json(error)
    } else {
        let color = uses_color(AutoStream::choice(&io::stderr()));
        report::graphical(error, color)
    };
    if !report.ends_with('\n') {
        report.push('\n');
    }
    report
}

/// Whether a stream with this choice has colour. miette's own rules are different.
fn uses_color(choice: ColorChoice) -> bool {
    choice != ColorChoice::Never
}

#[cfg(test)]
mod tests {
    use miette::{MietteDiagnostic, NamedSource, SourceSpan, diagnostic};

    use super::*;
    use crate::ui::report::value;

    /// Has everything a report can show.
    #[derive(Debug, thiserror::Error, Diagnostic)]
    #[error("f isn't valid")]
    #[diagnostic(code(test::parse), help("fix it"), url("https://example.com"))]
    struct ParseFailed {
        #[source_code]
        text: NamedSource<String>,
        #[label("bad")]
        at: SourceSpan,
        #[related]
        related: Vec<MietteDiagnostic>,
        source: io::Error,
    }

    #[test]
    fn a_warning_only_changes_the_severity() {
        let error = ParseFailed {
            text: NamedSource::new("f", "{ ]".to_owned()),
            at: (2..3).into(),
            related: vec![diagnostic!("related")],
            source: io::Error::other("inner"),
        };
        let mut expected = value(&error);
        assert_eq!(expected["severity"], "error");
        expected["severity"] = "warning".into();
        let ((), lines) = capture(|| warn(error.into()));
        assert_eq!(lines, [Line::Warning(expected)]);
    }
}
