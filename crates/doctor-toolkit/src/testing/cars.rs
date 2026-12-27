//! A car of the miniature game: a template, its stream, rig, collision and
//! a list of cars a district uses.

use std::fs;
use std::path::Path;

use super::{GLOBALS, MATERIAL_NAME, header, material, toc_bytes};
use crate::car::{VEHICLES, class};
use crate::container::ustream::{FileHeader, Storage, StreamLayout, StreamWriter};
use crate::hash::{crc32, sdbm};
use crate::io::Endian;
use crate::logic_graph::LogicSchema;
use crate::resource::mesh_build::{BuildOptions, PartGeometry, build};
use crate::resource::partsdb::{
    Group, KIND_VEHICLE, MaterialSwap, Part, PartsDb, Preset, PresetChoice, PresetItem, Set,
    SlotChoice, Variant,
};
use crate::resource::rcb::sample_rig_of;
use crate::resource::simgroup::{Guid, Hash32, SimGroup, Value};
use crate::toc::{Toc, guid_hash};
use crate::{Error, Result};

/// The car: name of its set, and the last part of its stream.
pub const CAR: &str = "sedan50_01";
/// The stream of a district whose traffic is the list with [`CAR`].
pub const DISTRICT: &str = "gf2/town/local/north";
/// GUIDs of the template and of the list of cars.
pub const CAR_GUID: Guid = Guid(*b"\0CARTEMPLATE\0TST");
pub const CAR_LIST: Guid = Guid(*b"\0CARLIST\0\0\0\0\0TST");
const CAR_STREAM: [u8; 16] = *b"\x41\x42\x43\x44\x45\x46\x47\x48DOCTORTK";
const MODEL: u32 = 0x5EDA_0001;
const RIG: u32 = 0x5EDA_0002;
const COLLISION: u32 = 0x5EDA_0003;

/// Middles of the wheels, their radius.
pub const WHEELS: [[f32; 3]; 4] = [
    [0.75, 0.35, 1.5],
    [-0.75, 0.35, 1.5],
    [0.75, 0.35, -1.5],
    [-0.75, 0.35, -1.5],
];
pub const RADIUS: f32 = 0.35;

fn block(low: [f32; 3], high: [f32; 3], material: &str) -> PartGeometry {
    let positions: Vec<[f32; 3]> = (0..8)
        .map(|i| [0, 1, 2].map(|k| if i >> k & 1 == 0 { low[k] } else { high[k] }))
        .collect();
    let triangles = [
        [0, 2, 1],
        [1, 2, 3],
        [4, 5, 6],
        [5, 7, 6],
        [0, 1, 4],
        [1, 5, 4],
        [2, 6, 3],
        [3, 6, 7],
        [0, 4, 2],
        [2, 4, 6],
        [1, 3, 5],
        [3, 7, 5],
    ]
    .to_vec();
    PartGeometry {
        name: "block".into(),
        material_hash: crc32(material.as_bytes()),
        uv0: Some(positions.iter().map(|p| [p[0], p[2]]).collect()),
        positions,
        triangles,
        ..Default::default()
    }
}

fn copy_of(path: &Path) -> Result<StreamWriter> {
    let old = fs::read(path).map_err(|e| Error::io(path, e))?;
    let layout = StreamLayout::parse(&old)?;
    let mut stream = StreamWriter::new(&FileHeader::GF2_PC, Endian::Little);
    for (index, resource) in layout.resources.iter().enumerate() {
        stream.push_resource(
            &resource.header,
            &layout.resource_data(&old, index)?,
            Storage::RefPack,
        )?;
    }
    Ok(stream)
}

