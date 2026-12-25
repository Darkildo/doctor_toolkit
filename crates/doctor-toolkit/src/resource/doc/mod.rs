//! Resources as documents to read and edit: materials, collision (`hkx`),
//! effects (`vfx`) and cover (`covernodetable`). The files of a project
//! ([`crate::project`]) are written in them, and so are the documents the
//! editor, `document` and the MCP tools show and change.
//!
//! A document says what a resource holds in names and numbers and keeps
//! what is not understood as it is, under the number of its place. It is
//! only made when it gives the same bytes back ([`to_text`]); a resource
//! for which it does not is left as raw data, with the reason.

pub mod collision;
pub mod cover;
pub mod effect;
pub mod material;
pub mod ops;
pub mod tree;

use std::collections::HashMap;
use std::sync::OnceLock;

use serde::Serialize;
use serde::de::DeserializeOwned;

pub use tree::{Tree, TreeEdit};

use self::effect::TYPE_VFX;
use crate::game::GameInstance;
use crate::hash::crc32;
use crate::resource::hkx::TYPE_HKX;
use crate::resource::hkx::collision::CollisionMesh;
use crate::resource::material::TYPE_MATERIAL;
use crate::resource::names::type_tags;
use crate::resource::points::TYPE_POINTS;
use crate::resource::texture::TYPE_TG4H;
use crate::{Error, Result};

/// The types that have a document.
pub const TYPES: [u32; 4] = [TYPE_MATERIAL, TYPE_HKX, TYPE_VFX, TYPE_POINTS];

pub fn is_supported(type_id: u32) -> bool {
    TYPES.contains(&type_id)
}

/// The name hash of the engine: CRC-32 of the name in lower case.
pub(crate) fn hash_of(name: &str) -> u32 {
    crc32(name.to_ascii_lowercase().as_bytes())
}

/// What a document may name besides itself.
pub trait Files {
    /// The hash of the texture that is made from the picture `path`
    /// (relative to the folder of the manifest, or to the project).
    fn picture(&self, path: &str) -> Option<u32>;

    /// The hash of the texture with this name; an error when several
    /// different ones have it.
    fn texture(&self, name: &str) -> Result<Option<u32>>;

    /// The triangles of the model file `path`.
    fn model(&self, path: &str) -> Result<CollisionMesh> {
        Err(Error::InvalidArgument(format!(
            "{path}: there is no file to read here"
        )))
    }
}

/// The triangles of a model file on the disk.
pub(crate) fn read_model(path: &std::path::Path) -> Result<CollisionMesh> {
    let scene = crate::scene::read_file(path)?;
    Ok(crate::import::collision::mesh_from_gltf(&scene))
}

/// A document that stands alone.
pub struct NoFiles;

impl Files for NoFiles {
    fn picture(&self, _: &str) -> Option<u32> {
        None
    }

    fn texture(&self, _: &str) -> Result<Option<u32>> {
        Ok(None)
    }
}

/// The textures of the game by name, looked up when a document asks for one.
pub struct GameTextures<'a> {
    game: &'a GameInstance,
    names: OnceLock<HashMap<String, Vec<u32>>>,
}

impl<'a> GameTextures<'a> {
    pub fn new(game: &'a GameInstance) -> Self {
        Self {
            game,
            names: OnceLock::new(),
        }
    }
}

impl Files for GameTextures<'_> {
    fn picture(&self, _: &str) -> Option<u32> {
        None
    }

    fn texture(&self, name: &str) -> Result<Option<u32>> {
        let names = self.names.get_or_init(|| {
            let index = crate::navigation::GameIndex::build(self.game, &|_, _| {});
            let mut names: HashMap<String, Vec<u32>> = HashMap::new();
            for id in index.ids() {
                let record = index.record(id);
                let key = index.key(id);
                if key.type_id == TYPE_TG4H
                    && let Some(name) = record.name()
                {
                    let list = names.entry(name.to_ascii_lowercase()).or_default();
                    if !list.contains(&key.ids[3]) {
                        list.push(key.ids[3]);
                    }
                }
            }
            names
        });
        match names.get(&name.to_ascii_lowercase()).map(Vec::as_slice) {
            None => Ok(None),
            Some([one]) => Ok(Some(*one)),
            Some(many) => {
                let mut list: Vec<String> =
                    many.iter().map(|h| format!("{name}#{h:08x}")).collect();
                list.sort();
                Err(Error::InvalidArgument(format!(
                    "the game has {} textures named `{name}`; write one of {}",
                    many.len(),
                    list.join(", ")
                )))
            }
        }
    }

    fn model(&self, path: &str) -> Result<CollisionMesh> {
        read_model(std::path::Path::new(path))
    }
}

