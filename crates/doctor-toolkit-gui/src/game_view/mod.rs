//! The game in a tab of the editor (stage 33).
//!
//! - **Linux** (and other X11 systems): the game runs on an X server of its
//!   own ([`nested`]: Xvfb, or Xephyr in a host window that is never shown);
//!   its frames become a texture of the tab and the keys, buttons and mouse
//!   motion of the tab go to it ([`x11`]).
//! - **Windows**: the game starts in a window, which is put inside the
//!   editor's window over the tab ([`windows`]); input goes to it directly.
//!
//! Either the game or the editor has the mouse and keyboard, never both. A
//! click on the picture or Shift+F1 gives them to the game, Shift+F1 takes
//! them back. On X11 Esc does it too (Shift+Esc sends Esc to the game); on
//! Windows Esc goes to the game.
//!
//! The editor's Play (`app/play.rs`) starts and follows the game; this view
//! draws it and turns input into the game's input ([`keys`]).

pub mod keys;
#[cfg(all(unix, not(target_os = "macos")))]
pub mod nested;
#[cfg(all(windows, target_pointer_width = "64"))]
pub mod windows;
#[cfg(all(unix, not(target_os = "macos")))]
pub mod x11;

use std::collections::BTreeSet;
use std::sync::Arc;

use egui::{
    Color32, ColorImage, Event, Key, Order, Rect, RichText, Sense, TextureHandle, Vec2,
    ViewportCommand,
};

use doctor_toolkit::play::{LaunchPlan, SessionState};
use doctor_toolkit_mods::i18n::tr;

/// How long a button of the tab holds its key in the game.
#[cfg(all(unix, not(target_os = "macos")))]
const TAP_HOLD: std::time::Duration = std::time::Duration::from_millis(700);

/// The keysym of Escape.
#[cfg(all(unix, not(target_os = "macos")))]
const ESCAPE: u32 = 0xff1b;

/// Size of the game's screen when the settings give none.
pub const DEFAULT_SIZE: [u32; 2] = [1280, 720];

/// The line that tells how to take the input back from the game.
const CAPTURED: &str = if cfg!(windows) {
    "gametab.captured_windows"
} else {
    "gametab.captured"
};

/// Takes Shift+F1 out of `events`; whether it was pressed (a held key
/// repeats, that counts once).
fn take_hotkey(events: &mut Vec<Event>) -> bool {
    let mut asked = false;
    events.retain(|event| match event {
        Event::Key {
            key: Key::F1,
            pressed: true,
            repeat,
            modifiers,
            ..
        } if modifiers.shift => {
            asked |= !repeat;
            false
        }
        _ => true,
    });
    asked
}

/// What the buttons of the tab ask the editor to do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    Play,
    Stop,
    Restart,
    Screenshot,
    Options,
}

/// What the editor tells the tab about the game.
pub struct Info {
    /// One line: starting, running, exited…
    pub status: String,
    /// Where the game starts (`Havana, spawn point 3`).
    pub start: String,
    /// Play can start the game now.
    pub can_play: bool,
}

#[cfg(all(unix, not(target_os = "macos")))]
struct Running {
    game: nested::TabGame,
    link: Option<x11::Link>,
    link_error: Option<String>,
}

#[cfg(all(windows, target_pointer_width = "64"))]
struct Running {
    session: doctor_toolkit::play::Session,
    embedded: Option<windows::Embedded>,
    keys: Option<windows::Keys>,
    pids: Vec<u32>,
    closing: Option<Closing>,
}

/// How long the game may take to close its window before it is ended.
#[cfg(any(windows, test))]
const CLOSE_LIMIT: std::time::Duration = std::time::Duration::from_secs(5);

/// A game asked to close (Windows): it gets the time to do so, then its
/// process is ended. A window inside another one has no close button, and a
/// game that does not answer would keep Stop and Restart waiting forever.
#[cfg(any(windows, test))]
#[derive(Debug)]
struct Closing {
    asked: std::time::Instant,
    ended: bool,
}

