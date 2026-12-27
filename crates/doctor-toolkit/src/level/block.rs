//! Reproducible plans for flat city blocks. All dimensions are metres.
//! North faces the negative Z axis, a building's front in local space.

use super::building::Building;
use super::new_district::{DistrictPlan, Piece, Street, Surface};
use crate::Result;
use serde::{Deserialize, Serialize};

pub const VERSION: u32 = 1;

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
            Self::North => [0., -1.],
            Self::East => [1., 0.],
            Self::South => [0., 1.],
            Self::West => [-1., 0.],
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
}

impl Lot {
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
}

impl Default for BlockSpec {
    fn default() -> Self {
        Self {
            version: VERSION,
            level: "gf2/queens".into(),
            id: "block_01".into(),
            min: [0., 0.],
            size: [120., 160.],
            height: 6.4,
            style: Style::Residential,
            seed: 1,
            density: 80,
            sidewalk: 3.,
            setback: 2.,
            min_storeys: 1,
            max_storeys: 3,
            businesses: 2,
            pins: Vec::new(),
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
                bottom: None,
                surface: Surface::Paving,
            }],
            roads: vec![street],
            walks: vec![],
            model: None,
            connect: vec![],
            lod: None,
            stream: None,
        };
        plan.validate()?;
        Ok(plan)
    }
}
