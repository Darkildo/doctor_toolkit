//! Which version of each mesh and tree of a level is on the GPU.
//!
//! An edit of the workspace gives the parts it concerns other keys
//! ([`Part::key`]); only those are loaded. Until a new version is there the
//! old one stays in the picture, and an undo finds the version before still
//! on the GPU. A part that changed in nothing but its textures keeps its
//! geometry there and gets other materials.

use std::collections::{HashMap, HashSet};

use doctor_toolkit::level::{Level, LevelAssets};

use super::loader::{self, Converted, Failed, Have, Part, Retextured, Uses};
use crate::render::{MeshKey, SceneRenderer, TextureKey};

/// What a mesh on the GPU is drawn with.
struct Known {
    uses: Uses,
    shape: MeshKey,
    named: Vec<TextureKey>,
    textures: Vec<TextureKey>,
}

#[derive(Default)]
struct Entry {
    key: MeshKey,
    uses: Uses,
}

/// Notes that `old` became `new`; what became `old` before is `new` too.
fn rename(renamed: &mut HashMap<MeshKey, MeshKey>, old: MeshKey, new: MeshKey) {
    for key in renamed.values_mut().filter(|key| **key == old) {
        *key = new;
    }
    renamed.insert(old, new);
}

/// The versions of the parts of a level.
#[derive(Default)]
pub struct Parts {
    /// The version in the picture (or to come, when none is there yet).
    shown: HashMap<Part, Entry>,
    /// Every version loaded so far.
    known: HashMap<MeshKey, Known>,
    pub failed: Vec<Failed>,
    /// Asked for since something changed: one that still is not there after
    /// its load is not asked for again and again.
    asked: HashSet<MeshKey>,
    /// Keys the items of the scene have to be given instead of older ones.
    renamed: HashMap<MeshKey, MeshKey>,
}

impl Parts {
    pub fn clear(&mut self) {
        *self = Self::default();
    }

    /// Parts that could not be loaded may be asked for again.
    pub fn ask_again(&mut self) {
        self.asked.clear();
    }

    /// Key of the version of `part` in the picture.
    pub fn key(&self, part: Part) -> MeshKey {
        self.shown.get(&part).map_or(0, |e| e.key)
    }

    /// Gives every part of `level` a key.
    pub fn take_level(&mut self, level: &Level, assets: &LevelAssets) {
        for part in loader::parts(level) {
            self.shown.entry(part).or_insert_with(|| Entry {
                key: part.key(&level.source, assets, &Uses::default()),
                uses: Uses::default(),
            });
        }
    }

    /// Meshes the renderer has to keep for `level`.
    pub fn claimed<'a>(&'a self, level: &'a Level) -> impl Iterator<Item = MeshKey> + 'a {
        loader::parts(level).filter_map(|p| Some(self.shown.get(&p)?.key))
    }

    /// The parts of `level` whose version is not on the GPU and has not
    /// been asked for. Parts whose version is there are shown with it.
    pub fn missing(
        &mut self,
        level: &Level,
        assets: &LevelAssets,
        renderer: &mut SceneRenderer,
    ) -> Vec<Part> {
        let mut missing = Vec::new();
        let mut wanted_keys = HashSet::new();
        for part in loader::parts(level) {
            let entry = self.shown.entry(part).or_default();
            // What a version is drawn with is known once it was loaded: a
            // material that is back has its textures back too.
            let mut wanted = part.key(&level.source, assets, &entry.uses);
            for _ in 0..4 {
                match self.known.get(&wanted) {
                    Some(known) if known.uses != entry.uses => {
                        entry.uses = known.uses.clone();
                        wanted = part.key(&level.source, assets, &entry.uses);
                    }
                    _ => break,
                }
            }
            wanted_keys.insert(wanted);
            if self.known.contains_key(&wanted) && renderer.has_mesh(wanted) {
                if entry.key != wanted {
                    rename(&mut self.renamed, entry.key, wanted);
                    entry.key = wanted;
                }
            } else if self
                .failed
                .iter()
                .all(|f| f.part != part || f.key != wanted)
                && self.asked.insert(wanted)
            {
                missing.push(part);
            }
        }
        self.failed.retain(|f| wanted_keys.contains(&f.key));
        missing
    }

