//! Compact report tied to the current run. Never trust actor indices from
//! another journal: the same index can identify a different graph object.
use doctor_toolkit::logic_graph::LogicGraph;
use doctor_toolkit::logic_graph::run::{Entry, Run, compare_runs};
use doctor_toolkit_mods::i18n::{tr, trf};

use super::debug_mode::Asked;

pub(super) struct Report {
    link: String,
    uncertain: bool,
    difference: Option<Difference>,
}

struct Difference {
    number: usize,
    expected: String,
    actual: String,
    actor: Option<usize>,
}

fn line(entry: Option<&Entry>) -> String {
    entry.map_or_else(|| tr("logic_check.ended").into(), Entry::line)
}

impl Report {
    pub fn new(
        expected: &[Entry],
        run: &Run,
        graph: Option<&LogicGraph>,
        link: String,
        incomplete: bool,
    ) -> Self {
        let actual = run.journal();
        let result = compare_runs(expected, actual);
        let difference = result.first.map(|index| {
            let left = expected.get(index);
            let right = actual.get(index);
            let actor = right
                .and_then(Entry::subject)
                .and_then(|who| who.actor)
                .or_else(|| {
                    let who = left?.subject()?;
                    let guid = who.guid.as_deref()?;
                    let found = run.find(guid);
                    let [i] = found.as_slice() else { return None };
                    let actor = run.actors().get(*i)?;
                    (actor.guid.to_string() == guid
                        && who.class.as_deref() == Some(actor.class.as_str()))
                    .then_some(*i)
                })
                .filter(|&i| {
                    run.actors().get(i).is_some_and(|a| {
                        graph
                            .and_then(|g| g.node_of(a.location, a.object))
                            .is_some()
                    })
                });
            let mut expected = line(left);
            let mut actual = line(right);
            if expected == actual
                && let (Some(a), Some(b)) = (left, right)
            {
                // A short label rounds time and can hide distinct recipients.
                expected = serde_json::to_string(a).unwrap_or(expected);
                actual = serde_json::to_string(b).unwrap_or(actual);
            }
            Difference {
                number: index + 1,
                expected,
                actual,
                actor,
            }
        });
        Self {
            link,
            uncertain: incomplete || result.uncertain,
            difference,
        }
    }

    #[cfg(test)]
    pub(super) fn detail(&self) -> Option<(Option<usize>, &str, &str)> {
        self.difference
            .as_ref()
            .map(|d| (d.actor, d.expected.as_str(), d.actual.as_str()))
    }

    pub fn ui(&self, ui: &mut egui::Ui, run: &Run) -> Option<Asked> {
        let mut asked = None;
        egui::ScrollArea::vertical()
            .id_salt("run-first-difference")
            .auto_shrink(false)
            .show(ui, |ui| {
                if let Some(difference) = &self.difference {
                    ui.horizontal_wrapped(|ui| {
                        ui.strong(trf("logic_check.first", &[("n", &difference.number)]));
                        if let Some(i) = difference.actor
                            && let Some(actor) = run.actors().get(i)
                        {
                            if ui
                                .link(trf("logic_check.goto", &[("actor", &actor.label())]))
                                .on_hover_text(format!(
                                    "{}#{} · {}",
                                    actor.stream, actor.location.resource, actor.guid
                                ))
                                .clicked()
                            {
                                asked = Some(Asked::Select(i));
                            }
                        } else {
                            ui.small(tr("logic_check.no_node"));
                        }
                    });
                    ui.label(trf(
                        "logic_check.expected",
                        &[("event", &difference.expected)],
                    ));
                    ui.label(trf("logic_check.actual", &[("event", &difference.actual)]));
                } else {
                    ui.strong(tr("logic_check.matches"));
                }
                if self.uncertain {
                    ui.label(tr("logic_check.uncertain"));
                }
                ui.small(&self.link);
            });
        asked
    }
}
