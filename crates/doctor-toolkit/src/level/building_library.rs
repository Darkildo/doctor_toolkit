//! Reusable local-space interiors. Only dimensions, item kinds and positions
//! are serialized. Installation creates new entity, light and cover IDs.
//! Static furniture is part of the shell for both render and triangle collision.
mod fixtures;

use super::{
    IDENTITY, TYPE_METAMODEL,
    building::{Building, Placement, solid, world},
    place::Placed,
};
use crate::resource::{
    doc::{
        cover::{self, CoverDoc, CoverKind, GroupDoc, PointDoc},
        tree::Bits,
    },
    mesh_build::PartGeometry,
    metamodel::{MetaModel, Part, PropValue, Property},
    points::TYPE_POINTS,
    simgroup::Hash32,
    simgroup_edit::new_object_guid,
};
use crate::scene::{Scene, ScenePart};
use crate::workspace::{NewResourceEdit, ResourceKey, StorageChoice, Workspace};
use crate::{
    Error, Result, create,
    game::{GameInstance, ResourceIndex},
    hash::string_id,
};
use serde::{Deserialize, Serialize};

pub const MAX_ITEMS: usize = 48;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    Desk,
    Bench,
    Shelf,
    Light,
    Cover,
    Teller,
    Display,
    FishTray,
    Pallet,
    Casks,
    Press,
    Locker,
    Dining,
    Billiards,
    Sofa,
    Bed,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct Item {
    /// Zero-based storey. The roof and exterior flights are never furnished.
    pub floor: u8,
    pub kind: Kind,
    pub x: f32,
    pub z: f32,
}

#[derive(Default, Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct Furnishing {
    pub items: Vec<Item>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Layout {
    Office,
    Storage,
    Guard,
}

impl Layout {
    pub fn fit(self, b: &Building) -> Furnishing {
        let mut items = Vec::new();
        let x = b.width * 0.5 - 1.6;
        let z = 1.35 - b.depth * 0.5;
        let (left, right) = match self {
            Self::Office => (Kind::Desk, Kind::Bench),
            Self::Storage => (Kind::Shelf, Kind::Shelf),
            Self::Guard => (Kind::Cover, Kind::Desk),
        };
        for floor in 0..b.storeys {
            items.extend([
                Item {
                    floor,
                    kind: left,
                    x: -x,
                    z,
                },
                Item {
                    floor,
                    kind: right,
                    x,
                    z,
                },
                Item {
                    floor,
                    kind: Kind::Light,
                    x: 0.,
                    z: 0.,
                },
            ]);
            if b.depth >= 10. && !(b.vault && floor == 0) {
                for sign in [-1., 1.] {
                    items.push(Item {
                        floor,
                        kind: if self == Self::Guard {
                            Kind::Cover
                        } else {
                            Kind::Shelf
                        },
                        x: sign * x,
                        z: 0.,
                    });
                }
            }
        }
        Furnishing { items }
    }
}

impl Item {
    /// Conservative half footprint. A cover also reserves the space for a
    /// person behind it. A lamp sits under the ceiling and has no collision.
    pub fn radius(&self) -> [f32; 2] {
        match self.kind {
            Kind::Desk => [0.9, 0.44],
            Kind::Bench => [0.85, 0.36],
            Kind::Shelf => [0.8, 0.34],
            Kind::Cover => [0.88, 0.92],
            Kind::Light => [0.2; 2],
            Kind::Teller | Kind::Display | Kind::FishTray => [1.32, 0.54],
            Kind::Pallet => [1.02, 0.63],
            Kind::Casks => [0.92, 0.46],
            Kind::Press => [0.97, 0.56],
            Kind::Locker => [0.84, 0.38],
            Kind::Dining => [1.22, 0.68],
            Kind::Billiards => [1.48, 0.83],
            Kind::Sofa => [1.11, 0.5],
            Kind::Bed => [0.9, 1.08],
        }
    }

