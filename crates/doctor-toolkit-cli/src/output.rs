//! What the commands print: `out!` (a line) and `out_text!` (text as it is).
//!
//! A reader may stop reading before the command has said everything
//! (`… | head`). The command then goes on without a word: many print what
//! they are about to do before they do it, and an exit at that point would
//! drop the work with exit code 0. A command that only prints and has no end
//! of its own asks [`closed`].
//!
//! The same goes for the messages: `eprintln!` of this program is the one
//! below. That of the standard library panics when nobody reads the errors
//! (`… 2>&1 | head -1`), and the program would end in the middle of its work
//! on a warning.

use std::io::Write as _;
use std::sync::atomic::{AtomicBool, Ordering};

static CLOSED: AtomicBool = AtomicBool::new(false);

/// Prints a line, as `println!`.
macro_rules! out {
    () => { $crate::output::print(format_args!("\n")) };
    ($($arg:tt)*) => {
        $crate::output::print(format_args!("{}\n", format_args!($($arg)*)))
    };
}

/// Prints text, as `print!`.
macro_rules! out_text {
    ($($arg:tt)*) => { $crate::output::print(format_args!($($arg)*)) };
}

/// Prints a line to the errors; nobody reading them is no reason to stop.
macro_rules! eprintln {
    () => { $crate::output::complain(format_args!("\n")) };
    ($($arg:tt)*) => {
        $crate::output::complain(format_args!("{}\n", format_args!($($arg)*)))
    };
}

/// Whether nobody reads the output any more.
pub fn closed() -> bool {
    CLOSED.load(Ordering::Relaxed)
}

pub fn print(text: std::fmt::Arguments<'_>) {
    if closed() {
        return;
    }
    if let Err(error) = std::io::stdout().write_fmt(text) {
        CLOSED.store(true, Ordering::Relaxed);
        if error.kind() != std::io::ErrorKind::BrokenPipe {
            eprintln!("warning: the output cannot be written: {error}");
        }
    }
}

pub fn complain(text: std::fmt::Arguments<'_>) {
    // There is nowhere left to say that this cannot be said.
    let _ = std::io::stderr().write_fmt(text);
}
