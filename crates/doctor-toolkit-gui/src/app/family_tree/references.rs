//! Direct references to an actor are evidence of use, not proof that a
//! particular mission or cutscene runs. Keep the two target GUIDs distinct.
use super::BrowserApp;
use crate::app::{
    FileSel,
    tasks::{Ended, Touches},
};
use doctor_toolkit::{
    level::{edit, refs::Reference},
    npc::families::{Links, Person},
    resource::simgroup::Guid,
};
use doctor_toolkit_mods::i18n::tr;
use egui::Ui;

type Stamp = (usize, u64);

#[derive(Default)]
pub(super) struct View {
    results: Option<(Stamp, Links)>,
    request: Option<Request>,
}

enum Request {
    Scan,
    Dialogue(String),
    Object(Reference),
}

impl View {
    pub(super) fn stale(&self, stamp: Stamp) -> bool {
        self.results
            .as_ref()
            .is_some_and(|(previous, _)| *previous != stamp)
    }

    pub(super) fn show(&mut self, ui: &mut Ui, p: &Person) {
        ui.separator();
        ui.strong(tr("family.sources"));
        if let Some(path) = &p.dialogue {
            ui.label(tr("family.dialogue"));
            if ui.link(path).clicked() {
                self.request = Some(Request::Dialogue(path.clone()));
            }
        }
        ui.weak(tr("family.sources_scope"));
        let Some((_, links)) = &self.results else {
            if ui.button(tr("family.inspect")).clicked() {
                self.request = Some(Request::Scan);
            }
            return;
        };
        for (kind, id) in [("SimNpc", p.sim), ("CommonNPC", p.template)] {
            let refs = links.to(id);
            ui.label(format!("{kind} · {}", refs.len()))
                .on_hover_text(id.to_string());
            for r in refs {
                let text = format!("{} #{} · {}", r.class, r.object, r.attribute);
                if ui.link(text).on_hover_text(r.key.to_string()).clicked() {
                    self.request = Some(Request::Object(r.clone()));
                }
                ui.small(&r.key.stream);
            }
        }
    }
}

impl BrowserApp {
    pub(super) fn family_reference_action(&mut self) {
        let Some(action) = self.family_tree.references.request.take() else {
            return;
        };
        self.family_tree.error = None;
        let Some(game) = self.game.clone() else {
            return;
        };
        match action {
            Request::Scan => {
                let ws = match self.family_reader() {
                    Ok(ws) => ws,
                    Err(error) => {
                        self.family_tree.error = Some(error);
                        return;
                    }
                };
                let stamp = self.history_place();
                let catalog = self.family_tree.catalog.clone();
                self.run_task(
                    tr("family.inspect").to_owned(),
                    Touches::Nothing,
                    move || catalog.references(&game, &ws),
                    move |app, result| match result {
                        Ended::Done(links) => {
                            app.family_tree.references.results = Some((stamp, links))
                        }
                        Ended::Failed(error) => app.family_tree.error = Some(error),
                        Ended::Cancelled => (),
                    },
                );
            }
            Request::Dialogue(path) => {
                if let Some(stream) = game.find_stream(&path) {
                    self.open_file(FileSel::Stream(stream), true);
                    self.family_tree.open = false;
                } else {
                    self.family_tree.error = Some(tr("family.missing_stream").to_owned());
                }
            }
            Request::Object(r) => {
                let Some(loc) = self.locate_key(&r.key.to_string()) else {
                    self.family_tree.error = Some(tr("family.no_tab").to_owned());
                    return;
                };
                let result = self.family_reader().and_then(|ws| {
                    let at = doctor_toolkit::level::Location {
                        stream: loc.stream,
                        resource: loc.resource,
                    };
                    let group = edit::current_group(&game, &ws, at).map_err(|e| e.to_string())?;
                    let target = r.guid.parse::<Guid>().map_err(|e| e.to_string())?;
                    if group
                        .objects
                        .get(r.object)
                        .is_some_and(|o| o.links.contains(&target))
                        || group
                            .references_to(&target)
                            .iter()
                            .any(|(i, _, _)| *i == r.object)
                    {
                        Ok(())
                    } else {
                        Err(tr("family.stale_link").to_owned())
                    }
                });
                match result {
                    Ok(()) => {
                        self.show_group_object(loc, r.object);
                        self.family_tree.open = false;
                    }
                    Err(error) => {
                        self.family_tree.references.results = None;
                        self.family_tree.error = Some(error);
                    }
                }
            }
        }
    }
}

#[test]
fn a_link_opens_the_current_group_and_a_stale_reference_does_not() {
    use crate::app::details::tests::fixture_with;
    use doctor_toolkit::{npc::families::Catalog, testing as mini};

    let mut f = fixture_with("family-reference", |root| {
        mini::write_extra_streams(root).unwrap();
        mini::write_characters(root).unwrap();
    });
    let app = &mut f.app;
    let history = app.history_place();
    let catalog = Catalog::read(
        app.game.as_ref().unwrap(),
        app.index.as_ref().unwrap(),
        app.workspace.as_ref().unwrap(),
        "en",
    )
    .unwrap();
    let template = catalog.people[0].template;
    let w = &mut app.family_tree;
    w.catalog = catalog;
    w.open = true;
    w.references.request = Some(Request::Scan);
    app.family_reference_action();
    let w = &mut app.family_tree;
    let link = w.references.results.as_ref().unwrap().1.to(template)[0].clone();
    let mut stale = link.clone();
    stale.object = usize::MAX;
    w.references.request = Some(Request::Object(stale));
    app.family_reference_action();
    assert!(app.family_tree.open);
    assert!(app.family_tree.error.is_some());
    app.family_tree.references.request = Some(Request::Object(link.clone()));
    app.family_reference_action();
    assert!(!app.family_tree.open);
    assert!(app.family_tree.error.is_none());
    let loc = app.locate_key(&link.key.to_string()).unwrap();
    assert!(app.docs.values().any(|d| d.loc == loc));
    assert_eq!(app.history_place(), history);
}