    fn fits(&self, b: &Building) -> bool {
        let [w, d] = self.radius();
        let (x, z) = (b.width * 0.5, b.depth * 0.5);
        if self.floor >= b.storeys
            || !self.x.is_finite()
            || !self.z.is_finite()
            || self.x.abs() + w > x - 0.3
            || self.z.abs() + d > z - 0.3
        {
            return false;
        }
        if b.vault && self.floor == 0 {
            // Reserve the vault, both partitions and the evacuation route.
            let clearance = if self.x - w < -1.7 { 2.15 } else { 1. };
            if self.z.abs() - d < clearance && !(self.kind == Kind::Light && self.x.abs() + w < 1.7)
            {
                return false;
            }
        }
        if self.kind == Kind::Light {
            return true;
        }
        // Clear central approach, top cross passage and both stair landings.
        if self.x.abs() - w < 0.8 || self.z + d > z - 1.5 - 0.8 {
            return false;
        }
        self.floor > 0 || self.z - d >= -z + 1.6 || self.x.abs() - w >= b.door * 0.5 + 0.6
    }

    fn conflicts(&self, b: &Item) -> bool {
        if self.floor != b.floor || (self.kind == Kind::Light) != (b.kind == Kind::Light) {
            return false;
        }
        let ([x, z], [w, d]) = (self.radius(), b.radius());
        (self.x - b.x).abs() < x + w + 0.1 && (self.z - b.z).abs() < z + d + 0.1
    }
}

impl Furnishing {
    pub fn fits(&self, b: &Building) -> bool {
        self.items.len() <= MAX_ITEMS
            && self
                .items
                .iter()
                .enumerate()
                .all(|(i, a)| a.fits(b) && !self.items[..i].iter().any(|other| a.conflicts(other)))
    }

    /// Find a free place for adding an item from the panel.
    pub fn insert(&mut self, b: &Building, kind: Kind, floor: u8) -> bool {
        if self.items.len() >= MAX_ITEMS {
            return false;
        }
        for row in 0..(b.depth * 2.) as usize {
            for col in 0..(b.width * 2.) as usize {
                let item = Item {
                    floor,
                    kind,
                    x: col as f32 * 0.5 - b.width * 0.5,
                    z: row as f32 * 0.5 - b.depth * 0.5,
                };
                if item.fits(b) && !self.items.iter().any(|other| item.conflicts(other)) {
                    self.items.push(item);
                    return true;
                }
            }
        }
        false
    }

    pub(super) fn append(&self, b: &Building, scene: &mut Scene) {
        let mut mesh = PartGeometry {
            name: "interior".into(),
            ..Default::default()
        };
        let mut fixtures = super::building::details::Finish::default();
        for item in &self.items {
            let (x, y, z) = (item.x, 0.04 + f32::from(item.floor) * b.height, item.z);
            let mut block = |a, c, d, e, f, g| {
                solid(&mut mesh, [x + a, y + c, z + d], [x + e, y + f, z + g], 0.)
            };
            match item.kind {
                Kind::Desk | Kind::Bench => {
                    let [w, d] = item.radius();
                    let h = if item.kind == Kind::Desk { 0.78 } else { 0.48 };
                    block(-w, h - 0.1, -d, w, h, d);
                    for l in [-w, w - 0.1] {
                        block(l, 0., -d + 0.05, l + 0.1, h - 0.1, d - 0.05);
                    }
                    if item.kind == Kind::Bench {
                        block(-w, h, d - 0.09, w, h + 0.45, d);
                    }
                }
                Kind::Shelf => {
                    for l in [-0.8, 0.72] {
                        block(l, 0., -0.34, l + 0.08, 1.9, 0.34);
                    }
                    for h in [0.05, 0.65, 1.25, 1.82] {
                        block(-0.72, h, -0.34, 0.72, h + 0.08, 0.34);
                    }
                }
                Kind::Cover => block(-0.88, 0., -0.85, 0.88, 1.05, 0.0),
                Kind::Light => {
                    let h = b.height - 0.22;
                    block(-0.2, h - 0.08, -0.2, 0.2, h, 0.2);
                }
                _ => item.fixture(&mut fixtures, y),
            }
        }
        fixtures.push(scene, "furnishings");
        if !mesh.positions.is_empty() {
            scene.parts.push(ScenePart {
                name: mesh.name.clone(),
                object: "house".into(),
                material: Some(1),
                geometry: mesh,
            });
        }
    }
}

