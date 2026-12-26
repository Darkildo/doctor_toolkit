//! The first project uses one texture from the chosen installation.
//! Only the generated replacement is written, in a fresh project workspace.

use std::path::{Path, PathBuf};

use doctor_toolkit::game::{GameInstance, ResourceIndex};
use doctor_toolkit::project::{self, NewDocument};
use doctor_toolkit::resource::{
    texture::{self, Texture},
    tg4::Tg4Header,
};
use doctor_toolkit::work::{self, Stage};
use doctor_toolkit::workspace::{ResourceEdit, StorageChoice};
use doctor_toolkit::{Error, Result};
use doctor_toolkit_mods::i18n::{tr, trf};

use super::tasks::{Ended, Touches};
use super::unsaved::Leave;
use super::{BrowserApp, Command, Level};
use crate::nav::Location;

impl BrowserApp {
    pub(super) fn starter_button(&mut self, ui: &mut egui::Ui) {
        let enabled = self.index.is_some() && self.enabled(Command::ProjectNew);
        let button = egui::Button::new(tr("ux.starter"))
            .min_size(egui::vec2(ui.available_width().min(310.), 28.))
            .wrap();
        if ui
            .add_enabled(enabled, button)
            .on_hover_text(tr("ux.starter_hint"))
            .clicked()
            && let Some(parent) = rfd::FileDialog::new()
                .set_title(tr("ux.starter_folder"))
                .pick_folder()
        {
            self.start_example(parent);
        }
    }

    pub(super) fn start_example(&mut self, parent: PathBuf) {
        let (Some(game), Some(index)) = (self.disk_game(), self.index.clone()) else {
            return;
        };
        self.run_task(
            tr("ux.starter_task").to_owned(),
            Touches::Nothing,
            move || make_example(&game, &index, &parent),
            |app, end| match end {
                Ended::Done((root, loc)) => {
                    // If closing a draft is cancelled, the completed example
                    // remains available from Recent projects.
                    app.settings.add_recent_project(&root);
                    app.leave(Leave::OpenExample(root, loc), &app.ctx.clone());
                }
                Ended::Cancelled => {}
                Ended::Failed(error) => {
                    app.notify(Level::Error, trf("ux.starter_fail", &[("error", &error)]))
                }
            },
        );
    }
}

/// A generated checkerboard, readable even in the smallest thumbnail.
fn checkerboard(header: &Tg4Header) -> Result<Texture> {
    let mut pixels = Vec::with_capacity(128 * 128 * 4);
    for y in 0..128 {
        for x in 0..128 {
            pixels.extend_from_slice(if (x / 16 + y / 16) % 2 == 0 {
                &[240, 148, 42, 255]
            } else {
                &[24, 90, 160, 255]
            });
        }
    }
    texture::from_rgba(header, 128, 128, pixels, Some(header.mip_count()))
}

fn choice(game: &GameInstance, index: &ResourceIndex) -> Result<(Location, [ResourceEdit; 2])> {
    let mut streams = std::collections::BTreeSet::new();
    for e in &index.entries {
        if e.header.type_id == texture::TYPE_TG4H && (e.stream as usize) < game.disk_stream_count()
        {
            let stream = e.stream as usize;
            streams.insert((game.streams()[stream].len, stream));
        }
    }
    work::stage(Stage::Reading, streams.len());
    for (_, stream) in streams {
        work::check()?;
        work::item(&game.streams()[stream].rel_path);
        if let Ok(file) = game.open_stream(stream) {
            for pair in texture::pairs(file.layout()) {
                work::check()?;
                let Ok(header) = file
                    .resource_data(pair.header)
                    .and_then(|b| Tg4Header::parse(&b))
                else {
                    continue;
                };
                let Ok(replacement) = checkerboard(&header) else {
                    continue;
                };
                // Some formats store only a mask, or cannot be previewed.
                // Keep looking until two distinct, visible squares survive encoding.
                let Ok((_, _, pixels)) = replacement.rgba(0) else {
                    continue;
                };
                if pixels[3] == 0
                    || pixels[16 * 4 + 3] == 0
                    || pixels[..3] == pixels[16 * 4..16 * 4 + 3]
                {
                    continue;
                }
                let Ok(header) = replacement.header.to_bytes() else {
                    continue;
                };
                let edit = |index, data| ResourceEdit {
                    index,
                    data,
                    storage: StorageChoice::Keep,
                };
                return Ok((
                    Location {
                        stream,
                        resource: pair.header,
                    },
                    [edit(pair.header, header), edit(pair.data, replacement.data)],
                ));
            }
        }
        work::advance();
    }
    Err(Error::InvalidArgument(tr("ux.starter_missing").into()))
}

fn make_example(
    game: &GameInstance,
    index: &ResourceIndex,
    parent: &Path,
) -> Result<(PathBuf, Location)> {
    let canonical = |dir: &Path| dir.canonicalize().map_err(|e| Error::io(dir, e));
    if canonical(parent)?.starts_with(canonical(game.root())?) {
        return Err(Error::InvalidArgument(tr("ux.starter_game").into()));
    }
    let (loc, edits) = choice(game, index)?;
    work::no_return()?;
    // Reserve the name atomically, never reuse even an empty directory.
    let mut n = 1;
    let (root, name) = loop {
        let name = if n == 1 {
            "Texture Studio".to_owned()
        } else {
            format!("Texture Studio {n}")
        };
        let root = parent.join(&name);
        match std::fs::create_dir(&root) {
            Ok(()) => break (root, name),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => n += 1,
            Err(e) => return Err(Error::io(root, e)),
        }
    };
    let project = project::create_document(
        game,
        &root,
        &NewDocument {
            name,
            id: None,
            author: String::new(),
        },
    )?;
    let mut ws = project.workspace(game)?;
    ws.set_resources(game, tr("ux.starter_texture"), loc.stream, &edits)?;
    Ok((root, loc))
}