#[cfg(any(windows, test))]
impl Closing {
    /// `asked`: the window got the message; without a window there is
    /// nothing to wait for.
    fn new(asked: bool, now: std::time::Instant) -> Self {
        Self {
            asked: if asked {
                now
            } else {
                now.checked_sub(CLOSE_LIMIT).unwrap_or(now)
            },
            ended: false,
        }
    }

    /// Whether to end the process now (once).
    fn due(&mut self, now: std::time::Instant) -> bool {
        let due = !self.ended && now.duration_since(self.asked) >= CLOSE_LIMIT;
        self.ended |= due;
        due
    }
}

#[cfg(not(any(
    all(unix, not(target_os = "macos")),
    all(windows, target_pointer_width = "64")
)))]
struct Running {
    session: doctor_toolkit::play::Session,
}

/// The game tab.
#[derive(Default)]
pub struct GameView {
    run: Option<Running>,
    size: [u32; 2],
    texture: Option<TextureHandle>,
    /// Number of the frame in the texture.
    shown: u64,
    /// The frame in the texture (for screenshots).
    frame: Option<Arc<ColorImage>>,
    /// Mouse and keyboard go to the game.
    captured: bool,
    /// Raw mouse motion arrives (else the pointer's motion is used).
    raw_motion: bool,
    /// The pointer was put back in the middle: its next motion is not the user's.
    skip_delta: bool,
    held_keys: BTreeSet<u32>,
    held_buttons: BTreeSet<u8>,
    /// A key pressed by a button of the tab, released at that time.
    tap: Option<(u32, std::time::Instant)>,
    rest: Vec2,
    /// Input taken from egui at the start of the frame, for the game.
    queued: Vec<Event>,
    /// Shift+F1 was pressed: the input changes hands in this frame.
    toggle: bool,
    /// Where the picture was drawn last.
    image: Option<Rect>,
    /// Frame (pass) the tab was drawn in last.
    drawn_pass: u64,
    /// The X server to use instead of the one found (tests).
    #[cfg(all(unix, not(target_os = "macos")))]
    pub server: Option<nested::Server>,
    /// The editor's own window (Windows: the parent of the game's window).
    #[cfg_attr(not(windows), allow(dead_code))]
    pub parent_window: Option<isize>,
}

