//! Another mod, project or workspace to compare the tables with.

use std::path::Path;

use super::sheet::{Indexed, RESOURCES};
use crate::game::GameInstance;
use crate::mods::{ModArchive, ModManager, ModResource};
use crate::project::{PROJECT_FILE, ProjectConfig};
use crate::resource::delta;
use crate::tunables::locate;
use crate::workspace::{Blob, ResourceKey, Workspace};
use crate::{Error, Result};

/// The resources of the tables as another mod or project has them.
#[derive(Debug)]
pub struct Other {
    /// Name of the mod, or the path that was opened.
    pub title: String,
    pub(super) parts: Vec<Option<Indexed>>,
}

impl Other {
    /// Opens a mod package (`.zip`), an installed mod by its id, a
    /// project folder or a workspace folder. What the mod does not touch has
    /// the value of the game.
    pub fn open(game: &GameInstance, ws: Option<&Workspace>, what: &str) -> Result<Self> {
        let path = Path::new(what);
        if path.is_file() {
            let mut package = ModArchive::open(path)?;
            // A mod with variants: as it is installed when nothing is chosen.
            let manifest = package.manifest();
            let manifest = manifest.chosen(&manifest.default_choice());
            return Self::of_mod(game, ws, manifest.name, &manifest.resources, |blob| {
                package.read_payload(blob)
            });
        }
        if path.is_dir() {
            let dir = if Workspace::exists(path) {
                path.to_owned()
            } else if path.join(PROJECT_FILE).is_file() {
                ProjectConfig::read(path)?
                    .workspace_dir(path)
                    .ok_or_else(|| {
                        Error::InvalidArgument(format!(
                            "{what}: the project has no workspace of its own"
                        ))
                    })?
            } else {
                return Err(Error::InvalidArgument(format!(
                    "{what} holds neither a workspace nor a project"
                )));
            };
            let theirs = Workspace::open_read_only(dir)?;
            return Self::read(game, ws, what.to_owned(), |key, base| {
                match theirs.change(key) {
                    Some(change) if change.removed => Ok(None),
                    Some(_) => theirs.data(key),
                    None => Ok(Some(base)),
                }
            });
        }
        let manager = ModManager::open(game)?;
        let Some(installed) = manager.get(what) else {
            return Err(Error::InvalidArgument(format!(
                "{what} is neither a mod package, a project, a workspace, nor an installed mod"
            )));
        };
        let store = installed.store();
        Self::of_mod(
            game,
            ws,
            installed.manifest.name.clone(),
            &installed.manifest.resources,
            |blob| store.get(blob),
        )
    }

    fn of_mod(
        game: &GameInstance,
        ws: Option<&Workspace>,
        title: String,
        resources: &[ModResource],
        mut payload: impl FnMut(&Blob) -> Result<Vec<u8>>,
    ) -> Result<Self> {
        Self::read(game, ws, title, |key, base| {
            let mut data = base;
            for resource in resources.iter().filter(|r| r.key == *key) {
                if resource.removed {
                    return Ok(None);
                }
                let given = payload(&resource.payload)?;
                data = match resource.is_delta() {
                    true => delta::apply_resource(key.type_id, &given, &data)?.data,
                    false => given,
                };
            }
            Ok(Some(data))
        })
    }

    /// `give`: the data of a resource, from the data it has without the
    /// workspace; `None` when it is removed.
    fn read(
        game: &GameInstance,
        ws: Option<&Workspace>,
        title: String,
        mut give: impl FnMut(&ResourceKey, Vec<u8>) -> Result<Option<Vec<u8>>>,
    ) -> Result<Self> {
        let parts = RESOURCES
            .iter()
            .map(|key| {
                let key: ResourceKey = key.parse()?;
                let Ok((stream, index)) = locate(game, &key) else {
                    return Ok(None);
                };
                let base = match ws {
                    Some(ws) => match ws.change(&key) {
                        Some(change) => ws.store().get(change.made_on())?,
                        None => ws.current_data(game, stream, index)?,
                    },
                    None => game.open_stream(stream)?.resource_data(index)?,
                };
                give(&key, base)?
                    .map(|data| Indexed::parse(key.type_id, &data))
                    .transpose()
            })
            .collect::<Result<Vec<_>>>()?;
        Ok(Self { title, parts })
    }
}
