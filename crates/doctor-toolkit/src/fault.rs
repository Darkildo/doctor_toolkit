//! Tests: a failure, or the death of the program, at any step that changes
//! the disk.
//!
//! The functions that write files ([`crate::atomic`], [`crate::game::GameWrite`])
//! pass a [`point`] before each step that changes something. A test numbers
//! the points of an operation and lets it fail at each of them, or lets a
//! child process die there ([`KILL_AT`]) without running a destructor, as
//! a power cut would. In a release build a point is nothing.

/// The environment variable that lets a program die at a point: the number
/// of the point, counted from 1 when [`arm_from_env`] is called.
#[cfg(any(test, feature = "testing"))]
pub const KILL_AT: &str = "DOCTOR_TOOLKIT_KILL_AT";
/// The environment variable that stops a program at the point [`KILL_AT`]
/// instead: the path of a file it makes there; it goes on when the file is
/// gone.
#[cfg(any(test, feature = "testing"))]
pub const PAUSE: &str = "DOCTOR_TOOLKIT_PAUSE";
/// The code a program ends with that died at a point.
#[cfg(any(test, feature = "testing"))]
pub const KILLED: i32 = 86;

/// What happens at the points of this thread.
#[cfg(any(test, feature = "testing"))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Plan {
    /// This point fails, the ones after it do not.
    Fail(u64),
    /// This point and all after it fail: the disk is gone.
    FailFrom(u64),
    /// The program ends at this point.
    Kill(u64),
}

#[cfg(any(test, feature = "testing"))]
thread_local! {
    static PLAN: std::cell::Cell<Option<Plan>> = const { std::cell::Cell::new(None) };
    static PASSED: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// Starts counting points anew, with `plan` for them. Returns how many were
/// passed since the last call.
#[cfg(any(test, feature = "testing"))]
pub fn arm(plan: Option<Plan>) -> u64 {
    PLAN.set(plan);
    PASSED.replace(0)
}

/// [`arm`] with the point named by [`KILL_AT`], if it is set.
#[cfg(any(test, feature = "testing"))]
pub fn arm_from_env() {
    let at = std::env::var(KILL_AT).ok().and_then(|n| n.parse().ok());
    arm(at.map(Plan::Kill));
}

/// A step that changes the disk comes next.
#[cfg(any(test, feature = "testing"))]
pub(crate) fn point() -> std::io::Result<()> {
    let number = PASSED.get() + 1;
    PASSED.set(number);
    let fails = match PLAN.get() {
        Some(Plan::Kill(at)) if at == number => {
            let Some(mark) = std::env::var_os(PAUSE) else {
                std::process::exit(KILLED);
            };
            std::fs::write(&mark, b"here")?;
            while std::path::Path::new(&mark).exists() {
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
            false
        }
        Some(Plan::Fail(at)) => at == number,
        Some(Plan::FailFrom(at)) => at <= number,
        _ => false,
    };
    match fails {
        true => Err(std::io::Error::other("a failure made by a test")),
        false => Ok(()),
    }
}

/// A step that changes the disk comes next.
#[cfg(not(any(test, feature = "testing")))]
#[inline(always)]
pub(crate) fn point() -> std::io::Result<()> {
    Ok(())
}
