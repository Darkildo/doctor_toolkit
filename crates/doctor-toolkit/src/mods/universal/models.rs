//! Some otherwise identical objects use a different local metamodel on
//! the PAL disc. A variant may change Entity.CMD_SetModel only when the
//! original objects and metamodel headers independently agree.
use super::{
    BTreeMap, Blob, Delta, GameInstance, ModArchive, ModManifest, ModResource, ResourceKey, Result,
    StreamFile, VariantGroup, bad, delta, original,
};
use crate::create::TYPE_METAMODEL;
use crate::resource::delta::simgroup::{DeltaValue, Op, SimGroupDelta};
use crate::resource::metamodel::MetaModel;
use crate::resource::simgroup::{ATTR_SET_MODEL, CLASS_ENTITY, Guid, SimGroup};

fn local(file: &StreamFile, id: u32) -> Result<Option<MetaModel>> {
    let mut list = file
        .layout()
        .resources
        .iter()
        .enumerate()
        .filter(|(_, r)| r.header.type_id == TYPE_METAMODEL && r.header.ids == [id; 4]);
    let Some((index, _)) = list.next() else {
        return Ok(None);
    };
    if list.next().is_some() {
        return Err(bad(format!("ambiguous local metamodel {id:08x}")));
    }
    let m = MetaModel::parse(&file.resource_data(index)?)?;
    if m.ids != [id; 4] || m.header[1] != id {
        return Err(bad(format!(
            "metamodel {id:08x} has inconsistent internal IDs"
        )));
    }
    Ok(Some(m))
}

fn same_model(a: &MetaModel, b: &MetaModel) -> bool {
    a.version == b.version
        && a.header[0] != 0
        && a.header[0] == b.header[0]
        && a.header[2] != 0
        && a.header[2..] == b.header[2..]
}

/// All source objects using this model must still exist by GUID and
/// class and agree on the replacement. Never match by resource position.
fn counterpart(a: &SimGroup, b: &SimGroup, id: u32) -> Result<Option<u32>> {
    let mut found = None;
    for o in a.objects.iter().filter(|o| a.model(o) == Some(id)) {
        let mut candidates = b
            .objects
            .iter()
            .filter(|other| other.guid == o.guid && other.class == o.class);
        let new = candidates
            .next()
            .and_then(|other| b.model(other))
            .ok_or_else(|| bad(format!("no matching Entity.CMD_SetModel for {}", o.guid)))?;
        if candidates.next().is_some() || found.is_some_and(|known| known != new) {
            return Err(bad(format!("ambiguous model for {id:08x} at {}", o.guid)));
        }
        found = Some(new);
    }
    Ok(found)
}

fn translate(doc: &mut SimGroupDelta, mut lookup: impl FnMut(u32) -> Result<u32>) -> Result<bool> {
    let mut dirty = false;
    let mut convert = |id: u32| -> Result<u32> {
        let target = lookup(id)?;
        dirty |= id != target;
        Ok(target)
    };
    let value =
        |value: &mut DeltaValue, convert: &mut dyn FnMut(u32) -> Result<u32>| -> Result<()> {
            if let DeltaValue::Guid(g) = value
                && let Some(id) = g.resource_id()
            {
                *g = Guid::from_resource_id(convert(id)?);
            }
            Ok(())
        };
    for op in &mut doc.ops {
        match op {
            Op::Add { packets, .. } => {
                for p in packets.iter_mut().filter(|p| p.class.0 == CLASS_ENTITY) {
                    for a in p.attrs.iter_mut().filter(|a| a.index == ATTR_SET_MODEL) {
                        value(&mut a.value, &mut convert)?;
                    }
                }
            }
            Op::Set {
                attribute,
                old,
                new,
                ..
            } if attribute.class == CLASS_ENTITY && attribute.index == ATTR_SET_MODEL => {
                for v in old.iter_mut().chain(new) {
                    value(v, &mut convert)?;
                }
            }
            Op::Model { old, model, .. } => {
                for v in old.iter_mut().chain(model) {
                    v.0 = convert(v.0)?;
                }
            }
            _ => {}
        }
    }
    if dirty {
        doc.layout = None;
    }
    Ok(dirty)
}

pub(super) fn data(file: &StreamFile, key: &ResourceKey) -> Result<Vec<u8>> {
    let index = key
        .find_in(file.layout())
        .ok_or_else(|| bad(format!("{key} missing")))?;
    file.resource_data(index)
}

