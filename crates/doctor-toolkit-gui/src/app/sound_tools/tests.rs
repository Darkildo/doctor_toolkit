//! The import window and the pages of the music and of the table of voice
//! lines, driven without a window on the miniature game with radio and speech.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use doctor_toolkit::game::GameInstance;
use doctor_toolkit::testing as mini;

use super::super::sound::Page;
use super::*;
use crate::settings::{Settings, Store};

struct Fixture {
    dir: PathBuf,
    ctx: egui::Context,
    app: BrowserApp,
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn fixture(name: &str, build: impl FnOnce(&Path)) -> Fixture {
    let dir = std::env::temp_dir().join(format!("dt-tones-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    mini::write_game(&dir).unwrap();
    build(&dir);
    let ctx = egui::Context::default();
    let cc = eframe::CreationContext::_new_kittest(ctx.clone());
    let store = Store { dir: None };
    let mut app = BrowserApp::new(&cc, None, None, None, Settings::default(), store);
    app.notes.log_to_file = false;
    app.sound.preset_used = true;
    app.wizards.preset_used = true;
    app.level_preset_used = true;
    let game = Arc::new(GameInstance::open(&dir).unwrap());
    app.index = Some(Arc::new(game.build_index(|_| {}).0));
    app.game = Some(game);
    Fixture { dir, ctx, app }
}

fn with_music(dir: &Path) {
    mini::write_languages(dir).unwrap();
    mini::write_extra_streams(dir).unwrap();
    mini::write_sound_stream(dir).unwrap();
    mini::write_music(dir).unwrap();
}

fn frame(f: &mut Fixture) {
    use eframe::App as _;
    let input = egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::vec2(1280.0, 800.0),
        )),
        ..Default::default()
    };
    let mut eframe_frame = eframe::Frame::_new_kittest();
    let mut output = f.ctx.run_ui(input, |ui| f.app.ui(ui, &mut eframe_frame));
    output.textures_delta.clear();
}

fn head(f: &Fixture) -> usize {
    f.app.workspace.as_ref().map_or(0, |ws| ws.head())
}

fn wav(dir: &Path) -> PathBuf {
    let pcm = mini::tone(1.5, 44_100);
    let path = dir.join("new.wav");
    let data = doctor_toolkit::resource::audio::wav(&pcm.samples, pcm.channels, pcm.sample_rate);
    std::fs::write(&path, data).unwrap();
    path
}

#[test]
fn the_music_page_replaces_adds_and_takes_out() {
    let mut f = fixture("music", with_music);
    let file = wav(&f.dir);
    f.app.sound.open = true;
    f.app.sound.page = Page::Music;
    frame(&mut f);
    frame(&mut f);
    assert_eq!(f.app.sound.error, None);
    let list = f.app.sound.music.library.as_ref().unwrap().lists[0].clone();
    assert_eq!(list.tracks.len(), 2);

    // Another recording, through the window, checked first.
    let track = Target::Track("song_one".into());
    assert_eq!(
        f.app.music_action(MusicAction::Import(track.clone())),
        Ok(None)
    );
    assert_eq!(f.app.sound_import_target(), Some(&track));
    f.app.sound_import.set_file(file.display().to_string());
    frame(&mut f);
    f.app.sound_import_do(&track, Pressed::Check);
    assert_eq!(f.app.sound_import.error, None);
    assert!(f.app.sound_import.outcome.is_some());
    assert_eq!(head(&f), 0, "a check records nothing");
    f.app.sound_import_do(&track, Pressed::Record);
    assert_eq!(f.app.sound_import.error, None);
    assert!(f.app.sound_import.done.is_some());
    assert_eq!(head(&f), 1);
    frame(&mut f);

    // A station of its own, and a song less.
    let station = MusicAction::AddStation {
        city: "mia".into(),
        songs: vec!["song_two".into()],
    };
    assert!(f.app.music_action(station).unwrap().is_some());
    let less = MusicAction::Remove {
        list: list.id.clone(),
        name: "song_two".into(),
    };
    assert!(f.app.music_action(less).unwrap().is_some());
    assert_eq!(head(&f), 3);
    frame(&mut f);
    frame(&mut f);
    let library = f.app.sound.music.library.as_ref().unwrap();
    assert_eq!(library.lists[0].tracks.len(), 1, "the page follows");
}

#[test]
fn the_voice_page_checks_and_records_a_table() {
    let mut f = fixture("voices", |dir| mini::write_sound(dir).unwrap());
    wav(&f.dir);
    let table = f.dir.join("voices.csv");
    std::fs::write(&table, "line;file;en\nd_one;new.wav;New words.\n").unwrap();
    f.app.sound.open = true;
    f.app.sound.page = Page::Voices;
    f.app.sound.voices.set(table);
    let mut page = std::mem::take(&mut f.app.sound.voices);
    let check = VoicesAction::Import { check: true };
    assert_eq!(f.app.voices_action(&mut page, &check), Ok(None));
    assert_eq!(page.report.as_ref().unwrap().recorded.len(), 1);
    assert_eq!(head(&f), 0);
    let record = VoicesAction::Import { check: false };
    assert!(f.app.voices_action(&mut page, &record).unwrap().is_some());
    assert_eq!(head(&f), 1);
    f.app.sound.voices = page;
    frame(&mut f);
    frame(&mut f);
    assert_eq!(f.app.sound.error, None);
}
