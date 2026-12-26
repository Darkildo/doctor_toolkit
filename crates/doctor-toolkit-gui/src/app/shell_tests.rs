//! The shell keeps the user's work: unsaved edits of a view live through
//! edits made elsewhere, a wizard touches its own operations only, and what
//! belongs to one game or project does not reach another.

use std::path::{Path, PathBuf};

use doctor_toolkit::resource::lh2::StringTable;
use doctor_toolkit::testing as mini;

use super::commands::Command;
use super::docs::ResourceDoc;
use super::unsaved::Answer;
use super::*;
use crate::nav::Location;
use crate::settings::Store;
use crate::text_view::TextView;

pub(super) struct Fixture {
    pub base: PathBuf,
    pub ctx: egui::Context,
    pub app: BrowserApp,
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.base);
    }
}

impl Fixture {
    pub fn game_dir(&self) -> PathBuf {
        self.base.join("game")
    }

    /// Another copy of the game, open in the editor instead of the first.
    pub fn open_other_game(&mut self) {
        let dir = self.base.join("other");
        write_game(&dir);
        self.open(&dir);
    }

    pub fn open(&mut self, dir: &Path) {
        self.app.open_game(dir.to_owned(), &self.ctx);
        self.wait();
    }

    /// Until the running job is done.
    pub fn wait(&mut self) {
        let started = Instant::now();
        while self.app.job.is_some() {
            assert!(started.elapsed() < Duration::from_secs(60));
            self.app.handle_results(&self.ctx);
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    pub fn frame(&mut self) {
        frame(&self.ctx, &mut self.app, Vec::new());
    }

    pub fn press(&mut self, key: egui::Key) {
        frame(
            &self.ctx,
            &mut self.app,
            vec![egui::Event::Key {
                key,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers::COMMAND | egui::Modifiers::CTRL,
            }],
        );
    }

    pub fn at(&self, stream: &str, resource: usize) -> Location {
        let game = self.app.game.as_ref().unwrap();
        Location {
            stream: game.find_stream(stream).unwrap(),
            resource,
        }
    }

    /// The string table of the text stream.
    pub fn strings(&self) -> Location {
        self.at(mini::TEXT, 0)
    }

    pub fn table(&self, loc: Location) -> StringTable {
        StringTable::parse(&self.app.current_data(loc).unwrap()).unwrap()
    }

    /// Records `text` as entry `row` of the string table at `loc`, as an
    /// edit made elsewhere in the editor.
    pub fn record_text(&mut self, loc: Location, row: usize, text: &str) {
        let mut table = self.table(loc);
        table.strings[0][row] = text.into();
        self.app.save_string_table(loc, &table);
    }

    pub fn labels(&self) -> Vec<String> {
        self.app
            .workspace
            .iter()
            .flat_map(|ws| &ws.operations()[..ws.head()])
            .map(|op| op.label.clone())
            .collect()
    }

    /// Opens the strings in a tab and types into entry 1.
    pub fn type_in_tab(&mut self, text: &str) -> u64 {
        let loc = self.strings();
        let id = self.app.open_resource_tab(loc);
        self.app.apply_dock_ops();
        let mut view = view_of(&self.table(loc));
        assert!(view.set_text(1, text));
        put_view(self.app.docs.get_mut(&id).unwrap(), view);
        id
    }

    pub fn unsaved(&self, id: u64) -> bool {
        self.app
            .docs
            .get(&id)
            .is_some_and(ResourceDoc::has_unsaved_edits)
    }
}

fn write_game(dir: &Path) {
    std::fs::create_dir_all(dir).unwrap();
    mini::write_game(dir).unwrap();
    mini::write_town(dir).unwrap();
}

/// An editor without a window, a game or settings files.
pub(super) fn headless(store: Store) -> (egui::Context, BrowserApp) {
    let ctx = egui::Context::default();
    let cc = eframe::CreationContext::_new_kittest(ctx.clone());
    let mut app = BrowserApp::new(&cc, None, None, None, Settings::default(), store);
    app.notes.log_to_file = false;
    (ctx, app)
}

pub(super) fn frame(
    ctx: &egui::Context,
    app: &mut BrowserApp,
    events: Vec<egui::Event>,
) -> egui::FullOutput {
    frame_of(ctx, app, events, egui::vec2(1280.0, 800.0))
}

/// Where `text` was drawn, as far as it can be seen.
pub(super) fn seen(output: &egui::FullOutput, text: &str) -> Vec<egui::Rect> {
    let mut out = Vec::new();
    for clipped in &output.shapes {
        if let egui::Shape::Text(shape) = &clipped.shape
            && shape.galley.text() == text
        {
            let rect = shape.visual_bounding_rect().intersect(clipped.clip_rect);
            if rect.is_positive() {
                out.push(rect);
            }
        }
    }
    out
}

/// A frame of a window of this size.
pub(super) fn frame_of(
    ctx: &egui::Context,
    app: &mut BrowserApp,
    events: Vec<egui::Event>,
    size: egui::Vec2,
) -> egui::FullOutput {
    use eframe::App as _;
    let input = egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, size)),
        events,
        ..Default::default()
    };
    let mut eframe_frame = eframe::Frame::_new_kittest();
    let mut output = ctx.run_ui(input, |ui| app.ui(ui, &mut eframe_frame));
    // No renderer takes the textures.
    output.textures_delta.clear();
    output
}

