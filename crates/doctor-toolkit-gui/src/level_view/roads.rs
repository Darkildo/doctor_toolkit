//! "Roads from a file…" of the navigation graph panel: a vehicle graph for
//! new land from a JSON plan of its roads
//! (`doctor_toolkit::resource::graph::road::RoadPlan`), stage 89.

use std::path::Path;

use doctor_toolkit::resource::graph::road::RoadPlan;
use doctor_toolkit_mods::i18n::{tr, trf};

use super::LevelAction;

/// The stream new roads go into.
#[derive(Debug, Clone, Copy, Default)]
pub struct RoadTarget(usize);

impl RoadTarget {
    /// The stream choice and the button; `streams` are those of the loaded
    /// zones with their names.
    pub fn ui(
        &mut self,
        ui: &mut egui::Ui,
        streams: &[(usize, String)],
    ) -> Option<Result<LevelAction, String>> {
        self.0 = self.0.min(streams.len().saturating_sub(1));
        let (stream, name) = streams.get(self.0)?;
        let mut action = None;
        ui.horizontal_wrapped(|ui| {
            egui::ComboBox::from_id_salt("navgraph-road-stream")
                .selected_text(name)
                .show_ui(ui, |ui| {
                    for (k, (_, name)) in streams.iter().enumerate() {
                        ui.selectable_value(&mut self.0, k, name);
                    }
                });
            if ui
                .button(tr("navgraph.roads_file"))
                .on_hover_text(tr("navgraph.roads_file_hint"))
                .clicked()
                && let Some(path) = rfd::FileDialog::new()
                    .add_filter("JSON", &["json"])
                    .pick_file()
            {
                action = Some(from_file(&path, *stream));
            }
        });
        action
    }
}

/// The plan in `path` as an edit that adds its graph to `stream`.
pub fn from_file(path: &Path, stream: usize) -> Result<LevelAction, String> {
    let wrong = |e: String| {
        trf(
            "navgraph.roads_file_wrong",
            &[("file", &path.display()), ("error", &e)],
        )
    };
    let text = std::fs::read_to_string(path).map_err(|e| wrong(e.to_string()))?;
    let plan: RoadPlan = serde_json::from_str(&text).map_err(|e| wrong(e.to_string()))?;
    Ok(LevelAction::Roads {
        stream,
        plan: Box::new(plan),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_plan_is_read_or_refused_with_the_reason() {
        let path = std::env::temp_dir().join(format!("doctor-roads-{}.json", std::process::id()));
        std::fs::write(&path, r#"{"roads":[{"points":[[0,0,0],[9,0,0]]}]}"#).unwrap();
        let Ok(LevelAction::Roads { stream, plan }) = from_file(&path, 4) else {
            panic!("a plan");
        };
        assert_eq!((stream, plan.roads.len()), (4, 1));
        std::fs::write(&path, r#"{"roads":[{"points":[], "lane":2}]}"#).unwrap();
        let e = from_file(&path, 4).err().unwrap();
        std::fs::remove_file(&path).unwrap();
        assert!(e.contains("lane"), "{e}");
    }
}
