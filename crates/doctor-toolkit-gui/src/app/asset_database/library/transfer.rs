//! Preview and decisions contain no open database handles.
use super::*;
use doctor_toolkit::project::snapshot::{Decision, Match, Publication, Transfer};

#[derive(Clone)]
pub(in crate::app::asset_database) struct Migration {
    target: SnapshotInfo,
    checked: Option<Arc<Publication>>,
    plan: Arc<Transfer>,
    choices: Vec<Option<Decision>>,
    selected: usize,
    structure_checked: bool,
    out: Option<PathBuf>,
}

fn label(status: Match) -> &'static str {
    tr(match status {
        Match::SameBase => "migration.same",
        Match::AlreadyPresent => "migration.present",
        Match::ChangedBase => "migration.changed",
        Match::Moved => "migration.moved",
        Match::Missing => "migration.missing",
        Match::Ambiguous => "migration.ambiguous",
        Match::IncompletePair => "migration.incomplete",
    })
}

impl Migration {
    pub(super) fn new(info: SnapshotInfo, root: &Path) -> Result<Self> {
        let game = GameInstance::from_database(info.open()?);
        let plan = Arc::new(Transfer::preview(root, &game)?);
        let choices: Vec<_> = plan
            .rows()
            .iter()
            .map(|row| row.default_decision())
            .collect();
        let selected = choices.iter().position(Option::is_none).unwrap_or(0);
        Ok(Self {
            target: info,
            checked: None,
            plan,
            choices,
            selected,
            structure_checked: false,
            out: None,
        })
    }

    pub(super) fn check(mut self, out: &Path) -> Result<Self> {
        if !self.plan.structure().is_empty() && !self.structure_checked {
            return Err(Error::InvalidArgument(tr("migration.accept").into()));
        }
        self.checked = Some(Arc::new(self.plan.review(&self.choices, out)?));
        self.out = Some(out.into());
        Ok(self)
    }

    pub(super) fn apply(&self, out: &Path) -> Result<Project> {
        self.checked
            .as_ref()
            .filter(|r| {
                r.matches(&self.plan, &self.choices, out)
                    && (self.plan.structure().is_empty() || self.structure_checked)
            })
            .ok_or_else(|| Error::InvalidArgument(tr("migration.check").into()))?
            .publish()
    }

