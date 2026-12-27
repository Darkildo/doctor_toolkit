//! A local population volume for a new block. Copy the city's default
//! lists from its persistent local group, never the temporary lists,
//! activation messages or mission overrides in a neighbouring zone.
use crate::{
    Error, Result,
    car::density::{CAR_CAP, PEDESTRIAN_CAP, Period, Population},
    game::GameInstance,
    hash::string_id,
    level::{
        IDENTITY, TYPE_SIMGROUP,
        block::BlockSpec,
        edit::{self, GroupAt},
    },
    resource::simgroup::{Guid, SimGroup, Value},
    workspace::Workspace,
};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct Limits {
    pub pedestrians: u8,
    pub cars: u8,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct PopulationProfile {
    pub day: Limits,
    pub night: Limits,
    pub weather: Limits,
}

impl Default for PopulationProfile {
    fn default() -> Self {
        Self {
            day: Limits {
                pedestrians: 10,
                cars: 5,
            },
            night: Limits {
                pedestrians: 6,
                cars: 4,
            },
            weather: Limits {
                pedestrians: 3,
                cars: 3,
            },
        }
    }
}

fn bad(msg: &str) -> Error {
    Error::InvalidArgument(msg.into())
}

impl PopulationProfile {
    pub fn validate(self) -> Result<()> {
        for limits in [self.day, self.night, self.weather] {
            if !(1..=CAR_CAP).contains(&i32::from(limits.cars))
                || !(1..=PEDESTRIAN_CAP).contains(&i32::from(limits.pedestrians))
            {
                return Err(bad(
                    "local population profile exceeds the pedestrian or vehicle cap",
                ));
            }
        }
        Ok(())
    }

    pub(crate) fn install(
        self,
        game: &GameInstance,
        ws: &mut Workspace,
        spec: &BlockSpec,
        target: &GroupAt,
        taken: &dyn Fn(&Guid) -> bool,
    ) -> Result<()> {
        self.validate()?;
        let local = format!("{}/local", spec.level);
        let stream = game
            .find_stream(&local)
            .ok_or_else(|| bad("missing city local stream"))?;
        let source = game.open_stream(stream)?;
        let region = string_id("DemographicRegion");
        let volume = string_id("DemographicVolume");
        let mut sample = None;
        for (resource, entry) in source.layout().resources.iter().enumerate() {
            if entry.header.type_id != TYPE_SIMGROUP {
                continue;
            }
            let group = SimGroup::parse(&ws.current_data(game, stream, resource)?)?;
            let mut found = None;
            for (i, o) in group
                .objects
                .iter()
                .enumerate()
                .filter(|(_, o)| o.class == region)
            {
                if group.attr(o, region, 2).is_some() || group.attr(o, region, 3).is_some() {
                    continue;
                }
                let Some(v) = group.objects.iter().position(|v| {
                    v.class == volume && group.attr(v, volume, 0) == Some(&Value::Guid(o.guid))
                }) else {
                    continue;
                };
                if sample.is_some() || found.is_some() {
                    return Err(bad("ambiguous default city population volume"));
                }
                found = Some((i, v));
            }
            if let Some((i, v)) = found {
                sample = Some((group, i, v));
            }
        }
        let (source, r, v) =
            sample.ok_or_else(|| bad("no default population volume in the city local stream"))?;
        let mut group = edit::current_group_at(game, ws, target)?;
        let name = format!("dt_{}", spec.id);
        let region_id = edit::new_guid(ws, &group, &format!("{local}/{name}/population"), taken);
        let dest = group.copy_object_from(&source, r, region_id)?;
        group.set_class_attr(dest, region, 0, Some(Value::String(name.clone())))?;
        group.set_class_attr(dest, region, 2, Some(Value::Int(100)))?;
        for (i, limits) in [self.day, self.night, self.weather].into_iter().enumerate() {
            let offset = 13 * i as u16;
            // Keep the game free to spawn fewer entities. No parking extra
            // on a generated perimeter street, which has no parking layout.
            for (slot, value) in [
                (5, 0),
                (6, limits.pedestrians),
                (9, 0),
                (10, limits.cars),
                (11, 0),
                (12, 0),
            ] {
                group.set_class_attr(
                    dest,
                    region,
                    offset + slot,
                    Some(Value::Int(value.into())),
                )?;
            }
            let recorded = Population::read(&group, dest, Period::ALL[i])?;
            if recorded.cars.max != i32::from(limits.cars)
                || recorded.pedestrians.max != i32::from(limits.pedestrians)
            {
                return Err(bad("could not write population limits"));
            }
        }
        let volume_id = edit::new_guid(ws, &group, &format!("{local}/{name}/volume"), taken);
        let box_index = group.copy_object_from(&source, v, volume_id)?;
        group.set_class_attr(box_index, volume, 0, Some(Value::Guid(region_id)))?;
        let mut frame = IDENTITY;
        let [w, d] = spec.size;
        frame[0][0] = w;
        frame[1][1] = 40.;
        frame[2][2] = d;
        frame[3] = [
            spec.min[0] + w * 0.5,
            spec.height + 10.,
            spec.min[1] + d * 0.5,
            1.,
        ];
        group.set_transform(box_index, frame)?;
        edit::set_group(game, ws, target, &group, "Set local block population")?;
        Ok(())
    }
}