    /// Takes the parts out of `missing` that differ from the version in the
    /// picture in their textures only. Those whose textures are on the GPU
    /// get them at once, the others are returned: load their textures and
    /// call [`Parts::retexture`].
    pub fn retextured(
        &mut self,
        level: &Level,
        assets: &LevelAssets,
        renderer: &mut SceneRenderer,
        missing: &mut Vec<Part>,
    ) -> Vec<Retextured> {
        let source = &level.source;
        let mut found = Vec::new();
        missing.retain(|&part| {
            let Some(entry) = self.shown.get(&part) else {
                return true;
            };
            let Some(known) = self.known.get(&entry.key) else {
                return true;
            };
            if entry.uses != known.uses
                || known.shape != part.shape(source, assets, &known.uses)
                || !renderer.has_mesh(entry.key)
            {
                return true;
            }
            let named = loader::named(source, &known.uses);
            found.push(Retextured {
                part,
                old: entry.key,
                key: part.key(source, assets, &known.uses),
                uses: known.uses.clone(),
                textures: known
                    .named
                    .iter()
                    .copied()
                    .zip(named.iter().copied())
                    .filter(|(old, new)| old != new)
                    .collect(),
                named,
            });
            false
        });
        let (ready, wait): (Vec<_>, Vec<_>) = found
            .into_iter()
            .partition(|r| r.textures.values().all(|&t| renderer.has_texture(t)));
        for r in ready {
            let part = r.part;
            if !self.retexture(renderer, r) {
                missing.push(part);
            }
        }
        wait
    }

    /// Gives a part on the GPU its other textures, which are there now, and
    /// shows it so. `false`: the renderer lost the part, so it has to be
    /// loaded as a whole.
    pub fn retexture(&mut self, renderer: &mut SceneRenderer, new: Retextured) -> bool {
        if !renderer.retexture(new.old, new.key, &new.textures) {
            self.asked.remove(&new.key);
            return false;
        }
        if let Some(old) = self.known.get(&new.old) {
            let known = Known {
                uses: new.uses.clone(),
                shape: old.shape,
                named: new.named,
                textures: old
                    .textures
                    .iter()
                    .map(|t| *new.textures.get(t).unwrap_or(t))
                    .collect(),
            };
            self.known.insert(new.key, known);
        }
        self.show(new.part, new.key, new.uses);
        true
    }

    /// What does not have to be loaded again for `level`.
    pub fn have(&self, level: &Level, renderer: &mut SceneRenderer) -> Have {
        let mut have = Have::default();
        for part in loader::parts(level) {
            let Some(entry) = self.shown.get(&part) else {
                continue;
            };
            let Some(known) = self.known.get(&entry.key) else {
                continue;
            };
            if !renderer.has_mesh(entry.key) {
                continue;
            }
            have.meshes.insert(part, (entry.key, known.uses.clone()));
            have.textures
                .extend(known.textures.iter().filter(|&&t| renderer.has_texture(t)));
        }
        have
    }

    /// A version that is on the GPU now goes into the picture.
    pub fn loaded(&mut self, new: &Converted) {
        let textures = new
            .mesh
            .parts
            .iter()
            .flat_map(|p| p.material.textures())
            .collect();
        self.known.insert(
            new.key,
            Known {
                uses: new.uses.clone(),
                shape: new.shape,
                named: new.named.clone(),
                textures,
            },
        );
        self.show(new.part, new.key, new.uses.clone());
    }

    /// A version that cannot be shown: nothing is, instead of an older one.
    pub fn failed(&mut self, failed: Failed) {
        self.show(failed.part, failed.key, Uses::default());
        self.failed.retain(|f| f.part != failed.part);
        self.failed.push(failed);
    }

    fn show(&mut self, part: Part, key: MeshKey, uses: Uses) {
        let entry = self.shown.entry(part).or_default();
        if entry.key != key {
            rename(&mut self.renamed, entry.key, key);
        }
        *entry = Entry { key, uses };
    }

    /// The keys that changed since the last call, old to new.
    pub fn take_renamed(&mut self) -> HashMap<MeshKey, MeshKey> {
        std::mem::take(&mut self.renamed)
    }
}
