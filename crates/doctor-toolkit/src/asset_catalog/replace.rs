//! Prepare a replacement without writing any files. Check its inputs again
//! before submitting all edits as a single undoable workspace operation.

use std::collections::{BTreeMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

use crate::game::GameInstance;
use crate::resource::{
    mesh,
    picture::PictureKind,
    texture::{self, Texture},
};
use crate::workspace::{
    Change, ResourceEdit, ResourceKey, StorageChoice, Workspace, store::sha256_hex,
};
use crate::{Error, Result, work};

use super::{Catalog, TYPE_MESH, TYPE_TG4H, View, digest, is_half, total};

#[derive(Debug, Clone)]
pub struct Replacement {
    pub targets: Vec<ResourceKey>,
    pub source: Option<ResourceKey>,
    pub before_bytes: u64,
    pub after_bytes: u64,
    root: PathBuf,
    workspace: PathBuf,
    revision: u64,
    before: String,
    input: Input,
    data: Vec<Vec<u8>>,
    checked_targets: Vec<ResourceKey>,
}

#[derive(Debug, Clone)]
enum Input {
    Asset(ResourceKey, String),
    File(PathBuf, String),
}

fn invalid(reason: impl Into<String>) -> Error {
    Error::InvalidArgument(reason.into())
}

fn stale() -> Error {
    invalid("the asset, its companion or workspace changed; refresh the catalog and preview again")
}

fn view<'a>(
    game: &GameInstance,
    ws: &'a Workspace,
    key: &ResourceKey,
) -> Result<(View<'a>, usize)> {
    work::check()?;
    let stream = game.find_stream(&key.stream).unwrap_or(usize::MAX);
    let extra = ws
        .changes()
        .filter(|c| c.is_added() && !c.removed && c.key.stream == key.stream)
        .collect();
    let v = View::open(game, Some(ws), stream, extra)?;
    let i = v
        .keys
        .iter()
        .position(|k| k == key)
        .filter(|i| !v.hidden.contains(i))
        .ok_or_else(stale)?;
    Ok((v, i))
}

fn checked(
    game: &GameInstance,
    ws: &Workspace,
    key: &ResourceKey,
    expected: &str,
) -> Result<Vec<Vec<u8>>> {
    let (v, i) = view(game, ws, key)?;
    let (_, bytes) = v.asset(i)?;
    if digest(key.type_id, &bytes) != expected {
        return Err(stale());
    }
    Ok(bytes)
}

impl Catalog {
    /// Copy an asset with its companion. For textures retain the target's
    /// package and name; for arbitrary resource types allow only versions
    /// carrying the same logical ids.
    pub fn preview(
        &self,
        game: &GameInstance,
        ws: &Workspace,
        group: usize,
        targets: &[ResourceKey],
        source: &ResourceKey,
    ) -> Result<Replacement> {
        let id = self
            .group_for(source)
            .ok_or_else(|| invalid("unknown source"))?;
        let expected = &self.groups[id].digest;
        self.prepare(
            game,
            ws,
            group,
            targets,
            Input::Asset(source.clone(), expected.clone()),
        )
    }

    /// Imports a PNG or DDS into all selected placements of a texture.
    pub fn preview_file(
        &self,
        game: &GameInstance,
        ws: &Workspace,
        group: usize,
        targets: &[ResourceKey],
        path: &Path,
    ) -> Result<Replacement> {
        // The digest is filled in while encoding, from the very same bytes.
        self.prepare(
            game,
            ws,
            group,
            targets,
            Input::File(path.into(), String::new()),
        )
    }