fn bad(text: &str) -> Error {
    Error::InvalidArgument(text.into())
}

fn light(model: &mut MetaModel, at: [f32; 3], seed: &str) -> Result<()> {
    // Point source with the same attribute layout as the PC EARSLight
    // parts (Queens, genna/high/filler_118_2). No resource references.
    let mut m = IDENTITY;
    m[3][..3].copy_from_slice(&at);
    let kind = "EARSLight";
    let guid = new_object_guid(seed, |g| model.parts.iter().any(|p| p.guid == *g));
    let first = model.properties.len();
    for (name, index, type_flag, value) in [
        ("CMD_LoadMatrix", 1, 0x20, PropValue::Matrix(m)),
        ("CMD_Set_t_Light_Type", 0, 2, PropValue::Int(11)),
        ("CMD_Set_t_radius", 2, 4, PropValue::Float(5.)),
        ("CMD_Set_t_flag", 3, 2, PropValue::Int(0)),
        (
            "CMD_Set_t_color",
            5,
            0x40,
            PropValue::Color(Hash32(0xffc5e1ff)),
        ),
        ("CMD_Set_t_intensity", 6, 4, PropValue::Float(0.55)),
        ("CMD_Set_t_fullbrightRadius", 8, 4, PropValue::Float(0.45)),
        ("CMD_Set_t_diffuseAmbient", 9, 4, PropValue::Float(0.1)),
    ] {
        model.properties.push(Property {
            name: name.into(),
            hash: Hash32(string_id(name)),
            class: if type_flag == 0x20 {
                "CSystemCommands".into()
            } else {
                kind.into()
            },
            index,
            type_flag,
            value,
        });
    }
    let state = model
        .states
        .iter_mut()
        .find(|s| s.type_name != "Transition")
        .ok_or_else(|| bad("cannot attach a light without a model state"))?;
    state.parts.push(model.parts.len());
    model.parts.push(Part {
        type_hash: string_id(kind),
        type_name: kind.into(),
        guid,
        flags: 8,
        name: format!("house_light_{}", model.parts.len()),
        properties: (first..model.properties.len()).collect(),
    });
    Ok(())
}

fn add_cover(doc: &mut CoverDoc, at: [f32; 3], heading: f32, seed: &str) {
    let mut point = PointDoc::new(CoverKind::Over, at, heading);
    point.guid = Some(new_object_guid(seed, |g| {
        doc.groups
            .iter()
            .flat_map(|group| &group.points)
            .any(|p| p.guid == Some(*g))
    }));
    if let Some(group) = doc.groups.iter_mut().find(|g| g.message.is_zero()) {
        group.points.push(point);
    } else {
        doc.groups.push(GroupDoc {
            message: Bits(0),
            points: vec![point],
        });
    }
}