pub(super) fn fixture_root(name: &str, pid: u32) -> PathBuf {
    std::env::temp_dir().join(format!("dt-shell-{name}-{pid}"))
}

/// An editor without a window with a game open.
pub(super) fn fixture(name: &str) -> Fixture {
    let base = fixture_root(name, std::process::id());
    let _ = std::fs::remove_dir_all(&base);
    let (ctx, mut app) = headless(Store { dir: None });
    for dir in ["game", "other"] {
        app.settings.game_mut(&base.join(dir)).skip_first_run = true;
    }
    app.level_preset_used = true;
    let mut f = Fixture { base, ctx, app };
    let dir = f.game_dir();
    write_game(&dir);
    f.open(&dir);
    assert!(f.app.game.is_some(), "{}", f.app.status);
    f
}

pub(super) fn view_of(table: &StringTable) -> TextView {
    TextView::from_table(Ok(table.clone()), None)
}

pub(super) fn put_view(doc: &mut ResourceDoc, view: TextView) {
    let at = doc.views.iter().position(|(id, _)| *id == "text").unwrap();
    doc.views[at].1 = Box::new(view);
    assert!(doc.has_unsaved_edits());
}

fn duplicate_an_object(f: &mut Fixture, level: u64) {
    let at = f.at(mini::LEVEL, mini::SIMGROUP);
    let group = doctor_toolkit::level::Location {
        stream: at.stream,
        resource: at.resource,
    };
    let before = f.labels().len();
    f.app.level_action(
        level,
        crate::level_view::LevelAction::Duplicate { group, object: 0 },
    );
    assert_eq!(f.labels().len(), before + 1, "{}", f.app.status);
}

/// A09-02, A10-01: any edit, undo or redo elsewhere loads every tab again.
#[test]
fn typed_text_lives_through_edits_elsewhere() {
    let mut f = fixture("elsewhere");
    let id = f.type_in_tab("typed");
    let level = f.app.new_pane_id();
    duplicate_an_object(&mut f, level);
    assert!(f.unsaved(id));
    f.app.undo();
    assert!(f.unsaved(id));
    f.app.redo();
    assert!(f.unsaved(id));
    assert!(f.app.docs[&id].conflict.is_none());
    // Another entry of the same table: the typed text moves to it.
    let loc = f.strings();
    f.record_text(loc, 1, "elsewhere");
    assert!(f.unsaved(id));
    assert!(f.app.docs[&id].conflict.is_none());
}

