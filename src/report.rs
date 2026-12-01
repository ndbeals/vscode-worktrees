//! Turning errors and warnings into reports.

use std::fmt::{self, Write};
use std::ops::Range;
use std::path::Path;

use miette::{
    Diagnostic, JSONReportHandler, MietteHandler, MietteHandlerOpts, NamedSource, ReportHandler,
    SourceSpan,
};
use thiserror::Error;

/// A file that couldn't be parsed, pointing to the mistake if its position is known. Each kind of
/// file wraps this in its own error, which adds the code and help.
#[derive(Debug, Error, Diagnostic)]
#[error("couldn't parse {path}")]
pub struct ParseError {
    path: String,
    problem: String,
    #[source_code]
    text: NamedSource<String>,
    #[label("{problem}")]
    mistake: Option<SourceSpan>,
    /// Only without a label, which already shows the problem.
    #[source]
    cause: Option<Problem>,
}

#[derive(Debug, Error)]
#[error("{0}")]
struct Problem(String);

impl ParseError {
    /// `span` is in bytes, from the start of `text`. Only its first line is labelled. An unclosed
    /// bracket's span goes on to the end of the file, and the report would show all of it.
    pub fn new(file: &Path, text: &str, problem: String, span: Option<Range<usize>>) -> ParseError {
        let path = file.display().to_string();
        let span = span.map(|span| {
            let lines = text.get(span.clone()).unwrap_or_default();
            match lines.find(['\r', '\n']) {
                Some(length) if length > 0 => span.start..span.start + length,
                _ => span,
            }
        });
        let mut text = text.to_owned();
        if span.as_ref().is_some_and(|span| span.start >= text.len()) {
            // miette only shows a label that has a character to point to.
            text.push('\n');
        }
        ParseError {
            text: NamedSource::new(&path, text),
            path,
            cause: span.is_none().then(|| Problem(problem.clone())),
            mistake: span.map(SourceSpan::from),
            problem,
        }
    }
}

/// A JSON report on one line, without the final newline.
pub fn json(diagnostic: &dyn Diagnostic) -> String {
    let mut report = String::new();
    // Writing to a `String` can't fail.
    let _ = JSONReportHandler::new().render_report(&mut report, diagnostic);
    // Do this before escaping. An escaped colour code is still one once the JSON is read.
    let report = without_color(&report);

    // The handler doesn't escape every control character. It only writes them inside strings, so
    // they can all be escaped here.
    let mut json = String::with_capacity(report.len());
    for c in report.chars() {
        if c < ' ' {
            let _ = write!(json, "\\u{:04x}", u32::from(c));
        } else {
            json.push(c);
        }
    }
    json
}

/// Removes colour codes, such as any in a path. Other control characters stay.
fn without_color(text: &str) -> String {
    let mut parts = text.split("\x1b[");
    let mut plain = parts.next().unwrap_or_default().to_owned();
    for part in parts {
        // A colour code is `ESC[`, any of these characters, then `m`.
        let rest = part.trim_start_matches(|c| matches!(c, '0'..='?'));
        if let Some(rest) = rest.strip_prefix('m') {
            plain.push_str(rest);
        } else {
            plain.push_str("\x1b[");
            plain.push_str(part);
        }
    }
    plain
}

/// A report for people to read.
pub fn graphical(diagnostic: &dyn Diagnostic, color: bool) -> String {
    let handler = MietteHandlerOpts::new()
        .force_graphical(true)
        .color(color)
        // Wrapping can split a path, which makes it hard to copy.
        .wrap_lines(false)
        .terminal_links(false)
        .build();
    Graphical {
        handler,
        diagnostic,
    }
    .to_string()
}

/// `MietteHandler` can only write to a `Formatter`.
struct Graphical<'a> {
    handler: MietteHandler,
    diagnostic: &'a dyn Diagnostic,
}

impl fmt::Display for Graphical<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.handler.debug(self.diagnostic, f)
    }
}

/// The parsed JSON report, for tests.
#[cfg(test)]
pub fn value(diagnostic: &dyn Diagnostic) -> serde_json::Value {
    serde_json::from_str(&json(diagnostic)).unwrap()
}

#[cfg(test)]
mod tests {
    use miette::diagnostic;

    use super::*;

    #[test]
    fn json_is_always_one_valid_line() {
        let message = format!("a{}b{}c\nd", '\0', '\x1b');
        let json = json(&diagnostic!("{message}"));
        assert!(!json.contains(|c| c < ' '), "{json:?}");
        let value: serde_json::Value = serde_json::from_str(&json).unwrap();
        assert_eq!(value["message"], message);
    }

    #[test]
    fn json_never_has_colour_codes() {
        let red = "\x1b[1;31mred\x1b[0m \x1b[38:5:9mtoo\x1b[m";
        let error = diagnostic!(code = red, help = red, "{red}");
        let value: serde_json::Value = serde_json::from_str(&json(&error)).unwrap();
        for key in ["message", "code", "help"] {
            assert_eq!(value[key], "red too", "{key}");
        }
        let file = Path::new("\x1b[31mf\x1b[0m");
        let error = ParseError::new(file, "text", red.to_owned(), Some(0..1));
        let value: serde_json::Value = serde_json::from_str(&json(&error)).unwrap();
        assert_eq!(value["message"], "couldn't parse f");
        assert_eq!(value["filename"], "f");
        assert_eq!(value["labels"][0]["label"], "red too");
        // This moves the cursor, so it isn't a colour code.
        assert_eq!(without_color("a\x1b[2Ab"), "a\x1b[2Ab");
    }

    #[test]
    fn a_parse_error_without_a_position_keeps_its_problem() {
        let error = ParseError::new(Path::new("f"), "text", "bad".to_owned(), None);
        let json: serde_json::Value = serde_json::from_str(&json(&error)).unwrap();
        assert_eq!(json["labels"], serde_json::json!([]));
        assert_eq!(json["causes"], serde_json::json!(["bad"]));
    }

    #[test]
    fn a_label_at_the_end_is_shown() {
        for text in ["", "a", "a\n", "a\r\n"] {
            let span = text.len()..text.len();
            let error = ParseError::new(Path::new("f"), text, "unclosed".to_owned(), Some(span));
            let shown = graphical(&error, false);
            assert!(shown.contains("unclosed"), "{text:?}:\n{shown}");
        }
    }

    #[test]
    fn colour_is_only_added_when_asked() {
        let error = diagnostic!(code = "a::b", help = "h", "m");
        assert!(graphical(&error, true).contains('\x1b'));
        assert!(!graphical(&error, false).contains('\x1b'));
    }

    #[test]
    fn long_paths_stay_whole() {
        let path = "/a-folder".repeat(23)[..200].to_owned();
        let error = diagnostic!(help = format!("open {path}"), "bad {path}");
        let text = graphical(&error, false);
        assert_eq!(text.matches(&path).count(), 2, "{text}");
    }
}