/// Adds the car [`CAR`] with its rig, collision and list to [`GLOBALS`],
/// its stream and the district [`DISTRICT`]. Goes after everything else: it
/// adds to the table of contents.
pub fn write_cars(root: &Path) -> Result<()> {
    use crate::resource::hkx::collision::{self, CollisionKind, CollisionMesh};
    let write = |name: &str, data: Vec<u8>| {
        let path = root.join(format!("{name}.str"));
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).map_err(|e| Error::io(parent, e))?;
        }
        fs::write(&path, data).map_err(|e| Error::io(&path, e))
    };
    // The stream of the car.
    let mut stream = StreamWriter::new(&FileHeader::GF2_PC, Endian::Little);
    for (tag, data) in [
        ("tg4h", super::texture_header().to_bytes()?),
        ("tg4d", vec![0u8; 8]),
    ] {
        let hash = sdbm(tag.as_bytes());
        stream.push_resource(
            &header(tag.as_bytes(), [0, hash, 7, super::TEXTURE_HASH]),
            &data,
            Storage::Raw,
        )?;
    }
    for (n, name) in ["car_body", "car_body_dent", MATERIAL_NAME]
        .iter()
        .enumerate()
    {
        stream.push_resource(
            &header(b"material", [0x5EDA_0010 + n as u32; 4]),
            &material(name, super::TEXTURE_HASH),
            Storage::RefPack,
        )?;
    }
    let slots = [
        "body", "door_fl", "hood", "wheel_fl", "wheel_fr", "wheel_kl", "wheel_kr",
    ];
    let mut parts = Vec::new();
    for (n, slot) in slots.iter().enumerate() {
        let geometry = |scale: f32| match *slot {
            "body" => block([-0.9, 0.3, -2.4], [0.9, 1.5 * scale, 2.4], "car_body"),
            "door_fl" => block([0.8, 0.4, -0.4], [0.9, 1.0 * scale, 0.7], "car_body"),
            "hood" => block([-0.7, 0.9, 1.0], [0.7, 1.0 * scale, 2.3], "car_body"),
            _ => {
                let c = WHEELS[n - 3];
                block(
                    [c[0] - 0.1, c[1] - RADIUS, c[2] - RADIUS],
                    [c[0] + 0.1, c[1] + RADIUS, c[2] + RADIUS],
                    MATERIAL_NAME,
                )
            }
        };
        let mut models = [Hash32(0); 5];
        for level in [0usize, 1, 3, 4] {
            let id = 0x5EDA_0100 + (n * 8 + level) as u32;
            let name = format!("{CAR}__{slot}_{level}");
            let (image, _) = build(
                &[geometry(1.0 - level as f32 * 0.01)],
                &BuildOptions {
                    name,
                    ..Default::default()
                },
            )?;
            let (mesh, volatile) = image.encode()?;
            stream.push_resource(&header(b"mesh", [id; 4]), &mesh, Storage::RefPack)?;
            if !volatile.is_empty() {
                stream.push_resource(
                    &header(b"meshvolatile", [!id; 4]),
                    &volatile,
                    Storage::Raw,
                )?;
            }
            models[level] = Hash32(id);
        }
        parts.push(Part {
            name: format!("{CAR}__{slot}"),
            slot: Some(n),
            models,
            label: String::new(),
            tags: vec![],
        });
    }
    let db = PartsDb {
        name: CAR.into(),
        kind: KIND_VEHICLE,
        slots: slots.map(str::to_owned).to_vec(),
        variants: parts
            .iter()
            .enumerate()
            .map(|(n, p)| Variant {
                name: p.name.clone(),
                parts: vec![n as u16],
            })
            .collect(),
        parts,
        presets: vec![Preset {
            name: "car_body_color".into(),
            items: vec![PresetItem {
                name: "red".into(),
                blender: None,
                swaps: vec![MaterialSwap {
                    from: Hash32(crc32(b"car_body")),
                    to: Hash32(crc32(MATERIAL_NAME.as_bytes())),
                    damaged: Hash32(crc32(b"car_body_dent")),
                }],
            }],
        }],
        blenders: Vec::new(),
        sets: vec![Set {
            name: CAR.into(),
            choices: (0..slots.len())
                .map(|slot| SlotChoice {
                    slot,
                    variants: vec![slot],
                })
                .collect(),
            materials: Vec::new(),
            presets: vec![PresetChoice {
                preset: 0,
                items: vec![0],
            }],
        }],
        groups: vec![Group {
            name: "_all".into(),
            sets: vec![0],
        }],
    };
    stream.push_resource(
        &header(b"partsdb", [0x5EDA_0004; 4]),
        &db.encode()?,
        Storage::RefPack,
    )?;
    stream.push_resource(
        &header(b"metamodel", [MODEL; 4]),
        &super::prop_metamodel(MODEL, 0x5EDA_0100, None),
        Storage::RefPack,
    )?;
    let car_stream = format!("{VEHICLES}/{CAR}");
    write(&car_stream, stream.finish())?;
    write(
        VEHICLES,
        StreamWriter::new(&FileHeader::GF2_PC, Endian::Little).finish(),
    )?;

    // The globals.
    let schema = LogicSchema::gf2();
    let mut group = SimGroup::empty();
    let add = |group: &mut SimGroup, class: u32, guid: Guid| {
        let layout = schema.layout(class).ok_or_else(|| {
            Error::InvalidArgument(format!("the schema has no layout of class {class:08x}"))
        })?;
        group.push_object(class, guid, layout)
    };
    let id = |v: u32| Value::Guid(Guid::from_resource_id(v));
    let text = |s: &str| Value::String(s.into());
    let car = add(&mut group, class::CAR, CAR_GUID)?;
    let mut values = vec![
        (class::ENTITY, 1, id(MODEL)),
        (class::ANIMATED, 2, id(RIG)),
        (class::ANIMATED, 4, Value::Guid(Guid(CAR_STREAM))),
        (class::WHITEBOX, 85, text(CAR)),
        (class::WHITEBOX, 3, text("BP_seat_FL")),
        (class::WHITEBOX, 7, text("BP_standspot_FL")),
        (class::WHITEBOX, 15, Value::Vec3([2.2, 0.5, 90.0])),
        (class::WHEELS, 0, Value::Float(RADIUS)),
        (class::CHASSIS, 0, Value::Float(1500.0)),
        (class::WHEELED, 1, Value::Vec3([0.0, RADIUS, 0.0])),
    ];
    for (n, name) in ["FL", "FR", "KL", "KR"].iter().enumerate() {
        let n16 = n as u16;
        let [x, y, z] = WHEELS[n];
        values.push((
            class::WHEEL_BONES,
            n16 + 1,
            text(&format!("JO_wheel_{name}")),
        ));
        for (index, y) in [(n16, y + RADIUS / 3.0), (n16 + 4, y - RADIUS / 3.0)] {
            values.push((class::HARDPOINTS, index, Value::Vec3([x, y, z])));
        }
    }
    for (packet, index, value) in values {
        group.set_class_attr(car, packet, index, Some(value))?;
    }
    group.add_link(car, Guid::from_resource_id(COLLISION))?;
    let list = add(&mut group, class::LIST, CAR_LIST)?;
    group.set_class_attr(list, class::LIST, 0, Some(Value::Guid(CAR_GUID)))?;

    let path = root.join(format!("{GLOBALS}.str"));
    let mut globals = copy_of(&path)?;
    let [fl, fr, kl, kr] = WHEELS;
    let rig = sample_rig_of(
        &[
            ("vehicle", None, [0.0; 3]),
            ("jo_root", Some(0), [0.0; 3]),
            ("jo_wheel_fl", Some(1), fl),
            ("jo_wheel_fr", Some(1), fr),
            ("jo_wheel_kl", Some(1), kl),
            ("jo_wheel_kr", Some(1), kr),
            ("jo_door_fl", Some(1), [0.85, 0.7, 0.7]),
            ("jo_hood", Some(1), [0.0, 1.0, 1.0]),
        ],
        &[
            ("bp_seat_fl", [0.4, 0.1, 0.0]),
            ("bp_standspot_fl", [1.4, 0.0, 0.2]),
        ],
        &[(6, [0.0, 0.1, 0.0])],
    );
    globals.push_resource(&header(b"rcb", [RIG; 4]), &rig, Storage::RefPack)?;
    let body = block([-0.9, 0.35, -2.4], [0.9, 1.4, 2.4], "");
    let mut mesh = CollisionMesh::default();
    mesh.append(&body.positions, &body.triangles);
    let (hkx, _) = collision::build(
        &mesh,
        CollisionKind::Hull,
        collision::DEFAULT_MATERIAL,
        "DynamicObject",
    )?;
    globals.push_resource(&header(b"hkx", [COLLISION; 4]), &hkx, Storage::RefPack)?;
    globals.push_resource(
        &header(b"simgroup", [0x5EDA_0005; 4]),
        &group.encode(),
        Storage::RefPack,
    )?;
    write(GLOBALS, globals.finish())?;

    // The district.
    let mut group = SimGroup::empty();
    let region = add(&mut group, class::REGION, Guid(*b"\0REGION\0\0\0\0\0\0TST"))?;
    for index in crate::car::REGION_LISTS {
        group.set_class_attr(region, class::REGION, index, Some(Value::Guid(CAR_LIST)))?;
    }
    // Explicit daytime limits, a quieter night and inherited bad weather.
    for (index, value) in [
        (5, 10),
        (6, 15),
        (10, 7),
        (12, 4),
        (18, 5),
        (19, 10),
        (23, 5),
        (31, -1),
        (32, -1),
        (35, -1),
        (36, -1),
    ] {
        group.set_class_attr(region, class::REGION, index, Some(Value::Int(value)))?;
    }
    let mut stream = StreamWriter::new(&FileHeader::GF2_PC, Endian::Little);
    stream.push_resource(
        &header(b"simgroup", [0x5EDA_0006; 4]),
        &group.encode(),
        Storage::RefPack,
    )?;
    write(DISTRICT, stream.finish())?;

    // The table of contents.
    let path = root.join("gf2/level.toc");
    let old = Toc::parse(&fs::read(&path).map_err(|e| Error::io(&path, e))?)?;
    let mut names: Vec<String> = old
        .names
        .iter()
        .map(|n| crate::workspace::key::normalize_stream(&n.name_lossy()))
        .collect();
    for name in [VEHICLES, &car_stream, DISTRICT] {
        if !names.iter().any(|n| n == name) {
            names.push(name.to_owned());
        }
    }
    let mut listed = Vec::new();
    for name in &names {
        let path = root.join(format!("{name}.str"));
        let data = fs::read(&path).map_err(|e| Error::io(&path, e))?;
        listed.push((name.as_str(), StreamLayout::parse(&data)?.total_data_size()));
    }
    let mut table = Toc::parse(&toc_bytes(&listed))?;
    for (n, name) in names.iter().enumerate() {
        if *name == car_stream {
            table.names[n].hash = guid_hash(&CAR_STREAM);
        }
    }
    fs::write(&path, table.to_bytes()?).map_err(|e| Error::io(&path, e))
}