/// The typed text and the change made elsewhere are the same entry: neither
/// is dropped without a word.
#[test]
fn a_change_of_the_typed_text_is_a_conflict() {
    let mut f = fixture("conflict");
    let id = f.type_in_tab("typed");
    let loc = f.strings();
    let row = f.table(loc).find(1).unwrap();
    f.record_text(loc, row, "elsewhere");
    let doc = &f.app.docs[&id];
    assert!(doc.has_unsaved_edits());
    let conflict = doc.conflict.as_ref().expect("a conflict is shown");
    assert!(conflict.conflicts[0].contains("elsewhere"), "{conflict:?}");
    // Saving waits for the choice.
    let mut doc = f.app.docs.remove(&id).unwrap();
    let action = doc.views.iter_mut().find(|(n, _)| *n == "text").unwrap();
    let action = action.1.save_draft().unwrap().remove(0);
    let held = f
        .app
        .hold_conflict(&doc, Some(super::browse::DocAction::View(action)));
    assert!(held.is_none());
    assert_eq!(f.table(loc).strings[0][row], "elsewhere");
    // Another edit elsewhere does not lose the question.
    f.app.docs.insert(id, doc);
    let level = f.app.new_pane_id();
    duplicate_an_object(&mut f, level);
    assert!(f.app.docs[&id].conflict.is_some());
    // The recorded version is taken: nothing is left of the typed text.
    let mut doc = f.app.docs.remove(&id).unwrap();
    f.app.discard_edits(&mut doc);
    assert!(!doc.has_unsaved_edits() && doc.conflict.is_none());
}

/// A selection of another resource in the Details panel puts the unsaved
/// edits aside; they are back with the resource.
#[test]
fn details_keep_unsaved_edits_for_the_next_visit() {
    let mut f = fixture("parked");
    let (loc, other) = (f.strings(), f.at(mini::LEVEL, mini::MATERIAL));
    let mut doc = f.app.load_doc(loc, None);
    let mut view = view_of(&f.table(loc));
    assert!(view.set_text(1, "typed"));
    put_view(&mut doc, view);
    let material = f.app.load_doc(other, Some(doc));
    assert!(!material.has_unsaved_edits());
    assert_eq!(f.app.parked.len(), 1);
    let back = f.app.load_doc(loc, Some(material));
    assert!(back.has_unsaved_edits());
    assert!(f.app.parked.is_empty());
}

/// A09-04: a pinned Details panel shows what is recorded now.
#[test]
fn a_pinned_panel_catches_up_before_it_saves() {
    let mut f = fixture("pinned");
    let loc = f.strings();
    let mut pinned = f.app.load_doc(loc, None);
    let mut view = view_of(&f.table(loc));
    assert!(view.set_text(1, "typed"));
    put_view(&mut pinned, view);
    let table = f.table(loc);
    let other = (0..table.hashes.len())
        .find(|&i| table.hashes[i] != 1)
        .unwrap();
    f.record_text(loc, other, "newer");
    f.app.catch_up(&mut pinned);
    assert!(pinned.has_unsaved_edits() && pinned.conflict.is_none());
    let action = pinned.views.iter_mut().find(|(n, _)| *n == "text").unwrap();
    for action in action.1.save_draft().unwrap() {
        f.app.view_action(loc, action);
    }
    let now = f.table(loc);
    assert_eq!(now.strings[0][other], "newer");
    assert_eq!(now.strings[0][now.find(1).unwrap()], "typed");
}

// ------------------------------------------------- the question about edits

fn answer(f: &mut Fixture, answer: Answer) {
    let ctx = f.ctx.clone();
    assert!(f.app.asks_about_unsaved(), "{}", f.app.status);
    f.app.answer_unsaved(answer, &ctx);
}

/// A09-03, GUI-08: Ctrl+W on a tab with unsaved edits asks first.
#[test]
fn closing_a_tab_asks_about_its_edits() {
    let mut f = fixture("close-tab");
    let loc = f.strings();
    let close = |f: &mut Fixture, id: u64| {
        let dock = f.app.dock.as_ref().unwrap();
        f.app.active_doc = dock::find(dock, |p| p.id() == Some(id));
        f.press(egui::Key::W);
        f.frame();
    };
    let id = f.type_in_tab("typed");
    f.frame();
    close(&mut f, id);
    assert!(f.unsaved(id));
    answer(&mut f, Answer::Cancel);
    f.frame();
    assert!(f.unsaved(id));
    close(&mut f, id);
    answer(&mut f, Answer::Save);
    f.frame();
    assert!(!f.app.docs.contains_key(&id));
    let row = f.table(loc).find(1).unwrap();
    assert_eq!(f.table(loc).strings[0][row], "typed");
    // Not saved: the tab closes and nothing is recorded.
    let id = f.type_in_tab("again");
    f.frame();
    close(&mut f, id);
    answer(&mut f, Answer::Discard);
    f.frame();
    assert!(!f.app.docs.contains_key(&id));
    assert_eq!(f.table(loc).strings[0][row], "typed");
    // Nothing is unsaved: closed at once.
    let id = f.app.open_resource_tab(loc);
    f.app.apply_dock_ops();
    f.frame();
    close(&mut f, id);
    assert!(!f.app.asks_about_unsaved() && !f.app.docs.contains_key(&id));
}

