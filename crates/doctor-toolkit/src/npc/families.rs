//! Family rosters, templates and read-only snapshots. Save records name a
//! SimNpc, never a CommonNPC template or a display name. Multiple story
//! doubles may share the same name and appearance.

pub mod influence;
pub mod recruit;
mod tree;
pub use tree::{Assignment, Finding, PLACES, Problem, Tree};

use super::{BaseKind, class, global_groups, guid, names_in, string, word};
use crate::{
    Error, Result,
    game::{GameInstance, ResourceIndex},
    hash::{sdbm, string_id},
    resource::simgroup::Guid,
    save::{self, Families, SaveFile},
    workspace::Workspace,
};
use std::collections::{BTreeMap, HashMap};
use std::path::Path;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    Player,
    Rival,
    Other,
}

#[derive(Clone, Debug)]
pub struct Family {
    pub name: String,
    pub hash: u32,
    pub kind: Kind,
}

#[derive(Clone, Debug)]
pub struct Person {
    pub sim: Guid,
    pub template: Guid,
    pub family: u32,
    pub name: String,
    pub designer: String,
    pub dialogue: Option<String>,
    /// Sentient.1 in the template. Even a potential recruit with rank 3
    /// does not occupy a place until recruited.
    pub rank: Option<u32>,
    pub kind: BaseKind,
    pub specialties: u32,
    pub weapon: Option<Guid>,
    pub licence: Option<u8>,
}

#[derive(Clone, Debug, Default)]
pub struct Catalog {
    pub families: Vec<Family>,
    pub people: Vec<Person>,
    /// Gun names from tuning, resolved against this installation.
    pub guns: Vec<(Guid, &'static str)>,
}

impl Catalog {
    /// Read the currently edited globals. Keep guards, potential recruits
    /// and named opponents distinct. The actual roster comes from a save.
    pub fn read(
        game: &GameInstance,
        index: &ResourceIndex,
        ws: &Workspace,
        language: &str,
    ) -> Result<Self> {
        const FAMILY: u32 = sdbm(b"family");
        let groups = global_groups(game, ws)?;
        let names = names_in(game, index, ws, language);
        let mut families = BTreeMap::new();
        let mut templates = HashMap::new();
        for (_, g) in &groups {
            for o in &g.objects {
                if o.class == FAMILY
                    && let Some(name) = string(g, o, FAMILY, 1)
                {
                    let hash = string_id(name);
                    let kind = match name.to_ascii_lowercase().as_str() {
                        "corleone" => Kind::Player,
                        "rosato_carmine" | "rosato_tony" | "granados" | "mangano" | "almeida" => {
                            Kind::Rival
                        }
                        _ => Kind::Other,
                    };
                    families.insert(
                        hash,
                        Family {
                            name: name.to_owned(),
                            hash,
                            kind,
                        },
                    );
                }
                if o.class == class::COMMON_NPC {
                    templates.insert(o.guid, (g, o));
                }
            }
        }
        let mut families: Vec<_> = families.into_values().collect();
        families.sort_by(|a, b| (a.kind as u8, &a.name).cmp(&(b.kind as u8, &b.name)));
        let mut people = Vec::new();
        for (_, g) in &groups {
            for sim in g.objects.iter().filter(|o| o.class == class::SIM_NPC) {
                let Some(template) = guid(g, sim, class::SIM_NPC, 1) else {
                    continue;
                };
                let Some(&(group, o)) = templates.get(&template) else {
                    continue;
                };
                let designer = string(group, o, class::NPC, 2).unwrap_or_default();
                let name = names
                    .as_ref()
                    .and_then(|(table, column)| {
                        let k = table.find(word(group, o, class::NPC, 18)?)?;
                        table
                            .strings
                            .get(*column)?
                            .get(k)
                            .filter(|s| !s.trim().is_empty())
                    })
                    .cloned()
                    .unwrap_or_else(|| designer.to_owned());
                let kind = BaseKind::of(designer);
                people.push(Person {
                    sim: sim.guid,
                    template,
                    family: word(group, o, class::SENTIENT, 2).unwrap_or(0),
                    name,
                    designer: designer.to_owned(),
                    dialogue: string(group, o, class::NPC, 5).map(str::to_owned),
                    rank: word(group, o, class::SENTIENT, 1),
                    kind,
                    specialties: word(group, o, class::CREW, 0).unwrap_or(0) & 0xFC,
                    licence: if kind == BaseKind::Recruit {
                        word(g, sim, class::SIM_NPC, 0).and_then(recruit::licence)
                    } else {
                        None
                    },
                    weapon: guid(group, o, class::COMMON_NPC, 1),
                });
            }
        }
        people.sort_by(|a, b| a.designer.cmp(&b.designer).then(a.sim.0.cmp(&b.sim.0)));
        let guns = super::weapons()
            .into_iter()
            .filter_map(|name| {
                super::find_item(&groups, name, true)
                    .ok()
                    .map(|id| (id, name))
            })
            .collect();
        Ok(Self {
            families,
            people,
            guns,
        })
    }

    /// One scan per workspace revision, shared by every character. A dialogue
    /// path and indirect triggers are not GUID references.
    pub fn references(&self, game: &GameInstance, ws: &Workspace) -> Result<Links> {
        let ids = self
            .people
            .iter()
            .flat_map(|p| [p.sim, p.template])
            .collect();
        let mut links = Links::default();
        for r in crate::level::refs::references_to(game, ws, &ids)? {
            links.0.entry(r.guid.parse()?).or_default().push(r);
        }
        Ok(links)
    }

    pub fn person(&self, sim: Guid) -> Option<&Person> {
        self.people.iter().find(|p| p.sim == sim)
    }

    pub fn family(&self, hash: u32) -> Option<&Family> {
        self.families.iter().find(|f| f.hash == hash)
    }
}

#[derive(Default)]
pub struct Links(HashMap<Guid, Vec<crate::level::refs::Reference>>);

impl Links {
    pub fn to(&self, guid: Guid) -> &[crate::level::refs::Reference] {
        self.0.get(&guid).map_or(&[], Vec::as_slice)
    }
}

/// A snapshot never retains the path of a save or writes into it. If the
/// building list is absent, a valid roster remains available.
pub struct Snapshot {
    pub roster: Families,
    pub owners: Result<influence::Owners>,
    pub variables: Result<Vec<save::SavedVariable>>,
}

pub fn read_save(path: &Path) -> Result<Families> {
    Ok(read_snapshot(path)?.roster)
}

pub fn read_snapshot(path: &Path) -> Result<Snapshot> {
    use std::io::Read;
    let mut bytes = Vec::new();
    std::fs::File::open(path)
        .and_then(|f| f.take(save::FILE_SIZE as u64 + 1).read_to_end(&mut bytes))
        .map_err(|e| Error::io(path, e))?;
    if bytes.len() != save::FILE_SIZE {
        return Err(Error::InvalidArgument("unexpected PC save size".into()));
    }
    let file = SaveFile::parse(&bytes)?;
    snapshot(&file)
}

pub fn snapshot(file: &SaveFile) -> Result<Snapshot> {
    if !file.checksums.ok() {
        return Err(Error::InvalidArgument("save checksum mismatch".into()));
    }
    let chunk = file
        .chunk_named("families")
        .ok_or_else(|| Error::InvalidArgument("save has no family roster".into()))?;
    Ok(Snapshot {
        roster: save::families(&chunk.data)?,
        owners: influence::owners(file),
        variables: file.variables(),
    })
}

#[cfg(test)]
mod tests;
