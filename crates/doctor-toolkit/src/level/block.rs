//! Reproducible plans for flat city blocks. All dimensions are metres.
//! As on the in-game map, +Z is north and +X is west. Shells face −Z locally.

use std::{io::Read, path::Path};

use super::building::{Architecture, Building, Facade, WALL_MATERIALS};
use super::new_district::{DistrictPlan, Piece, Street, Surface};
use crate::{Error, Result};
use serde::{Deserialize, Serialize};

pub const VERSION: u32 = 2;

pub mod population;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum Style {
    Residential,
    Commercial,
    Industrial,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum Facing {
    North,
    East,
    South,
    West,
}

impl Facing {
    pub fn direction(self) -> [f32; 2] {
        match self {
            Self::South => [0., -1.],
            Self::West => [1., 0.],
            Self::North => [0., 1.],
            Self::East => [-1., 0.],
        }
    }
}

/// Intent in the portable plan. Does not itself add a strategy venue,
/// lock doors or change a mission.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum Purpose {
    Facade,
    Interior,
    Story,
    Business,
    Bank,
}

impl Purpose {
    pub fn reserves_business(self) -> bool {
        matches!(self, Self::Business | Self::Bank)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct Usage {
    pub purpose: Purpose,
    /// Local time, 0–23. Equal hours mean open all day.
    pub opens: u8,
    pub closes: u8,
}

impl Usage {
    pub fn active_at(self, hour: u8) -> bool {
        hour < 24
            && if self.opens < self.closes {
                (self.opens..self.closes).contains(&hour)
            } else {
                hour >= self.opens || hour < self.closes
            }
    }
}

/// A pinned lot carries its entire recipe, including manual edits.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct Lot {
    pub id: u32,
    /// World position of the centre of the shell at ground level.
    pub position: [f32; 3],
    pub facing: Facing,
    pub building: Building,
    /// Reserved for a future venue. Does not grant income.
    pub business: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub usage: Option<Usage>,
}

impl Lot {
    pub fn usage(&self) -> Usage {
        self.usage.unwrap_or(Usage {
            purpose: if self.business {
                Purpose::Business
            } else {
                Purpose::Interior
            },
            opens: 0,
            closes: 0,
        })
    }

    /// The vault's second exit, local +X in the building frame.
    pub fn exit(&self) -> Option<[f32; 3]> {
        let [x, y, z] = self.position;
        let [dx, dz] = self.facing.direction();
        let half = self.building.width * 0.5;
        self.building
            .vault
            .then_some([x - dz * half, y, z + dx * half])
    }
    pub fn entrance(&self) -> [f32; 3] {
        let [x, y, z] = self.position;
        let [dx, dz] = self.facing.direction();
        let depth = self.building.depth / 2.;
        [x + dx * depth, y, z + dz * depth]
    }

