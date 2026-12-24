//! Several objects in one undoable operation: what a multiple selection of
//! the level view does (move, duplicate, delete), for every surface.
//!
//! Each function records the single edits of [`super::edit`] and joins
//! them ([`edit::as_one`]), so that one undo takes the whole action back.

use crate::game::GameInstance;
use crate::resource::simgroup::Guid;
use crate::workspace::Workspace;
use crate::{Error, Result};

use super::RowMatrix;
use super::edit::{self, GroupAt};

/// An object: its SimGroup and its number there.
pub type ObjectAt = (GroupAt, usize);

fn check_distinct(objects: &[ObjectAt]) -> Result<()> {
    for (i, a) in objects.iter().enumerate() {
        if objects[..i].contains(a) {
            return Err(Error::InvalidArgument(format!(
                "object {} is named twice",
                a.1
            )));
        }
    }
    Ok(())
}

/// Gives each object its new world matrix: one undoable operation. Returns
/// how many objects changed.
pub fn transform_many(
    game: &GameInstance,
    ws: &mut Workspace,
    objects: &[(GroupAt, usize, RowMatrix)],
) -> Result<usize> {
    edit::as_one(
        ws,
        |ws| {
            let mut changed = 0;
            for (at, object, matrix) in objects {
                changed += edit::set_transform_at(game, ws, at, *object, *matrix)? as usize;
            }
            Ok(changed)
        },
        |changed| format!("Move {changed} objects"),
    )
}

/// Copies each object, the copies moved by `offset`: one undoable
/// operation. Returns the copies with their GUIDs, in the order of `objects`.
pub fn duplicate_many(
    game: &GameInstance,
    ws: &mut Workspace,
    objects: &[ObjectAt],
    offset: [f32; 3],
    taken: &dyn Fn(&Guid) -> bool,
) -> Result<Vec<(GroupAt, usize, Guid)>> {
    check_distinct(objects)?;
    edit::as_one(
        ws,
        |ws| {
            let mut copies = Vec::new();
            for (at, object) in objects {
                let (copy, guid) = edit::duplicate_at(game, ws, at, *object, offset, taken)?;
                copies.push((at.clone(), copy, guid));
            }
            Ok(copies)
        },
        |_| format!("Duplicate {} objects", objects.len()),
    )
}

/// Removes the objects: one undoable operation. The objects of a SimGroup
/// go from the last to the first, so that the numbers given stay true
/// while they go. Returns how many attributes of the objects left in these
/// SimGroups still name the GUID of a removed one
/// ([`super::refs::references_to`] finds those of the whole game).
pub fn remove_many(game: &GameInstance, ws: &mut Workspace, objects: &[ObjectAt]) -> Result<usize> {
    check_distinct(objects)?;
    let mut order: Vec<&ObjectAt> = objects.iter().collect();
    order.sort_by_key(|o| std::cmp::Reverse(o.1));
    let mut groups: Vec<&GroupAt> = Vec::new();
    let mut removed: Vec<Guid> = Vec::new();
    for (at, object) in objects {
        if !groups.contains(&at) {
            groups.push(at);
        }
        let g = edit::current_group_at(game, ws, at)?;
        removed.extend(g.objects.get(*object).map(|o| o.guid));
    }
    edit::as_one(
        ws,
        |ws| {
            for (at, object) in &order {
                edit::remove_at(game, ws, at, *object)?;
            }
            // Counted when all are gone: what named a removed object may
            // have been removed as well.
            let mut dangling = 0;
            for at in &groups {
                let g = edit::current_group_at(game, ws, at)?;
                dangling += removed
                    .iter()
                    .map(|guid| g.references_to(guid).len())
                    .sum::<usize>();
            }
            Ok(dangling)
        },
        |_| format!("Remove {} objects", objects.len()),
    )
}