/// GUI-15: Save that cannot be recorded closes nothing and says why.
#[test]
fn a_refused_save_keeps_the_edits() {
    let mut f = fixture("refused");
    let id = f.type_in_tab("typed");
    f.frame();
    let dir = f.app.workspace_dir().unwrap();
    let lock = doctor_toolkit::workspace::WorkspaceLock::acquire(&dir, "other").unwrap();
    let ctx = f.ctx.clone();
    f.app.run(Command::Quit, &ctx);
    answer(&mut f, Answer::Save);
    assert!(f.app.asks_about_unsaved() && !f.app.quitting);
    assert!(f.unsaved(id));
    drop(lock);
    answer(&mut f, Answer::Save);
    assert!(f.app.quitting && !f.unsaved(id));
    assert_eq!(f.labels().len(), 1);
}

/// Another game or project, and the end of the program, wait for the answer.
#[test]
fn what_takes_edits_away_asks_first() {
    let mut f = fixture("leave");
    let ctx = f.ctx.clone();
    let (first, other) = (f.game_dir(), f.base.join("other"));
    let id = f.type_in_tab("typed");
    f.open_other_game();
    answer(&mut f, Answer::Cancel);
    assert_eq!(f.app.game.as_ref().unwrap().root(), first);
    assert!(f.unsaved(id));
    let project = f.base.join("Mod");
    f.app.run(Command::Quit, &ctx);
    answer(&mut f, Answer::Cancel);
    assert!(!f.app.quitting && f.unsaved(id));
    f.app.new_document(&project, false, &ctx).unwrap();
    assert!(!f.app.unsaved_documents().is_empty() || !f.unsaved(id));
    f.type_in_tab("typed in the project");
    f.app.run(Command::ProjectClose, &ctx);
    answer(&mut f, Answer::Save);
    assert!(f.app.document.is_none());
    let recorded = doctor_toolkit::workspace::Workspace::open(project.join("workspace")).unwrap();
    assert_eq!(recorded.head(), 1);
    f.type_in_tab("typed again");
    f.open(&other);
    answer(&mut f, Answer::Discard);
    f.wait();
    assert_eq!(f.app.game.as_ref().unwrap().root(), other);
    assert!(f.app.unsaved_documents().is_empty());
}

/// File → Save records what is typed in every tab.
#[test]
fn save_records_the_open_edits() {
    let mut f = fixture("save-all");
    let id = f.type_in_tab("typed");
    let ctx = f.ctx.clone();
    f.app.run(Command::Save, &ctx);
    assert!(!f.unsaved(id), "{}", f.app.status);
    assert_eq!(f.labels().len(), 1);
}

// ---------------------------------------------------- the game and its work

/// A09-07: what the Mods window started ends also when it is closed.
#[test]
fn mods_are_followed_with_the_window_closed() {
    let mut f = fixture("mods-closed");
    let ctx = f.ctx.clone();
    f.app.mods_open = true;
    let idle = |f: &mut Fixture| {
        let started = Instant::now();
        while f.app.mods.is_busy() || f.app.mods.manager().is_none() {
            assert!(started.elapsed() < Duration::from_secs(60));
            f.frame();
            std::thread::sleep(Duration::from_millis(5));
        }
    };
    idle(&mut f);
    f.app.mods.apply(&ctx);
    f.app.mods_open = false;
    f.app.files.release();
    idle(&mut f);
    f.frame();
    assert!(!f.app.files.is_released());
    let (game, stream) = (f.app.game.clone().unwrap(), f.strings().stream);
    assert!(f.app.files.get(&game, stream).is_ok());
}