    pub(super) fn ui(&mut self, ui: &mut egui::Ui) -> Option<Action> {
        let config = self.plan.project();
        ui.strong(format!(
            "{} · {} → {}",
            config.project.name,
            &config.game.database_sha256[..12],
            self.target.name
        ));
        ui.label(self.plan.root().display().to_string());
        ui.weak(tr("migration.scope"));
        let pending = self.choices.iter().filter(|c| c.is_none()).count();
        let count = self
            .choices
            .iter()
            .filter(|c| matches!(c, Some(Decision::Copy | Decision::At(_))))
            .count();
        ui.horizontal_wrapped(|ui| {
            ui.label(trf(
                "migration.summary",
                &[
                    ("count", &count),
                    ("total", &self.choices.len()),
                    ("pending", &pending),
                    ("lost", &self.plan.unavailable().len()),
                ],
            ));
            if pending > 0 && ui.button(tr("migration.next")).clicked() {
                let len = self.choices.len();
                if let Some(i) = (1..=len)
                    .map(|d| (self.selected + d) % len)
                    .find(|&i| self.choices[i].is_none())
                {
                    self.selected = i;
                }
            }
        });
        let unavailable = self.plan.unavailable();
        if !unavailable.is_empty() {
            ui.collapsing(tr("migration.unavailable"), |ui| {
                egui::ScrollArea::vertical()
                    .id_salt("transfer-unavailable")
                    .max_height(4.0 * ROW_HEIGHT)
                    .show_rows(ui, ROW_HEIGHT, unavailable.len(), |ui, range| {
                        for key in &unavailable[range] {
                            let name = key.to_string();
                            ui.add(egui::Label::new(&name).truncate())
                                .on_hover_text(&name);
                        }
                    });
            });
        }
        let mut action = None;
        let group = self.plan.structure();
        if !group.is_empty() {
            ui.label(trf(
                "migration.structure",
                &[
                    ("added", &group.added.len()),
                    ("removed", &group.affected.len()),
                    ("streams", &group.streams.len()),
                ],
            ));
            if let Some(reason) = &group.conflict {
                ui.colored_label(
                    ui.visuals().warn_fg_color,
                    format!("{} · {reason}", tr("migration.conflict")),
                );
            } else {
                let coverage = group.coverage;
                ui.weak(trf(
                    "migration.coverage",
                    &[
                        ("links", &group.dependencies.len()),
                        ("streams", &coverage.unreadable_streams),
                        ("records", &coverage.unreadable_records),
                        ("unknown", &coverage.unscanned_records),
                    ],
                ));
                ui.collapsing(tr("migration.links"), |ui| {
                    let add = group.added.len();
                    let remove = add + group.affected.len();
                    let streams = remove + group.streams.len();
                    egui::ScrollArea::vertical()
                        .id_salt("transfer-links")
                        .max_height(6.0 * ROW_HEIGHT)
                        .show_rows(
                            ui,
                            ROW_HEIGHT,
                            streams + group.dependencies.len(),
                            |ui, range| {
                                for i in range {
                                    let name = if i < add {
                                        format!("+ {}", group.added[i].key)
                                    } else if i < remove {
                                        format!("− {}", group.affected[i - add])
                                    } else if i < streams {
                                        let stream = &group.streams[i - remove];
                                        format!(
                                            "+ {} · {} · {}",
                                            stream.name,
                                            stream.parent,
                                            stream.tocs.join(", ")
                                        )
                                    } else {
                                        let edge = &group.dependencies[i - streams];
                                        let target = edge
                                            .target
                                            .as_ref()
                                            .map(ToString::to_string)
                                            .unwrap_or_else(|| {
                                                format!(
                                                    "? {}",
                                                    edge.unresolved.as_deref().unwrap_or_default()
                                                )
                                            });
                                        format!("{} · {} → {target}", edge.source, edge.field)
                                    };
                                    let key = if i >= streams {
                                        let link = &group.dependencies[i - streams];
                                        if group.added.iter().any(|c| c.key == link.source) {
                                            link.target.as_ref()
                                        } else {
                                            Some(&link.source)
                                        }
                                    } else if (add..remove).contains(&i) {
                                        Some(&group.affected[i - add])
                                    } else {
                                        None
                                    };
                                    if let Some(key) =
                                        key.filter(|k| !group.added.iter().any(|c| c.key == **k))
                                    {
                                        if ui
                                            .add(egui::Button::new(&name).truncate())
                                            .on_hover_text(format!(
                                                "{} · {name}",
                                                tr("migration.graph")
                                            ))
                                            .clicked()
                                        {
                                            action = Some(Action::Inspect(Box::new((
                                                self.target.clone(),
                                                key.clone(),
                                            ))));
                                        }
                                    } else {
                                        ui.add(egui::Label::new(&name).truncate())
                                            .on_hover_text(&name);
                                    }
                                }
                            },
                        );
                });
                ui.checkbox(&mut self.structure_checked, tr("migration.accept"));
            }
        }
        let approved = group.is_empty() || self.structure_checked;
        ui.horizontal_wrapped(|ui| {
            if ui.button(tr("asset_db.parent")).clicked()
                && let Some(parent) = rfd::FileDialog::new()
                    .set_title(tr("asset_db.parent"))
                    .pick_folder()
            {
                self.out = Some(parent.join(format!(
                    "{}-{}",
                    self.plan.project().project.id,
                    self.target.name
                )));
            }
            if let Some(out) = &self.out {
                ui.label(out.display().to_string());
                let valid = self.plan.validate(&self.choices).is_ok() && approved;
                if self
                    .checked
                    .as_ref()
                    .is_some_and(|r| !r.matches(&self.plan, &self.choices, out) || !approved)
                {
                    self.checked = None;
                }
                if ui
                    .add_enabled(valid, egui::Button::new(tr("migration.check")))
                    .clicked()
                {
                    action = Some(Request::CheckTransfer(self.clone(), out.clone()).action());
                }
                if ui
                    .add_enabled(
                        valid && self.checked.is_some(),
                        egui::Button::new(tr("migration.apply")),
                    )
                    .clicked()
                {
                    action = Some(Request::Transfer(self.clone(), out.clone()).action());
                }
                if !valid && pending == 0 && approved {
                    ui.colored_label(ui.visuals().warn_fg_color, tr("migration.invalid"));
                }
            }
        });
        if let Some(checked) = &self.checked {
            for left in &checked.leftovers {
                ui.colored_label(
                    ui.visuals().warn_fg_color,
                    trf(
                        "migration.left",
                        &[
                            ("path", &left.path.display()),
                            ("size", &human_size(left.bytes)),
                        ],
                    ),
                );
            }
            ui.label(trf(
                "migration.report",
                &[
                    ("changes", &checked.changes),
                    ("files", &checked.assembly.len()),
                    ("skipped", &checked.skipped.len()),
                    ("sources", &checked.sources.len()),
                ],
            ));
            if let Some(zip) = &checked.archive {
                ui.label(trf(
                    "migration.zip",
                    &[
                        ("size", &human_size(zip.file_size)),
                        ("count", &zip.resources),
                    ],
                ));
                if !zip.notes.is_empty() {
                    ui.collapsing(tr("migration.notes"), |ui| {
                        for note in &zip.notes {
                            ui.label(note);
                        }
                    });
                }
            } else {
                ui.weak(tr("migration.empty"));
            }
            ui.collapsing(tr("migration.files"), |ui| {
                egui::ScrollArea::vertical()
                    .id_salt("transfer-report")
                    .max_height(5.0 * ROW_HEIGHT)
                    .show(ui, |ui| {
                        for key in &checked.skipped {
                            ui.label(format!("{} · {key}", tr("migration.skip")));
                        }
                        for file in &checked.assembly {
                            ui.monospace(file);
                        }
                    });
            });
        }
        ui.separator();
        let Some(row) = self.plan.rows().get(self.selected) else {
            return action;
        };
        ui.strong(format!("{} · {}", label(row.status), row.change.key));
        let decision = &mut self.choices[self.selected];
        let place = decision
            .as_ref()
            .and_then(|d| row.placement(d))
            .or_else(|| row.placement(&Decision::Copy));
        let show = |ui: &mut egui::Ui,
                    part: &doctor_toolkit::workspace::Change,
                    base: Option<&doctor_toolkit::workspace::Blob>| {
            let target = base.map_or("—", |b| &b.sha256[..12]);
            ui.monospace(trf(
                "migration.hashes",
                &[
                    ("from", &&part.made_on().sha256[..12]),
                    ("to", &target),
                    ("edit", &&part.payload.sha256[..12]),
                    ("extra", &row.other_streams),
                ],
            ));
        };
        show(ui, &row.change, place.map(|p| &p.base));
        if let Some(part) = &row.partner {
            ui.label(format!("{} · {}", tr("migration.pair"), part.key));
            show(
                ui,
                part,
                place.and_then(|p| p.partner.as_ref().map(|(_, b)| b)),
            );
        }
        if let Some(place) = place {
            ui.horizontal_wrapped(|ui| {
                if ui.link(tr("migration.graph")).clicked() {
                    action = Some(Action::Inspect(Box::new((
                        self.target.clone(),
                        place.key.clone(),
                    ))));
                }
                if let Some(file) = self
                    .checked
                    .as_ref()
                    .and_then(|r| r.sources.get(&place.key))
                    && let Some(out) = &self.out
                    && ui
                        .link(file)
                        .on_hover_text(tr("migration.copy_path"))
                        .clicked()
                {
                    ui.ctx().copy_text(out.join(file).display().to_string());
                }
            });
            ui.label(format!("→ {} · {}", place.key.stream, label(place.content)));
        }
        if row.placements.len() > 1 || (row.destination.is_none() && !row.placements.is_empty()) {
            egui::ComboBox::from_id_salt(("transfer-target", self.selected))
                .selected_text(tr("migration.choose"))
                .show_ui(ui, |ui| {
                    for p in &row.placements {
                        let hashes = p.partner.as_ref().map_or_else(
                            || p.base.sha256[..12].to_owned(),
                            |(_, part)| {
                                format!("{} + {}", &p.base.sha256[..12], &part.sha256[..12])
                            },
                        );
                        let copy = if p.content == Match::ChangedBase {
                            tr("migration.replace")
                        } else {
                            tr("migration.copy")
                        };
                        let title = format!(
                            "{copy} → {} · {} · {hashes}",
                            p.key.stream,
                            label(p.content)
                        );
                        ui.selectable_value(decision, Some(Decision::At(p.key.clone())), title);
                    }
                });
        }
        ui.horizontal_wrapped(|ui| {
            if let Some(p) = row.placement(&Decision::Copy) {
                let copy = if p.content == Match::ChangedBase {
                    tr("migration.replace")
                } else {
                    tr("migration.copy")
                };
                ui.radio_value(
                    decision,
                    Some(Decision::Copy),
                    format!("{copy} → {}", p.key.stream),
                );
            }
            ui.radio_value(decision, Some(Decision::Skip), tr("migration.skip"));
        });
        ui.separator();
        egui::ScrollArea::vertical()
            .id_salt("transfer-rows")
            .show_rows(ui, ROW_HEIGHT, self.choices.len(), |ui, range| {
                for i in range {
                    let row = &self.plan.rows()[i];
                    let decision = match &self.choices[i] {
                        None => "?",
                        Some(Decision::Skip) => tr("migration.skip"),
                        Some(Decision::Copy | Decision::At(_)) => tr("migration.copy"),
                    };
                    let title =
                        format!("{} · {} · {}", decision, label(row.status), row.change.key);
                    if ui
                        .add_sized(
                            [ui.available_width(), ROW_HEIGHT],
                            egui::Button::selectable(self.selected == i, &title).truncate(),
                        )
                        .on_hover_text(&title)
                        .clicked()
                    {
                        self.selected = i;
                    }
                }
            });
        action
    }
}