    /// World XZ extents including the external staircase and its landings.
    pub fn bounds(&self) -> [[f32; 2]; 2] {
        let [x, _, z] = self.position;
        let [dx, dz] = self.facing.direction();
        let b = &self.building;
        let rear = if b.roof_access || b.storeys > 1 {
            2.4
        } else {
            0.
        };
        let w = b.width / 2.;
        let d = b.depth / 2.;
        let hx = dz.abs() * w + dx.abs() * d;
        let hz = dx.abs() * w + dz.abs() * d;
        [
            [x - hx - dx.max(0.) * rear, z - hz - dz.max(0.) * rear],
            [x + hx - dx.min(0.) * rear, z + hz - dz.min(0.) * rear],
        ]
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct BlockSpec {
    pub version: u32,
    pub level: String,
    pub id: String,
    /// Minimum X and Z, then width and depth along these axes.
    pub min: [f32; 2],
    pub size: [f32; 2],
    pub height: f32,
    pub style: Style,
    /// Optional street and building kit. Older recipes retain their layout,
    /// unadorned houses and surfaces.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub streetscape: Option<Architecture>,
    pub seed: u64,
    /// Percent of available frontage slots.
    pub density: u8,
    pub sidewalk: f32,
    pub setback: f32,
    pub min_storeys: u8,
    pub max_storeys: u8,
    pub businesses: u8,
    #[serde(default)]
    pub pins: Vec<Lot>,
    /// An independent local profile for the new district only.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub population: Option<population::PopulationProfile>,
    /// Optional two-way connections of the perimeter street and sidewalks to the city.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub connect: Vec<crate::resource::graph::road::Connection>,
}

impl Default for BlockSpec {
    fn default() -> Self {
        Self {
            version: VERSION,
            level: "gf2/queens".into(),
            id: "block_01".into(),
            min: [-520., 60.],
            size: [120., 160.],
            height: 6.2,
            style: Style::Residential,
            streetscape: None,
            seed: 1,
            density: 80,
            sidewalk: 3.,
            setback: 2.,
            min_storeys: 1,
            max_storeys: 3,
            businesses: 2,
            pins: Vec::new(),
            population: None,
            connect: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct BlockPlan {
    pub spec: BlockSpec,
    pub lots: Vec<Lot>,
    pub warnings: Vec<String>,
}

impl BlockSpec {
    /// Perimeter street, with a sidewalk on either side.
    pub fn district(&self) -> Result<DistrictPlan> {
        self.validate()?;
        let [x, z] = self.min;
        let max = [x + self.size[0], z + self.size[1]];
        let mut street = Street::new(Vec::new());
        let offset = self.sidewalk + street.width() / 2.;
        let (a, b, c, d) = (x + offset, z + offset, max[0] - offset, max[1] - offset);
        street.closed = true;
        street.points = vec![[a, b], [c, b], [c, d], [a, d]];
        let plan = DistrictPlan {
            id: self.id.clone(),
            level: self.level.clone(),
            land: vec![Piece {
                min: self.min,
                max,
                height: self.height,
                slope: None,
                bottom: None,
                surface: Surface::Paving,
            }],
            roads: vec![street],
            walks: vec![],
            model: None,
            connect: self.connect.clone(),
            lod: None,
            stream: None,
        };
        plan.validate()?;
        Ok(plan)
    }
}

pub const MAX_LOTS: usize = 64;
const GAP: f32 = 1.;
type Rect = [[f32; 2]; 2];

fn invalid(message: impl Into<String>) -> Error {
    Error::InvalidArgument(message.into())
}

impl BlockSpec {
    /// Buildable area excludes the full road, both sidewalks and the setback.
    fn inner(&self) -> Rect {
        let inset = Street::new(vec![]).width() + 2. * self.sidewalk + self.setback;
        let [x, z] = self.min;
        [
            [x + inset, z + inset],
            [x + self.size[0] - inset, z + self.size[1] - inset],
        ]
    }

    pub fn validate(&self) -> Result<()> {
        super::new_district::connections::validate(&self.level, &self.connect)?;
        if let Some(profile) = self.population {
            profile.validate()?;
        }
        if !(1..=VERSION).contains(&self.version) {
            return Err(invalid(format!(
                "unsupported block version {}, expected 1–{VERSION}",
                self.version
            )));
        }
        if !matches!(self.level.as_str(), "gf2/queens" | "gf2/miami" | "gf2/cuba") {
            return Err(invalid(
                "block level must be gf2/queens, gf2/miami or gf2/cuba",
            ));
        }
        if self.id.is_empty()
            || self.id.len() > 48
            || !self
                .id
                .bytes()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'_')
        {
            return Err(invalid(
                "block id needs 1–48 lowercase ASCII letters, digits or underscores",
            ));
        }
        if !self.min.iter().all(|v| (-10000.0..=10000.).contains(v))
            || !(-500.0..=500.).contains(&self.height)
        {
            return Err(invalid(
                "block X and Z must be within ±10000 m, height within ±500 m",
            ));
        }
        if !self.size.iter().all(|v| (64.0..=300.).contains(v)) {
            return Err(invalid("block width and depth must be 64–300 m"));
        }
        for link in &self.connect {
            let [x, y, z] = link.point;
            if (self.height - y).abs() > 0.1
                || [x, z]
                    .iter()
                    .enumerate()
                    .any(|(i, &v)| v < self.min[i] || v > self.min[i] + self.size[i])
            {
                return Err(invalid(
                    "a city connection is outside this plot: choose the endpoints again",
                ));
            }
        }
        if !(2.0..=8.).contains(&self.sidewalk) || !(0.0..=8.).contains(&self.setback) {
            return Err(invalid("sidewalk must be 2–8 m, setback 0–8 m"));
        }
        let [min, max] = self.inner();
        if (0..2).any(|axis| max[axis] - min[axis] < 12.) {
            return Err(invalid(
                "leave at least 12 m for buildings inside the street, sidewalks and setbacks",
            ));
        }
        if !(1..=4).contains(&self.max_storeys)
            || !(1..=self.max_storeys).contains(&self.min_storeys)
        {
            return Err(invalid("storeys must satisfy 1 ≤ minimum ≤ maximum ≤ 4"));
        }
        if self.density > 100 || self.businesses as usize > MAX_LOTS || self.pins.len() > MAX_LOTS {
            return Err(invalid(format!(
                "density must be 0–100%, at most {MAX_LOTS} reservations or pinned lots"
            )));
        }
        for (i, pin) in self.pins.iter().enumerate() {
            if pin.id == 0
                || !pin.position.iter().all(|v| v.is_finite())
                || pin.position[1] != self.height
                || !pin.building.valid()
            {
                return Err(invalid(format!(
                    "pin {} needs a positive id, valid building and position at ground height {}",
                    pin.id, self.height
                )));
            }
            if let Some(u) = pin.usage
                && (u.opens >= 24
                    || u.closes >= 24
                    || u.purpose.reserves_business() != pin.business)
            {
                return Err(invalid(format!(
                    "pin {}: hours must be 0–23 and business reservation must match use",
                    pin.id
                )));
            }
            if !inside(pin.bounds(), self.inner()) {
                return Err(invalid(format!(
                    "pin {} crosses the street, sidewalk or setback",
                    pin.id
                )));
            }
            for other in &self.pins[..i] {
                if other.id == pin.id {
                    return Err(invalid(format!("duplicate pin id {}", pin.id)));
                }
                if conflict(pin, other) {
                    return Err(invalid(format!(
                        "pins {} and {} conflict: leave 1 m between buildings and clear each entrance to the street",
                        other.id, pin.id
                    )));
                }
            }
        }
        Ok(())
    }
}

fn inside([lo, hi]: Rect, [min, max]: Rect) -> bool {
    // At 10 km the last place of an f32 is about 1 mm.
    (0..2).all(|axis| lo[axis] >= min[axis] - 0.002 && hi[axis] <= max[axis] + 0.002)
}

fn overlaps([lo, hi]: Rect, [a, b]: Rect, gap: f32) -> bool {
    (0..2).all(|axis| hi[axis] + gap > a[axis] && b[axis] + gap > lo[axis])
}

// All houses are inside the perimeter road. An unobstructed ray as wide
// as the doorway plus clearance reaches its sidewalk, even for moved pins.
fn approach(lot: &Lot) -> Rect {
    let [x, _, z] = lot.entrance();
    let w = lot.building.door * 0.5 + 0.5;
    let (lo, hi) = (f32::NEG_INFINITY, f32::INFINITY);
    match lot.facing {
        Facing::South => [[x - w, lo], [x + w, z]],
        Facing::West => [[x, z - w], [hi, z + w]],
        Facing::North => [[x - w, z], [x + w, hi]],
        Facing::East => [[lo, z - w], [x, z + w]],
    }
}

// Keep a two metre lane from a side exit towards the front sidewalk.
// Block plans can move a pin arbitrarily far back from the street.
fn blocks_exit(a: &Lot, b: &Lot) -> bool {
    let Some([x, _, z]) = a.exit() else {
        return false;
    };
    let [dx, dz] = a.facing.direction();
    let mut lane = approach(a);
    for (i, p, front, side) in [(0, x, dx, -dz), (1, z, dz, dx)] {
        if side != 0. {
            lane[0][i] = p + side - 1.;
            lane[1][i] = p + side + 1.;
        } else {
            lane[usize::from(front < 0.)][i] = p - front;
        }
    }
    overlaps(lane, b.bounds(), 0.)
}

fn conflict(a: &Lot, b: &Lot) -> bool {
    overlaps(a.bounds(), b.bounds(), GAP)
        || overlaps(a.bounds(), approach(b), 0.)
        || overlaps(b.bounds(), approach(a), 0.)
        || blocks_exit(a, b)
        || blocks_exit(b, a)
}

// SplitMix64. Draws are addressed by lot id and field rather than consumed
// from one shared stream, so changing a pin cannot reroll its neighbours.
fn draw(seed: u64, id: u32, field: u32) -> u64 {
    let key = (u64::from(id) << 32) | u64::from(field);
    let mut x = seed.wrapping_add(key.wrapping_mul(0x9e37_79b9_7f4a_7c15));
    x = (x ^ (x >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    x = (x ^ (x >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    x ^ (x >> 31)
}

/// Style is independent of plot dimensions, lot priority and entrance.
fn dress(lot: &mut Lot, kit: Architecture, variant: u64) {
    use super::building_library::{Kind, Layout};
    use Architecture::*;
    let b = &mut lot.building;
    let (main, accent) = match kit {
        Market => (Market, Square),
        Depot => (Depot, Workshop),
        Square => (Square, Residential),
        Park => (Park, Residential),
        Port => (Port, Depot),
        Foundry => (Foundry, Workshop),
        Residential => (Residential, Park),
        Workshop => (Workshop, Depot),
        Estate => (Estate, Park),
    };
    let style = if lot.business || !variant.is_multiple_of(3) {
        main
    } else {
        accent
    };
    b.architecture = Some(style);
    b.windows = true;
    b.facade = if matches!(style, Market | Square) || lot.business {
        Facade::Shopfront
    } else {
        Facade::Windows
    };
    let layout = match style {
        Port | Depot | Foundry | Workshop => Layout::Storage,
        _ => Layout::Office,
    };
    b.furnishing = layout.fit(b);
    // Keep a single light per shop at street level. A whole block of
    // four-storey tenements must not consume hundreds of dynamic lights.
    b.furnishing
        .items
        .retain(|i| i.kind != Kind::Light || (i.floor == 0 && lot.business));
}

fn candidates(spec: &BlockSpec) -> Vec<Lot> {
    let [lo, hi] = spec.inner();
    let (pitch, depth) = match spec.style {
        Style::Residential => (16., 8.),
        Style::Commercial => (19., 11.),
        Style::Industrial => (27., 18.),
    };
    let mut out = vec![];
    let sides = [Facing::North, Facing::East, Facing::South, Facing::West];
    for (side, facing) in sides.into_iter().enumerate() {
        let along = side % 2;
        let across = 1 - along;
        let span = hi[along] - lo[along];
        let count = ((span / pitch) as usize).max(1);
        let step = span / count as f32;
        for i in 0..count {
            let id = (side * 100 + i + 1) as u32;
            let roll = |field, n| (draw(spec.seed, id, field) % n) as u8;
            let mut building = match spec.style {
                Style::Residential => Building::default(),
                Style::Commercial => Building {
                    door: 3.6,
                    height: 3.8,
                    ..Building::default()
                },
                Style::Industrial => Building::warehouse(),
            };
            if spec.version == 1 {
                building.facade = Facade::Plain;
            } else {
                if spec.style == Style::Commercial {
                    building.facade = Facade::Shopfront;
                }
                building.wall_material =
                    WALL_MATERIALS[roll(5, WALL_MATERIALS.len() as u64) as usize].into();
            }
            building.storeys =
                spec.min_storeys + roll(1, u64::from(spec.max_storeys - spec.min_storeys + 1));
            building.width = (step - 2. - f32::from(roll(2, 4))).clamp(12., 36.);
            building.depth = (depth + f32::from(roll(3, 5))).min(hi[across] - lo[across] - 2.5);
            let mut pos = [0.; 2];
            pos[along] = lo[along] + step * (i as f32 + 0.5);
            pos[across] = if facing.direction()[across] < 0. {
                lo[across] + building.depth * 0.5
            } else {
                hi[across] - building.depth * 0.5
            };
            out.push(Lot {
                id,
                position: [pos[0], spec.height, pos[1]],
                facing,
                building,
                business: false,
                usage: None,
            });
        }
    }
    out.sort_by_key(|lot| draw(spec.seed, lot.id, 4));
    out
}

/// Why a candidate frontage was not built by the generator. A conflicting
/// building may subsequently be removed by the density pass.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Omission {
    Pinned,
    Occupied(u32),
    Approach(u32),
    Capacity,
    Density,
}

/// Resolve pinned lots first. Fill the remaining perimeter by seeded
/// priority, then vary density without moving any surviving lot.
pub fn generate(spec: &BlockSpec) -> Result<BlockPlan> {
    generate_explained(spec, |_, _| {})
}

/// Same calculation and output as [`generate`], reporting each omitted
/// generated lot without changing the saved plan format.
pub fn generate_explained(
    spec: &BlockSpec,
    mut skipped: impl FnMut(u32, Omission),
) -> Result<BlockPlan> {
    spec.validate()?;
    let mut lots = spec.pins.clone();
    let mut warnings = Vec::new();
    // A district cell streams by distance from the centre. The corner of
    // a 300 m square is over 210 m away even at street level.
    if spec.size[0].hypot(spec.size[1]) * 0.5 >= 180. {
        warnings.push("New land extends beyond the usual 180 m loading radius of a high-detail cell. Split large sites to keep the far corners loaded.".into());
    }
    if spec.level == "gf2/queens" && spec.height <= 0.9 {
        warnings.push("Queens water return triggers may reach this ground height (≤ 0.9 m)".into());
    }
    if spec
        .pins
        .iter()
        .any(|pin| !(spec.min_storeys..=spec.max_storeys).contains(&pin.building.storeys))
    {
        warnings.push("pinned buildings retain their previous storey counts".into());
    }
    let mut full = false;
    for candidate in candidates(spec) {
        let id = candidate.id;
        if full {
            skipped(id, Omission::Capacity);
        } else if spec.pins.iter().any(|pin| pin.id == id) {
            skipped(id, Omission::Pinned);
        } else if let Some(other) = lots.iter().find(|l| conflict(l, &candidate)) {
            let reason = if overlaps(candidate.bounds(), other.bounds(), GAP) {
                Omission::Occupied(other.id)
            } else {
                Omission::Approach(other.id)
            };
            skipped(id, reason);
        } else if lots.len() == MAX_LOTS {
            warnings.push(format!("block reached its {MAX_LOTS} lot limit"));
            skipped(id, Omission::Capacity);
            full = true;
        } else {
            lots.push(candidate);
        }
    }
    let count = (lots.len() * usize::from(spec.density)).div_ceil(100);
    if count < spec.pins.len() {
        warnings.push("pinned buildings exceed the requested density".into());
    }
    for lot in lots.drain(count.max(spec.pins.len())..) {
        skipped(lot.id, Omission::Density);
    }
    let wanted = usize::from(spec.businesses);
    let reserved = spec.pins.iter().filter(|l| l.business).count();
    let free = &mut lots[spec.pins.len()..];
    if reserved > wanted {
        warnings.push(format!(
            "{reserved} business reservations kept on pinned lots, more than the requested {wanted}"
        ));
    } else if wanted > reserved + free.len() {
        warnings.push(format!(
            "only {} of {wanted} business reservations fit: increase density or area, or edit pins",
            reserved + free.len()
        ));
    }
    for lot in free.iter_mut().take(wanted.saturating_sub(reserved)) {
        lot.business = true;
    }
    if let Some(kit) = spec.streetscape {
        for lot in free {
            dress(lot, kit, draw(spec.seed, lot.id, 6));
        }
    }
    lots.sort_by_key(|lot| lot.id);
    Ok(BlockPlan {
        spec: spec.clone(),
        lots,
        warnings,
    })
}

impl BlockPlan {
    /// Reject forged preview data. Manual edits live in spec.pins and
    /// should be regenerated before they are presented for approval.
    pub fn validate(&self) -> Result<()> {
        if self.lots.len() > MAX_LOTS || *self != generate(&self.spec)? {
            return Err(invalid(
                "the block preview is stale: pin edits in the recipe and regenerate",
            ));
        }
        Ok(())
    }

    pub fn district(&self) -> Result<DistrictPlan> {
        self.validate()?;
        self.spec.district()
    }

    /// Visible terrain, paving, signs and street furniture in world
    /// coordinates for the standalone new-land preview. Collision faces
    /// and houses are separate. City projects also account for neighbours
    /// and parking, which can suppress sections of the quayside.
    pub fn street_model(&self) -> Result<crate::scene::Scene> {
        let d = self.district()?;
        let mut scene = d
            .build_land()?
            .scene(&self.spec.id, [0.; 3], |s| s.slug().to_owned())?;
        let site = super::block_apply::site(self, &d, &Default::default());
        site.apply(&mut scene, [0.; 3]);
        scene.parts.retain(|p| !p.object.ends_with("@collision"));
        Ok(scene)
    }
}

#[test]
fn old_block_plans_keep_plain_walls_and_new_shops_keep_pinned_facades() {
    let mut spec = BlockSpec {
        version: 1,
        style: Style::Commercial,
        ..BlockSpec::default()
    };
    let old = generate(&spec).unwrap();
    let mut data = serde_json::to_value(&old).unwrap();
    for lot in data["lots"].as_array_mut().unwrap() {
        lot["building"].as_object_mut().unwrap().remove("facade");
    }
    let old: BlockPlan = serde_json::from_value(data).unwrap();
    old.validate().unwrap();
    assert!(
        old.lots
            .iter()
            .all(|lot| lot.building.facade == Facade::Plain)
    );
    spec.version = VERSION;
    let new = generate(&spec).unwrap();
    assert!(
        new.lots
            .iter()
            .all(|lot| lot.building.facade == Facade::Shopfront)
    );
    assert!(
        new.lots
            .iter()
            .any(|lot| lot.building.wall_material != new.lots[0].building.wall_material)
    );
    spec.pins.push(new.lots[0].clone());
    spec.style = Style::Industrial;
    spec.seed += 1;
    assert!(generate(&spec).unwrap().lots.contains(&spec.pins[0]));
}

/// Read either a portable recipe or the exact preview approved by its
/// author. Rebuild the latter before accepting it, including its warnings.
pub fn load(path: &Path) -> Result<BlockPlan> {
    // Even a full block of pinned, furnished buildings fits comfortably.
    const MAX_BYTES: u64 = 4 * 1024 * 1024;
    let mut bytes = Vec::new();
    std::fs::File::open(path)
        .and_then(|f| f.take(MAX_BYTES + 1).read_to_end(&mut bytes))
        .map_err(|e| Error::io(path, e))?;
    if bytes.len() as u64 > MAX_BYTES {
        return Err(invalid("block file exceeds 4 MiB"));
    }
    // Inspect just the shape, then deserialize from the original bytes so
    // duplicate keys remain errors and diagnostics include a line number.
    #[derive(Deserialize)]
    struct Shape {
        spec: Option<serde::de::IgnoredAny>,
    }
    let bad = |e: serde_json::Error| invalid(format!("{}: {e}", path.display()));
    if serde_json::from_slice::<Shape>(&bytes)
        .map_err(bad)?
        .spec
        .is_some()
    {
        let plan: BlockPlan = serde_json::from_slice(&bytes).map_err(bad)?;
        plan.validate()?;
        Ok(plan)
    } else {
        generate(&serde_json::from_slice(&bytes).map_err(bad)?)
    }
}

#[cfg(test)]
mod tests;
