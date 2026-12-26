//! Frozen object groups can cross streams only when their references can
//! be resolved from the destination. Capture no data from another game,
//! and never copy or invent dependencies as a side effect of placement.
use super::{TYPE_MESH, TYPE_MESH_VOLATILE, TYPE_METAMODEL, TYPE_SIMGROUP, compat, edit};
use crate::{
    Error, Result,
    game::{GameInstance, ResourceIndex, ancestors},
    resource::{
        hkx::{TYPE_HKX, TYPE_HKX_REFERENCE},
        metamodel::MetaModel,
        simgroup::{Guid, SimGroup, Value},
        texture::{TYPE_TG4D, TYPE_TG4H},
    },
    workspace::{ResourceKey, Workspace},
};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Problem {
    MissingModel(u32),
    MissingResource(u32, u32),
    IncompletePair(ResourceKey),
    Object(Guid, usize),
    Incompatible(String),
}

#[derive(Debug, Default)]
pub struct Check {
    /// A model id maps to the closest available stream. The user can
    /// replace one model throughout the frozen group before checking again.
    pub models: BTreeMap<u32, String>,
    pub external: usize,
    pub internal: usize,
    pub problems: Vec<Problem>,
}

pub fn replace_models(template: &SimGroup, choices: &BTreeMap<u32, u32>) -> Result<SimGroup> {
    let mut group = template.clone();
    let used: HashSet<_> = template
        .objects
        .iter()
        .filter_map(|o| template.model(o))
        .collect();
    let mut map = HashMap::new();
    for (&from, &to) in choices {
        if !used.contains(&from) || to == 0 {
            return Err(Error::InvalidArgument(
                "invalid template model mapping".into(),
            ));
        }
        if from != to {
            map.insert(Guid::from_resource_id(from), Guid::from_resource_id(to));
        }
    }
    let indices = (0..group.objects.len()).collect::<Vec<_>>();
    edit::rewire(&mut group, &indices, &map)?;
    Ok(group)
}

struct Scope<'a> {
    game: &'a GameInstance,
    workspace: Option<&'a Workspace>,
    // Target first, followed by TOC ancestors. Changes in each stream
    // shadow the original key, including removals and newly added keys.
    files: BTreeMap<(u32, u32), Vec<ResourceKey>>,
    at: HashMap<ResourceKey, (usize, usize)>,
}

impl<'a> Scope<'a> {
    fn new(
        game: &'a GameInstance,
        index: &ResourceIndex,
        ws: Option<&'a Workspace>,
        target: &str,
    ) -> Result<Self> {
        let mut parents = game.stream_parents()?;
        if let Some(ws) = ws {
            for added in ws.new_streams() {
                let list = parents.entry(added.name.clone()).or_default();
                list.push(added.parent.clone());
                list.extend(added.toc_parents.values().cloned());
            }
        }
        let mut names = vec![target.to_owned()];
        names.extend(ancestors(&parents, target));
        let positions = names
            .iter()
            .enumerate()
            .map(|(i, s)| (s.as_str(), i))
            .collect::<HashMap<_, _>>();
        let mut streams = HashMap::new();
        for name in &names {
            if let Some(at) = game.find_stream(name) {
                streams.insert(at, name);
            }
        }
        let mut at = HashMap::new();
        for entry in &index.entries {
            let stream = entry.stream as usize;
            if let Some(name) = streams.get(&stream) {
                let key = ResourceKey::new(name, &entry.header);
                at.insert(key, (stream, entry.resource as usize));
            }
        }
        let mut effective = at.keys().cloned().collect::<HashSet<_>>();
        if let Some(ws) = ws {
            for c in ws
                .changes()
                .filter(|c| positions.contains_key(c.key.stream.as_str()))
            {
                if c.removed {
                    effective.remove(&c.key);
                } else {
                    effective.insert(c.key.clone());
                }
            }
        }
        let mut files = BTreeMap::<_, Vec<_>>::new();
        for key in effective {
            files
                .entry((key.type_id, key.name_id()))
                .or_default()
                .push(key);
        }
        for keys in files.values_mut() {
            keys.sort_by_key(|k| (positions[k.stream.as_str()], k.ids));
        }
        Ok(Self {
            game,
            workspace: ws,
            files,
            at,
        })
    }

