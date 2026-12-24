//! The processes of the game on Windows: a job object holds the launched
//! program and everything it starts, also after the program itself ended
//! (a launcher that starts the game and goes). Closing the job — the server
//! ends in whatever way — ends what is in it, as the game goes with its X
//! server on Linux.

use std::io;
use std::mem::{size_of, zeroed};
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::process::Child;
use std::time::{Duration, Instant};

use windows_sys::Win32::Foundation::{HANDLE, HWND, LPARAM};
use windows_sys::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
    JOBOBJECT_BASIC_PROCESS_ID_LIST, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
    JobObjectBasicProcessIdList, JobObjectExtendedLimitInformation, QueryInformationJobObject,
    SetInformationJobObject, TerminateJobObject,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GetWindowThreadProcessId, PostMessageW, WM_CLOSE,
};
use windows_sys::core::BOOL;

/// Process ids asked for at once; the game has a handful.
const MOST: usize = 256;

pub struct Job(OwnedHandle);

impl Job {
    /// Puts `child`, just started, into a job of its own.
    pub fn of(child: &Child) -> io::Result<Self> {
        // SAFETY: plain calls; the handle made is owned right away, and the
        // information structure lives across the call that reads it.
        unsafe {
            let handle = CreateJobObjectW(std::ptr::null(), std::ptr::null());
            if handle.is_null() {
                return Err(io::Error::last_os_error());
            }
            let job = Self(OwnedHandle::from_raw_handle(handle));
            let mut limits: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = zeroed();
            limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
            if SetInformationJobObject(
                handle,
                JobObjectExtendedLimitInformation,
                (&raw const limits).cast(),
                size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
            ) == 0
                || AssignProcessToJobObject(handle, child.as_raw_handle()) == 0
            {
                return Err(io::Error::last_os_error());
            }
            Ok(job)
        }
    }

    fn handle(&self) -> HANDLE {
        self.0.as_raw_handle()
    }

    /// The processes of the job that still run.
    pub fn processes(&self) -> io::Result<Vec<u32>> {
        #[repr(C)]
        struct List {
            head: JOBOBJECT_BASIC_PROCESS_ID_LIST,
            rest: [usize; MOST],
        }
        // SAFETY: the buffer is as long as said, and the count read back is
        // held to what fits into it (the ids start in the head's array).
        unsafe {
            let mut list: List = zeroed();
            if QueryInformationJobObject(
                self.handle(),
                JobObjectBasicProcessIdList,
                (&raw mut list).cast(),
                size_of::<List>() as u32,
                std::ptr::null_mut(),
            ) == 0
            {
                return Err(io::Error::last_os_error());
            }
            let count = (list.head.NumberOfProcessIdsInList as usize).min(MOST);
            let first = (&raw const list)
                .byte_add(std::mem::offset_of!(
                    JOBOBJECT_BASIC_PROCESS_ID_LIST,
                    ProcessIdList
                ))
                .cast::<usize>();
            Ok((0..count).map(|i| first.add(i).read() as u32).collect())
        }
    }

    /// Asks the windows of the job's processes to close.
    pub fn ask_to_close(&self) {
        unsafe extern "system" fn close(window: HWND, pids: LPARAM) -> BOOL {
            // SAFETY: `pids` is the vector below, alive while the windows
            // are gone through.
            unsafe {
                let pids = &*(pids as *const Vec<u32>);
                let mut pid = 0;
                GetWindowThreadProcessId(window, &mut pid);
                if pids.contains(&pid) {
                    PostMessageW(window, WM_CLOSE, 0, 0);
                }
            }
            1
        }
        let pids = self.processes().unwrap_or_default();
        if !pids.is_empty() {
            // SAFETY: see `close`.
            unsafe { EnumWindows(Some(close), (&raw const pids) as LPARAM) };
        }
    }

    /// Ends every process of the job.
    pub fn terminate(&self) -> io::Result<()> {
        // SAFETY: a call on a handle this value owns.
        if unsafe { TerminateJobObject(self.handle(), 1) } == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }

    /// Waits until no process of the job runs, at most `longest`. Returns
    /// whether none does.
    pub fn wait(&self, longest: Duration) -> bool {
        let until = Instant::now() + longest;
        loop {
            if self.processes().is_ok_and(|p| p.is_empty()) {
                return true;
            }
            if Instant::now() >= until {
                return false;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::{Command, Stdio};

    /// A program that starts another one: both end, and only then is the
    /// job said to be empty.
    #[test]
    fn a_job_ends_the_program_and_what_it_started() {
        let mut child = Command::new("cmd")
            .args(["/c", "ping -n 60 127.0.0.1 & echo done"])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .spawn()
            .unwrap();
        let job = Job::of(&child).unwrap();
        let until = Instant::now() + Duration::from_secs(20);
        while job.processes().unwrap().len() < 2 && Instant::now() < until {
            std::thread::sleep(Duration::from_millis(50));
        }
        let running = job.processes().unwrap();
        assert!(running.contains(&child.id()), "{running:?}");
        assert!(running.len() >= 2, "{running:?}");
        job.ask_to_close();
        assert!(!job.wait(Duration::from_millis(300)), "it has no window");
        job.terminate().unwrap();
        assert!(job.wait(Duration::from_secs(10)));
        assert!(!child.wait().unwrap().success());
    }
}