/// Add point lights to a freshly created building or district model.
/// The metamodel uses local coordinates for its light transforms.
pub(super) fn install_lights(
    game: &GameInstance,
    ws: &mut Workspace,
    name: &str,
    id: u32,
    points: impl Iterator<Item = [f32; 3]>,
) -> Result<()> {
    let mut points = points.peekable();
    if points.peek().is_some() {
        let key = ws
            .changes()
            .find(|c| {
                c.is_added()
                    && c.key.stream == name
                    && c.key.type_id == TYPE_METAMODEL
                    && c.key.ids[3] == id
            })
            .map(|c| c.key.clone())
            .ok_or_else(|| bad("lights require a new model in its own stream"))?;
        let mut model = MetaModel::parse(&ws.data(&key)?.ok_or_else(|| bad("missing new model"))?)?;
        for (i, at) in points.enumerate() {
            light(&mut model, at, &format!("{name}/{id:08x}/lamp/{i}"))?;
        }
        let bytes = model.encode()?;
        MetaModel::parse(&bytes)?;
        ws.change_resources_and_added(game, "Building lights", &[], &[], &[(key, Some(bytes))])?;
    }
    Ok(())
}

/// Called after placing the new model inside the same edit::as_one transaction.
/// Lights belong only to the new model. Cover points use the destination stream.
pub fn install(
    game: &GameInstance,
    index: &ResourceIndex,
    ws: &mut Workspace,
    b: &Building,
    position: [f32; 3],
    placed: &Placed,
) -> Result<()> {
    if !b.valid() || !position.iter().all(|v| v.is_finite() && v.abs() <= 100000.) {
        return Err(bad("invalid building or position"));
    }
    install_at(game, index, ws, b, &Placement::unturned(placed, position))
}