    fn closest(&self, kind: u32, id: u32) -> Option<&ResourceKey> {
        let hits = self.files.get(&(kind, id))?;
        let key = hits.first()?;
        if hits.get(1).is_some_and(|other| other.stream == key.stream) {
            return None;
        }
        Some(key)
    }

    fn read(&self, key: &ResourceKey) -> Result<Vec<u8>> {
        if let Some(ws) = self.workspace
            && let Some(data) = ws.data(key)?
        {
            return Ok(data);
        }
        let &(s, r) = self
            .at
            .get(key)
            .ok_or_else(|| Error::InvalidArgument(key.to_string()))?;
        if let Some(ws) = self.workspace
            && ws.wrote_stream(&key.stream)
        {
            return ws.current_data(self.game, s, r);
        }
        self.game.resource_data(s, r)
    }

    fn check_pair(&self, key: &ResourceKey) -> Result<bool> {
        let (kind, id) = match key.type_id {
            TYPE_MESH => (TYPE_MESH_VOLATILE, !key.name_id()),
            TYPE_MESH_VOLATILE => (TYPE_MESH, !key.name_id()),
            TYPE_TG4H => (TYPE_TG4D, key.name_id()),
            TYPE_TG4D => (TYPE_TG4H, key.name_id()),
            _ => return Ok(true),
        };
        let matching = |a: &ResourceKey, b: &ResourceKey| {
            a.stream == b.stream
                && crate::create::are_halves((a.type_id, a.ids), (b.type_id, b.ids))
        };
        let mut matches = self
            .files
            .get(&(kind, id))
            .into_iter()
            .flatten()
            .filter(|b| matching(key, b));
        if let Some(other) = matches.next() {
            return Ok(matches.next().is_none()
                && self.files[&(key.type_id, key.name_id())]
                    .iter()
                    .filter(|k| matching(k, other))
                    .count()
                    == 1);
        }
        // An explicitly removed half must never be treated as an inline mesh.
        if self.at.keys().any(|b| matching(key, b)) {
            return Ok(false);
        }
        // Some meshes keep all vertex data inline.
        Ok(key.type_id == TYPE_MESH
            && crate::resource::mesh::Model::parse(&self.read(key)?, &[]).is_ok())
    }
}

