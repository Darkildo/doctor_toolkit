//! Optional, bounded assistance in the actual game menu. Require successive
//! stable, distinct screens and the launched foreground process before input.
//! No fallback sequence of key presses. No captured frames are stored.
use super::{BrowserApp, Level, Session, tr};
use doctor_toolkit::play::profiles::story::{MAX_ROWS, supported_resolution};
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
    cream: usize,
    dark: usize,
    brown: usize,
    orange: usize,
}

struct Frame {
    bgra: Vec<u8>,
    width: usize,
    height: usize,
}

impl Frame {
    fn screen(&self) -> Screen {
        if !supported_resolution((self.width as u32, self.height as u32))
            || self.bgra.len() != self.width * self.height * 4
        {
            return Screen::Unknown;
        }
        let full = self.probe(self.width);
        let width = (self.height * 4 / 3).min(self.width);
        if width == self.width {
            return full;
        }
        // Title art spans the frame, menu labels use the centred
        // four-thirds canvas. A full-width probe cannot authorize Resume.
        match (full, self.probe(width)) {
            (Screen::Title, Screen::Unknown | Screen::Title) => Screen::Title,
            (Screen::Title, _) | (_, Screen::Title) => Screen::Unknown,
            (Screen::Profile(a), Screen::Profile(b)) if a != b => Screen::Unknown,
            (_, screen) => screen,
        }
    }

