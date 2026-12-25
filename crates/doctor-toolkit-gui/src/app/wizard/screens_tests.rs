//! Menus, the HUD and screens made in the window on the miniature game, and
//! the view of a movie that moves what the wizard added.

use std::path::PathBuf;
use std::sync::Arc;

use doctor_toolkit::game::GameInstance;
use doctor_toolkit::screens::render::Library;
use doctor_toolkit::screens::{self, Words};
use doctor_toolkit::testing as mini;

use super::*;
use crate::movie_view::MovieView;
use crate::settings::{Settings, Store};
use crate::views::ViewAction;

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

fn fixture() -> Fixture {
    let dir = std::env::temp_dir().join(format!("dt-screens-wizard-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    mini::write_game(&dir).unwrap();
    mini::write_languages(&dir).unwrap();
    mini::write_extra_streams(&dir).unwrap();
    mini::write_interface(&dir).unwrap();
    let ctx = egui::Context::default();
    let cc = eframe::CreationContext::_new_kittest(ctx.clone());
    let (settings, store) = (Settings::default(), Store { dir: None });
    let mut app = BrowserApp::new(&cc, None, None, None, settings, store);
    app.notes.log_to_file = false;
    app.wizards.preset_used = true;
    app.level_preset_used = true;
    let game = Arc::new(GameInstance::open(&dir).unwrap());
    let (index, errors) = game.build_index(|_| {});
    assert!(errors.is_empty(), "{errors:?}");
    app.game = Some(game);
    app.index = Some(Arc::new(index));
    app.open_workspace();
    Fixture { dir, ctx, app }
}

/// Fills the wizard as a preset does, draws its steps and records it.
fn make(f: &mut Fixture, preset: &[(&str, &str)]) {
    let mut w = f.app.new_wizard(Kind::Screens, &Start::default());
    let State::Screens(t) = &mut w.state else {
        panic!("another wizard");
    };
    for (key, value) in preset {
        t.preset(key, value, &mut f.app);
    }
    for step in 0..2 {
        let (app, mut tx) = (&mut f.app, Tx::default());
        let mut output = f.ctx.run_ui(egui::RawInput::default(), |ui| {
            w.state.task().ui(step, ui, app, &mut tx);
        });
        output.textures_delta.clear();
        f.app.wizard_next(&mut w);
        assert_eq!(w.error, None);
    }
    let before = f.app.workspace.as_ref().map_or(0, |ws| ws.head());
    f.app.wizard_record(&mut w);
    assert_eq!(w.error, None);
    assert_eq!(f.app.workspace.as_ref().unwrap().head(), before + 1);
}

fn view(f: &Fixture, title: &str) -> MovieView {
    let (game, index) = (f.app.game.as_ref().unwrap(), f.app.index.as_ref().unwrap());
    let ws = f.app.workspace.as_ref().unwrap();
    let movie = screens::find(game, ws, index, None, title).unwrap();
    let lib = Library::new(game, ws, index, None);
    let words = Words::all(game, ws, index);
    MovieView::new(index.clone(), lib, words, movie)
}

#[test]
fn a_menu_item_a_counter_and_a_screen_are_made_and_moved() {
    let mut f = fixture();
    make(
        &mut f,
        &[
            ("what", "screen"),
            ("tag", "shop"),
            ("heading", "Shop"),
            ("button", "Back"),
            ("message", "open_shop"),
        ],
    );
    make(
        &mut f,
        &[("what", "item"), ("text", "Shop"), ("opens", "shop")],
    );
    make(
        &mut f,
        &[
            ("what", "hud"),
            ("name", "coins"),
            ("count", "coin_found:5"),
        ],
    );

    let mut movie = view(&f, "hud");
    movie.choose("coins");
    let was = movie.place_of();
    let Some(ViewAction::Apply { run, .. }) = movie.move_by(30.0, -4.0) else {
        panic!("nothing to record");
    };
    let game = f.app.game.clone().unwrap();
    let ws = f.app.workspace_mut().unwrap();
    let before = ws.head();
    run(&game, ws).unwrap();
    assert_eq!(ws.head(), before + 1);
    let mut movie = view(&f, "hud");
    movie.choose("coins");
    assert_eq!(movie.place_of(), [was[0] + 30.0, was[1] - 4.0]);
}