/// Why the game would not read `data`, a changed resource of a type with
/// documents. What the original already was is not the edit's fault.
pub fn problem(type_id: u32, data: &[u8], original: Option<&[u8]>) -> Option<String> {
    use crate::resource::hkx::physics::{Physics, more_than_bodies};
    let read = |data: &[u8]| -> Result<()> {
        match type_id {
            TYPE_MATERIAL => crate::resource::material::Material::parse(data).map(|_| ()),
            TYPE_HKX => match Physics::parse(data) {
                Err(e) if !more_than_bodies(&e) => Err(e),
                _ => Ok(()),
            },
            TYPE_VFX => effect::read(data).map(|_| ()),
            TYPE_POINTS => crate::resource::points::PointTable::parse(data).map(|_| ()),
            _ => Ok(()),
        }
    };
    let error = read(data).err()?;
    match original {
        Some(o) if o == data || read(o).is_err() => None,
        _ => Some(error.to_string()),
    }
}

/// The text of a document.
trait Document: Serialize + DeserializeOwned {
    fn to_text(&self) -> Result<Vec<u8>> {
        Ok(Tree::of(self)?.to_text().into_bytes())
    }
}

impl Document for material::MaterialDoc {}
impl Document for collision::CollisionDoc {}
impl Document for cover::CoverDoc {}

fn unsupported(type_id: u32) -> Error {
    Error::InvalidArgument(format!(
        "a {} has no document; materials, collision, effects and cover have one",
        type_tags().display(type_id)
    ))
}

/// The document of a resource, checked to give its data back byte for byte.
pub fn to_text(type_id: u32, data: &[u8]) -> Result<Vec<u8>> {
    let text = match type_id {
        TYPE_MATERIAL => material::read(data)?.to_text()?,
        TYPE_HKX => collision::read(data)?.to_text()?,
        TYPE_POINTS => cover::read(data)?.to_text()?,
        TYPE_VFX => effect::read(data)?.to_text().into_bytes(),
        _ => return Err(unsupported(type_id)),
    };
    if from_text(type_id, &text, Some(data), &NoFiles)? != data {
        return Err(Error::InvalidArgument(
            "the document does not write back byte for byte".into(),
        ));
    }
    Ok(text)
}

/// Whether the document is written over the data of the resource it was made
/// from: it does not say everything itself.
pub fn needs_base(type_id: u32) -> bool {
    type_id == TYPE_HKX
}

/// The resource data a document describes; `base` is what it is written
/// over ([`needs_base`]).
pub fn from_text(
    type_id: u32,
    text: &[u8],
    base: Option<&[u8]>,
    files: &dyn Files,
) -> Result<Vec<u8>> {
    match type_id {
        TYPE_MATERIAL => tree::read_text::<material::MaterialDoc>(text)?
            .to_material(files)?
            .to_bytes(),
        TYPE_HKX => {
            let base = base.ok_or_else(|| {
                Error::InvalidArgument("collision is written over the data it had".into())
            })?;
            tree::read_text::<collision::CollisionDoc>(text)?.to_data(base, files)
        }
        TYPE_POINTS => tree::read_text::<cover::CoverDoc>(text)?.to_data(),
        TYPE_VFX => effect::write(&Tree::parse(text)?),
        _ => Err(unsupported(type_id)),
    }
}

/// `data` with edits of its document. Data the edits do not change stays as
/// it is.
pub fn edit(type_id: u32, data: &[u8], edits: &[TreeEdit], files: &dyn Files) -> Result<Vec<u8>> {
    let mut tree = Tree::parse(&to_text(type_id, data)?)?;
    for edit in edits {
        tree.edit(edit)?;
    }
    from_text(type_id, tree.to_text().as_bytes(), Some(data), files)
}
