//! A parked car: its definition in the globals and the object of
//! [`super::YARD`] that puts it there.

use crate::Result;
use crate::game::GameInstance;
use crate::level::edit::{self, GroupAt};
use crate::level::{Location, TYPE_SIMGROUP};
use crate::npc::class;
use crate::resource::simgroup::Value;
use crate::workspace::Workspace;

/// Parks a new car at `position` as one operation: `armoured` or not, and
/// one the player can `drive` or one he finds locked. For the game of
/// [`super::write_characters`] with [`super::write_town`].
pub fn park_car(
    game: &GameInstance,
    ws: &mut Workspace,
    name: &str,
    armoured: bool,
    drive: bool,
    position: [f32; 3],
) -> Result<()> {
    let schema = crate::logic_graph::LogicSchema::gf2();
    let layout = |class: u32| schema.layout(class).expect("the schema has the class");
    let (globals, mut cars) = crate::npc::global_groups(game, ws)?
        .pop()
        .expect("the globals have a SimGroup");
    let car = edit::new_guid(ws, &cars, name, &|_| false);
    let o = cars.push_object(class::CAR, car, layout(class::CAR))?;
    let int = |on: bool| on.then_some(Value::Int(1));
    cars.set_class_attr(o, class::CAR_DAMAGE, 17, int(armoured))?;
    cars.set_class_attr(o, class::CAR_BODY, 55, int(drive))?;
    cars.set_class_attr(o, class::CAR_BODY, 85, Some(Value::String(name.into())))?;

    let stream = game.find_stream(super::YARD).expect("the town is written");
    let resource = game
        .open_stream(stream)?
        .layout()
        .resources
        .iter()
        .position(|e| e.header.type_id == TYPE_SIMGROUP)
        .expect("the yard has a SimGroup");
    let at = Location { stream, resource };
    let mut yard = edit::current_group(game, ws, at)?;
    let guid = edit::new_guid(ws, &yard, name, &|_| false);
    let o = yard.push_object(class::FUNC_SPAWN, guid, layout(class::FUNC_SPAWN))?;
    yard.set_class_attr(o, class::FUNC_SPAWN, 2, Some(Value::Guid(car)))?;
    let mut matrix = [[0.0f32; 4]; 4];
    for (k, row) in matrix.iter_mut().enumerate() {
        row[k] = 1.0;
    }
    matrix[3][..3].copy_from_slice(&position);
    yard.set_transform(o, matrix)?;

    edit::as_one(
        ws,
        |ws| {
            edit::set_group(game, ws, &GroupAt::Game(globals), &cars, "car")?;
            edit::set_group(game, ws, &GroupAt::Game(at), &yard, "spawn")
        },
        |_| format!("Park {name}"),
    )?;
    Ok(())
}
