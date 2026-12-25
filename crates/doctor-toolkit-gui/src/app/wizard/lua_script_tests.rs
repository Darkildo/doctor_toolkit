//! A Lua script written in the window on the miniature game: the wizard
//! makes it with its object, finds its text again with the comments, and
//! tells of names the game does not have.

use std::path::PathBuf;
use std::sync::Arc;

use doctor_toolkit::game::GameInstance;
use doctor_toolkit::script::deploy;
use doctor_toolkit::testing as mini;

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

fn fixture() -> Fixture {
    let dir = std::env::temp_dir().join(format!("dt-lua-wizard-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    mini::write_game(&dir).unwrap();
    mini::write_extra_streams(&dir).unwrap();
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

fn script(w: &mut Wizard) -> &mut lua_script::LuaScript {
    match &mut w.state {
        State::Script(t) => t,
        _ => panic!("another wizard"),
    }
}

/// Draws the current step.
fn draw(f: &mut Fixture, w: &mut Wizard) {
    let step = w.step.min(1);
    let input = egui::RawInput::default();
    let (app, mut tx) = (&mut f.app, Tx::default());
    let mut output = f.ctx.run_ui(input, |ui| {
        w.state.task().ui(step, ui, app, &mut tx);
    });
    output.textures_delta.clear();
}

#[test]
fn a_script_is_written_and_goes_on_with_its_comments() {
    let mut f = fixture();
    let mut w = f.app.new_wizard(Kind::LuaScript, &Start::default());
    draw(&mut f, &mut w);
    f.app.wizard_next(&mut w);
    assert!(w.error.take().is_some(), "a script needs a name");
    script(&mut w).stream = mini::LEVEL.to_owned();
    script(&mut w).name = "typed".into();
    f.app.wizard_next(&mut w);
    assert_eq!((w.step, w.error.as_deref()), (1, None));
    assert!(script(&mut w).text.contains("startup"), "a template");
    draw(&mut f, &mut w);
    // An error keeps the step; a script that never ends does not hang.
    script(&mut w).text = "x = = 1".into();
    f.app.wizard_next(&mut w);
    assert!(w.error.take().is_some());
    script(&mut w).text = "x = 1\nwhile true do end".into();
    script(&mut w).try_it();
    assert!(script(&mut w).trial().concat().contains("typed.lua:2:"));
    let text = "-- why it is there\nSendMessage('x')\nNoSuchFunction()\n";
    script(&mut w).text = text.into();
    draw(&mut f, &mut w);
    f.app.wizard_next(&mut w);
    assert_eq!((w.step, w.error.as_deref()), (2, None));
    let summary = w.state.task_ref().summary(&f.app);
    assert_eq!(summary.len(), 3, "{summary:?}");
    f.app.wizard_record(&mut w);
    assert_eq!(w.error, None);
    let ws = f.app.workspace.as_ref().unwrap();
    assert_eq!(ws.head(), 1);
    let game = f.app.game.clone().unwrap();
    let level = game.find_stream(mini::LEVEL).unwrap();
    let found = deploy::find(&game, ws, level, "typed.lua")
        .unwrap()
        .unwrap();
    assert_eq!(found.objects.len(), 1);

    // The same name again: the text as it was written.
    let mut w = f.app.new_wizard(Kind::LuaScript, &Start::default());
    script(&mut w).stream = mini::LEVEL.to_owned();
    script(&mut w).name = "typed.lua".into();
    draw(&mut f, &mut w);
    f.app.wizard_next(&mut w);
    assert_eq!(script(&mut w).text, text);
    script(&mut w).text = text.replace("why", "how");
    f.app.wizard_next(&mut w);
    f.app.wizard_record(&mut w);
    assert_eq!(w.error, None);
    assert_eq!(f.app.workspace.as_ref().unwrap().head(), 2);
}
