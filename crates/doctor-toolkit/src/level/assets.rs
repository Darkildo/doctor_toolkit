//! Materials and textures of a level, found like the game finds them:
//! materials by the name hash in their data among the streams of the scope,
//! textures by name hash (the last id of `tg4h`), nearest stream first.

//!
//! The edits of a workspace are taken from the source at each call, so the
//! map of the game files is built once per scope.

use std::collections::HashMap;

use rayon::prelude::*;

use crate::resource::material::Material;
use crate::resource::texture::Texture;

use super::edits::material_hash;
use super::{Found, LevelSource, Location, TYPE_MATERIAL};

/// Where the materials of a level are, by name hash.
#[derive(Debug, Default)]
pub struct LevelAssets {
    materials: HashMap<u32, Vec<Location>>,
}

impl LevelAssets {
    /// Reads the name hash of every material in the scope (in parallel).
    pub fn new(source: &LevelSource) -> Self {
        let found: Vec<(u32, Location)> = source
            .scope
            .streams
            .par_iter()
            .flat_map_iter(|&s| {
                let Ok(stream) = source.stream(s) else {
                    return Vec::new();
                };
                source
                    .lookup
                    .in_stream(s, TYPE_MATERIAL)
                    .filter_map(|r| {
                        let hash = material_hash(&stream.resource_data(r).ok()?)?;
                        Some((
                            hash,
                            Location {
                                stream: s,
                                resource: r,
                            },
                        ))
                    })
                    .collect::<Vec<_>>()
            })
            .collect();
        let mut materials: HashMap<u32, Vec<Location>> = HashMap::new();
        for (hash, location) in found {
            materials.entry(hash).or_default().push(location);
        }
        Self { materials }
    }

    pub fn material_count(&self) -> usize {
        self.materials.len()
    }

    fn find(&self, source: &LevelSource, hash: u32) -> Option<Found> {
        let locations = self.materials.get(&hash).map_or(&[][..], Vec::as_slice);
        source
            .find_among(TYPE_MATERIAL, hash, locations)
            .filter(Found::in_scope)
    }

    pub fn material(&self, source: &LevelSource, hash: u32) -> Option<Material> {
        Material::parse(&self.material_data(source, hash)?).ok()
    }

    /// Bytes of the exact material resolved in this scope and workspace.
    pub fn material_data(&self, source: &LevelSource, hash: u32) -> Option<Vec<u8>> {
        source.data_at(TYPE_MATERIAL, hash, self.find(source, hash)?)
    }

    /// Tells the data of a material from that of another state of the
    /// workspace: 0 when no edit concerns it.
    pub fn material_version(&self, source: &LevelSource, hash: u32) -> u64 {
        let locations = self.materials.get(&hash).map_or(&[][..], Vec::as_slice);
        source.version_among(TYPE_MATERIAL, hash, locations, self.find(source, hash))
    }

    pub fn texture(&self, source: &LevelSource, hash: u32) -> Option<Texture> {
        source.texture(hash)
    }
}