impl GameView {
    /// Whether the game can be shown in a tab here; the reason when not.
    pub fn available() -> Result<String, String> {
        #[cfg(all(unix, not(target_os = "macos")))]
        {
            nested::Server::find()
                .map(|s| s.name())
                .ok_or_else(|| tr("gametab.no_server").to_owned())
        }
        #[cfg(all(windows, target_pointer_width = "64"))]
        {
            Ok("SetParent".to_owned())
        }
        #[cfg(not(any(
            all(unix, not(target_os = "macos")),
            all(windows, target_pointer_width = "64")
        )))]
        {
            Err(tr("gametab.unsupported").to_owned())
        }
    }

    /// Starts `plan` for the tab with a screen of `size` pixels.
    pub fn start(
        &mut self,
        plan: &LaunchPlan,
        size: [u32; 2],
        ctx: &egui::Context,
    ) -> Result<(), String> {
        self.release(ctx);
        self.size = size;
        self.frame = None;
        self.texture = None;
        self.shown = 0;
        #[cfg(all(unix, not(target_os = "macos")))]
        {
            let server = self
                .server
                .clone()
                .or_else(nested::Server::find)
                .ok_or_else(|| tr("gametab.no_server").to_owned())?;
            let game = nested::TabGame::start(plan, &server, size)?;
            let display = game.display().map(|d| d.name()).unwrap_or_default();
            let (link, link_error) = match x11::Link::connect(&display, ctx) {
                Ok(link) => (Some(link), None),
                Err(e) => (None, Some(e)),
            };
            self.run = Some(Running {
                game,
                link,
                link_error,
            });
        }
        #[cfg(all(windows, target_pointer_width = "64"))]
        {
            let _ = ctx;
            let session = doctor_toolkit::play::Session::start(plan).map_err(|e| e.to_string())?;
            self.run = Some(Running {
                session,
                embedded: None,
                keys: None,
                pids: Vec::new(),
                closing: None,
            });
        }
        #[cfg(not(any(
            all(unix, not(target_os = "macos")),
            all(windows, target_pointer_width = "64")
        )))]
        {
            let _ = ctx;
            let session = doctor_toolkit::play::Session::start(plan).map_err(|e| e.to_string())?;
            self.run = Some(Running { session });
        }
        Ok(())
    }

    /// Whether a game of the tab is followed.
    pub fn is_running(&self) -> bool {
        self.run.is_some()
    }

    /// Whether the game was asked to stop and has not yet.
    pub fn is_stopping(&self) -> bool {
        #[cfg(all(unix, not(target_os = "macos")))]
        {
            self.run.as_ref().is_some_and(|r| r.game.stopping())
        }
        #[cfg(all(windows, target_pointer_width = "64"))]
        {
            self.run.as_ref().is_some_and(|r| r.closing.is_some())
        }
        #[cfg(not(any(
            all(unix, not(target_os = "macos")),
            all(windows, target_pointer_width = "64")
        )))]
        {
            false
        }
    }

    /// The state of the game after a process scan that found `running`;
    /// `None` without a game. Once it exited the tab lets it go.
    pub fn poll(&mut self, running: &[u32], ctx: &egui::Context) -> Option<SessionState> {
        let run = self.run.as_mut()?;
        #[cfg(all(unix, not(target_os = "macos")))]
        let state = {
            if run.link.is_none()
                && let Some(display) = run.game.display()
            {
                match x11::Link::connect(&display.name(), ctx) {
                    Ok(link) => {
                        run.link = Some(link);
                        run.link_error = None;
                    }
                    Err(e) => run.link_error = Some(e),
                }
            }
            run.game.poll(running)
        };
        #[cfg(all(windows, target_pointer_width = "64"))]
        let state = {
            let _ = ctx;
            run.pids = running.to_vec();
            run.pids.extend(run.session.pid());
            run.session.poll(running)
        };
        #[cfg(not(any(
            all(unix, not(target_os = "macos")),
            all(windows, target_pointer_width = "64")
        )))]
        let state = {
            let _ = ctx;
            run.session.poll(running)
        };
        if matches!(state, SessionState::Exited | SessionState::NotStarted(_)) {
            self.release(ctx);
            self.run = None;
        }
        Some(state)
    }

    /// Asks the game to end.
    pub fn stop(&mut self, ctx: &egui::Context) {
        self.release(ctx);
        #[cfg(all(unix, not(target_os = "macos")))]
        if let Some(run) = &mut self.run {
            run.game.stop();
        }
        #[cfg(all(windows, target_pointer_width = "64"))]
        if let Some(run) = &mut self.run
            && run.closing.is_none()
        {
            // `taskkill` without /F asks top-level windows only: the game's
            // is a child of the editor's, so it is asked here.
            let asked = match &run.embedded {
                Some(embedded) => embedded.close(),
                None => windows::find_window(&run.pids).is_some_and(windows::close),
            };
            run.closing = Some(Closing::new(asked, std::time::Instant::now()));
            self.end_closing(ctx);
        }
    }

    /// Ends the process of a game that was asked to close and did not.
    #[cfg(all(windows, target_pointer_width = "64"))]
    fn end_closing(&mut self, ctx: &egui::Context) {
        let Some(run) = &mut self.run else { return };
        let Some(closing) = &mut run.closing else {
            return;
        };
        ctx.request_repaint_after(std::time::Duration::from_millis(200));
        if !closing.due(std::time::Instant::now()) {
            return;
        }
        // The program started here and the owner of the window; the ones the
        // last scan found when there is no window.
        let window = run.embedded.as_ref().and_then(windows::Embedded::pid);
        let mut pids: Vec<u32> = run.session.pid().into_iter().chain(window).collect();
        if window.is_none() {
            pids.extend(&run.pids);
        }
        pids.sort_unstable();
        pids.dedup();
        for pid in pids {
            windows::terminate(pid);
        }
    }

    /// The last frame as RGBA bytes, for a screenshot.
    pub fn screenshot(&self) -> Option<([usize; 2], Vec<u8>)> {
        let frame = self.frame.as_ref()?;
        let rgba = frame
            .pixels
            .iter()
            .flat_map(|c| [c.r(), c.g(), c.b(), 255])
            .collect();
        Some((frame.size, rgba))
    }

    /// Takes the input of this frame away from the editor while the game
    /// has it: shortcuts and widgets do not see it. Call before anything
    /// else reads input.
    pub fn take_input(&mut self, ctx: &egui::Context) {
        self.take_hotkey(ctx);
        if !self.captured {
            return;
        }
        // The game's window has the keyboard, the editor's does not: who is
        // in front is followed by `windows::Keys`. The mouse stays with the
        // editor, so that its button works while the game is busy loading.
        if cfg!(windows) {
            ctx.input_mut(|i| {
                i.events
                    .retain(|e| !matches!(e, Event::Key { .. } | Event::Text(_)))
            });
            return;
        }
        let focused = ctx.input(|i| i.viewport().focused) != Some(false);
        if !focused {
            self.release(ctx);
            return;
        }
        ctx.input_mut(|i| {
            let (game, editor): (Vec<Event>, Vec<Event>) =
                std::mem::take(&mut i.events).into_iter().partition(|e| {
                    matches!(
                        e,
                        Event::Key { .. }
                            | Event::Text(_)
                            | Event::PointerButton { .. }
                            | Event::MouseWheel { .. }
                            | Event::MouseMoved(_)
                            | Event::Copy
                            | Event::Cut
                            | Event::Paste(_)
                            | Event::Zoom(_)
                    )
                });
            i.events = editor;
            self.queued.extend(game);
        });
    }

    /// Shift+F1 while the tab is shown: kept from the editor (F1 is its
    /// help) and from the game.
    fn take_hotkey(&mut self, ctx: &egui::Context) {
        let shown = self.drawn_pass + 1 >= ctx.cumulative_pass_nr();
        if self.run.is_none() || !shown {
            return;
        }
        let pressed = ctx.input_mut(|i| take_hotkey(&mut i.events));
        #[cfg(not(all(windows, target_pointer_width = "64")))]
        {
            self.toggle |= pressed;
        }
        // The key is watched apart there: the game's window gets it.
        #[cfg(all(windows, target_pointer_width = "64"))]
        {
            let _ = pressed;
            let keys = self.run.as_ref().and_then(|r| r.keys.as_ref());
            match keys.and_then(windows::Keys::asked) {
                Some(windows::Asked::Toggle) => self.toggle = true,
                Some(windows::Asked::Left) if self.captured => self.release(ctx),
                _ => {}
            }
        }
    }

    /// After the frame: a tab that was not drawn (another tab is shown)
    /// gives the input back and hides the game's window.
    pub fn after_frame(&mut self, ctx: &egui::Context) {
        #[cfg(all(windows, target_pointer_width = "64"))]
        self.end_closing(ctx);
        let pass = ctx.cumulative_pass_nr();
        if self.drawn_pass + 1 < pass {
            if self.captured {
                self.release(ctx);
            }
            self.queued.clear();
            #[cfg(all(windows, target_pointer_width = "64"))]
            if let Some(embedded) = self.run.as_ref().and_then(|r| r.embedded.as_ref()) {
                embedded.place(None);
            }
        }
    }

    /// Gives the mouse and keyboard back to the editor; keys and buttons
    /// held in the game are released.
    pub fn release(&mut self, ctx: &egui::Context) {
        self.end_tap(ctx, true);
        #[cfg(all(unix, not(target_os = "macos")))]
        if let Some(input) = self.input() {
            for &key in &self.held_keys {
                input.key(key, false);
            }
            for &button in &self.held_buttons {
                input.button(button, false);
            }
            input.flush();
        }
        #[cfg(all(windows, target_pointer_width = "64"))]
        if let Some(run) = &self.run
            && let (Some(embedded), Some(parent)) = (&run.embedded, self.parent_window)
        {
            embedded.release(parent);
            if let Some(keys) = &run.keys {
                keys.set_captured(false);
            }
        }
        self.held_keys.clear();
        self.held_buttons.clear();
        self.queued.clear();
        self.toggle = false;
        if std::mem::take(&mut self.captured) && !cfg!(windows) {
            ctx.send_viewport_cmd(ViewportCommand::CursorGrab(egui::CursorGrab::None));
            ctx.send_viewport_cmd(ViewportCommand::CursorVisible(true));
        }
    }

    #[cfg(all(unix, not(target_os = "macos")))]
    fn input(&self) -> Option<&x11::Input> {
        self.run.as_ref()?.link.as_ref().map(|l| l.input())
    }

    /// One line about the display, the frame rate and how frames are read.
    fn details(&self) -> Option<String> {
        #[cfg(all(unix, not(target_os = "macos")))]
        {
            let run = self.run.as_ref()?;
            let display = run.game.display()?;
            let mut text = format!(
                "{} {} · {}×{}",
                display.server(),
                display.name(),
                display.size()[0],
                display.size()[1]
            );
            if let Some(link) = &run.link {
                let stats = link.stats();
                text += &doctor_toolkit_mods::i18n::trf(
                    "gametab.stats",
                    &[
                        ("fps", &format!("{:.1}", stats.fps)),
                        ("ms", &format!("{:.1}", stats.read_ms)),
                    ],
                );
                if let Some(error) = link.error() {
                    text += &format!(" · {error}");
                }
            } else if let Some(error) = &run.link_error {
                text += &format!(" · {error}");
            }
            Some(text)
        }
        #[cfg(not(all(unix, not(target_os = "macos"))))]
        {
            let _ = self.run.as_ref()?;
            Some(format!("{}×{}", self.size[0], self.size[1]))
        }
    }

    /// The tab.
    pub fn ui(&mut self, ui: &mut egui::Ui, info: &Info) -> Option<Action> {
        let ctx = ui.ctx().clone();
        self.drawn_pass = ctx.cumulative_pass_nr();
        let mut action = None;
        let running = self.run.is_some();
        ui.horizontal_wrapped(|ui| {
            if running {
                if ui
                    .button(tr("gametab.stop"))
                    .on_hover_text(tr("gametab.stop_hint"))
                    .clicked()
                {
                    action = Some(Action::Stop);
                }
                if ui
                    .button(tr("gametab.restart"))
                    .on_hover_text(tr("gametab.restart_hint"))
                    .clicked()
                {
                    action = Some(Action::Restart);
                }
            } else if ui
                .add_enabled(info.can_play, egui::Button::new(tr("gametab.play")))
                .on_hover_text(tr("gametab.play_hint"))
                .clicked()
            {
                action = Some(Action::Play);
            }
            if ui
                .add_enabled(
                    self.frame.is_some(),
                    egui::Button::new(tr("gametab.screenshot")),
                )
                .on_hover_text(tr("gametab.screenshot_hint"))
                .clicked()
            {
                action = Some(Action::Screenshot);
            }
            let (label, hint) = if self.captured {
                ("gametab.release", "gametab.release_hint")
            } else {
                ("gametab.control", "gametab.control_hint")
            };
            if ui
                .add_enabled(running, egui::Button::new(tr(label)))
                .on_hover_text(tr(hint))
                .clicked()
            {
                self.toggle = true;
            }
            #[cfg(all(unix, not(target_os = "macos")))]
            if ui
                .add_enabled(running, egui::Button::new(tr("gametab.send_escape")))
                .on_hover_text(tr("gametab.send_escape_hint"))
                .clicked()
                && let Some(input) = self.input()
            {
                // Held like a finger would: the game reads its keys once a
                // frame, and its pause menu misses shorter presses.
                input.key(ESCAPE, true);
                input.flush();
                self.tap = Some((ESCAPE, std::time::Instant::now() + TAP_HOLD));
            }
            if ui.button(tr("gametab.options")).clicked() {
                action = Some(Action::Options);
            }
            ui.separator();
            ui.label(&info.status);
        });
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new(&info.start).weak());
            if let Some(details) = self.details() {
                ui.label(RichText::new(details).weak().small());
            }
        });
        if running {
            let (text, color) = if self.captured {
                (tr(CAPTURED), ui.visuals().warn_fg_color)
            } else {
                (tr("gametab.editor_has"), ui.visuals().weak_text_color())
            };
            ui.colored_label(color, text);
        }
        ui.separator();
        self.update_texture(&ctx);
        self.end_tap(&ctx, false);
        let available = ui.available_rect_before_wrap();
        let size = if self.size[0] > 0 {
            self.size
        } else {
            DEFAULT_SIZE
        };
        let image = keys::fit(available, size, ctx.pixels_per_point());
        let response = ui.allocate_rect(available, Sense::click());
        ui.painter().rect_filled(available, 0.0, Color32::BLACK);
        if let Some(texture) = &self.texture {
            ui.painter().image(
                texture.id(),
                image,
                Rect::from_min_max(egui::Pos2::ZERO, egui::pos2(1.0, 1.0)),
                Color32::WHITE,
            );
        } else {
            let text = if running {
                tr("gametab.waiting")
            } else {
                tr("gametab.idle")
            };
            ui.painter().text(
                available.center(),
                egui::Align2::CENTER_CENTER,
                text,
                egui::FontId::proportional(16.0),
                ui.visuals().weak_text_color(),
            );
        }
        self.image = Some(image);
        self.embed(&ctx, image);
        let clicked = response
            .interact_pointer_pos()
            .filter(|pos| response.clicked() && image.contains(*pos));
        if !running {
            self.toggle = false;
        } else if std::mem::take(&mut self.toggle) {
            if self.captured {
                self.release(&ctx);
            } else {
                self.capture(&ctx, image.center(), image);
            }
        } else if let Some(pos) = clicked.filter(|_| !self.captured) {
            self.capture(&ctx, pos, image);
        } else if !self.captured && response.hovered() {
            response.on_hover_text(tr("gametab.click_to_play"));
        }
        if self.captured && !cfg!(windows) {
            self.send_input(&ctx, image);
            self.block_editor(&ctx);
        }
        if running {
            ctx.request_repaint_after(std::time::Duration::from_millis(250));
        }
        action
    }

    /// Releases the key of a button of the tab once it was held long
    /// enough (or at once with `now`).
    fn end_tap(&mut self, ctx: &egui::Context, now: bool) {
        let Some((key, until)) = self.tap else {
            return;
        };
        if now || std::time::Instant::now() >= until {
            self.tap = None;
            #[cfg(all(unix, not(target_os = "macos")))]
            if let Some(input) = self.input() {
                input.key(key, false);
                input.flush();
            }
            let _ = key;
        } else {
            ctx.request_repaint_after(until - std::time::Instant::now());
        }
    }

    fn update_texture(&mut self, ctx: &egui::Context) {
        #[cfg(all(unix, not(target_os = "macos")))]
        if let Some(link) = self.run.as_ref().and_then(|r| r.link.as_ref()) {
            let (serial, frame) = link.frame();
            if serial != self.shown
                && let Some(frame) = frame
            {
                self.shown = serial;
                let data = egui::ImageData::Color(Arc::clone(&frame));
                match &mut self.texture {
                    Some(texture) if texture.size() == frame.size => {
                        texture.set(data, egui::TextureOptions::LINEAR)
                    }
                    _ => {
                        self.texture =
                            Some(ctx.load_texture("game-frame", data, egui::TextureOptions::LINEAR))
                    }
                }
                self.frame = Some(frame);
            }
        }
        let _ = ctx;
    }

    /// Windows: the game's window over the picture.
    fn embed(&mut self, ctx: &egui::Context, image: Rect) {
        #[cfg(all(windows, target_pointer_width = "64"))]
        if let (Some(run), Some(parent)) = (self.run.as_mut(), self.parent_window) {
            if run.embedded.as_ref().is_some_and(|e| !e.alive()) {
                run.embedded = None;
                run.keys = None;
                self.captured = false;
            }
            if run.embedded.is_none()
                && run.closing.is_none()
                && let Some(window) = windows::find_window(&run.pids)
            {
                let embedded = windows::Embedded::attach(window, parent);
                // It took the mouse when it opened: the user gives it.
                embedded.release(parent);
                self.captured = false;
                run.keys = Some(windows::Keys::watch(parent, ctx.clone()));
                run.embedded = Some(embedded);
            }
            if let Some(embedded) = &run.embedded {
                let ppp = ctx.pixels_per_point();
                embedded.place(Some([
                    (image.min.x * ppp).round() as i32,
                    (image.min.y * ppp).round() as i32,
                    (image.width() * ppp).round() as i32,
                    (image.height() * ppp).round() as i32,
                ]));
            }
        }
        let _ = (ctx, image);
    }

    /// The game takes the mouse and keyboard; the pointer goes to `pos`.
    fn capture(&mut self, ctx: &egui::Context, pos: egui::Pos2, image: Rect) {
        #[cfg(all(windows, target_pointer_width = "64"))]
        {
            let Some(run) = &self.run else { return };
            // No window yet: nothing to give the input to.
            let Some(embedded) = &run.embedded else {
                return;
            };
            embedded.capture();
            if let Some(keys) = &run.keys {
                keys.set_captured(true);
            }
            self.captured = true;
            let _ = (ctx, pos, image);
        }
        #[cfg(not(all(windows, target_pointer_width = "64")))]
        self.capture_pointer(ctx, pos, image);
    }

    #[cfg(not(all(windows, target_pointer_width = "64")))]
    fn capture_pointer(&mut self, ctx: &egui::Context, pos: egui::Pos2, image: Rect) {
        self.captured = true;
        self.rest = Vec2::ZERO;
        self.skip_delta = true;
        ctx.send_viewport_cmd(ViewportCommand::CursorGrab(egui::CursorGrab::Confined));
        ctx.send_viewport_cmd(ViewportCommand::CursorVisible(false));
        #[cfg(all(unix, not(target_os = "macos")))]
        if let (Some(input), Some([x, y])) = (self.input(), keys::to_game(pos, image, self.size)) {
            input.warp(x, y);
            input.flush();
        }
        let _ = (pos, image);
    }

    /// The queued input of this frame to the game.
    fn send_input(&mut self, ctx: &egui::Context, image: Rect) {
        let events = std::mem::take(&mut self.queued);
        let mut raw = Vec2::ZERO;
        let mut escape = false;
        #[cfg(all(unix, not(target_os = "macos")))]
        let input = self
            .run
            .as_ref()
            .and_then(|r| r.link.as_ref())
            .map(|l| l.input());
        #[cfg(not(all(unix, not(target_os = "macos"))))]
        let input: Option<&()> = None;
        for event in events {
            match event {
                Event::Key {
                    key,
                    physical_key,
                    pressed,
                    repeat,
                    modifiers,
                } => {
                    let key = physical_key.unwrap_or(key);
                    if key == Key::Escape && pressed && !modifiers.shift {
                        escape = true;
                        continue;
                    }
                    let Some(sym) = keys::keysym(key) else {
                        continue;
                    };
                    if pressed {
                        if !repeat && self.held_keys.insert(sym) {
                            send_key(input, sym, true);
                        }
                    } else if self.held_keys.remove(&sym) {
                        send_key(input, sym, false);
                    }
                }
                Event::PointerButton {
                    button, pressed, ..
                } => {
                    let b = keys::x_button(button);
                    if pressed {
                        if self.held_buttons.insert(b) {
                            send_button(input, b, true);
                        }
                    } else if self.held_buttons.remove(&b) {
                        send_button(input, b, false);
                    }
                }
                Event::MouseWheel { unit, delta, .. } => {
                    let per_line = match unit {
                        egui::MouseWheelUnit::Line => 1.0,
                        egui::MouseWheelUnit::Page => 0.05,
                        egui::MouseWheelUnit::Point => 50.0,
                    };
                    for b in keys::wheel_buttons(delta, per_line) {
                        send_button(input, b, true);
                        send_button(input, b, false);
                    }
                }
                Event::MouseMoved(delta) => {
                    self.raw_motion = true;
                    raw += delta;
                }
                _ => {}
            }
        }
        // Mouse motion: raw device motion when the system gives it, else
        // the pointer's own motion (it stops at the window's edges).
        let delta = if self.raw_motion {
            raw
        } else if std::mem::take(&mut self.skip_delta) {
            Vec2::ZERO
        } else {
            ctx.input(|i| i.pointer.delta())
        };
        let [dx, dy] = keys::motion(delta, 1.0, &mut self.rest);
        if dx != 0 || dy != 0 {
            send_motion(input, dx, dy);
        }
        // Keep the hidden pointer over the picture.
        let centre = image.center();
        if let Some(pos) = ctx.input(|i| i.pointer.latest_pos())
            && (pos - centre).length() > image.width().min(image.height()) / 4.0
        {
            ctx.send_viewport_cmd(ViewportCommand::CursorPosition(centre));
            self.skip_delta = true;
        }
        #[cfg(all(unix, not(target_os = "macos")))]
        if let Some(input) = input {
            input.flush();
        }
        if escape {
            self.release(ctx);
        }
    }

    /// While the game has the mouse nothing else of the editor reacts to
    /// it: a layer over the whole window takes the pointer.
    fn block_editor(&self, ctx: &egui::Context) {
        let screen = ctx.content_rect();
        egui::Area::new(egui::Id::unique("game-tab-capture"))
            .order(Order::Foreground)
            .fixed_pos(screen.min)
            .show(ctx, |ui| {
                ui.allocate_rect(screen, Sense::click_and_drag());
                ui.painter().text(
                    egui::pos2(screen.center().x, screen.max.y - 24.0),
                    egui::Align2::CENTER_CENTER,
                    tr(CAPTURED),
                    egui::FontId::proportional(13.0),
                    Color32::from_white_alpha(160),
                );
            });
    }
}