pub(super) fn install_at(
    game: &GameInstance,
    index: &ResourceIndex,
    ws: &mut Workspace,
    b: &Building,
    placed: &Placement,
) -> Result<()> {
    let name = super::edit::group_stream(game, ws, &placed.group)?;
    let stream = game.find_stream(&name);
    let items = |kind| {
        b.furnishing
            .items
            .iter()
            .enumerate()
            .filter(move |(_, i)| i.kind == kind)
    };
    install_lights(
        game,
        ws,
        &name,
        placed.model,
        items(Kind::Light).map(|(_, p)| [p.x, (f32::from(p.floor) + 1.) * b.height - 0.48, p.z]),
    )?;
    if items(Kind::Cover).next().is_none() {
        return Ok(());
    }
    let added = ws
        .changes()
        .find(|c| c.is_added() && c.key.stream == name && c.key.type_id == TYPE_POINTS)
        .map(|c| c.key.clone());
    let original = index
        .entries
        .iter()
        .find(|e| Some(e.stream as usize) == stream && e.header.type_id == TYPE_POINTS);
    let mut doc = if let Some(key) = &added {
        cover::read(&ws.data(key)?.ok_or_else(|| bad("missing cover table"))?)?
    } else if let Some(e) = original {
        let key = ResourceKey::new(&name, &e.header);
        if ws.change(&key).is_some_and(|c| c.removed) {
            return Err(bad("the stream cover table was removed"));
        }
        cover::read(&ws.current_data(game, e.stream as usize, e.resource as usize)?)?
    } else {
        CoverDoc { groups: vec![] }
    };
    for (i, p) in items(Kind::Cover) {
        let at = world(
            &placed.matrix,
            [p.x, 0.04 + f32::from(p.floor) * b.height, p.z + 0.52],
        );
        let back = placed.matrix[2];
        let heading = 180. + back[0].atan2(back[2]).to_degrees();
        add_cover(
            &mut doc,
            at,
            heading,
            &format!("{:?}/cover/{i}", placed.guid),
        );
    }
    let bytes = doc.to_data()?;
    cover::read(&bytes)?;
    if let Some(key) = added {
        ws.change_resources_and_added(game, "Building cover", &[], &[], &[(key, Some(bytes))])?;
    } else if let Some(e) = original {
        ws.set_resource(
            game,
            e.stream as usize,
            e.resource as usize,
            bytes,
            "Building cover",
        )?;
    } else {
        let defaults = create::type_defaults(TYPE_POINTS);
        let ids = ws.used_ids(index).new_ids(
            create::IdForm::for_type(TYPE_POINTS),
            TYPE_POINTS,
            &[0; 4],
            &format!("{:?}/cover_table", placed.guid),
        );
        let header = crate::container::ustream::ResourceHeader {
            mem_policy: defaults.mem_policy,
            alignment: defaults.alignment,
            type_id: TYPE_POINTS,
            ids,
            data_size: 0,
        };
        ws.add_resources(
            game,
            "Building cover",
            &[NewResourceEdit {
                stream: name,
                header,
                data: bytes,
                storage: StorageChoice::Refpack,
                before: None,
            }],
        )?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::resource::{metamodel::State, simgroup::Guid};
    #[test]
    fn presets_fit_extremes_and_legacy_templates_default_to_empty() {
        for width in [12., 36.] {
            for depth in [6., 10., 28.] {
                for layout in [Layout::Office, Layout::Storage, Layout::Guard] {
                    let mut b = Building {
                        width,
                        depth,
                        storeys: 4,
                        door: 5.,
                        ..Default::default()
                    };
                    b.furnishing = layout.fit(&b);
                    assert!(b.valid(), "{b:?}");
                    assert!(
                        b.scene()
                            .unwrap()
                            .parts
                            .iter()
                            .any(|p| p.name == "interior")
                    );
                    let mut json = serde_json::to_value(&b).unwrap();
                    assert_eq!(serde_json::from_value::<Building>(json.clone()).unwrap(), b);
                    json.as_object_mut().unwrap().remove("furnishing");
                    assert!(
                        serde_json::from_value::<Building>(json)
                            .unwrap()
                            .furnishing
                            .items
                            .is_empty()
                    );
                }
            }
        }
    }

    #[test]
    fn reject_obstacles_in_front_centre_stair_landings_and_other_furniture() {
        let mut b = Building::default();
        for (x, z) in [
            (0., 0.),
            (1.7, -3.),
            (-5.6, 2.),
            (5.6, 2.4),
            (100., 0.),
            (f32::NAN, 0.),
        ] {
            b.furnishing.items = vec![Item {
                kind: Kind::Desk,
                x,
                z,
                floor: 0,
            }];
            assert!(!b.valid());
            assert!(b.scene().is_err());
        }
        let mut contents = Furnishing::default();
        assert!(contents.insert(&b, Kind::Desk, 0));
        assert!(contents.insert(&b, Kind::Cover, 0));
        assert!(contents.fits(&b));
        contents.items.push(contents.items[0]);
        assert!(!contents.fits(&b));
    }

    #[test]
    fn light_parts_and_cover_nodes_round_trip_with_independent_guids() {
        let mut model = MetaModel {
            version: 14,
            ids: [11; 4],
            header: [string_id("metamodel"), 11, 11, 0, u32::MAX],
            states: vec![State {
                type_hash: string_id("LodState"),
                type_name: "LodState".into(),
                name: "initial".into(),
                guid: Guid([1; 16]),
                flags: 1,
                properties: vec![],
                parts: vec![],
                conditions: vec![],
            }],
            resources: vec![],
            parts: vec![],
            variables: vec![],
            conditions: vec![],
            properties: vec![],
            sub_objects: vec![],
        };
        let mut doc = CoverDoc { groups: vec![] };
        for id in ["A", "B"] {
            light(&mut model, [1., 2., 3.], &format!("{id}/lamp")).unwrap();
            add_cover(&mut doc, [1., 0., 3.], 180., &format!("{id}/cover"));
        }
        let model = MetaModel::parse(&model.encode().unwrap()).unwrap();
        assert_eq!(model.parts.len(), 2);
        assert_ne!(model.parts[0].guid, model.parts[1].guid);
        assert_eq!(model.properties[0].hash.0, 0xd550688c);
        let doc = cover::read(&doc.to_data().unwrap()).unwrap();
        let points = &doc.groups[0].points;
        assert_eq!(points.len(), 2);
        assert_ne!(points[0].guid, points[1].guid);
    }
}
