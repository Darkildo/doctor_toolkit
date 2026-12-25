//! The New car wizard without a window on the miniature game.

use std::path::PathBuf;
use std::sync::Arc;

use doctor_toolkit::game::GameInstance;
use doctor_toolkit::testing::{self as mini, cars};

use super::*;
use crate::settings::{Settings, Store};

struct Fixture {
    dir: PathBuf,
    app: BrowserApp,
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn fixture(name: &str) -> Fixture {
    let dir = std::env::temp_dir().join(format!("dt-car-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    mini::write_game(&dir).unwrap();
    mini::write_languages(&dir).unwrap();
    mini::write_extra_streams(&dir).unwrap();
    mini::write_town(&dir).unwrap();
    cars::write_cars(&dir).unwrap();
    std::fs::write(dir.join("van.glb"), cars::car_glb()).unwrap();
    let ctx = egui::Context::default();
    let cc = eframe::CreationContext::_new_kittest(ctx);
    let mut app = BrowserApp::new(
        &cc,
        None,
        None,
        None,
        Settings::default(),
        Store { dir: None },
    );
    app.notes.log_to_file = false;
    app.wizards.preset_used = true;
    let game = Arc::new(GameInstance::open(&dir).unwrap());
    let (index, errors) = game.build_index(|_| {});
    assert!(errors.is_empty(), "{errors:?}");
    app.game = Some(game);
    app.index = Some(Arc::new(index));
    Fixture { dir, app }
}

fn of(w: &mut Wizard) -> &mut car::Car {
    match &mut w.state {
        State::Car(c) => c,
        _ => panic!(),
    }
}

fn stays(app: &mut BrowserApp, w: &mut Wizard) {
    let step = w.step;
    app.wizard_next(w);
    assert_eq!(w.step, step);
    assert!(w.error.is_some(), "it says why");
}

fn next(app: &mut BrowserApp, w: &mut Wizard) {
    let step = w.step;
    app.wizard_next(w);
    assert_eq!((w.step, &w.error), (step + 1, &None));
}

#[test]
fn a_car_is_made_step_by_step() {
    let mut f = fixture("steps");
    let file = f.dir.join("van.glb");
    let app = &mut f.app;
    let mut w = app.new_wizard(Kind::NewCar, &Start::default());
    assert!(app.workspace.is_none(), "an open wizard writes nothing");
    stays(app, &mut w);
    let c = of(&mut w);
    assert_eq!(c.bases.len(), 1);
    c.base = Some(0);
    c.id = "My van".into();
    stays(app, &mut w);
    of(&mut w).id = "van".into();
    next(app, &mut w);

    // A file that is no model is told; a right one shows its parts.
    stays(app, &mut w);
    of(&mut w).set_file(app, PathBuf::from("/nowhere/car.glb"));
    stays(app, &mut w);
    let c = of(&mut w);
    c.set_file(app, file);
    let plan = c.plan.clone().unwrap().unwrap();
    assert_eq!(plan.wheels.len(), 4);
    assert!(
        plan.parts
            .iter()
            .any(|p| p.part == "hood" && p.from == "none")
    );
    // The hood of the base can stay.
    c.keep.push("hood".into());
    c.plan(app);
    let plan = c.plan.clone().unwrap().unwrap();
    assert!(
        plan.parts
            .iter()
            .any(|p| p.part == "hood" && p.from == "base")
    );
    next(app, &mut w);
    assert!(app.workspace.as_ref().is_none_or(|ws| ws.is_empty()));

    let c = of(&mut w);
    assert_eq!(c.levels, [("gf2/town".to_owned(), false)]);
    c.levels[0].1 = true;
    c.place.position = Some([4.0, 0.0, 6.0]);
    stays(app, &mut w);
    of(&mut w).place.stream = mini::YARD.into();
    next(app, &mut w);
    let lines = w.state.task_ref().summary(app).join("\n");
    for part in ["van", cars::CAR, "gf2/town", mini::YARD] {
        assert!(lines.contains(part), "{part}: {lines}");
    }
    app.wizard_record(&mut w);
    assert_eq!(w.error, None);
    assert_eq!(app.workspace.as_ref().unwrap().head(), 1, "one operation");
    let c = of(&mut w);
    let made = c.made.as_ref().unwrap();
    assert_eq!((made.placed.len(), made.traffic.len()), (1, 1));
    assert!(c.checked.as_ref().unwrap().ok, "{:?}", c.checked);
}
