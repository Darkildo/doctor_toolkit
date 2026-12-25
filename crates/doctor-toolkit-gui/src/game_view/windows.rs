//! The game's window inside the editor's (Windows).
//!
//! The game starts in a window (`-windowed -resolution W H`, stage 32); once
//! its top-level window appears it becomes a child of the editor's window
//! (`SetParent`, `WS_CHILD` instead of the caption and frame) and is kept
//! over the game tab. When the game exits or the tab closes the window is
//! given back to the desktop.
//!
//! # Who has the mouse and keyboard
//!
//! The game confines the mouse to its window and reads the keyboard through
//! DirectInput without a cooperative level, that is in the background too.
//! It gives both up on `WM_ACTIVATEAPP`, which Windows sends to top-level
//! windows only: inside the editor's window it would keep them for good. So
//! the editor tells it, with messages its window procedure (`0x0069EB50`)
//! answers anyway:
//!
//! - `WM_ACTIVATEAPP` — whether it is the active program (`0x0112A028`).
//!   Its window often becomes a child before it was ever active, and then it
//!   ignores clicks and the devices: the player stands still. The game goes
//!   on either way;
//! - `WM_ENTERMENULOOP` — frees the mouse and ignores the devices, active or
//!   not;
//! - `WM_LBUTTONUP` — takes them, as after a click in its window.
//!
//! While the editor has the input the game's window is disabled: a click on
//! it goes to the editor, which decides ([`super::GameView`]).

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};

use windows_sys::Win32::Foundation::{CloseHandle, HWND, LPARAM};
use windows_sys::Win32::System::Threading::{OpenProcess, PROCESS_TERMINATE, TerminateProcess};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    EnableWindow, GetAsyncKeyState, SetFocus, VK_F1, VK_SHIFT,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    ClipCursor, EnumWindows, GW_OWNER, GWL_STYLE, GetForegroundWindow, GetWindow,
    GetWindowLongPtrW, GetWindowThreadProcessId, IsWindow, IsWindowVisible, MoveWindow,
    PostMessageW, SW_HIDE, SW_SHOW, SetParent, SetWindowLongPtrW, ShowWindow, WM_ACTIVATEAPP,
    WM_CLOSE, WM_ENTERMENULOOP, WM_LBUTTONUP, WS_CAPTION, WS_CHILD, WS_POPUP, WS_THICKFRAME,
};

fn hwnd(handle: isize) -> HWND {
    handle as HWND
}

