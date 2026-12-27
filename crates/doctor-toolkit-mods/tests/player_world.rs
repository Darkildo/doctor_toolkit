//! Exercise both hosts in a separate process because the locale is global.
use std::sync::Arc;

use doctor_toolkit::game::GameInstance;
use doctor_toolkit::testing;
use doctor_toolkit_mods::i18n::{choose_language, tr};
use doctor_toolkit_mods::{ModsPanel, skin};

fn visible(out: &egui::FullOutput, screen: egui::Rect, key: &str) -> bool {
    out.shapes.iter().any(|s| {
        let egui::Shape::Text(t) = &s.shape else {
            return false;
        };
        let bounds = egui::Rect::from_min_size(t.pos, t.galley.size());
        t.galley.text() == tr(key)
            && screen.contains_rect(bounds)
            && s.clip_rect.expand(1.).contains_rect(bounds)
    })
}

#[test]
fn city_and_review_controls_fit_the_minimum_window_in_both_languages() {
    let dir = tempfile::tempdir().unwrap();
    testing::write_game(dir.path()).unwrap();
    let game = Arc::new(GameInstance::open(dir.path()).unwrap());
    for language in ["ru", "en"] {
        choose_language(Some(language));
        for standalone in [false, true] {
            let ctx = egui::Context::default();
            let mut panel = if standalone {
                skin::install(&ctx);
                ModsPanel::standalone()
            } else {
                ModsPanel::new()
            };
            panel.set_game(Some(game.clone()), &ctx);
            panel.wait();
            let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(640., 420.));
            // The first pass of a modal measures it for centering.
            for pass in 0..6 {
                if pass == 2 {
                    panel.open_world_settings();
                }
                let input = egui::RawInput {
                    screen_rect: Some(screen),
                    ..Default::default()
                };
                let mut out = ctx.run_ui(input, |ui| {
                    egui::CentralPanel::default().show(ui, |ui| {
                        if standalone {
                            ui.add_space(116.); // logo, play and settings
                        }
                        panel.show(ui, None);
                    });
                });
                out.textures_delta.clear();
                if pass == 1 {
                    assert!(
                        visible(&out, screen, "player_world.title"),
                        "entry in {language}, standalone={standalone}"
                    );
                }
                if pass == 5 {
                    for key in [
                        "quality.ny",
                        "quality.miami",
                        "quality.cuba",
                        "player_world.preview",
                        "tab.close",
                    ] {
                        assert!(
                            visible(&out, screen, key),
                            "{key} in {language}, standalone={standalone}"
                        );
                    }
                }
            }
        }
    }
}
