//! Regional traffic limits. See docs/kb/classes/DemographicRegion.md.
//! The game copies these over TrafficManager on entering a volume or
//! changing the active period. No population is spawned by the editor.

use super::{
    GameInstance, Guid, SimGroup, TYPE_SIMGROUP, Value, Workspace, bad, class, normalize_stream,
};
use crate::Result;
use crate::workspace::{ResourceEdit, ResourceKey, StorageChoice};
use serde::Serialize;

/// Largest explicit caps observed in the stock districts of three cities.
/// These are editor limits, not engine pool sizes.
pub const CAR_CAP: i32 = 13;
pub const PEDESTRIAN_CAP: i32 = 30;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Period {
    Day,
    Night,
    Weather,
}

impl Period {
    pub const ALL: [Self; 3] = [Self::Day, Self::Night, Self::Weather];

    fn offset(self) -> u16 {
        match self {
            Self::Day => 0,
            Self::Night => 13,
            Self::Weather => 26,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Caps {
    pub cars: Option<i32>,
    pub pedestrians: Option<i32>,
}

impl Caps {
    fn check(self) -> Result<()> {
        for (name, value, max) in [
            ("cars", self.cars, CAR_CAP),
            ("pedestrians", self.pedestrians, PEDESTRIAN_CAP),
        ] {
            if let Some(value) = value
                && !(1..=max).contains(&value)
            {
                return Err(bad(format!("{name}: expected 1..={max}, got {value}")));
            }
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct Limits {
    pub min: i32,
    pub max: i32,
}

impl Limits {
    fn capped(self, requested: Option<i32>) -> Self {
        match requested {
            // Do not turn a disabled or inherited slot into an explicit population.
            Some(max) if self.max > 0 => Self {
                min: self.min.min(max),
                max,
            },
            _ => self,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct Population {
    pub cars: Limits,
    pub pedestrians: Limits,
}

pub fn is_region(class_id: u32) -> bool {
    class_id == class::REGION
}

impl Population {
    pub fn read(group: &SimGroup, index: usize, period: Period) -> Result<Self> {
        let slot = group.slot_of(index, class::REGION)?;
        let object = &group.objects[index];
        let packet = &group.packets[object.packets[slot]];
        if !is_region(object.class) || packet.attr_count < 43 {
            return Err(bad("expected a DemographicRegion with 43 attributes"));
        }
        let count = |n: u16| {
            let at = period.offset() + n;
            match group.attr(object, class::REGION, at) {
                None => Ok(0),
                Some(Value::Int(v)) if *v >= -1 => Ok(*v),
                _ => Err(bad(format!(
                    "invalid DemographicRegion.{at} on {}",
                    object.guid
                ))),
            }
        };
        Ok(Self {
            cars: Limits {
                min: count(9)?,
                max: count(10)?,
            },
            pedestrians: Limits {
                min: count(5)?,
                max: count(6)?,
            },
        })
    }

    pub fn preview(self, caps: Caps) -> Result<Self> {
        caps.check()?;
        Ok(Self {
            cars: self.cars.capped(caps.cars),
            pedestrians: self.pedestrians.capped(caps.pedestrians),
        })
    }
}

/// Apply one preview to an in-memory group. Only the four count fields for
/// this period can change. A lower maximum may need to lower its minimum.
pub fn adjust(group: &mut SimGroup, object: usize, period: Period, caps: Caps) -> Result<bool> {
    let before = Population::read(group, object, period)?;
    let after = before.preview(caps)?;
    for (n, old, new) in [
        (5, before.pedestrians.min, after.pedestrians.min),
        (6, before.pedestrians.max, after.pedestrians.max),
        (9, before.cars.min, after.cars.min),
        (10, before.cars.max, after.cars.max),
    ] {
        if old != new {
            group.set_class_attr(
                object,
                class::REGION,
                period.offset() + n,
                Some(Value::Int(new)),
            )?;
        }
    }
    Ok(before != after)
}

#[derive(Debug, PartialEq, Eq, Serialize)]
pub struct District {
    pub resource: ResourceKey,
    pub object: usize,
    pub guid: Guid,
    pub title: String,
    pub period: Period,
    pub before: Population,
    pub after: Population,
}

#[derive(Debug, Serialize)]
pub struct Report {
    pub districts: Vec<District>,
    pub seq: Option<u64>,
}

/// Preview a stream subtree or record every change as one workspace operation.
/// Read the workspace's group, including prior edits and newly added groups.
pub fn districts(
    game: &GameInstance,
    ws: &mut Workspace,
    level: &str,
    region: Option<Guid>,
    periods: &[Period],
    caps: Caps,
    record: bool,
) -> Result<Report> {
    let mode = if record { Mode::Record } else { Mode::Preview };
    run(game, ws, level, region, periods, caps, mode)
}

/// Record one district only if it still has exactly the previewed identity,
/// attributes and effective changes. Compare against the same group data
/// used to construct the edit, before recording anything.
pub fn record_preview(
    game: &GameInstance,
    ws: &mut Workspace,
    level: &str,
    region: Guid,
    periods: &[Period],
    caps: Caps,
    expected: &[District],
) -> Result<Report> {
    if region.is_nil() || expected.len() != periods.len() {
        return Err(bad("expected one uniquely identified DemographicRegion"));
    }
    run(
        game,
        ws,
        level,
        Some(region),
        periods,
        caps,
        Mode::Confirm(expected),
    )
}

enum Mode<'a> {
    Preview,
    Record,
    Confirm(&'a [District]),
}

fn run(
    game: &GameInstance,
    ws: &mut Workspace,
    level: &str,
    region: Option<Guid>,
    periods: &[Period],
    caps: Caps,
    mode: Mode<'_>,
) -> Result<Report> {
    let record = !matches!(mode, Mode::Preview);
    crate::work::check()?;
    caps.check()?;
    let prefix = normalize_stream(level.trim().trim_end_matches(['/', '\\']));
    if prefix.is_empty() || periods.is_empty() || (record && caps == Caps::default()) {
        return Err(bad(
            "choose a level, a period and at least one cap to record",
        ));
    }
    let under = |name: &str| {
        name == prefix
            || name
                .strip_prefix(prefix.as_str())
                .is_some_and(|rest| rest.starts_with('/'))
    };
    let mut districts = Vec::new();
    let mut update = |key: &ResourceKey, data: Vec<u8>| -> Result<Option<Vec<u8>>> {
        crate::work::check()?;
        let mut group = SimGroup::parse(&data).map_err(|e| bad(format!("{key}: {e}")))?;
        let mut changed = false;
        for object in 0..group.objects.len() {
            let o = &group.objects[object];
            let guid = o.guid;
            if !is_region(o.class) || region.is_some_and(|id| id != guid) {
                continue;
            }
            let title = match group.attr(o, class::REGION, 0) {
                Some(Value::String(s)) => s.clone(),
                _ => String::new(),
            };
            for &period in &Period::ALL {
                if !periods.contains(&period) {
                    continue;
                }
                let before = Population::read(&group, object, period)?;
                let after = before.preview(caps)?;
                if record && before != after {
                    changed |= adjust(&mut group, object, period, caps)?;
                }
                districts.push(District {
                    resource: key.clone(),
                    object,
                    guid,
                    title: title.clone(),
                    period,
                    before,
                    after,
                });
            }
        }
        Ok(changed.then(|| group.encode()))
    };
    let mut edits = Vec::new();
    for (stream, file) in game.streams().iter().enumerate() {
        let name = file.stream_name();
        if !under(&name) {
            continue;
        }
        crate::work::check()?;
        let opened = game.open_stream(stream)?;
        let mut resources = Vec::new();
        for (index, entry) in opened.layout().resources.iter().enumerate() {
            if entry.header.type_id != TYPE_SIMGROUP {
                continue;
            }
            let key = ResourceKey::new(&name, &entry.header);
            if ws.change(&key).is_some_and(|c| c.removed || c.is_added()) {
                continue;
            }
            if let Some(data) = update(&key, ws.current_data(game, stream, index)?)? {
                resources.push(ResourceEdit {
                    index,
                    data,
                    storage: StorageChoice::Keep,
                });
            }
        }
        if !resources.is_empty() {
            edits.push((stream, resources));
        }
    }
    let mut added = Vec::new();
    for c in ws.changes().filter(|c| {
        c.is_added() && !c.removed && c.key.type_id == TYPE_SIMGROUP && under(&c.key.stream)
    }) {
        let bytes = ws
            .data(&c.key)?
            .ok_or_else(|| bad(format!("missing {}", c.key)))?;
        if let Some(data) = update(&c.key, bytes)? {
            added.push((c.key.clone(), Some(data)));
        }
    }
    if districts.is_empty() {
        return Err(bad(format!("no matching DemographicRegion under {prefix}")));
    }
    if let Mode::Confirm(expected) = mode
        && districts.as_slice() != expected
    {
        return Err(bad(
            "DemographicRegion or traffic limits changed. Preview the district again",
        ));
    }
    crate::work::check()?;
    let seq = if edits.is_empty() && added.is_empty() {
        None
    } else {
        ws.change_resources_and_added(
            game,
            &format!("Traffic limits in {prefix}"),
            &edits,
            &[],
            &added,
        )?
    };
    Ok(Report { districts, seq })
}