#[cfg(all(unix, not(target_os = "macos")))]
fn send_key(input: Option<&x11::Input>, sym: u32, down: bool) {
    if let Some(input) = input {
        input.key(sym, down);
    }
}

#[cfg(all(unix, not(target_os = "macos")))]
fn send_button(input: Option<&x11::Input>, button: u8, down: bool) {
    if let Some(input) = input {
        input.button(button, down);
    }
}

#[cfg(all(unix, not(target_os = "macos")))]
fn send_motion(input: Option<&x11::Input>, dx: i32, dy: i32) {
    if let Some(input) = input {
        input.motion(dx, dy);
    }
}

#[cfg(not(all(unix, not(target_os = "macos"))))]
fn send_key(_: Option<&()>, _: u32, _: bool) {}

#[cfg(not(all(unix, not(target_os = "macos"))))]
fn send_button(_: Option<&()>, _: u8, _: bool) {}

#[cfg(not(all(unix, not(target_os = "macos"))))]
fn send_motion(_: Option<&()>, _: i32, _: i32) {}

impl Drop for GameView {
    fn drop(&mut self) {
        // The game goes with the editor: its X server cannot outlive it.
        #[cfg(all(unix, not(target_os = "macos")))]
        if let Some(run) = &mut self.run {
            run.game.stop();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    /// Shift+F1 changes hands once however long it is held; the help on F1
    /// and the other keys are left alone.
    #[test]
    fn the_hotkey_is_taken_once() {
        let key = |key, pressed, repeat, modifiers| Event::Key {
            key,
            physical_key: None,
            pressed,
            repeat,
            modifiers,
        };
        let shift = egui::Modifiers::SHIFT;
        let mut events = vec![
            key(Key::W, true, false, shift),
            key(Key::F1, true, false, shift),
            key(Key::F1, true, true, shift),
            key(Key::F1, true, false, egui::Modifiers::NONE),
        ];
        assert!(take_hotkey(&mut events));
        assert_eq!(events.len(), 2);
        assert!(!take_hotkey(&mut events));
        let mut held = vec![key(Key::F1, true, true, shift)];
        assert!(!take_hotkey(&mut held));
        assert!(held.is_empty());
    }

    #[test]
    fn a_game_that_does_not_close_is_ended_once() {
        let now = Instant::now() + Duration::from_secs(60);
        let mut asked = Closing::new(true, now);
        assert!(!asked.due(now));
        assert!(!asked.due(now + CLOSE_LIMIT - Duration::from_millis(1)));
        assert!(asked.due(now + CLOSE_LIMIT));
        assert!(!asked.due(now + CLOSE_LIMIT * 2));
        // No window to ask (it is still starting): at once.
        assert!(Closing::new(false, now).due(now));
    }
}
