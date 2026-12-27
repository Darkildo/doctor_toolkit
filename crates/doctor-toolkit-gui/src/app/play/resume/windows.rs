use super::{Duration, Key, thread};
use std::{cell::Cell, ptr::null_mut};
use windows_sys::Win32::{
    Foundation::{HWND, RECT},
    Graphics::Gdi::*,
    UI::{Input::KeyboardAndMouse::*, WindowsAndMessaging::*},
};

pub(super) struct Window {
    pid: u32,
    current: Cell<HWND>,
}
impl Window {
    pub fn new(pid: u32) -> Option<Self> {
        (pid != 0).then(|| Self {
            pid,
            current: Cell::new(null_mut()),
        })
    }
    fn foreground(&self) -> Option<HWND> {
        let mut pid = 0;
        let mut rect = RECT::default();
        // SAFETY: HWND is a borrowed OS handle. Out parameters live for the call.
        unsafe {
            let w = GetForegroundWindow();
            if w.is_null()
                || (!self.current.get().is_null() && self.current.get() != w)
                || GetWindowThreadProcessId(w, &mut pid) == 0
                || self.pid != pid
                || GetClientRect(w, &mut rect) == 0
                || (rect.right, rect.bottom) != (1024, 768)
            {
                return None;
            }
            Some(w)
        }
    }
    pub fn frame(&self) -> Option<Vec<u8>> {
        let w = self.foreground()?;
        let mut frame = vec![0u8; 1024 * 768 * 4];
        let mut info = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: 1024,
                biHeight: -768,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB,
                ..Default::default()
            },
            ..Default::default()
        };
        // SAFETY: copy the client DC into a compatible memory DC. Deselect
        // before GetDIBits. Buffer and header agree on width, height and bpp.
        unsafe {
            let src = GetDC(w);
            if src.is_null() {
                return None;
            }
            let dc = CreateCompatibleDC(src);
            let image = CreateCompatibleBitmap(src, 1024, 768);
            let mut ok = false;
            if !dc.is_null() && !image.is_null() {
                let old = SelectObject(dc, image);
                if !old.is_null() {
                    let copied = BitBlt(dc, 0, 0, 1024, 768, src, 0, 0, SRCCOPY) != 0;
                    SelectObject(dc, old);
                    ok = copied
                        && GetDIBits(
                            dc,
                            image,
                            0,
                            768,
                            frame.as_mut_ptr().cast(),
                            &mut info,
                            DIB_RGB_COLORS,
                        ) == 768;
                }
            }
            if !image.is_null() {
                DeleteObject(image);
            }
            if !dc.is_null() {
                DeleteDC(dc);
            }
            ReleaseDC(w, src);
            if !ok {
                return None;
            }
        }
        self.current.set(w);
        Some(frame)
    }
    pub fn press(&self, key: Key) -> Option<()> {
        let (scan, extended) = match key {
            Key::Enter => (0x1c, 0),
            Key::Up => (0x48, KEYEVENTF_EXTENDEDKEY),
            Key::Down => (0x50, KEYEVENTF_EXTENDEDKEY),
        };
        let send = |flags| {
            let input = INPUT {
                r#type: INPUT_KEYBOARD,
                Anonymous: INPUT_0 {
                    ki: KEYBDINPUT {
                        wScan: scan,
                        dwFlags: KEYEVENTF_SCANCODE | extended | flags,
                        ..Default::default()
                    },
                },
            };
            // SAFETY: one initialized keyboard event and its ABI size.
            unsafe { SendInput(1, &input, size_of::<INPUT>() as i32) == 1 }
        };
        // SAFETY: virtual key indices, no pointers.
        if (1..=254).any(|v| unsafe { GetAsyncKeyState(v) < 0 }) {
            return None;
        }
        self.foreground()?;
        if !send(0) {
            return None;
        }
        thread::sleep(Duration::from_millis(95));
        send(KEYEVENTF_KEYUP).then_some(())
    }
}