    fn probe(&self, width: usize) -> Screen {
        let bgra = &self.bgra;
        let sample = |left: usize, top: usize, w, h| {
            let mut p = Pixels::default();
            for y in (top..top + h).step_by(3) {
                for x in (left..left + w).step_by(3) {
                    let x = (self.width - width) / 2 + (2 * x + 1) * width / 2048;
                    let y = (2 * y + 1) * self.height / 1536;
                    let i = (y * self.width + x) * 4;
                    let (r, g, b) = (bgra[i + 2], bgra[i + 1], bgra[i]);
                    if r >= 135 && b > 110 && r.abs_diff(g) < 24 {
                        p.light += 1;
                    } else if r >= 135 && b > 90 && r.abs_diff(g) < 24 {
                        p.cream += 1;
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
        // Include 1366×768, where pixel rounding shifts the ratio slightly.
        let wide = (self.width * 9).abs_diff(self.height * 16) <= 8;
        let corner = sample(29, 17, 134, 60);
        if (corner.brown > 860
            || (corner.brown > 430
                && corner.brown + corner.dark > 860
                && self.width * 3 > self.height * 4))
            && sample(695, 585, 218, 36).light > 160
            // The Russian 16:9 title sits higher and farther right. Require
            // its dark backing and the lower-right stripe as well as text.
            && (sample(619, 448, 270, 99).light > 950
                || (wide && width == self.width && {
                    let logo = sample(714, 366, 215, 198);
                    logo.light > 900 && logo.dark > 3200 && sample(949, 620, 64, 90).brown > 400
                }))
        {
            return Screen::Title;
        }
        let lower = sample(108, 498, 202, 56);
        if corner.light > 860 && lower.light > 200 && lower.dark > 760 {
            let resume = sample(108, 245, 219, 28);
            let online = sample(108, 282, 140, 28);
            let new_game = sample(108, 318, 140, 28);
            // The selected label pulses between brown and bright orange.
            // Neither shade may be present on either neighbouring action.
            return if resume.brown + resume.orange > 95
                && resume.light == 0
                && resume.dark > 430
                && online.light > 45
                && online.brown + online.orange == 0
                && new_game.light > 45
                && new_game.brown + new_game.orange == 0
            {
                Screen::Resume
            } else {
                Screen::OtherMenu
            };
        }
        if corner.dark < 850 {
            return Screen::Unknown;
        }
        // The spinning autosave icon is anchored to the right edge
        // even when the confirmation panel remains centred.
        let icon = sample(495 + (self.width - width) * 512 / width, 450, 60, 61);
        let button = sample(450, 578, 138, 26);
        // Some 720p arrow pixels are cream. Count this shade only on
        // the spinning icon, with the dark disk and orange surround.
        let cream_arrows = wide
            && width < self.width
            && icon.dark > 145
            && icon.light > 35
            && icon.light + icon.cream > 85
            && (80..145).contains(&icon.orange);
        if icon.dark > 125
            && (icon.light > 75 || cream_arrows)
            && button.orange > 250
            && button.brown > 35
            && sample(304, 330, 429, 52).dark > 220
        {
            return Screen::Autosave;
        }
        let buttons = sample(425, 554, 298, 23);
        let header = sample(394, 172, 198, 28);
        if header.dark > 45 && header.orange > 400 && buttons.dark > 50 && buttons.orange > 380 {
            let mut selected = None;
            let mut rows = 0;
            // Look for an unbroken run of names and exactly one highlight.
            // Blank trailing slots also exclude a longer list than expected.
            for n in 0..=MAX_ROWS {
                let row = sample(407, 262 + 32 * n, 165, 27);
                // On the 16:9 panel the portrait casts a shadow into the
                // last 24 px of the empty overflow slot. Ignore only that
                // edge after a blank row, never a centred name or a sixth
                // row following five consecutive profiles.
                if wide
                    && width < self.width
                    && n == MAX_ROWS
                    && rows < n
                    && row.orange > 450
                    && row.light == 0
                    && row.dark == 0
                    && row.brown > 12
                    && sample(407, 262 + 32 * n, 141, 27).brown == 0
                {
                    continue;
                }
                match (row.light > 16, row.brown > 12) {
                    (true, false) if n == rows && selected.is_none() => {
                        selected = Some(n);
                        rows += 1;
                    }
                    (false, true) if n == rows => rows += 1,
                    (false, false) if row.orange > 450 => {}
                    _ => return Screen::Unknown,
                }
            }
            if let Some(index) = selected
                && rows <= MAX_ROWS
            {
                return Screen::Profile(Target { index, rows });
            }
        }
        Screen::Unknown
    }
}

#[derive(Debug, Default, PartialEq)]
enum Stage {
    #[default]
    Title,
    Profile,
    VerifyRow(usize),
    Autosave,
    Resume,
    Done,
}
impl Stage {
    // Confirm each individual movement. A skipped row cancels assistance.
    fn advance(&mut self, expected: Target, seen: Screen) -> Result<Option<Key>, ()> {
        use Screen::*;
        let (next, key) = match (&self, seen) {
            (Self::Title, Title) => (Self::Profile, Key::Enter),
            (Self::Profile | Self::VerifyRow(_), Profile(row))
                if row.rows == expected.rows
                    && expected.rows <= MAX_ROWS
                    && expected.index < expected.rows
                    && row.index < row.rows =>
            {
                if let Self::VerifyRow(previous) = *self {
                    if row.index == previous {
                        return Ok(None);
                    }
                    if previous.abs_diff(row.index) != 1
                        || row.index.abs_diff(expected.index) >= previous.abs_diff(expected.index)
                    {
                        return Err(());
                    }
                }
                if row == expected {
                    (Self::Autosave, Key::Enter)
                } else {
                    (
                        Self::VerifyRow(row.index),
                        if row.index > expected.index {
                            Key::Up
                        } else {
                            Key::Down
                        },
                    )
                }
            }
            (Self::Autosave, Autosave) => (Self::Resume, Key::Enter),
            (Self::Resume, Resume) => (Self::Done, Key::Enter),
            (Self::Autosave, Profile(row)) if row == expected => return Ok(None),
            (_, Unknown) | (Self::Profile, Title) | (Self::Resume, Autosave) => return Ok(None),
            _ => return Err(()),
        };
        *self = next;
        Ok(Some(key))
    }
}

pub(super) struct Watch {
    result: Receiver<Option<Instant>>,
    sent_at: Option<Instant>,
    _cancel: mpsc::Sender<()>,
}

#[derive(Debug, PartialEq)]
enum Feedback {
    Stopped,
    Sent,
    InGame,
}

impl Watch {
    fn feedback(
        &mut self,
        now: Instant,
        live: impl FnOnce(Instant) -> Option<bool>,
    ) -> Option<Feedback> {
        let sent = match self.sent_at {
            Some(sent) => sent,
            None => match self.result.try_recv() {
                Ok(Some(sent)) => *self.sent_at.insert(sent),
                Err(mpsc::TryRecvError::Empty) => return None,
                _ => return Some(Feedback::Stopped),
            },
        };
        // Loading can interrupt capture or briefly show another menu. Only
        // Live can confirm a player in the world. Never retry a sent Enter.
        match live(sent) {
            Some(true) => Some(Feedback::InGame),
            Some(false) if now.saturating_duration_since(sent) < Duration::from_secs(15) => None,
            _ => Some(Feedback::Sent),
        }
    }
}

fn run(pid: u32, target: Target, stop: Receiver<()>) -> Option<Instant> {
    #[cfg(target_os = "macos")]
    return None;
    #[cfg(not(target_os = "macos"))]
    {
        let window = platform::Window::new(pid)?;
        let mut stage = Stage::Title;
        let mut previous = Screen::Unknown;
        let deadline = Instant::now() + Duration::from_secs(180);
        let mut active = false;
        let mut size = None;
        let mut last_input = Instant::now();
        let mut stable_since = Instant::now();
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
            // Before the title there may be a language chooser or videos.
            // Once active, refuse a resized window or stalled transition.
            let dimensions = (frame.width, frame.height);
            if active
                && (size != Some(dimensions) || last_input.elapsed() > Duration::from_secs(15))
            {
                return None;
            }
            if size != Some(dimensions) {
                previous = Screen::Unknown;
            }
            size = Some(dimensions);
            let current = frame.screen();
            // The game draws Resume during its entrance animation, well
            // before it accepts Enter. Recheck focus and selection every
            // frame throughout that transition. Never retry a sent key.
            if current != previous {
                stable_since = Instant::now();
            }
            if current == previous
                && (current != Screen::Resume
                    || stable_since.elapsed() >= Duration::from_millis(1500))
                && let Some(key) = stage.advance(target, current).ok()?
            {
                active = true;
                if !matches!(stop.try_recv(), Err(mpsc::TryRecvError::Empty)) {
                    return None;
                }
                window.press(key)?;
                last_input = Instant::now();
                if stage == Stage::Done {
                    return Some(last_input);
                }
                stable_since = last_input;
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
            let _ = tx.send(run(pid, target, stop));
        });
        self.play.resume = Some(Watch {
            result,
            sent_at: None,
            _cancel: cancel,
        });
        self.notify(Level::Info, tr("story.wait").into());
    }
    pub(super) fn poll_resume(&mut self) {
        let Some(watch) = &mut self.play.resume else {
            return;
        };
        let Some(feedback) =
            watch.feedback(Instant::now(), |sent| self.play.live.in_game_since(sent))
        else {
            return;
        };
        self.play.resume = None;
        let (level, key) = match feedback {
            Feedback::Stopped => (Level::Warning, "story.fallback"),
            Feedback::Sent => (Level::Info, "story.sent"),
            Feedback::InGame => (Level::Info, "story.in_game"),
        };
        self.notify(level, tr(key).into());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn sent_enter_is_never_a_failed_launch_or_proof_of_loading() {
        let (tx, result) = mpsc::channel();
        let mut watch = Watch {
            result,
            sent_at: None,
            _cancel: mpsc::channel().0,
        };
        let now = Instant::now();
        assert_eq!(watch.feedback(now, |_| Some(true)), None);
        tx.send(None).unwrap();
        assert_eq!(watch.feedback(now, |_| Some(true)), Some(Feedback::Stopped));
        tx.send(Some(now)).unwrap();
        drop(tx);
        assert_eq!(watch.feedback(now, |_| Some(false)), None);
        assert_eq!(watch.feedback(now, |_| None), Some(Feedback::Sent));
        assert_eq!(
            watch.feedback(now + Duration::from_secs(15), |_| Some(false)),
            Some(Feedback::Sent)
        );
        assert_eq!(
            watch.feedback(now, |sent| Some(sent == now)),
            Some(Feedback::InGame)
        );
        for code in ["en", "ru"] {
            let table = doctor_toolkit_mods::i18n::table(code).unwrap();
            for key in ["story.in_game", "story.sent", "story.fallback"] {
                assert!(!table.strings[key].is_empty());
            }
        }
    }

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
        assert!(stage.advance(second, Screen::Profile(first)).is_err());
        assert_eq!(
            stage.advance(second, Screen::Autosave),
            Ok(Some(Key::Enter))
        );
        assert!(stage.advance(second, Screen::OtherMenu).is_err());
        assert_eq!(stage.advance(second, Screen::Resume), Ok(Some(Key::Enter)));
        assert_eq!(stage, Stage::Done);
        assert!(stage.advance(second, Screen::Resume).is_err());
        for v in [0, 127, 255] {
            assert_eq!(
                Frame {
                    bgra: vec![v; 1024 * 768 * 4],
                    width: 1024,
                    height: 768
                }
                .screen(),
                Screen::Unknown
            );
        }
    }

    #[test]
    fn verify_each_step_and_abort_on_skipped_row() {
        let mut stage = Stage::Profile;
        let row = |index| Target { index, rows: 4 };
        assert_eq!(
            stage.advance(row(3), Screen::Profile(row(0))),
            Ok(Some(Key::Down))
        );
        assert_eq!(stage.advance(row(3), Screen::Profile(row(0))), Ok(None));
        assert!(stage.advance(row(3), Screen::Profile(row(3))).is_err());
        assert_eq!(
            stage.advance(row(3), Screen::Profile(row(1))),
            Ok(Some(Key::Down))
        );
        assert!(stage.advance(row(3), Screen::Profile(row(0))).is_err());
        assert_eq!(
            stage.advance(row(3), Screen::Profile(row(2))),
            Ok(Some(Key::Down))
        );
        assert_eq!(
            stage.advance(row(3), Screen::Profile(row(3))),
            Ok(Some(Key::Enter))
        );
        assert!(stage.advance(row(3), Screen::OtherMenu).is_err());
    }

    #[test]
    fn wide_title_needs_the_prompt_and_the_corner_stripe() {
        let mut frame = Frame {
            width: 1280,
            height: 720,
            bgra: vec![0; 1280 * 720 * 4],
        };
        let paint = |f: &mut Frame, x: usize, y: usize, w: usize, h: usize, c: [u8; 4]| {
            for j in y..y + h {
                for i in x..x + w {
                    let p = (j * f.width + i) * 4;
                    f.bgra[p..p + 4].copy_from_slice(&c);
                }
            }
        };
        let brown = [0, 62, 144, 255];
        paint(&mut frame, 0, 0, 150, 100, brown);
        paint(&mut frame, 950, 374, 176, 66, [225; 4]);
        paint(&mut frame, 1185, 575, 90, 100, brown);
        assert_eq!(frame.screen(), Screen::Unknown);
        paint(&mut frame, 900, 551, 113, 20, [180; 4]);
        assert_eq!(frame.screen(), Screen::Title);
        paint(&mut frame, 1185, 575, 90, 100, [0; 4]);
        assert_eq!(frame.screen(), Screen::Unknown);
    }

    #[test]
    fn independently_scaled_windows_reject_ambiguous_highlights() {
        for (width, height) in [(800usize, 600usize), (1280, 720), (1366, 768), (1920, 1080)] {
            let mut frame = Frame {
                width,
                height,
                bgra: vec![0; width * height * 4],
            };
            let paint =
                |frame: &mut Frame, x0: usize, y0: usize, x1: usize, y1: usize, color: [u8; 4]| {
                    for y in y0 * height / 768..y1 * height / 768 {
                        let canvas = height * 4 / 3;
                        let origin = (width - canvas) / 2;
                        for x in origin + x0 * canvas / 1024..origin + x1 * canvas / 1024 {
                            let p = (y * width + x) * 4;
                            frame.bgra[p..p + 4].copy_from_slice(&color);
                        }
                    }
                };
            let (orange, brown, light, dark) =
                ([0, 105, 205, 255], [0, 70, 130, 255], [225; 4], [0; 4]);
            paint(&mut frame, 300, 150, 740, 590, orange);
            paint(&mut frame, 432, 174, 525, 186, dark);
            paint(&mut frame, 458, 556, 550, 569, dark);
            for row in 0..4 {
                paint(
                    &mut frame,
                    465,
                    268 + 32 * row,
                    520,
                    281 + 32 * row,
                    if row == 3 { light } else { brown },
                );
            }
            assert_eq!(
                frame.screen(),
                Screen::Profile(Target { index: 3, rows: 4 })
            );
            let canvas = height * 4 / 3;
            if width > canvas {
                // A shadow beyond the name column after a blank slot is
                // harmless. A sixth name, or a gap before one, is not.
                paint(&mut frame, 555, 422, 564, 449, brown);
                assert_eq!(
                    frame.screen(),
                    Screen::Profile(Target { index: 3, rows: 4 })
                );
                paint(&mut frame, 465, 428, 520, 441, brown);
                assert_eq!(frame.screen(), Screen::Unknown);
                paint(&mut frame, 465, 396, 520, 409, brown);
                assert_eq!(frame.screen(), Screen::Unknown);
                paint(&mut frame, 407, 422, 572, 449, orange);
                assert_eq!(
                    frame.screen(),
                    Screen::Profile(Target { index: 3, rows: 5 })
                );
                paint(&mut frame, 465, 364, 520, 377, brown);
                paint(&mut frame, 465, 396, 520, 409, light);
                assert_eq!(
                    frame.screen(),
                    Screen::Profile(Target { index: 4, rows: 5 })
                );
                paint(&mut frame, 555, 422, 564, 449, brown);
                assert_eq!(
                    frame.screen(),
                    Screen::Unknown,
                    "ambiguous overflow after five names"
                );
                paint(&mut frame, 407, 422, 572, 449, orange);
            }
            paint(&mut frame, 465, 268, 521, 281, light);
            assert_eq!(frame.screen(), Screen::Unknown);

            frame.bgra.fill(0);
            paint(&mut frame, 24, 10, 170, 90, light);
            paint(&mut frame, 110, 498, 175, 530, light);
            paint(&mut frame, 110, 282, 176, 309, light);
            paint(&mut frame, 110, 318, 176, 345, light);
            for shade in [brown, orange] {
                paint(&mut frame, 110, 245, 177, 273, shade);
                assert_eq!(frame.screen(), Screen::Resume);
            }
            paint(&mut frame, 151, 318, 176, 345, orange);
            assert_eq!(frame.screen(), Screen::OtherMenu);

            frame.bgra.fill(0);
            let x = 495 + (width - canvas) * 512 / canvas;
            paint(&mut frame, 300, 310, 745, 610, orange);
            paint(&mut frame, 340, 335, 580, 350, dark);
            paint(&mut frame, x, 450, x + 43, 511, dark);
            paint(&mut frame, x, 450, x + 9, 511, light);
            paint(&mut frame, x + 9, 450, x + 18, 511, [104, 158, 158, 255]);
            assert_eq!(frame.screen(), Screen::Unknown, "no confirm button");
            paint(&mut frame, 450, 578, 480, 604, brown);
            if width > canvas {
                assert_eq!(frame.screen(), Screen::Autosave);
            } else {
                assert_eq!(frame.screen(), Screen::Unknown);
            }
            paint(&mut frame, x, 450, x + 18, 511, light);
            assert_eq!(frame.screen(), Screen::Autosave);
        }
    }

    #[test]
    #[ignore = "requires local EN/RU game captures from the isolated test account"]
    fn captured_screens() {
        let root = std::path::PathBuf::from(std::env::var_os("GF2_MENU_FIXTURES").unwrap());
        for (path, expected) in [
            (
                "v7multi/choice6",
                Screen::Profile(Target { index: 0, rows: 3 }),
            ),
            (
                "v7multi/choice7",
                Screen::Profile(Target { index: 1, rows: 3 }),
            ),
            (
                "v7multi/choice8",
                Screen::Profile(Target { index: 2, rows: 3 }),
            ),
            ("v7menu/lang", Screen::Unknown),
            ("v7menu/start", Screen::Title),
            (
                "v7menu/profiles",
                Screen::Profile(Target { index: 0, rows: 1 }),
            ),
            ("v7menu/autosave", Screen::Autosave),
            ("v7menu/continue", Screen::Resume),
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
            let (w, h, mut rgba) = doctor_toolkit::resource::pixels::decode_png(&bytes).unwrap();
            for pixel in rgba.chunks_exact_mut(4) {
                pixel.swap(0, 2);
            }
            assert_eq!(
                Frame {
                    bgra: rgba,
                    width: w,
                    height: h
                }
                .screen(),
                expected,
                "{path}"
            );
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
    assert!(rows <= MAX_ROWS && index < rows);
    let (_cancel, stop) = mpsc::channel();
    assert!(run(pid, Target { index, rows }, stop).is_some());
}