/// A09-12: in direct mode a refused write still shows the recorded edit.
#[test]
fn a_refused_direct_write_shows_the_edit() {
    let mut f = fixture("direct-refused");
    f.app.direct = true;
    f.app.play.set_running(vec![1]);
    let loc = f.strings();
    f.record_text(loc, 0, "new");
    assert_eq!(f.labels().len(), 1);
    let status = f.app.ws_status.as_ref().unwrap();
    assert_eq!(status.changes.len(), 1);
}

/// A09-13: "Discard all changes" takes the replaced files back too, and one
/// Undo brings everything back.
#[test]
fn discarding_everything_includes_files() {
    let mut f = fixture("discard-all");
    let movies = f.game_dir().join("movies");
    std::fs::create_dir_all(&movies).unwrap();
    std::fs::write(movies.join("a.vp6"), b"old").unwrap();
    let loc = f.strings();
    f.record_text(loc, 0, "new");
    let game = f.app.game.clone().unwrap();
    let key = doctor_toolkit::workspace::FileKey::Loose("movies/a.vp6".into());
    let ws = f.app.workspace.as_mut().unwrap();
    ws.set_file(&game, &key, b"new".to_vec(), "movie").unwrap();
    f.app.after_edit(None);
    let count = |f: &Fixture| {
        let ws = f.app.workspace.as_ref().unwrap();
        (ws.changes().count(), ws.file_changes().count())
    };
    assert_eq!(count(&f), (1, 1));
    f.app.revert_all();
    assert_eq!(count(&f), (0, 0));
    f.app.undo();
    assert_eq!(count(&f), (1, 1));
}

/// GUI-24: settings that could not be written are written later.
#[test]
fn settings_are_tried_again_after_a_failure() {
    let mut f = fixture("settings");
    let dir = f.base.join("cfg");
    f.app.store = Store {
        dir: Some(dir.clone()),
    };
    // A file where the folder must be.
    std::fs::write(&dir, b"").unwrap();
    f.app.settings.reopen_last = false;
    assert!(!f.app.save_settings());
    std::fs::remove_file(&dir).unwrap();
    assert!(f.app.save_settings());
    assert!(dir.join("settings.toml").is_file());
}

/// A view with a bug.
struct Panics;

impl crate::views::ResourceViewer for Panics {
    fn show(
        &mut self,
        _ui: &mut egui::Ui,
        _cx: &mut crate::views::ViewContext<'_>,
    ) -> Option<crate::views::ViewAction> {
        panic!("a bug in a view");
    }
}

/// A09-10: a panic in one tab leaves the dock and the other tabs.
#[test]
fn a_panic_in_a_tab_keeps_the_dock() {
    let mut f = fixture("panic");
    let id = f.type_in_tab("typed");
    f.frame();
    let broken = f.at(mini::LEVEL, mini::MATERIAL);
    let tab = f.app.open_resource_tab(broken);
    f.app.apply_dock_ops();
    let doc = f.app.docs.get_mut(&tab).unwrap();
    doc.views.clear();
    doc.views.push(("broken", Box::new(Panics)));
    // As `doctor_toolkit_mods::guard` does.
    let guarded_frame = |f: &mut Fixture| {
        use eframe::App as _;
        let mut frame = eframe::Frame::_new_kittest();
        let mut panicked = false;
        let mut output = f.ctx.run_ui(Default::default(), |ui| {
            let app = std::panic::AssertUnwindSafe(|| f.app.ui(ui, &mut frame));
            panicked |= std::panic::catch_unwind(app).is_err();
        });
        output.textures_delta.clear();
        panicked
    };
    let told = (0..5).filter(|_| guarded_frame(&mut f)).count();
    assert_eq!(told, 1, "told once, with the report window");
    assert!(f.app.dock.is_some());
    assert!(f.unsaved(id));
    // "Continue": the tab says what happened, the others work.
    f.frame();
    f.frame();
    assert!(f.app.dock.is_some() && f.unsaved(id));
}