    fn prepare(
        &self,
        game: &GameInstance,
        ws: &Workspace,
        group: usize,
        targets: &[ResourceKey],
        mut input: Input,
    ) -> Result<Replacement> {
        ws.check_snapshot(game)?;
        let before = &self
            .groups
            .get(group)
            .ok_or_else(|| invalid("unknown group"))?
            .digest;
        if self.root != game.root()
            || self.snapshot.as_deref() != game.database().map(|d| d.snapshot_sha256())
        {
            return Err(stale());
        }
        let first = targets
            .first()
            .ok_or_else(|| invalid("choose at least one placement"))?;
        let mut unique = HashSet::new();
        let mut sample = None;
        work::stage(work::Stage::Checking, targets.len());
        for key in targets {
            if self.group_for(key) != Some(group) || is_half(key.type_id) || !unique.insert(key) {
                return Err(invalid(format!(
                    "not a distinct placement of this version: {key}"
                )));
            }
            work::item(&key.stream);
            let bytes = checked(game, ws, key, before)?;
            if sample.is_none() {
                sample = Some(bytes);
            }
            work::advance();
        }
        let old = sample.expect("nonempty selection");
        let (source, data) = match &mut input {
            Input::Asset(key, expected) => {
                if key.type_id != first.type_id || targets.contains(key) {
                    return Err(invalid("choose another source asset of the same type"));
                }
                let bytes = checked(game, ws, key, expected)?;
                let replaced = match key.type_id {
                    TYPE_TG4H => {
                        let source = to_texture(&bytes)?;
                        encode(&old, &source.to_dds()?)?
                    }
                    TYPE_MESH => {
                        if bytes.len() != old.len() {
                            return Err(invalid("incompatible mesh companions"));
                        }
                        mesh::Model::parse(&bytes[0], bytes.get(1).map_or(&[], Vec::as_slice))?;
                        bytes
                    }
                    _ => {
                        if targets.iter().any(|target| target.ids != key.ids) {
                            return Err(invalid(
                                "only another version of the same resource can be copied",
                            ));
                        }
                        bytes
                    }
                };
                (Some(key.clone()), replaced)
            }
            Input::File(path, hash) => {
                if first.type_id != TYPE_TG4H {
                    return Err(invalid("image import needs a texture"));
                }
                let bytes = fs::read(&*path).map_err(|e| Error::io(&*path, e))?;
                if !matches!(
                    PictureKind::of(&bytes),
                    Some(PictureKind::Png | PictureKind::Dds)
                ) {
                    return Err(invalid("expected a PNG or DDS file"));
                }
                *hash = sha256_hex(&bytes);
                (None, encode(&old, &bytes)?)
            }
        };
        if data == old {
            return Err(invalid("the replacement would change nothing"));
        }
        Ok(Replacement {
            targets: targets.to_vec(),
            source,
            before_bytes: total(&old) * targets.len() as u64,
            after_bytes: total(&data) * targets.len() as u64,
            root: game.root().to_owned(),
            workspace: ws.dir().to_owned(),
            revision: ws.manifest().revision,
            before: before.clone(),
            input,
            data,
            checked_targets: targets.to_vec(),
        })
    }
}

fn to_texture(parts: &[Vec<u8>]) -> Result<Texture> {
    let [header, data] = parts else {
        return Err(invalid("texture has no pixel data"));
    };
    Texture::from_data(header, data.clone())
}

fn encode(parts: &[Vec<u8>], file: &[u8]) -> Result<Vec<Vec<u8>>> {
    let texture = texture::from_file(&to_texture(parts)?.header, file, None)?;
    Ok(vec![texture.header.to_bytes()?, texture.data])
}

impl Replacement {
    /// No workspace mutation until every selected placement still matches.
    pub fn apply(&self, game: &GameInstance, ws: &mut Workspace) -> Result<Option<u64>> {
        ws.check_snapshot(game)?;
        if self.root != game.root()
            || self.workspace != ws.dir()
            || self.revision != ws.manifest().revision
            || self.targets != self.checked_targets
        {
            return Err(stale());
        }
        match &self.input {
            Input::Asset(key, expected) => {
                checked(game, ws, key, expected)?;
            }
            Input::File(path, hash) => {
                let data = fs::read(path).map_err(|e| Error::io(path, e))?;
                if sha256_hex(&data) != *hash {
                    return Err(stale());
                }
            }
        }
        let mut edits = BTreeMap::<usize, Vec<ResourceEdit>>::new();
        let mut added = Vec::new();
        work::stage(work::Stage::Checking, self.targets.len());
        for key in &self.targets {
            work::item(&key.stream);
            let (v, j) = view(game, ws, key)?;
            let (placement, old) = v.asset(j)?;
            if digest(key.type_id, &old) != self.before || old.len() != self.data.len() {
                return Err(stale());
            }
            for (part, data) in std::iter::once(key)
                .chain(&placement.companions)
                .zip(&self.data)
            {
                if ws.change(part).is_some_and(Change::is_added) {
                    added.push((part.clone(), Some(data.clone())));
                } else {
                    let index = v.keys.iter().position(|k| k == part).ok_or_else(stale)?;
                    let storage = ws.change(part).map_or(StorageChoice::Keep, |c| c.storage);
                    edits.entry(v.stream).or_default().push(ResourceEdit {
                        index,
                        data: data.clone(),
                        storage,
                    });
                }
            }
            work::advance();
        }
        work::check()?;
        ws.change_resources_and_added(
            game,
            "Replace asset placements",
            &edits.into_iter().collect::<Vec<_>>(),
            &[],
            &added,
        )
    }
}
