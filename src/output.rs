//! What `vscode-worktrees` tells the user.

#[derive(Clone, Debug, PartialEq)]
pub enum Line {
    Info(String),
    Warning(String),
}

/// Why `vscode-worktrees` stopped. Both exit with a failure code.
#[derive(Debug, PartialEq)]
pub enum Stop {
    Error(String),
    Warning(String),
}

impl From<String> for Stop {
    fn from(error: String) -> Stop {
        Stop::Error(error)
    }
}

/// Prints normal output to stdout, and warnings to stderr.
pub fn print(line: &Line) {
    match line {
        Line::Info(text) => anstream::println!("{text}"),
        Line::Warning(text) => print_warning(text),
    }
}

pub fn print_stop(stop: &Stop) {
    match stop {
        Stop::Error(text) => anstream::eprintln!("\x1b[1;31merror:\x1b[0m {text}"),
        Stop::Warning(text) => print_warning(text),
    }
}

/// `anstream` removes the colour if stderr isn't a terminal, or if `NO_COLOR` is set.
fn print_warning(text: &str) {
    anstream::eprintln!("\x1b[1;33mwarning:\x1b[0m {text}");
}
