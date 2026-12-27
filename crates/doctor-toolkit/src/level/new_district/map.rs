//! The land on the big map (Don's View). The map of a city is a model of its
//! own: one stream (`<city>/global/dons_view/…`), loaded by the "map"
//! partition of the world grid, with a `ZoneRenderLOD` for every part of the
//! city whose metamodel has one state `Map`, a mesh in the coordinates of
//! the world and materials `dv_…`. New land gets one more object there.

use std::sync::Arc;

use super::land::Land;
use super::{City, Surface, bad, plan_model};
use crate::Result;
use crate::game::{GameInstance, ResourceIndex};
use crate::level::edit::{current_group_at, new_guid, set_group};
use crate::level::{Location, TYPE_SIMGROUP};
use crate::resource::simgroup::Guid;
use crate::workspace::Workspace;

/// The materials of the maps, in the order of [`Surface::ALL`]; the streams
/// of all three cities have them.
const MATERIALS: [&str; 3] = ["dv_terrain_default", "dv_road", "dv_grass"];

/// Adds the land to the map of the city. The object is a copy of one of the
/// map, with the model of the land.
#[allow(clippy::too_many_arguments)]
pub(super) fn add(
    game: &Arc<GameInstance>,
    index: &ResourceIndex,
    ws: &mut Workspace,
    city: &City,
    land: &Land,
    id: &str,
    origin: [f32; 3],
    taken: &dyn Fn(&Guid) -> bool,
) -> Result<()> {
    let (name, template) = city.map;
    let (stream, resource) = super::find_model(game, city.map)?;
    let scene = land.scene(id, origin, |s| {
        let n = Surface::ALL.iter().position(|o| *o == s).unwrap_or(0);
        MATERIALS[n].to_owned()
    })?;
    let planned = plan_model(
        &mut crate::create::ReferenceChecker::new(game)?,
        index,
        ws,
        &mut crate::game::GameAssets::new(game.clone(), index),
        (stream, resource),
        &scene,
        format!("{id}_map"),
        false,
    )?;
    let model = planned
        .new_metamodel()
        .ok_or_else(|| bad(format!("{template:08x} of {name} is no metamodel")))?;
    planned.commit(ws, game)?;

    let file = game.open_stream(stream)?;
    for (i, r) in file.layout().resources.iter().enumerate() {
        if r.header.type_id != TYPE_SIMGROUP {
            continue;
        }
        let at = Location {
            stream,
            resource: i,
        }
        .into();
        let mut g = current_group_at(game, ws, &at)?;
        let like = |o| g.model(o) == Some(template);
        let Some(source) = g.objects.iter().position(like) else {
            continue;
        };
        let guid = new_guid(ws, &g, &format!("{id}/map"), taken);
        let o = g.duplicate_object(source, guid)?;
        g.set_transform(o, super::moved(origin))?;
        g.set_model(o, Some(model))?;
        set_group(game, ws, &at, &g, &format!("District {id} on the big map"))?;
        return Ok(());
    }
    Err(bad(format!("{name} does not show {template:08x}")))
}
