//! Optional, bounded assistance in the actual game menu. Require successive
//! stable, distinct screens and the launched foreground process before input.
//! No fallback sequence of key presses. No captured frames are stored.
use super::{BrowserApp, Level, Session, tr};
use std::sync::mpsc::{self, Receiver};
use std::thread;
use std::time::{Duration, Instant};

#[cfg(all(unix, not(target_os = "macos")))]
#[path = "resume/x11.rs"]
mod platform;
#[cfg(windows)]
#[path = "resume/windows.rs"]
mod platform;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Target {
    pub index: usize,
    pub rows: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Screen {
    Title,
    Profile(Target),
    Autosave,
    Resume,
    OtherMenu,
    Unknown,
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Key {
    Enter,
    Up,
    Down,
}

#[derive(Default)]
struct Pixels {
    light: usize,
    dark: usize,
    brown: usize,
    orange: usize,
}

fn screen(bgra: &[u8]) -> Screen {
    if bgra.len() != 1024 * 768 * 4 {
        return Screen::Unknown;
    }
    // Probe separate landmarks, including the unselected options around a
    // selected one. Ranges calibrated at 1024×768 with the EN and RU layouts.
    let sample = |left: usize, top: usize, w, h| {
        let mut p = Pixels::default();
        for y in (top..top + h).step_by(3) {
            for x in (left..left + w).step_by(3) {
                let i = (y * 1024 + x) * 4;
                let (r, g, b) = (bgra[i + 2], bgra[i + 1], bgra[i]);
                if r >= 135 && b > 110 && r.abs_diff(g) < 24 {
                    p.light += 1;
                } else if r < 50 && g < 45 && b < 40 {
                    p.dark += 1;
                } else if (85..=170).contains(&r) && (26..110).contains(&g) && b < 25 {
                    p.brown += 1;
                } else if r >= 171 && g >= 55 && b < 50 {
                    p.orange += 1;
                }
            }
        }
        p
    };
    let corner = sample(29, 17, 134, 60);
    if corner.brown > 860
        && sample(619, 448, 270, 99).light > 950
        && sample(695, 585, 218, 36).light > 160
    {
        return Screen::Title;
    }
    let lower = sample(108, 498, 202, 56);
    if corner.light > 860 && lower.light > 200 && lower.dark > 760 {
        let resume = sample(108, 245, 219, 28);
        let online = sample(108, 282, 140, 28);
        let new_game = sample(108, 318, 140, 28);
        return if resume.brown > 95
            && resume.light == 0
            && resume.dark > 430
            && online.light > 45
            && online.brown == 0
            && new_game.light > 45
            && new_game.brown == 0
        {
            Screen::Resume
        } else {
            Screen::OtherMenu
        };
    }
    if corner.dark < 850 {
        return Screen::Unknown;
    }
    let icon = sample(495, 450, 60, 61);
    let button = sample(450, 578, 138, 26);
    if icon.dark > 125
        && icon.light > 75
        && button.orange > 250
        && button.brown > 35
        && sample(304, 330, 429, 52).dark > 220
    {
        return Screen::Autosave;
    }
    let buttons = sample(425, 554, 298, 23);
    let header = sample(394, 172, 198, 28);
    if header.dark > 45
        && header.orange > 400
        && buttons.dark > 50
        && buttons.orange > 380
        && sample(407, 330, 165, 27).orange > 480
    {
        let a = sample(407, 262, 165, 27);
        let b = sample(407, 296, 165, 27);
        let selection = match (a.light > 16, b.light > 16, a.brown > 12, b.brown > 12) {
            (true, false, false, false) if b.orange > 480 => Some((0, 1)),
            (true, false, false, true) => Some((0, 2)),
            (false, true, true, false) => Some((1, 2)),
            _ => None,
        };
        if let Some((index, rows)) = selection {
            return Screen::Profile(Target { index, rows });
        }
    }
    Screen::Unknown
}

#[derive(Debug, Default, PartialEq)]
enum Stage {
    #[default]
    Title,
    Profile,
    VerifyRow,
    Autosave,
    Resume,
    Done,
}
impl Stage {
    // One navigation key at most. Verify the resulting highlight independently.
    fn advance(&mut self, expected: Target, seen: Screen) -> Result<Option<Key>, ()> {
        use Screen::*;
        let (next, key) = match (&self, seen) {
            (Self::Title, Title) => (Self::Profile, Key::Enter),
            (Self::Profile | Self::VerifyRow, Profile(row)) if row == expected => {
                (Self::Autosave, Key::Enter)
            }
            (Self::Profile, Profile(row)) if row.rows == 2 && expected.rows == 2 => (
                Self::VerifyRow,
                if expected.index == 0 {
                    Key::Up
                } else {
                    Key::Down
                },
            ),
            (Self::Autosave, Autosave) => (Self::Resume, Key::Enter),
            (Self::Resume, Resume) => (Self::Done, Key::Enter),
            (_, Unknown)
            | (Self::Profile, Title)
            | (Self::VerifyRow, Profile(_))
            | (Self::Autosave, Profile(_))
            | (Self::Resume, Autosave) => return Ok(None),
            _ => return Err(()),
        };
        *self = next;
        Ok(Some(key))
    }
}

pub(super) struct Watch {
    result: Receiver<bool>,
    _cancel: mpsc::Sender<()>,
}

fn run(pid: u32, target: Target, stop: Receiver<()>) -> Option<()> {
    #[cfg(target_os = "macos")]
    return None;
    #[cfg(not(target_os = "macos"))]
    {
        let window = platform::Window::new(pid)?;
        let mut stage = Stage::Title;
        let mut previous = Screen::Unknown;
        let deadline = Instant::now() + Duration::from_secs(180);
        let mut active = false;
        while Instant::now() < deadline {
            if !matches!(
                stop.recv_timeout(Duration::from_millis(160)),
                Err(mpsc::RecvTimeoutError::Timeout)
            ) {
                return None;
            }
            let Some(frame) = window.frame() else {
                if active {
                    return None;
                }
                continue;
            };
            let current = screen(&frame);
            if current == previous
                && let Some(key) = stage.advance(target, current).ok()?
            {
                active = true;
                if !matches!(stop.try_recv(), Err(mpsc::TryRecvError::Empty)) {
                    return None;
                }
                window.press(key)?;
                if stage == Stage::Done {
                    return Some(());
                }
                previous = Screen::Unknown;
            } else {
                previous = current;
            }
        }
        None
    }
}

impl BrowserApp {
    pub(super) fn start_resume(&mut self, target: Target) {
        let Some(pid) = self
            .play
            .session
            .as_ref()
            .and_then(|l| l.session.as_ref())
            .and_then(Session::pid)
        else {
            self.notify(Level::Warning, tr("story.fallback").into());
            return;
        };
        let (tx, result) = mpsc::channel();
        let (cancel, stop) = mpsc::channel();
        thread::spawn(move || {
            let _ = tx.send(run(pid, target, stop).is_some());
        });
        self.play.resume = Some(Watch {
            result,
            _cancel: cancel,
        });
        self.notify(Level::Info, tr("story.wait").into());
    }
    pub(super) fn poll_resume(&mut self) {
        if let Some(watch) = &self.play.resume {
            let sent = match watch.result.try_recv() {
                Err(mpsc::TryRecvError::Empty) => return,
                Ok(sent) => sent,
                Err(_) => false,
            };
            self.play.resume = None;
            if sent {
                self.notify(Level::Info, tr("story.sent").into())
            } else {
                self.notify(Level::Warning, tr("story.fallback").into())
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_a_verified_sequence_can_continue() {
        let first = Target { index: 0, rows: 2 };
        let second = Target { index: 1, rows: 2 };
        let mut stage = Stage::Title;
        assert!(stage.advance(second, Screen::Resume).is_err());
        assert_eq!(stage.advance(second, Screen::Unknown), Ok(None));
        assert_eq!(stage.advance(second, Screen::Title), Ok(Some(Key::Enter)));
        assert_eq!(stage.advance(second, Screen::Title), Ok(None));
        assert!(
            stage
                .advance(second, Screen::Profile(Target { index: 0, rows: 1 }))
                .is_err()
        );
        assert_eq!(
            stage.advance(second, Screen::Profile(first)),
            Ok(Some(Key::Down))
        );
        assert_eq!(stage.advance(second, Screen::Profile(first)), Ok(None));
        assert_eq!(
            stage.advance(second, Screen::Profile(second)),
            Ok(Some(Key::Enter))
        );
        assert!(stage.advance(second, Screen::Resume).is_err());
        assert_eq!(
            stage.advance(second, Screen::Autosave),
            Ok(Some(Key::Enter))
        );
        assert!(stage.advance(second, Screen::OtherMenu).is_err());
        assert_eq!(stage.advance(second, Screen::Resume), Ok(Some(Key::Enter)));
        assert_eq!(stage, Stage::Done);
        assert!(stage.advance(second, Screen::Resume).is_err());
        for v in [0, 127, 255] {
            assert_eq!(screen(&vec![v; 1024 * 768 * 4]), Screen::Unknown);
        }
    }

    #[test]
    #[ignore = "requires local EN/RU game captures from the isolated test account"]
    fn captured_screens() {
        let root = std::path::PathBuf::from(std::env::var_os("GF2_MENU_FIXTURES").unwrap());
        for (path, expected) in [
            ("resume/initial", Screen::Unknown),
            ("resume/s5", Screen::Title),
            ("resume/s6", Screen::Profile(Target { index: 0, rows: 1 })),
            ("resume/s7", Screen::Autosave),
            ("resume/s8", Screen::Resume),
            ("ru/title", Screen::Title),
            ("ru/profiles", Screen::Profile(Target { index: 0, rows: 1 })),
            ("ru/autosave", Screen::Autosave),
            ("ru/menu", Screen::OtherMenu),
            ("ru2/result", Screen::Resume),
            ("profiles/negative", Screen::OtherMenu),
            ("profiles/new-game2", Screen::OtherMenu),
            (
                "profiles/switch1",
                Screen::Profile(Target { index: 0, rows: 2 }),
            ),
            (
                "profiles/switch2",
                Screen::Profile(Target { index: 1, rows: 2 }),
            ),
        ] {
            let bytes = std::fs::read(root.join(format!("{path}.png"))).unwrap();
            let (_, _, mut rgba) = doctor_toolkit::resource::pixels::decode_png(&bytes).unwrap();
            for pixel in rgba.chunks_exact_mut(4) {
                pixel.swap(0, 2);
            }
            assert_eq!(screen(&rgba), expected, "{path}");
        }
    }
}

#[test]
#[cfg(target_os = "linux")]
#[ignore = "interactive test on a dedicated X11 display with an isolated Wine game"]
fn isolated_x11_menu() {
    let pid = std::env::var("GF2_TEST_GAME_PID").unwrap().parse().unwrap();
    let rows = std::env::var("GF2_TEST_ROWS")
        .unwrap_or_else(|_| "1".into())
        .parse()
        .unwrap();
    let index = std::env::var("GF2_TEST_ROW")
        .unwrap_or_else(|_| "0".into())
        .parse()
        .unwrap();
    assert!(matches!(rows, 1 | 2) && index < rows);
    let (_cancel, stop) = mpsc::channel();
    assert!(run(pid, Target { index, rows }, stop).is_some());
}
