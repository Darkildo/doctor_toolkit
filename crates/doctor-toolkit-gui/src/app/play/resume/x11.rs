use super::{Duration, Frame, Key, supported_resolution, thread};
use std::cell::Cell;
use x11rb::{
    connection::Connection,
    protocol::{xproto::*, xtest::ConnectionExt as _},
    rust_connection::RustConnection,
};

pub(super) struct Window {
    conn: RustConnection,
    pid: u32,
    pid_atom: Atom,
    current: Cell<Option<u32>>,
}

impl Window {
    pub fn new(pid: u32) -> Option<Self> {
        let (conn, _) = RustConnection::connect(None).ok()?;
        let pid_atom = conn
            .intern_atom(false, b"_NET_WM_PID")
            .ok()?
            .reply()
            .ok()?
            .atom;
        Some(Self {
            conn,
            pid,
            pid_atom,
            current: Cell::new(None),
        })
    }
    fn foreground(&self) -> Option<(u32, u16, u16)> {
        let conn = &self.conn;
        let w = conn.get_input_focus().ok()?.reply().ok()?.focus;
        if w <= 1 || self.current.get().is_some_and(|id| id != w) {
            return None;
        }
        let pid = conn
            .get_property(false, w, self.pid_atom, AtomEnum::CARDINAL, 0, 1)
            .ok()?
            .reply()
            .ok()?
            .value32()?
            .next()?;
        if pid != self.pid {
            return None;
        }
        let class = conn
            .get_property(false, w, AtomEnum::WM_CLASS, AtomEnum::STRING, 0, 128)
            .ok()?
            .reply()
            .ok()?;
        if !class
            .value
            .split(|&v| v == 0)
            .any(|s| s.eq_ignore_ascii_case(b"godfather2.exe"))
        {
            return None;
        }
        let size = conn.get_geometry(w).ok()?.reply().ok()?;
        if size.depth != 24 || !supported_resolution((size.width.into(), size.height.into())) {
            return None;
        }
        Some((w, size.width, size.height))
    }
    pub fn frame(&self) -> Option<Frame> {
        let (w, width, height) = self.foreground()?;
        let frame = self
            .conn
            .get_image(ImageFormat::Z_PIXMAP, w, 0, 0, width, height, u32::MAX)
            .ok()?
            .reply()
            .ok()?;
        self.current.set(Some(w));
        Some(Frame {
            bgra: frame.data,
            width: width.into(),
            height: height.into(),
        })
    }
    pub fn press(&self, key: Key) -> Option<()> {
        let conn = &self.conn;
        let sym = match key {
            Key::Enter => 0xff0d,
            Key::Up => 0xff52,
            Key::Down => 0xff54,
        };
        let setup = conn.setup();
        let min = setup.min_keycode;
        let map = conn
            .get_keyboard_mapping(min, setup.max_keycode - min + 1)
            .ok()?
            .reply()
            .ok()?;
        let code = min
            + u8::try_from(
                map.keysyms
                    .chunks(usize::from(map.keysyms_per_keycode.max(1)))
                    .position(|row| row[0] == sym)?,
            )
            .ok()?;
        // Never hold the X server during a delay. Keep the final focus check
        // and key-down together; always release even when focus has changed.
        conn.grab_server().ok()?.check().ok()?;
        let sent = (|| {
            self.foreground()?;
            if conn
                .query_keymap()
                .ok()?
                .reply()
                .ok()?
                .keys
                .iter()
                .any(|&v| v != 0)
            {
                return None;
            }
            conn.xtest_fake_input(KEY_PRESS_EVENT, code, x11rb::CURRENT_TIME, 0, 0, 0, 0)
                .ok()?
                .check()
                .ok()
        })();
        conn.ungrab_server().ok()?.check().ok()?;
        sent?;
        thread::sleep(Duration::from_millis(95));
        conn.xtest_fake_input(KEY_RELEASE_EVENT, code, x11rb::CURRENT_TIME, 0, 0, 0, 0)
            .ok()?
            .check()
            .ok()
    }
}