fn remap(
    source: &GameInstance,
    target: &GameInstance,
    r: &ModResource,
    doc: &SimGroupDelta,
    payloads: &mut BTreeMap<String, Vec<u8>>,
) -> Result<Option<ModResource>> {
    let a = original(source, &r.key.stream)?;
    let b = original(target, &r.key.stream)?;
    let aa = data(&a, &r.key)?;
    let bb = data(&b, &r.key)?;
    if aa == bb {
        return Ok(None);
    }
    let src = SimGroup::parse(&aa)?;
    let dst = SimGroup::parse(&bb)?;
    let mut copy = doc.clone();
    let mut cache = BTreeMap::new();
    let dirty = translate(&mut copy, |id| {
        if let Some(&v) = cache.get(&id) {
            return Ok(v);
        }
        let Some(model) = local(&a, id)? else {
            return Ok(id);
        };
        let other = counterpart(&src, &dst, id)?.unwrap_or(id);
        if !local(&b, other)?.is_some_and(|m| same_model(&model, &m)) {
            return Err(bad(format!(
                "metamodel {id:08x} has no verified counterpart (name, original path, source and LOD mask)"
            )));
        }
        cache.insert(id, other);
        Ok(other)
    })?;
    if !dirty {
        return Ok(None);
    }
    if Blob::of(&aa) != r.original {
        return Err(bad(
            "source SimGroup differs from the original named by the mod",
        ));
    }
    let trial = delta::simgroup::apply(&copy, &bb)?;
    if !trial.conflicts.is_empty() || !trial.skipped.is_empty() {
        return Err(bad("the regional SimGroup could not accept all operations"));
    }
    let bytes = Delta::SimGroup(copy).to_bytes();
    let payload = Blob::of(&bytes);
    payloads.insert(payload.sha256.clone(), bytes);
    Ok(Some(ModResource {
        payload,
        original: Blob::of(&bb),
        ..r.clone()
    }))
}

pub(super) fn variants(
    games: &[GameInstance],
    archive: &mut ModArchive,
    base: &mut ModManifest,
    group: &mut VariantGroup,
    payloads: &mut BTreeMap<String, Vec<u8>>,
) -> Result<()> {
    for r in std::mem::take(&mut base.resources) {
        if r.delta.is_none_or(|d| d.kind != delta::Kind::SimGroup) {
            base.resources.push(r);
            continue;
        }
        let Delta::SimGroup(doc) =
            super::super::read_delta(&r, &archive.read_payload(&r.payload)?)?
        else {
            return Err(bad("expected SimGroup delta"));
        };
        let mut variants = vec![None];
        for (game, v) in games.iter().zip(&group.variants).skip(1) {
            let choice = remap(&games[0], game, &r, &doc, payloads)
                .map_err(|e| bad(format!("{} {}: {e}", v.id, r.key)))?;
            variants.push(choice);
        }
        if variants.iter().any(Option::is_some) {
            for (variant, choice) in group.variants.iter_mut().zip(variants) {
                variant.resources.push(choice.unwrap_or_else(|| r.clone()));
            }
        } else {
            base.resources.push(r);
        }
    }
    for variant in &mut group.variants {
        variant.resources.sort_by(|a, b| a.key.cmp(&b.key));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{resource::simgroup_edit::new_object_guid, testing};

    fn group(models: &[u32]) -> SimGroup {
        let mut group = SimGroup::empty();
        for (i, &id) in models.iter().enumerate() {
            let guid = new_object_guid(&format!("obj-{i}"), |_| false);
            let index = group
                .push_object(CLASS_ENTITY, guid, &[(CLASS_ENTITY, 5)])
                .unwrap();
            group.set_model(index, Some(id)).unwrap();
        }
        group
    }

    #[test]
    fn only_a_consistent_class_and_object_mapping_can_replace_a_model() {
        let src = group(&[1, 1]);
        let dst = group(&[42, 42]);
        assert_eq!(counterpart(&src, &dst, 1).unwrap(), Some(42));
        assert!(counterpart(&src, &group(&[42]), 1).is_err());
        assert!(counterpart(&src, &group(&[42, 43]), 1).is_err());
        let mut wrong = dst.clone();
        wrong.objects[0].class = 3;
        assert!(counterpart(&src, &wrong, 1).is_err());

        let mut doc = delta::simgroup::diff(&src.encode(), &group(&[1, 1, 1]).encode())
            .unwrap()
            .unwrap();
        assert!(translate(&mut doc, |id| Ok(counterpart(&src, &dst, id)?.unwrap())).unwrap());
        let applied = delta::simgroup::apply(&doc, &dst.encode()).unwrap();
        assert!(applied.skipped.is_empty() && applied.conflicts.is_empty());
        let result = SimGroup::parse(&applied.data).unwrap();
        assert_eq!(result.model(&result.objects[2]), Some(42));
    }

    #[test]
    fn matching_ids_do_not_replace_a_missing_original_path_or_filter() {
        let mut a = MetaModel::parse(&testing::prop_metamodel(12, 13, None)).unwrap();
        a.header = [0x1234, 12, 22, 33, 1];
        let mut b = a.clone();
        b.header[4] = 8;
        assert!(!same_model(&a, &b));
        b.header[4] = 1;
        b.header[2] = 0;
        assert!(!same_model(&a, &b));
        b.header = [0x1234, 18, 22, 33, 1];
        assert!(same_model(&a, &b));
    }
}
