//! A project view of the navigation index. Re-read only workspace payloads,
//! then resolve both directions against the resulting set of anchors.

use std::collections::{BTreeMap, HashMap};

use crate::game::GameInstance;
use crate::resource::{mesh::TYPE_MESH, texture::TYPE_TG4H};
use crate::workspace::{Change, ResourceKey, Workspace};
use crate::{Error, Result, work};

use super::{Chunk, GameIndex, Record, harvest};

impl GameIndex {
    /// Apply a workspace to a game index in memory. Look records up by key.
    /// Existing records retain their positions. Additions without a position
    /// in the source are appended in the view only. The view cannot be saved
    /// as the installation's navigation cache.
    pub fn with_workspace(&self, game: &GameInstance, workspace: &Workspace) -> Result<Self> {
        workspace.check_snapshot(game)?;
        if self.workspace_view
            || self.root != game.root()
            || self.chunks.len() != game.streams().len()
            || self
                .chunks
                .iter()
                .zip(game.streams())
                .any(|(chunk, file)| chunk.rel_path != file.rel_path)
        {
            return Err(Error::InvalidArgument(
                "a workspace view requires the matching base index".into(),
            ));
        }
        let mut changes = BTreeMap::<&str, Vec<&Change>>::new();
        for change in workspace.changes() {
            changes.entry(&change.key.stream).or_default().push(change);
        }
        let mut view = Self {
            root: self.root.clone(),
            stream_names: self.stream_names.clone(),
            toc_names: self.toc_names.clone(),
            workspace_view: true,
            ..Self::default()
        };
        for (name, source) in self.stream_names.iter().zip(&self.chunks) {
            work::check()?;
            let mut chunk = source.clone();
            if let Some(edits) = changes.remove(name.as_str()) {
                overlay(&mut chunk, name, edits, workspace)?;
            }
            view.chunks.push(chunk);
        }
        for (name, edits) in changes {
            let mut chunk = Chunk {
                rel_path: format!("{name}.str"),
                ..Chunk::default()
            };
            overlay(&mut chunk, name, edits, workspace)?;
            view.stream_names.push(name.into());
            view.chunks.push(chunk);
        }
        work::check()?;
        view.link();
        Ok(view)
    }
}

fn overlay(
    chunk: &mut Chunk,
    name: &str,
    edits: Vec<&Change>,
    workspace: &Workspace,
) -> Result<()> {
    let mut positions = HashMap::new();
    for (i, r) in chunk.records.iter().enumerate() {
        positions.insert((r.header.type_id, r.header.ids), i);
    }
    // Insert the headers first so an added mesh can see its new companion,
    // regardless of the ordering of changes in the workspace.
    for edit in &edits {
        let key = &edit.key;
        if let Some(added) = &edit.added
            && let std::collections::hash_map::Entry::Vacant(at) =
                positions.entry((key.type_id, key.ids))
        {
            let i = chunk.records.len();
            at.insert(i);
            chunk.records.push(Record {
                resource: i as u32,
                header: added.header(key, edit.new_size()),
                ..Record::default()
            });
        }
    }
    for edit in edits {
        work::check()?;
        if edit.removed {
            continue;
        }
        let key = &edit.key;
        let Some(&i) = positions.get(&(key.type_id, key.ids)) else {
            return Err(Error::InvalidArgument(format!(
                "missing workspace resource {key}"
            )));
        };
        let companion = if matches!(key.type_id, TYPE_TG4H | TYPE_MESH) {
            chunk
                .records
                .iter()
                .map(|r| &r.header)
                .find(|h| {
                    crate::create::are_halves((key.type_id, key.ids), (h.type_id, h.ids))
                        && !workspace
                            .change(&ResourceKey::new(name, h))
                            .is_some_and(|c| c.removed)
                })
                .map(|h| h.ids[3])
        } else {
            None
        };
        let mut header = chunk.records[i].header;
        header.data_size = edit.new_size() as u32;
        let record = Record {
            resource: chunk.records[i].resource,
            header,
            stored_size: header.data_size,
            ..Record::default()
        };
        chunk.records[i] = harvest::fill(record, companion, || {
            workspace
                .data(key)?
                .ok_or_else(|| Error::InvalidArgument(format!("missing workspace data for {key}")))
        });
    }
    chunk.records.retain(|r| {
        !workspace
            .change(&ResourceKey::new(name, &r.header))
            .is_some_and(|c| c.removed)
    });
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing as mini;
    use crate::workspace::{NewResourceEdit, ResourceEdit, StorageChoice};

    #[test]
    fn overlay_relinks_changed_and_added_materials_and_keeps_base_untouched() {
        let dir = tempfile::tempdir().unwrap();
        mini::write_game(dir.path()).unwrap();
        let game = GameInstance::open(dir.path()).unwrap();
        let index = GameIndex::build(&game, &|_, _| {});
        let mut ws = Workspace::for_game(&game, None).unwrap();
        let stream = game.find_stream(mini::LEVEL).unwrap();
        let tex = index.locate(stream, mini::TEX_HEADER).unwrap();
        let mat = index.locate(stream, mini::MATERIAL).unwrap();
        assert!(index.used_by(tex).iter().any(|&(from, _)| from == mat));
        ws.set_resources(
            &game,
            "Rewire",
            stream,
            &[ResourceEdit {
                index: mini::MATERIAL,
                data: mini::material(mini::MATERIAL_NAME, 0xDEADC0DE),
                storage: StorageChoice::Keep,
            }],
        )
        .unwrap();
        let mut header = index.record(mat).header;
        header.ids = [0xA123; 4];
        ws.add_resources(
            &game,
            "Add material",
            &[NewResourceEdit {
                stream: mini::LEVEL.into(),
                header,
                data: mini::material("new_mat", mini::TEXTURE_HASH),
                storage: StorageChoice::Raw,
                before: None,
            }],
        )
        .unwrap();
        let view = index.with_workspace(&game, &ws).unwrap();
        let texture = view.find_key(&index.key(tex)).unwrap();
        let changed = view.find_key(&index.key(mat)).unwrap();
        let new = view
            .find_key(&ResourceKey::new(mini::LEVEL, &header))
            .unwrap();
        assert!(view.used_by(texture).iter().any(|&(from, _)| from == new));
        assert!(
            !view
                .used_by(texture)
                .iter()
                .any(|&(from, _)| from == changed)
        );
        assert!(
            view.uses(changed)
                .any(|(r, targets)| r.target.hash() == Some(0xDEADC0DE) && targets.is_empty())
        );
        assert!(index.used_by(tex).iter().any(|&(from, _)| from == mat));
        assert!(view.save(&dir.path().join("unsafe.cache")).is_err());
        ws.remove_resources(&game, "Remove", &[index.key(tex)])
            .unwrap();
        let removed = index.with_workspace(&game, &ws).unwrap();
        assert!(removed.find_key(&index.key(tex)).is_none());
        assert!(removed.find_key(&index.key(mat)).is_some());
        assert_eq!(
            removed.key(removed.locate(stream, mini::MATERIAL).unwrap()),
            index.key(mat)
        );
    }
}
