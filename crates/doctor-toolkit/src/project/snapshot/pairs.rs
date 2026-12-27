//! Edits in the workspace are byte deltas. A texture import can leave its
//! header untouched, so the other half must come from the pinned snapshot.
use super::*;
use crate::container::ustream::StreamLayout;
use crate::resource::{mesh::volatile_for, texture::pair_of};
use crate::workspace::{StorageChoice, remove::removal_half};

pub(in crate::project) fn paired(key: &ResourceKey) -> bool {
    matches!(
        key.type_id,
        TYPE_TG4D | TYPE_TG4H | TYPE_MESH | TYPE_MESH_VOLATILE
    )
}

/// Require a unique full-key pair in both directions. The normal texture and
/// model readers must agree too, as some older assets share a last ID.
pub(in crate::project) fn other(
    layout: &StreamLayout,
    key: &ResourceKey,
    index: usize,
) -> Option<(ResourceKey, usize)> {
    let second = removal_half(layout, key).ok()??;
    let partner = ResourceKey::new(&key.stream, &layout.resources[second].header);
    if removal_half(layout, &partner).ok()?? != index {
        return None;
    }
    let (a, b) = if matches!(key.type_id, TYPE_TG4H | TYPE_MESH) {
        (index, second)
    } else {
        (second, index)
    };
    let valid = match key.type_id {
        TYPE_TG4H | TYPE_TG4D => pair_of(layout, a).is_some_and(|p| p.header == a && p.data == b),
        _ => volatile_for(layout, a) == Some(b),
    };
    valid.then_some((partner, second))
}

pub(super) fn changes(ws: &Workspace, game: &GameInstance) -> Result<Vec<Row>> {
    let mut consumed = HashSet::new();
    let mut rows = Vec::new();
    let mut file = None;
    let mut current = String::new();
    for change in ws.changes().filter(|c| !c.removed && !c.is_added()) {
        work::check()?;
        let key = &change.key;
        if !consumed.insert(key.clone()) {
            continue;
        }
        let mut partner = None;
        if paired(key) {
            if current != key.stream {
                let s = game
                    .find_stream(&key.stream)
                    .ok_or_else(|| invalid(format!("missing source {key}")))?;
                file = Some(game.open_stream(s)?);
                current.clone_from(&key.stream);
            }
            let stream = file
                .as_ref()
                .ok_or_else(|| invalid("missing source stream"))?;
            let layout = stream.layout();
            let index = key
                .find_in(layout)
                .ok_or_else(|| invalid(format!("missing source {key}")))?;
            if let Some((other_key, second)) = other(layout, key, index) {
                consumed.insert(other_key.clone());
                partner = Some(if let Some(other) = ws.change(&other_key) {
                    other.clone()
                } else {
                    let original = Blob::of(&stream.resource_data(second)?);
                    Change {
                        key: other_key,
                        payload: original.clone(),
                        original,
                        storage: StorageChoice::Keep,
                        label: String::new(),
                        added: None,
                        made_on: None,
                        removed: false,
                    }
                });
            }
        }
        for part in std::iter::once(change).chain(partner.as_ref()) {
            if !crate::mods::is_sha256(&part.made_on().sha256)
                || !crate::mods::is_sha256(&part.payload.sha256)
            {
                return Err(invalid(format!("invalid digest for {}", part.key)));
            }
        }
        rows.push(Row {
            change: change.clone(),
            partner,
            status: Match::Missing,
            destination: None,
            base: None,
            other_streams: 0,
            placements: Vec::new(),
        });
    }
    Ok(rows)
}

pub(super) fn source_data(ws: &Workspace, game: &GameInstance, change: &Change) -> Result<Vec<u8>> {
    let key = &change.key;
    let data = if let Some(bytes) = ws.data(key)? {
        bytes
    } else {
        let s = game
            .find_stream(&key.stream)
            .ok_or_else(|| invalid(format!("missing source {key}")))?;
        let file = game.open_stream(s)?;
        let r = key
            .find_in(file.layout())
            .ok_or_else(|| invalid(format!("missing source {key}")))?;
        file.resource_data(r)?
    };
    if Blob::of(&data) != change.payload {
        return Err(invalid(format!("source content changed for {key}")));
    }
    Ok(data)
}
