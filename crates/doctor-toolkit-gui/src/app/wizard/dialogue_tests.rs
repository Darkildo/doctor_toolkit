//! A conversation made in the window on the miniature game: the wizard, the
//! tab of the new dialogue before anything is written, the wizard of voice
//! lines started for one of its lines.

use std::sync::Arc;

use doctor_toolkit::game::GameInstance;
use doctor_toolkit::testing::{self as mini, dialogue as talk};

use super::*;
use crate::settings::{Settings, Store};
use crate::views::VoiceRequest;

fn frame(ctx: &egui::Context, app: &mut BrowserApp) {
    use eframe::App as _;
    let input = egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(
            egui::Pos2::ZERO,
            egui::vec2(1280.0, 800.0),
        )),
        ..Default::default()
    };
    let mut eframe_frame = eframe::Frame::_new_kittest();
    let mut output = ctx.run_ui(input, |ui| app.ui(ui, &mut eframe_frame));
    output.textures_delta.clear();
}

#[test]
fn a_conversation_is_made_and_shown_before_anything_is_written() {
    let dir = std::env::temp_dir().join(format!("dt-dialogue-wizard-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    mini::write_game(&dir).unwrap();
    talk::write_dialogues(&dir).unwrap();
    let ctx = egui::Context::default();
    let cc = eframe::CreationContext::_new_kittest(ctx.clone());
    let store = Store { dir: None };
    let mut app = BrowserApp::new(&cc, None, None, None, Settings::default(), store);
    app.notes.log_to_file = false;
    app.wizards.preset_used = true;
    app.level_preset_used = true;
    let game = Arc::new(GameInstance::open(&dir).unwrap());
    app.index = Some(Arc::new(game.build_index(|_| {}).0));
    app.game = Some(game);
    app.open_workspace();

    let mut w = app.new_wizard(Kind::Dialogue, &Start::default());
    assert!(w.state.task_ref().check(0, &app).is_err(), "nothing said");
    let State::Dialogue(d) = &mut w.state else {
        panic!("the wizard of conversations");
    };
    for (key, value) in [
        ("clips", "00c0ffee"),
        ("name", "doctor_guard"),
        ("say", "Who_goes_there?"),
        ("answer1", "A_friend"),
        ("reply1", "Come_in."),
        ("answer2", "Nobody"),
        ("npc", &talk::CHARACTER.to_string()),
        ("message", "guard_spawned"),
        ("result", "guard_friend"),
    ] {
        d.preset(key, value, &mut app);
    }
    app.wizard_next(&mut w);
    app.wizard_next(&mut w);
    assert_eq!((w.error.as_deref(), w.step), (None, 2));
    app.wizard_record(&mut w);
    assert_eq!(w.error, None);
    let ws = app.workspace.as_ref().unwrap();
    assert_eq!(ws.head(), 1, "one operation");

    // Its tab: the graph, with nothing to complain about.
    let loc = app.dialogue_at("doctor_guard").expect("staged");
    let id = app.open_resource_tab(loc);
    frame(&ctx, &mut app);
    frame(&ctx, &mut app);
    let doc = &app.docs[&id];
    assert_eq!(doc.error, None);
    assert!(!doc.views.is_empty());

    // The same wizard started from it gives it to a character.
    let start = Start {
        loc: Some(loc),
        model: None,
    };
    let w = app.new_wizard(Kind::Dialogue, &start);
    assert_eq!(w.state.task_ref().steps().len(), 1);

    // The recording of its first line is asked for with all that is known.
    app.record_voice(VoiceRequest {
        speaker: None,
        event: "F2F_HELLO".into(),
        subtitles: vec![("en".into(), "Hello.".into())],
    });
    let voice = app
        .wizards
        .tabs
        .values()
        .find_map(|w| match &w.state {
            State::Voice(v) => Some(v),
            _ => None,
        })
        .unwrap();
    assert_eq!((voice.event.as_str(), voice.only), ("F2F_HELLO", true));
    assert_eq!(voice.subtitles[0], ("EN".to_owned(), "Hello.".to_owned()));
    let _ = std::fs::remove_dir_all(&dir);
}