/// The visible top-level window of one of `pids`, if it has one.
pub fn find_window(pids: &[u32]) -> Option<isize> {
    struct Search<'a> {
        pids: &'a [u32],
        found: Option<isize>,
    }
    unsafe extern "system" fn each(window: HWND, data: LPARAM) -> windows_sys::core::BOOL {
        // SAFETY: `data` is the `Search` passed to EnumWindows below, alive
        // for the whole call.
        let search = unsafe { &mut *(data as *mut Search<'_>) };
        let mut pid = 0u32;
        // SAFETY: plain queries of a window handle given by EnumWindows.
        let visible = unsafe {
            GetWindowThreadProcessId(window, &mut pid);
            IsWindowVisible(window) != 0 && GetWindow(window, GW_OWNER).is_null()
        };
        if visible && search.pids.contains(&pid) {
            search.found = Some(window as isize);
            return 0;
        }
        1
    }
    let mut search = Search { pids, found: None };
    // SAFETY: the callback only reads windows and writes into `search`.
    unsafe {
        EnumWindows(Some(each), &mut search as *mut Search<'_> as LPARAM);
    }
    search.found
}

/// Asks a window to close, as its close button does; whether it got the
/// message (it may still refuse).
pub fn close(window: isize) -> bool {
    // SAFETY: posts a message to a handle; a handle that is no longer valid
    // makes it fail.
    unsafe { PostMessageW(hwnd(window), WM_CLOSE, 0, 0) != 0 }
}

/// Ends process `pid`.
pub fn terminate(pid: u32) {
    // SAFETY: the handle is the one just opened, closed after use.
    unsafe {
        let process = OpenProcess(PROCESS_TERMINATE, 0, pid);
        if !process.is_null() {
            TerminateProcess(process, 1);
            CloseHandle(process);
        }
    }
}

/// The game's window, put inside the editor's.
pub struct Embedded {
    window: isize,
    style: isize,
}

impl Embedded {
    /// Makes `window` a child of `parent`.
    pub fn attach(window: isize, parent: isize) -> Self {
        // SAFETY: Win32 calls on window handles; a handle that is no longer
        // valid makes them fail, nothing else.
        let style = unsafe { GetWindowLongPtrW(hwnd(window), GWL_STYLE) };
        let child =
            (style & !((WS_POPUP | WS_CAPTION | WS_THICKFRAME) as isize)) | WS_CHILD as isize;
        unsafe {
            SetWindowLongPtrW(hwnd(window), GWL_STYLE, child);
            SetParent(hwnd(window), hwnd(parent));
            ShowWindow(hwnd(window), SW_SHOW);
        }
        Self { window, style }
    }

    /// Asks the game to close.
    pub fn close(&self) -> bool {
        close(self.window)
    }

    /// The process of the window, while it exists.
    pub fn pid(&self) -> Option<u32> {
        let mut pid = 0u32;
        // SAFETY: a query of a handle; 0 for one that is no longer valid.
        let thread = unsafe { GetWindowThreadProcessId(hwnd(self.window), &mut pid) };
        (thread != 0 && pid != 0).then_some(pid)
    }

    /// Whether the window still exists.
    pub fn alive(&self) -> bool {
        // SAFETY: a query of a handle.
        unsafe { IsWindow(hwnd(self.window)) != 0 }
    }

    /// Puts the window at `rect` (pixels of the editor's client area), or
    /// hides it while the tab is not shown.
    pub fn place(&self, rect: Option<[i32; 4]>) {
        // SAFETY: as in `attach`.
        unsafe {
            match rect {
                Some([x, y, w, h]) => {
                    MoveWindow(hwnd(self.window), x, y, w.max(1), h.max(1), 1);
                    ShowWindow(hwnd(self.window), SW_SHOW);
                }
                None => {
                    ShowWindow(hwnd(self.window), SW_HIDE);
                }
            }
        }
    }

    /// The game takes the mouse and keyboard.
    pub fn capture(&self) {
        // SAFETY: as in `attach`; the message is one of an ordinary click.
        unsafe {
            EnableWindow(hwnd(self.window), 1);
            SetFocus(hwnd(self.window));
            PostMessageW(hwnd(self.window), WM_ACTIVATEAPP, 1, 0);
            PostMessageW(hwnd(self.window), WM_LBUTTONUP, 0, 0);
        }
    }

    /// Gives the mouse and keyboard back to the editor's window `parent`.
    pub fn release(&self, parent: isize) {
        // SAFETY: as in `attach`; the cursor is freed at once, the game may
        // be busy for seconds.
        unsafe {
            PostMessageW(hwnd(self.window), WM_ENTERMENULOOP, 0, 0);
            PostMessageW(hwnd(self.window), WM_ACTIVATEAPP, 0, 0);
            EnableWindow(hwnd(self.window), 0);
            ClipCursor(std::ptr::null());
            // Not when the user went to another program.
            if GetForegroundWindow() == hwnd(parent) {
                SetFocus(hwnd(parent));
            }
        }
    }
}

/// What the keyboard asks of the tab.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Asked {
    /// Shift+F1.
    Toggle,
    /// Another program came to the front while the game had the input.
    Left,
}

const NOTHING: u8 = 0;
const TOGGLE: u8 = 1;
const LEFT: u8 = 2;

/// Watches Shift+F1 and the window in front while the game runs: with the
/// keyboard in the game's window the editor hears of neither.
pub struct Keys {
    asked: Arc<AtomicU8>,
    captured: Arc<AtomicBool>,
    stop: Arc<AtomicBool>,
}

impl Keys {
    pub fn watch(parent: isize, ctx: egui::Context) -> Self {
        let keys = Self {
            asked: Arc::default(),
            captured: Arc::default(),
            stop: Arc::default(),
        };
        let (asked, captured, stop) = (
            Arc::clone(&keys.asked),
            Arc::clone(&keys.captured),
            Arc::clone(&keys.stop),
        );
        std::thread::spawn(move || {
            let mut was = true;
            while !stop.load(Ordering::Relaxed) {
                // SAFETY: queries without arguments to go wrong.
                let (down, front) = unsafe {
                    (
                        GetAsyncKeyState(i32::from(VK_SHIFT)) < 0
                            && GetAsyncKeyState(i32::from(VK_F1)) < 0,
                        GetForegroundWindow() == hwnd(parent),
                    )
                };
                let ask = if !front && captured.load(Ordering::Relaxed) {
                    LEFT
                } else if front && down && !was {
                    TOGGLE
                } else {
                    NOTHING
                };
                was = down;
                if ask != NOTHING {
                    asked.store(ask, Ordering::Relaxed);
                    ctx.request_repaint();
                }
                std::thread::sleep(std::time::Duration::from_millis(15));
            }
        });
        keys
    }

    /// What was asked since the last call.
    pub fn asked(&self) -> Option<Asked> {
        match self.asked.swap(NOTHING, Ordering::Relaxed) {
            TOGGLE => Some(Asked::Toggle),
            LEFT => Some(Asked::Left),
            _ => None,
        }
    }

    pub fn set_captured(&self, captured: bool) {
        self.captured.store(captured, Ordering::Relaxed);
    }
}

impl Drop for Keys {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

impl Drop for Embedded {
    fn drop(&mut self) {
        if self.alive() {
            // SAFETY: as in `attach`; the window goes back to the desktop.
            unsafe {
                EnableWindow(hwnd(self.window), 1);
                SetParent(hwnd(self.window), std::ptr::null_mut());
                SetWindowLongPtrW(hwnd(self.window), GWL_STYLE, self.style);
                ShowWindow(hwnd(self.window), SW_SHOW);
            }
        }
    }
}