/// A model file for a new car after [`CAR`] (binary glTF): a body with the
/// material `car_body` and four wheels, each an object of its own.
pub fn car_glb() -> Vec<u8> {
    let mut parts = vec![(
        "body",
        block([-1.0, 0.5, -1.8], [1.0, 2.0, 1.8], ""),
        "car_body",
    )];
    for (name, x, z) in [
        ("wheel_fl", 0.8, 1.2),
        ("wheel_fr", -0.8, 1.2),
        ("wheel_rl", 0.8, -1.2),
        ("wheel_rr", -0.8, -1.2),
    ] {
        parts.push((
            name,
            block([x - 0.1, 0.0, z - 0.4], [x + 0.1, 0.8, z + 0.4], ""),
            "tyre",
        ));
    }
    let mut bin: Vec<u8> = Vec::new();
    let (mut views, mut accessors, mut meshes, mut nodes) = (vec![], vec![], vec![], vec![]);
    for (n, (name, geometry, _)) in parts.iter().enumerate() {
        let start = bin.len();
        for p in &geometry.positions {
            bin.extend(p.iter().flat_map(|v| v.to_le_bytes()));
        }
        views.push(serde_json::json!({
            "buffer": 0, "byteOffset": start, "byteLength": bin.len() - start
        }));
        let low = geometry.positions[0];
        let high = geometry.positions[geometry.positions.len() - 1];
        accessors.push(serde_json::json!({
            "bufferView": 2 * n, "componentType": 5126, "count": geometry.positions.len(),
            "type": "VEC3", "min": low, "max": high
        }));
        let start = bin.len();
        for t in geometry.triangles.iter().flatten() {
            bin.extend(t.to_le_bytes());
        }
        views.push(serde_json::json!({
            "buffer": 0, "byteOffset": start, "byteLength": bin.len() - start
        }));
        accessors.push(serde_json::json!({
            "bufferView": 2 * n + 1, "componentType": 5125,
            "count": 3 * geometry.triangles.len(), "type": "SCALAR"
        }));
        meshes.push(
            serde_json::json!({ "name": format!("Cube.{n:03}"), "primitives": [{
                "attributes": { "POSITION": 2 * n }, "indices": 2 * n + 1, "material": n.min(1)
            }]}),
        );
        nodes.push(serde_json::json!({ "name": name, "mesh": n }));
    }
    let json = serde_json::json!({
        "asset": { "version": "2.0" },
        "scene": 0,
        "scenes": [{ "nodes": (0..nodes.len()).collect::<Vec<_>>() }],
        "nodes": nodes, "meshes": meshes, "accessors": accessors, "bufferViews": views,
        "materials": [
            { "name": parts[0].2 },
            { "name": parts[1].2, "pbrMetallicRoughness": { "baseColorFactor": [0.05, 0.05, 0.05, 1.0] } }
        ],
        "buffers": [{ "byteLength": bin.len() }]
    });
    let mut json = json.to_string().into_bytes();
    json.resize(json.len().next_multiple_of(4), b' ');
    let mut out = Vec::new();
    for v in [
        0x4654_6C67u32,
        2,
        (28 + json.len() + bin.len()) as u32,
        json.len() as u32,
        0x4E4F_534A,
    ] {
        out.extend(v.to_le_bytes());
    }
    out.extend(json);
    out.extend((bin.len() as u32).to_le_bytes());
    out.extend(0x004E_4942u32.to_le_bytes());
    out.extend(bin);
    out
}
