//! Ctrl+C of the long commands: the first one cancels the command where it
//! can be ([`doctor_toolkit::work`]), which leaves the game, the workspace
//! and the project as they were; the second one ends the program at once.
//! Other commands end at the first, as any program.

use doctor_toolkit::work::Work;

/// The exit code of a cancelled command, as of a program ended by Ctrl+C.
pub const EXIT_CODE: u8 = 130;

/// Runs `command`; with `long` Ctrl+C cancels it. Returns whether it was
/// cancelled besides what it gave.
pub fn run<T>(
    long: bool,
    command: impl FnOnce() -> anyhow::Result<T>,
) -> (anyhow::Result<T>, bool) {
    let work = Work::new();
    if !long || !listen(&work) {
        return (command(), false);
    }
    let result = work.run(command);
    let cancelled = result.is_err() && work.is_cancelled();
    (result, cancelled)
}

/// Whether Ctrl+C reaches `work` now.
fn listen(work: &Work) -> bool {
    let work = work.clone();
    let mut asked = false;
    ctrlc::set_handler(move || {
        if std::mem::replace(&mut asked, true) {
            std::process::exit(EXIT_CODE.into());
        }
        if work.cancel() {
            eprintln!("\ncancelling… (Ctrl+C again ends at once)");
        } else {
            eprintln!(
                "\ntoo late to cancel: the files are being put in place (Ctrl+C again ends at once)"
            );
        }
    })
    .is_ok()
}