/// Check the model DAG and external links on the effective target and its
/// prerequisite streams. A link to an object must resolve exactly once.
/// A GUID with four matching words references a resource instead.
pub fn inspect(
    game: &GameInstance,
    index: &ResourceIndex,
    ws: Option<&Workspace>,
    target: &str,
    template: &SimGroup,
) -> Result<Check> {
    let mut result = Check::default();
    let scope = Scope::new(game, index, ws, target)?;
    let own = template
        .objects
        .iter()
        .map(|o| o.guid)
        .collect::<HashSet<_>>();
    if own.is_empty()
        || own.len() != template.objects.len()
        || own.iter().any(|g| g.is_nil() || g.resource_id().is_some())
    {
        return Err(Error::InvalidArgument(
            "invalid template object identifiers".into(),
        ));
    }
    let mut wanted = HashMap::new();
    let mut resources = BTreeSet::new();
    let mut models = BTreeSet::new();
    for o in &template.objects {
        if let Some(id) = template.model(o) {
            models.insert(id);
        }
        let attrs = template
            .object_packets(o)
            .flat_map(|p| &p.attrs)
            .filter_map(|a| {
                if let Value::Guid(id) = a.value {
                    Some(id)
                } else {
                    None
                }
            });
        for id in attrs.chain(o.links.iter().copied()).filter(|g| !g.is_nil()) {
            if own.contains(&id) {
                result.internal += 1;
                continue;
            }
            if let Some(id) = id.resource_id() {
                resources.insert(id);
            } else {
                wanted.insert(id, 0usize);
            }
        }
    }
    result.external = resources.len() + wanted.len();
    let mut targets = BTreeMap::<_, BTreeSet<_>>::new();
    for (&(kind, id), entries) in &scope.files {
        if kind == TYPE_METAMODEL
            && let Some(model) = scope.closest(kind, id)
        {
            result.models.insert(id, model.stream.clone());
        }
        if resources.contains(&id) {
            targets.entry(id).or_default().insert(kind);
        }
        if kind == TYPE_SIMGROUP && !wanted.is_empty() {
            for key in entries {
                crate::work::check()?;
                for o in SimGroup::parse(&scope.read(key)?)?.objects {
                    if let Some(count) = wanted.get_mut(&o.guid) {
                        *count += 1;
                    }
                }
            }
        }
    }
    let mut references = wanted.into_iter().collect::<Vec<_>>();
    references.sort_by_key(|(id, _)| id.0);
    for (id, count) in references {
        if count != 1 {
            result.problems.push(Problem::Object(id, count));
        }
    }
    let mut pending = models.clone();
    for &id in resources.difference(&models) {
        let Some(kinds) = targets.get(&id) else {
            result.problems.push(Problem::MissingResource(0, id));
            continue;
        };
        // A texture is one resource with two keys under the same name.
        if kinds.len() > 1 && *kinds != BTreeSet::from([TYPE_TG4D, TYPE_TG4H]) {
            result.problems.push(Problem::MissingResource(0, id));
            continue;
        }
        let kind = *kinds.first().unwrap();
        if kind == TYPE_METAMODEL {
            pending.insert(id);
        } else if let Some(key) = scope.closest(kind, id) {
            if !scope.check_pair(key)? {
                result.problems.push(Problem::IncompletePair(key.clone()));
            }
        } else {
            result.problems.push(Problem::MissingResource(kind, id));
        }
    }
    let mut seen = BTreeSet::new();
    while let Some(id) = pending.pop_first() {
        crate::work::check()?;
        if !seen.insert(id) {
            continue;
        }
        let Some(key) = scope.closest(TYPE_METAMODEL, id) else {
            result.problems.push(Problem::MissingModel(id));
            continue;
        };
        let Ok(model) = MetaModel::parse(&scope.read(key)?) else {
            result.problems.push(Problem::MissingModel(id));
            continue;
        };
        for (i, o) in template.objects.iter().enumerate() {
            if template.model(o) == Some(id)
                && let Some(issue) = compat::model_problem(template, i, &model)
            {
                result.problems.push(Problem::Incompatible(issue));
            }
        }
        for r in &model.resources {
            let kind = match r.type_id.0 {
                TYPE_HKX_REFERENCE => TYPE_HKX,
                t => t,
            };
            let id = r.target_id();
            if id == 0 {
                continue;
            }
            if kind == TYPE_METAMODEL {
                pending.insert(id);
                continue;
            }
            let Some(key) = scope.closest(kind, id) else {
                result.problems.push(Problem::MissingResource(kind, id));
                continue;
            };
            if !scope.check_pair(key)? {
                result.problems.push(Problem::IncompletePair(key.clone()));
            }
        }
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        level::Location,
        resource::simgroup::{CLASS_ENTITY, CLASS_SYSTEM_COMMANDS},
        testing as mini,
    };
    #[test]
    fn halves_must_be_unambiguous_and_in_the_same_stream() -> Result<()> {
        let d = tempfile::tempdir().unwrap();
        mini::write_game(d.path())?;
        let game = GameInstance::open(d.path())?;
        let key = |kind, ids| ResourceKey {
            stream: mini::LEVEL.to_owned(),
            type_id: kind,
            ids,
        };
        let mut scope = Scope {
            game: &game,
            workspace: None,
            files: BTreeMap::new(),
            at: HashMap::new(),
        };
        for (main, other) in [
            (key(TYPE_TG4H, [1, 2, 3, 4]), key(TYPE_TG4D, [5, 6, 3, 4])),
            (
                key(TYPE_MESH, [1, 2, 3, 4]),
                key(TYPE_MESH_VOLATILE, [!1, !2, !3, !4]),
            ),
        ] {
            let companion = (other.type_id, other.name_id());
            scope
                .files
                .insert((main.type_id, main.name_id()), vec![main.clone()]);
            scope.files.insert(companion, vec![other.clone()]);
            assert!(scope.check_pair(&main)? && scope.check_pair(&other)?);
            scope.files.get_mut(&companion).unwrap()[0].stream = "other".into();
            assert!(!scope.check_pair(&scope.files[&companion][0])?);
            scope
                .files
                .insert(companion, vec![other.clone(), other.clone()]);
            assert!(!scope.check_pair(&main)?);
            scope.at.insert(other, (0, 0));
            scope.files.remove(&companion);
            assert!(!scope.check_pair(&main)?);
        }
        Ok(())
    }
    #[test]
    fn another_stream_requires_models_and_external_guids_before_a_single_undoable_insert()
    -> Result<()> {
        let d = tempfile::tempdir().unwrap();
        mini::write_game(d.path())?;
        mini::write_town(d.path())?;
        let game = GameInstance::open(d.path())?;
        let index = game.build_index(|_| {}).0;
        let mut ws = Workspace::create(d.path().join("ws"), &game)?;
        let to = Location {
            stream: game.find_stream(mini::YARD).unwrap(),
            resource: mini::YARD_SIMGROUP,
        };
        let destination = edit::current_group(&game, &ws, to)?;
        let old_model = 0xbad0;
        let mut template = SimGroup::empty();
        let mut ids = Vec::new();
        for (i, key) in ["a", "b"].into_iter().enumerate() {
            let id = crate::resource::simgroup_edit::new_object_guid(key, |_| false);
            ids.push(id);
            template.push_object(
                CLASS_ENTITY,
                id,
                &[(CLASS_SYSTEM_COMMANDS, 4), (CLASS_ENTITY, 4)],
            )?;
            template.set_position(i, [4. * i as f32, 0., 0.])?;
            template.set_model(i, Some(old_model))?;
        }
        let external: Guid = mini::OBJECT_GUID.parse().unwrap();
        template.add_link(0, ids[1])?;
        template.add_link(1, external)?;
        template.add_link(0, Guid::from_resource_id(old_model))?;
        let before = ws.head();
        let check = inspect(&game, &index, Some(&ws), mini::YARD, &template)?;
        assert_eq!(check.internal, 1);
        assert!(check.models.contains_key(&mini::CRATE_MODEL_ID));
        assert!(check.problems.contains(&Problem::MissingModel(old_model)));
        assert!(check.problems.contains(&Problem::Object(external, 0)));
        assert!(
            edit::place_template(&game, &index, &mut ws, to, &template, [0.; 3], &|_| false)
                .is_err()
        );
        let mut prepared = replace_models(&template, &[(old_model, mini::CRATE_MODEL_ID)].into())?;
        prepared.set_link(1, 0, destination.objects[0].guid)?;
        let check = inspect(&game, &index, Some(&ws), mini::YARD, &prepared)?;
        assert!(check.problems.is_empty(), "{:?}", check.problems);
        assert_eq!(ws.head(), before);
        let mesh = Scope::new(&game, &index, Some(&ws), mini::YARD)?
            .closest(TYPE_MESH, mini::CRATE_MESH_ID)
            .unwrap()
            .clone();
        ws.remove_resources(&game, "remove required mesh", &[mesh])?;
        assert!(
            inspect(&game, &index, Some(&ws), mini::YARD, &prepared)?
                .problems
                .contains(&Problem::MissingResource(TYPE_MESH, mini::CRATE_MESH_ID))
        );
        ws.undo()?;
        for x in [5., 12.] {
            let at = [x, 1., 2.];
            let copies =
                edit::place_template(&game, &index, &mut ws, to, &prepared, at, &|_| false)?;
            let g = edit::current_group(&game, &ws, to)?;
            let a = &g.objects[copies[0]];
            let b = &g.objects[copies[1]];
            assert_eq!(
                a.links,
                [b.guid, Guid::from_resource_id(mini::CRATE_MODEL_ID)]
            );
            assert_eq!(b.links, [destination.objects[0].guid]);
            assert_eq!(g.model(a), Some(mini::CRATE_MODEL_ID));
            assert_eq!(g.transform(b).unwrap()[3][0], x + 4.);
            assert_eq!(
                g.objects
                    .iter()
                    .map(|o| o.guid)
                    .collect::<HashSet<_>>()
                    .len(),
                g.objects.len()
            );
        }
        assert_eq!(ws.head(), before + 2);
        ws.undo()?;
        assert_eq!(
            edit::current_group(&game, &ws, to)?.objects.len(),
            destination.objects.len() + 2
        );
        ws.undo()?;
        assert_eq!(
            edit::current_group(&game, &ws, to)?.encode(),
            destination.encode()
        );
        Ok(())
    }
}