/// GUI-20: the originals are put back for the workspace that was written
/// before Play, also when the editor works with another one after it.
#[test]
fn reverting_after_play_uses_the_workspace_of_the_launch() {
    let mut f = fixture("play-owner");
    let ctx = f.ctx.clone();
    let loc = f.strings();
    f.record_text(loc, 0, "played");
    f.app.apply(false);
    let launched = f.app.workspace_dir().unwrap();
    let file = f.app.game.as_ref().unwrap().streams()[loc.stream]
        .path
        .clone();
    let written = std::fs::read(&file).unwrap();
    let first = f.game_dir();
    f.open_other_game();
    let project = f.base.join("Mod");
    f.app.new_document(&project, false, &ctx).unwrap();
    f.app.play.exited_for_test(first, launched);
    f.app.finish_exit();
    assert_ne!(std::fs::read(&file).unwrap(), written, "{}", f.app.status);
}

/// A09-11, GUI-22: the index of a game opened before is not taken for the
/// open one's.
#[test]
fn an_index_belongs_to_its_game() {
    let mut f = fixture("index");
    let ctx = egui::Context::default();
    let mut nav = crate::nav::Nav::new(&ctx);
    let big = f.app.game.clone().unwrap();
    let dir = f.base.join("small");
    std::fs::create_dir_all(&dir).unwrap();
    mini::write_game(&dir).unwrap();
    let small = std::sync::Arc::new(GameInstance::open(&dir).unwrap());
    assert_ne!(big.streams().len(), small.streams().len());
    let settle = |nav: &mut crate::nav::Nav| {
        let started = Instant::now();
        while nav.busy() {
            assert!(started.elapsed() < Duration::from_secs(60));
            nav.poll();
            std::thread::sleep(Duration::from_millis(5));
        }
        std::thread::sleep(Duration::from_millis(200));
        nav.poll();
    };
    for _ in 0..10 {
        nav.open_game(big.clone());
        nav.refresh(big.clone());
        nav.open_game(small.clone());
        settle(&mut nav);
        let index = nav.index.as_ref().unwrap();
        let expected = doctor_toolkit::navigation::GameIndex::build(&small, &|_, _| {});
        assert_eq!(index.len(), expected.len());
    }
    f.frame();
}

/// A09-06: Export writes what the editor shows.
#[test]
fn export_writes_the_edited_version() {
    let mut f = fixture("export");
    let loc = f.strings();
    f.record_text(loc, 0, "my edit");
    let game = f.app.game.clone().unwrap();
    let out = f.base.join("out");
    let workspace = f.app.workspace_dir();
    f.app
        .nav
        .export_to(&game, workspace.clone(), vec![loc], out.clone());
    while f.app.nav.busy() {
        f.app.nav.poll();
        std::thread::sleep(Duration::from_millis(5));
    }
    let manifest = doctor_toolkit::navigation::unpack::Manifest::read(&out).unwrap();
    let text = std::fs::read_to_string(out.join(&manifest.files[0].path)).unwrap();
    assert!(text.contains("my edit"), "{text}");
    // "Extract shown" too.
    let raw = f.base.join("raw");
    let file = f.app.files.get(&game, loc.stream).unwrap();
    let ctx = f.ctx.clone();
    f.app.job = Some(jobs::extract(
        game,
        workspace,
        loc.stream,
        file,
        vec![loc.resource],
        raw.clone(),
        &ctx,
        &f.app.tx,
    ));
    f.wait();
    let entry = std::fs::read_dir(&raw).unwrap().next().unwrap().unwrap();
    let data = std::fs::read(entry.path()).unwrap();
    assert_eq!(StringTable::parse(&data).unwrap().strings[0][0], "my edit");
}

/// A09-16: on a small window nothing of the toolbar and the status bar is
/// drawn over something else.
#[test]
fn the_bars_fit_into_a_small_window() {
    let mut f = fixture("small");
    let ctx = f.ctx.clone();
    let project = f.base.join("A project with a long name");
    f.app.new_document(&project, false, &ctx).unwrap();
    f.app.run(Command::NewLevel, &ctx);
    let loc = f.strings();
    f.record_text(loc, 0, "a change with something to undo");
    f.type_in_tab("typed");
    f.app.direct = true;
    f.app
        .warn("a message that is much longer than the room there is for it".into());
    let overlaps = |f: &mut Fixture, width: f32| {
        use eframe::App as _;
        let mut texts: Vec<(String, egui::Rect)> = Vec::new();
        for _ in 0..4 {
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(width, 600.0),
                )),
                ..Default::default()
            };
            let mut frame = eframe::Frame::_new_kittest();
            let mut output = f.ctx.run_ui(input, |ui| f.app.ui(ui, &mut frame));
            output.textures_delta.clear();
            texts.clear();
            for shape in &output.shapes {
                // The toolbar is under the menu, the status bar at the end.
                if let egui::Shape::Text(t) = &shape.shape
                    && (t.pos.y > 578.0 || (24.0..54.0).contains(&t.pos.y))
                    && !t.galley.text().trim().is_empty()
                {
                    let rect = t.visual_bounding_rect().intersect(shape.clip_rect);
                    texts.push((t.galley.text().to_owned(), rect));
                }
            }
        }
        let mut found = Vec::new();
        for (i, (a, ra)) in texts.iter().enumerate() {
            for (b, rb) in &texts[i + 1..] {
                let both = ra.intersect(*rb);
                if both.width() > 1.0 && both.height() > 1.0 && a != b {
                    found.push(format!("{width}: {a:?} over {b:?}"));
                }
            }
        }
        assert!(texts.len() > 5, "{texts:?}");
        found
    };
    for width in [1600.0, 1024.0, 910.0, 800.0] {
        let found = overlaps(&mut f, width);
        assert!(found.is_empty(), "{found:#?}");
    }
}

/// GUI-26: a replaced file that waits to be put back is counted.
#[test]
fn a_file_to_put_back_is_counted() {
    let mut f = fixture("file-revert");
    let movies = f.game_dir().join("movies");
    std::fs::create_dir_all(&movies).unwrap();
    std::fs::write(movies.join("a.vp6"), b"old").unwrap();
    let key = doctor_toolkit::workspace::FileKey::Loose("movies/a.vp6".into());
    f.app.record_file(key, b"new".to_vec(), "movie");
    f.app.apply(false);
    assert_eq!(std::fs::read(movies.join("a.vp6")).unwrap(), b"new");
    f.app.undo();
    let text = f.app.workspace_bar_text().0;
    assert!(text.contains('1'), "{text}");
}

/// GUI-23: the streams shown are found by name in another copy of the game,
/// also when it has more streams.
#[test]
fn stream_tabs_follow_their_path_into_another_game() {
    let mut f = fixture("tabs");
    let loc = f.strings();
    f.app.open_location(loc);
    f.app.apply_dock_ops();
    let shown = |app: &BrowserApp| {
        let game = app.game.as_ref().unwrap();
        let tab = app.streams.values().next().expect("the tab is open");
        tab.path(game).or_else(|| tab.restore.clone())
    };
    let before = shown(&f.app);
    assert!(before.is_some());
    let dir = f.base.join("other");
    write_game(&dir);
    let game = GameInstance::open(&dir).unwrap();
    let first = &game.streams()[0];
    let copy = dir.join(&first.rel_path).with_file_name("aaa_first.str");
    std::fs::copy(&first.path, copy).unwrap();
    f.open(&dir);
    let game = f.app.game.as_ref().unwrap();
    assert_ne!(game.find_stream(mini::TEXT).unwrap(), loc.stream);
    assert_eq!(shown(&f.app), before);
}

/// A09-19, GUI-21: Cancel is offered only for work that can be cancelled.
#[test]
fn only_some_jobs_can_be_cancelled() {
    let mut f = fixture("cancel");
    let ctx = f.ctx.clone();
    let folder = f.base.join("nothing");
    f.app.tasks.in_background = true;
    f.app.pack_folder(folder);
    let job = f.app.job.as_ref().unwrap();
    assert!(job.cancellable && job.is_task);
    f.wait();
    // Reading a game has nothing to take back: another one is opened instead.
    let game = f.app.game.as_ref().unwrap().root().to_owned();
    let job = jobs::open_game(game, &ctx, &f.app.tx);
    assert!(!job.cancellable && !job.can_cancel() && !job.is_task);
    f.app.job = Some(job);
    f.wait();
    let (game, loc) = (f.app.game.clone().unwrap(), f.strings());
    let file = f.app.files.get(&game, loc.stream).unwrap();
    let out = f.base.join("raw");
    let job = jobs::extract(game, None, loc.stream, file, vec![0], out, &ctx, &f.app.tx);
    assert!(job.cancellable);
    f.app.job = Some(job);
    f.wait();
}
