//! Imports over a small stream of its own ([`STREAM`]): an object with an
//! intact, a far and a destroyed state, whose material has a colour, a
//! normal and a gloss map.

use std::fs;
use std::path::Path;
use std::sync::Arc;

use super::model::{self, ImportOptions, ImportPlan};
use crate::container::ustream::{FileHeader, Storage, StreamWriter};
use crate::game::{GameAssets, GameInstance, ResourceIndex};
use crate::hash::{crc32, sdbm};
use crate::io::Endian;

use crate::resource::material::{Material, ParamValue as ParamValueOf, TextureRole};
use crate::resource::mesh::TYPE_MESH;
use crate::resource::mesh_build::PartGeometry;
use crate::resource::metamodel::{MAGIC, OP_GT, OP_LE};
use crate::resource::tg4::{Format, PARAM_DATA_SIZE, PARAM_FORMAT, ParamValue, Tg4Header};
use crate::resource::{pixels, texture::Texture};
use crate::scene::{Scene, SceneImage, SceneMaterial, ScenePart};
use crate::testing::{self, header};
use crate::workspace::Workspace;

const STREAM: &str = "gf2/import";
const COLOUR: u32 = 0x1001;
const NORMAL: u32 = 0x1002;
const GLOSS: u32 = 0x1003;
/// Resources of the stream: three textures of two each, two materials.
const FIRST_MESH: usize = 8;
const METAMODEL: usize = 14;
const MATERIAL_NAME: &str = "pump_paint";

/// A material with a texture for every sampler.
fn material(name: &str, samplers: &[(&str, u32)]) -> Vec<u8> {
    let mut d = vec![0u8; 0x60];
    d[0..4].copy_from_slice(&0x0AA0_DEEDu32.to_le_bytes());
    d[4..8].copy_from_slice(&19u32.to_le_bytes());
    let hash = crc32(name.as_bytes());
    d[8..12].copy_from_slice(&hash.to_le_bytes());
    d[12..16].copy_from_slice(&hash.to_le_bytes());
    d[0x46..0x48].copy_from_slice(&(samplers.len() as u16).to_le_bytes());
    let mut strings = format!("{name}\0").into_bytes();
    let (mut table, mut data) = (Vec::new(), Vec::new());
    for (i, (sampler, texture)) in samplers.iter().enumerate() {
        table.extend_from_slice(&(i as u32 + 1).to_le_bytes());
        let empty = strings.len() + sampler.len();
        for v in [5, data.len(), strings.len(), empty] {
            table.extend_from_slice(&(v as u16).to_le_bytes());
        }
        strings.extend_from_slice(format!("{sampler}\0").as_bytes());
        data.extend_from_slice(&texture.to_le_bytes());
        data.extend_from_slice(&[0; 12]);
    }
    let data_at = (0x60 + table.len()).next_multiple_of(16);
    let strings_at = data_at + data.len();
    for (i, v) in [
        0x60,
        table.len(),
        data_at,
        data.len(),
        strings_at,
        strings.len(),
    ]
    .iter()
    .enumerate()
    {
        d[0x48 + 2 * i..0x4A + 2 * i].copy_from_slice(&(*v as u16).to_le_bytes());
    }
    d.extend_from_slice(&table);
    d.resize(data_at, 0);
    d.extend_from_slice(&data);
    d.extend_from_slice(&strings);
    d
}

/// A state of [`metamodel`]: name, conditions (variable, operator, value),
/// mesh id and collision id.
type Shape<'a> = (&'a str, &'a [(usize, u32, f32)], u32, Option<u32>);

/// A metamodel whose states show a mesh each, some with collision, with the
/// variables `health` and `distance`.
fn metamodel(id: u32, shapes: &[Shape<'_>]) -> Vec<u8> {
    let states_count = shapes.len();
    // A part with one resource each: state, type of the part and of the
    // resource, name of the property, id.
    let items: Vec<(usize, &str, u32, &str, u32)> = shapes
        .iter()
        .enumerate()
        .flat_map(|(i, s)| {
            let mesh = (i, "ModelPart", sdbm(b"mesh"), "Model", s.2);
            let collision = s.3.map(|c| {
                (
                    i,
                    "CollisionHavok4Part",
                    crate::resource::hkx::TYPE_HKX_REFERENCE,
                    "CollisionModel",
                    c,
                )
            });
            [Some(mesh), collision].into_iter().flatten()
        })
        .collect();
    let n = items.len();
    let conditions: Vec<_> = shapes.iter().flat_map(|s| s.1).collect();
    let strings_at = 0x70;
    let mut strings = b"\0State\0ModelPart\0Model\0health\0distance\0\
        CollisionHavok4Part\0CollisionModel\0"
        .to_vec();
    for s in shapes {
        strings.extend_from_slice(format!("{}\0", s.0).as_bytes());
    }
    let s = |name: &str| {
        let whole = format!("\0{name}\0");
        let at = strings
            .windows(whole.len())
            .position(|w| w == whole.as_bytes());
        (strings_at + at.unwrap() + 1) as u32
    };
    let mut at = (strings_at + strings.len()).next_multiple_of(16);
    let mut room = |size: usize| {
        let here = at;
        at += size;
        here
    };
    let resources = room(0x20 * n);
    let states = room(0x30 * states_count);
    let variables = room(0xC * 2);
    let properties = room(0x18 * n);
    let condition_table = room(0xC * conditions.len());
    let parts = room(0x24 * n);
    let part_lists = room(4 * n);
    let property_lists = room(4 * n);
    let condition_lists = room(4 * conditions.len());
    let mut d = vec![0u8; at];
    let size = at as u32;
    d[strings_at..strings_at + strings.len()].copy_from_slice(&strings);
    let mut put = |at: usize, v: u32| d[at..at + 4].copy_from_slice(&v.to_le_bytes());
    put(0, MAGIC);
    put(4, 14);
    put(8, size);
    for k in 0..4 {
        put(0x10 + 4 * k, id);
    }
    let two = |low: usize, high: usize| (low | (high << 16)) as u32;
    for (i, table) in [
        resources,
        states,
        variables,
        properties,
        condition_table,
        parts,
    ]
    .into_iter()
    .enumerate()
    {
        put(0x34 + 4 * i, table as u32);
    }
    put(0x58, two(n, states_count));
    put(0x5C, two(2, n));
    put(0x60, two(conditions.len(), n));
    for (i, name) in ["health", "distance"].iter().enumerate() {
        put(variables + 0xC * i, s(name));
        // As in the game: health is a whole number, the distance is not.
        put(variables + 0xC * i + 8, [2, 4][i]);
    }
    let mut next = 0;
    for (i, (name, when, _, collision)) in shapes.iter().enumerate() {
        let first = items.iter().position(|item| item.0 == i).unwrap();
        let drawn = 1 + usize::from(collision.is_some());
        let state = states + 0x30 * i;
        put(state, 0xFE60_4109);
        put(state + 4, s("State"));
        put(state + 8, s(name));
        put(state + 0xC, i as u32 + 1);
        put(state + 0x24, (part_lists + 4 * first) as u32);
        put(state + 0x28, (condition_lists + 4 * next) as u32);
        put(state + 0x2C, two(drawn, when.len()));
        for (variable, operator, value) in *when {
            let c = condition_table + 0xC * next;
            put(
                c,
                if *variable == 0 {
                    *value as u32
                } else {
                    value.to_bits()
                },
            );
            put(c + 4, (variables + 0xC * variable) as u32);
            put(c + 8, *operator);
            put(condition_lists + 4 * next, c as u32);
            next += 1;
        }
    }
    for (i, (state, kind, type_id, property, id)) in items.iter().enumerate() {
        let r = resources + 0x20 * i;
        put(r, 0x1234);
        put(r + 4, *id);
        put(r + 8, *type_id);
        for k in 0..4 {
            put(r + 0xC + 4 * k, *id);
        }
        let p = properties + 0x18 * i;
        put(p, r as u32);
        put(p + 4, s(property));
        put(p + 8, s(kind));
        put(p + 0xC, 1);
        put(p + 0x14, 0x10);
        let part = parts + 0x24 * i;
        put(part + 4, s(kind));
        put(part + 8, s(shapes[*state].0));
        put(part + 0x1C, (property_lists + 4 * i) as u32);
        put(part + 0x20, two(1, 2));
        put(part_lists + 4 * i, part as u32);
        put(property_lists + 4 * i, p as u32);
    }
    d
}

fn texture(hash: u32, name: &str, format: &str, bytes: usize) -> (Tg4Header, Vec<u8>) {
    let mut t = testing::texture_header();
    t.name_hash = hash;
    t.name = name.into();
    (t.width, t.height, t.data_size) = (8, 8, bytes as u32);
    t.set_param(PARAM_FORMAT, ParamValue::Str(format.into()));
    t.set_param(PARAM_DATA_SIZE, ParamValue::Int(bytes as u32));
    (t, vec![0x55; bytes])
}

/// Mesh ids of the intact, the far and the destroyed object.
const MESHES: [u32; 3] = [0x2001, 0x2002, 0x2003];
/// Collision ids of the intact and the destroyed object; the game has it in
/// another stream here.
const HKX: [u32; 2] = [0x4001, 0x4002];

struct Fixture {
    _dir: tempfile::TempDir,
    game: Arc<GameInstance>,
    index: ResourceIndex,
    assets: GameAssets,
    ws: Workspace,
}

fn write(root: &Path) {
    testing::write_game(root).unwrap();
    let mut out = StreamWriter::new(&FileHeader::GF2_PC, Endian::Little);
    for (hash, name, format, bytes) in [
        (COLOUR, "pump_c", "DXT1c", 32),
        (NORMAL, "pump_n", "DXT5_NM", 64),
        (GLOSS, "pump_g", "DXT1c", 32),
    ] {
        let (head, data) = texture(hash, name, format, bytes);
        let head = head.to_bytes().unwrap();
        out.push_resource(
            &header(b"tg4h", [0, sdbm(b"tg4h"), 7, hash]),
            &head,
            Storage::Raw,
        )
        .unwrap();
        out.push_resource(
            &header(b"tg4d", [0, sdbm(b"tg4d"), 7, hash]),
            &data,
            Storage::Raw,
        )
        .unwrap();
    }
    for name in [MATERIAL_NAME, "other_paint"] {
        let data = material(
            name,
            &[
                ("g_BaseSampler", COLOUR),
                ("g_materialNormalMap", NORMAL),
                ("g_GlossMapSampler", GLOSS),
            ],
        );
        let hash = crc32(name.as_bytes());
        out.push_resource(&header(b"material", [hash; 4]), &data, Storage::Raw)
            .unwrap();
    }
    for id in MESHES {
        let (mesh, volatile) = testing::quad_mesh("pump", MATERIAL_NAME).unwrap();
        out.push_resource(&header(b"mesh", [id; 4]), &mesh, Storage::RefPack)
            .unwrap();
        out.push_resource(&header(b"meshvolatile", [!id; 4]), &volatile, Storage::Raw)
            .unwrap();
    }
    let states: &[Shape<'_>] = &[
        ("S_broken", &[(0, OP_LE, 0.0)], MESHES[2], Some(HKX[1])),
        (
            "S_near",
            &[(0, OP_GT, 0.0), (1, OP_LE, 40.0)],
            MESHES[0],
            Some(HKX[0]),
        ),
        (
            "S_far",
            &[(0, OP_GT, 0.0), (1, OP_GT, 40.0)],
            MESHES[1],
            None,
        ),
    ];
    let meta = metamodel(0x3001, states);
    out.push_resource(&header(b"metamodel", [0x3001; 4]), &meta, Storage::Raw)
        .unwrap();
    fs::write(root.join(format!("{STREAM}.str")), out.finish()).unwrap();
    testing::rewrite_toc(root).unwrap();
}

impl Fixture {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        write(dir.path());
        let game = Arc::new(GameInstance::open(dir.path()).unwrap());
        let (index, errors) = game.build_index(|_| {});
        assert!(errors.is_empty(), "{errors:?}");
        let assets = GameAssets::new(game.clone(), &index);
        let ws = Workspace::for_game(&game, None).unwrap();
        Self {
            _dir: dir,
            game,
            index,
            assets,
            ws,
        }
    }

    fn plan(
        &mut self,
        resource: usize,
        scene: &Scene,
        options: &ImportOptions,
    ) -> crate::Result<ImportPlan> {
        let stream = self.game.find_stream(STREAM).unwrap();
        model::plan(
            &self.game,
            &self.ws,
            &self.index,
            &mut self.assets,
            stream,
            resource,
            scene,
            options,
        )
    }

    fn over_mesh(&mut self, material: SceneMaterial) -> ImportPlan {
        self.plan(FIRST_MESH, &scene(material), &ImportOptions::default())
            .unwrap()
    }
}

/// A triangle with `material`.
fn scene(material: SceneMaterial) -> Scene {
    Scene {
        name: "pump".into(),
        parts: vec![ScenePart {
            name: "p".into(),
            object: "pump".into(),
            material: Some(0),
            geometry: PartGeometry {
                positions: vec![[0.0; 3], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]],
                uv0: Some(vec![[0.0, 0.0], [1.0, 0.0], [0.0, 1.0]]),
                triangles: vec![[0, 1, 2]],
                ..Default::default()
            },
        }],
        materials: vec![material],
        ..Default::default()
    }
}

fn picture(width: usize, height: usize, pixel: [u8; 4]) -> SceneImage {
    let rgba = pixel.repeat(width * height);
    SceneImage::png("paint", pixels::encode_png(width, height, &rgba).unwrap())
}

fn painted(name: &str, image: SceneImage) -> SceneMaterial {
    SceneMaterial {
        name: name.into(),
        base_color: Some(image),
        ..Default::default()
    }
}

fn warned(plan: &ImportPlan, words: &str) -> bool {
    plan.summary.warnings.iter().any(|w| w.contains(words))
}

fn new_texture(plan: &ImportPlan, role: TextureRole) -> Option<Texture> {
    let materials: Vec<Material> = plan.new_materials();
    assert_eq!(materials.len(), 1, "{:?}", plan.summary);
    let hash = materials[0].texture(role)?;
    plan.new_textures()
        .into_iter()
        .find(|t| t.header.name_hash == hash)
}

/// The stand-in for a file that is not touched by the import: what the
/// workspace holds for a mesh against the game's.
fn replaced(f: &Fixture) -> Vec<bool> {
    let stream = f.game.find_stream(STREAM).unwrap();
    let file = f.game.open_stream(stream).unwrap();
    (0..3)
        .map(|i| {
            let mesh = FIRST_MESH + 2 * i;
            assert_eq!(file.layout().resources[mesh].header.type_id, TYPE_MESH);
            f.ws.current_data(&f.game, stream, mesh).unwrap() != file.resource_data(mesh).unwrap()
        })
        .collect()
}

/// A03-01: a model over a metamodel went into every state of it, the
/// destroyed one too, without a word.
#[test]
fn the_destroyed_object_keeps_its_mesh() {
    let mut f = Fixture::new();
    let own = || SceneMaterial {
        name: MATERIAL_NAME.into(),
        ..Default::default()
    };
    let states = |f: &mut Fixture, states: &str| {
        let options = ImportOptions {
            states: states.parse().unwrap(),
            ..Default::default()
        };
        f.plan(METAMODEL, &scene(own()), &options)
    };
    let plan = states(&mut f, "").unwrap();
    let report: Vec<(&str, bool)> = plan
        .summary
        .states
        .iter()
        .map(|s| (s.name.as_str(), s.replaced))
        .collect();
    assert_eq!(
        report,
        [("S_broken", false), ("S_near", true), ("S_far", true)]
    );
    assert!(warned(&plan, "S_broken"), "{:?}", plan.summary.warnings);
    let kept = &plan.summary.states[0].meshes;
    assert!(warned(&plan, &kept[0]), "{:?}", plan.summary.warnings);
    plan.commit(&mut f.ws, &f.game).unwrap();
    assert_eq!(replaced(&f), [true, true, false]);

    // Other choices, named and all.
    let plan = states(&mut f, "s_broken").unwrap();
    assert_eq!(plan.summary.meshes, *kept);
    let plan = states(&mut f, "all").unwrap();
    assert_eq!(plan.summary.meshes.len(), 3);
    assert!(warned(&plan, "look the same"), "{:?}", plan.summary);
    plan.commit(&mut f.ws, &f.game).unwrap();
    assert_eq!(replaced(&f), [true; 3]);
    let e = states(&mut f, "S_open").unwrap_err().to_string();
    assert!(e.contains("S_broken, S_far, S_near"), "{e}");

    // A new set takes the model in every state unless told otherwise.
    let options = ImportOptions {
        new_name: Some("doctor_pump".into()),
        ..Default::default()
    };
    let plan = f.plan(METAMODEL, &scene(own()), &options).unwrap();
    assert!(plan.summary.states.iter().all(|s| s.replaced));
}

/// A03-06: one picture in a format the program does not read stopped the
/// import of the whole model.
#[test]
fn an_unreadable_picture_is_left_out_with_a_warning() {
    let mut f = Fixture::new();
    let webp = SceneImage {
        name: "skin".into(),
        mime_type: "image/webp".into(),
        bytes: b"RIFF\x10\0\0\0WEBPVP8 ....".to_vec().into(),
    };
    let plan = f.over_mesh(painted("new_paint", webp));
    assert!(
        warned(&plan, "skin") && warned(&plan, "PNG"),
        "{:?}",
        plan.summary
    );
    assert_eq!(plan.summary.textures_imported, 0);
    assert_eq!(plan.summary.meshes.len(), 1);
}

/// A03-07: a new material silently kept the normal and gloss maps painted
/// for the old model, and a material with a colour only was the old one.
#[test]
fn maps_of_the_old_model_are_not_inherited_in_silence() {
    let mut f = Fixture::new();
    let plan = f.over_mesh(painted("new_paint", picture(8, 8, [200, 30, 30, 255])));
    let normal = new_texture(&plan, TextureRole::Normal).expect("a normal map of its own");
    let (_, _, mut rgba) = normal.rgba(0).unwrap();
    pixels::rebuild_normal_map(&mut rgba);
    assert!(
        rgba.chunks(4)
            .all(|p| p[0].abs_diff(128) < 6 && p[1].abs_diff(128) < 6 && p[2] > 250),
        "{:?}",
        &rgba[..4]
    );
    assert!(warned(&plan, "no normal map") && warned(&plan, "gloss 00001003"));

    // The game's own material with another colour keeps its relief.
    let plan = f.over_mesh(painted(MATERIAL_NAME, picture(8, 8, [200, 30, 30, 255])));
    assert!(new_texture(&plan, TextureRole::Normal).is_none());
    assert!(warned(&plan, "normal 00001002"), "{:?}", plan.summary);

    let plan = f.over_mesh(SceneMaterial {
        name: "green".into(),
        base_color_factor: [0.0, 1.0, 0.0, 1.0],
        ..Default::default()
    });
    let (_, _, rgba) = new_texture(&plan, TextureRole::Diffuse)
        .expect("a plain texture")
        .rgba(0)
        .unwrap();
    assert!(
        rgba[0] < 9 && rgba[1] > 246 && rgba[2] < 9,
        "{:?}",
        &rgba[..4]
    );
    assert!(warned(&plan, "plain texture"));
}

/// A03-08: transparency was dropped (DXT1 without alpha) in silence.
#[test]
fn transparency_is_kept_and_named_when_the_game_will_not_show_it() {
    let mut f = Fixture::new();
    let mut material = painted("leaves", picture(8, 8, [10, 200, 10, 40]));
    material.alpha = true;
    let plan = f.over_mesh(material.clone());
    let texture = new_texture(&plan, TextureRole::Diffuse).unwrap();
    assert_eq!(texture.header.format(), Format::Dxt5);
    let (_, _, rgba) = texture.rgba(0).unwrap();
    assert!(rgba[3].abs_diff(40) < 6, "{:?}", &rgba[..4]);
    assert!(warned(&plan, "transparent in places"), "{:?}", plan.summary);

    // An alpha channel the file does not use is not transparency.
    material.alpha = false;
    let plan = f.over_mesh(material);
    let texture = new_texture(&plan, TextureRole::Diffuse).unwrap();
    assert_eq!(texture.header.format(), Format::Dxt1c);
    assert!(!warned(&plan, "transparent in places"));
}

/// A03-09: a picture of any size became a texture of that size, which the
/// game's cards do not take with mip levels.
#[test]
fn pictures_get_sizes_the_game_can_use() {
    let mut f = Fixture::new();
    let plan = f.over_mesh(painted("new_paint", picture(100, 50, [90, 90, 90, 255])));
    let texture = new_texture(&plan, TextureRole::Diffuse).unwrap();
    assert_eq!((texture.header.width, texture.header.height), (128, 64));
    assert!(warned(&plan, "100x50"), "{:?}", plan.summary);
}

/// A03-17: a material named like one of another model of the game took that
/// material without a word.
#[test]
fn a_material_of_another_model_is_named() {
    let mut f = Fixture::new();
    let plan = f.over_mesh(SceneMaterial {
        name: "other_paint".into(),
        ..Default::default()
    });
    assert!(warned(&plan, "the game has one"), "{:?}", plan.summary);
    let plan = f.over_mesh(SceneMaterial {
        name: MATERIAL_NAME.into(),
        ..Default::default()
    });
    assert!(!warned(&plan, "the game has one"), "{:?}", plan.summary);
}

/// The part of [`scene`] as an object with this name, `size` metres wide.
fn object(name: &str, size: f32) -> ScenePart {
    let mut part = scene(SceneMaterial::default()).parts.remove(0);
    part.object = name.into();
    part.name = format!("{name}.0");
    part.geometry.name.clone_from(&part.name);
    part.geometry.positions = vec![
        [0.0; 3],
        [size, 0.0, 0.0],
        [0.0, size, 0.0],
        [0.0, 0.0, size],
    ];
    part.geometry.uv0 = Some(vec![[0.0, 0.0], [1.0, 0.0], [0.0, 1.0], [1.0, 1.0]]);
    part.geometry.triangles = vec![[0, 2, 1], [0, 1, 3], [0, 3, 2], [1, 2, 3]];
    part
}

fn objects(names: &[(&str, f32)]) -> Scene {
    Scene {
        parts: names.iter().map(|(n, s)| object(n, *s)).collect(),
        ..scene(SceneMaterial {
            name: MATERIAL_NAME.into(),
            ..Default::default()
        })
    }
}

/// The width of the intact, the far and the destroyed mesh in the workspace.
fn widths(f: &Fixture) -> Vec<f32> {
    let stream = f.game.find_stream(STREAM).unwrap();
    (0..3)
        .map(|i| {
            let mesh = FIRST_MESH + 2 * i;
            let data = |r| f.ws.current_data(&f.game, stream, r).unwrap();
            let model = crate::resource::mesh::Model::parse(&data(mesh), &data(mesh + 1)).unwrap();
            model
                .records
                .iter()
                .flat_map(|r| model.vertices(r).unwrap().positions)
                .map(|p| p[0])
                .fold(0.0, f32::max)
        })
        .collect()
}

/// One file brings a model of its own for every state; what the author did
/// not make stays the game's.
#[test]
fn every_state_gets_the_object_named_for_it() {
    let mut f = Fixture::new();
    let old = widths(&f);
    let file = objects(&[
        ("pump", 2.0),
        ("pump@S_broken", 3.0),
        ("pump@lod1", 4.0),
        ("notes@skip", 9.0),
    ]);
    let plan = f.plan(METAMODEL, &file, &Default::default()).unwrap();
    let s = &plan.summary;
    assert_eq!(s.meshes.len(), 3, "{s:?}");
    assert!(s.states.iter().all(|s| s.replaced), "{s:?}");
    let of: Vec<(&str, usize)> = s
        .objects
        .iter()
        .map(|o| (o.object.as_str(), o.meshes.len()))
        .collect();
    assert_eq!(
        of,
        [
            ("pump", 1),
            ("pump@S_broken", 1),
            ("pump@lod1", 1),
            ("notes@skip", 0)
        ]
    );
    assert_eq!(s.parts.len(), 3);
    assert_eq!(s.parts[1].name, "pump.0");
    plan.commit(&mut f.ws, &f.game).unwrap();
    assert_eq!(widths(&f), [2.0, 4.0, 3.0]);
    assert_eq!(f.ws.head(), 1);

    // Without an object for them, the other states keep theirs.
    let mut f = Fixture::new();
    let file = objects(&[("pump@destroyed", 3.0)]);
    let plan = f.plan(METAMODEL, &file, &Default::default()).unwrap();
    assert!(warned(&plan, "`S_near`"), "{:?}", plan.summary);
    plan.commit(&mut f.ws, &f.game).unwrap();
    assert_eq!(widths(&f), [old[0], old[1], 3.0]);
}

#[test]
fn an_object_with_no_place_is_an_error_that_says_what_to_do() {
    let mut f = Fixture::new();
    let mut fails = |names: &[(&str, f32)], options: &ImportOptions, resource: usize| {
        f.plan(resource, &objects(names), options)
            .unwrap_err()
            .to_string()
    };
    let none = ImportOptions::default();
    let e = fails(&[("pump@S_open", 1.0)], &none, METAMODEL);
    assert!(
        e.contains("pump@S_open") && e.contains("S_broken, S_near, S_far") && e.contains("skip"),
        "{e}"
    );
    // The intact states are taken by objects of their own.
    let all = [("a", 1.0), ("b@S_near", 1.0), ("c@S_far", 1.0)];
    let e = fails(&all, &none, METAMODEL);
    assert!(e.contains("`a`"), "{e}");
    let e = fails(&[("a@collision", 1.0)], &none, METAMODEL);
    assert!(e.contains("no model"), "{e}");
    // A single mesh cannot take two states.
    let two = [("a@S_near", 1.0), ("b@S_broken", 1.0)];
    let e = fails(&two, &none, FIRST_MESH);
    assert!(e.contains("metamodel"), "{e}");

    // The import can say it instead of the names.
    let options = ImportOptions {
        assign: vec![("a".into(), "S_broken".into())],
        ..Default::default()
    };
    let plan = f.plan(METAMODEL, &objects(&all), &options).unwrap();
    assert_eq!(plan.summary.meshes.len(), 3);
    let options = ImportOptions {
        assign: vec![("b@S_broken".into(), "skip".into())],
        ..Default::default()
    };
    let plan = f.plan(FIRST_MESH, &objects(&two), &options).unwrap();
    assert_eq!(plan.summary.parts.len(), 1);
}

/// Collision objects of the file, and collision of each state from its own
/// model.
#[test]
fn collision_is_built_for_the_state_it_belongs_to() {
    use crate::resource::hkx::collision::CollisionKind;
    let mut f = Fixture::new();
    let stream = f.game.find_stream(STREAM).unwrap();
    let references = |f: &Fixture| -> Vec<u32> {
        let data = f.ws.current_data(&f.game, stream, METAMODEL).unwrap();
        super::collision::collision_references(&data)
            .unwrap()
            .iter()
            .map(|r| r[3])
            .collect()
    };
    let near_and_broken = [HKX[1], HKX[0]];
    assert_eq!(references(&f), near_and_broken);
    let file = objects(&[
        ("pump", 2.0),
        ("pump@S_broken", 3.0),
        ("UCX_a", 2.0),
        ("UCX_b", 1.0),
    ]);
    // Only the collision the file has.
    let plan = f.plan(METAMODEL, &file, &Default::default()).unwrap();
    let c = plan.summary.collision.clone().unwrap();
    assert_eq!((c.kind, c.pieces), (CollisionKind::Parts, Some(2)));
    assert!(plan.summary.more_collision.is_empty());
    plan.commit(&mut f.ws, &f.game).unwrap();
    let now = references(&f);
    assert_eq!(now[0], HKX[1]);
    assert_ne!(now[1], HKX[0]);
    f.ws.undo().unwrap();
    assert_eq!(references(&f), near_and_broken);

    // Both states, the destroyed one from its model.
    let options = ImportOptions {
        collision: Some(CollisionKind::Hull),
        ..Default::default()
    };
    let plan = f.plan(METAMODEL, &file, &options).unwrap();
    let first = plan.summary.collision.clone().unwrap();
    let other = &plan.summary.more_collision;
    assert_eq!(other.len(), 1);
    let mut wide = [first.bounds_max[0], other[0].bounds_max[0]];
    wide.sort_by(f32::total_cmp);
    assert_eq!(wide, [2.0, 3.0]);
    plan.commit(&mut f.ws, &f.game).unwrap();
    let now = references(&f);
    assert!(now[0] != HKX[1] && now[1] != HKX[0] && now[0] != now[1]);

    // Imported again: the collision of the first import goes with it, in
    // the same operation, and an undo brings it back.
    let added = |f: &Fixture| -> Vec<u32> {
        let hkx = |c: &&crate::workspace::Change| {
            c.is_added() && c.key.type_id == crate::resource::hkx::TYPE_HKX
        };
        let mut ids: Vec<u32> = f.ws.changes().filter(hkx).map(|c| c.key.ids[3]).collect();
        ids.sort_unstable();
        ids
    };
    let sorted = |mut ids: Vec<u32>| {
        ids.sort_unstable();
        ids
    };
    let first = now;
    assert_eq!(added(&f), sorted(first.clone()));
    let head = f.ws.head();
    let plan = f.plan(METAMODEL, &file, &options).unwrap();
    plan.commit(&mut f.ws, &f.game).unwrap();
    let second = references(&f);
    assert_eq!(f.ws.head(), head + 1);
    assert!(
        second.iter().all(|id| !first.contains(id)),
        "{first:x?} {second:x?}"
    );
    assert_eq!(added(&f), sorted(second));
    f.ws.undo().unwrap();
    assert_eq!(added(&f), sorted(first.clone()));

    // Only one state again: the collision of the other stays.
    let plan = f.plan(METAMODEL, &file, &Default::default()).unwrap();
    plan.commit(&mut f.ws, &f.game).unwrap();
    let third = references(&f);
    assert_eq!(third[0], first[0]);
    assert_ne!(third[1], first[1]);
    assert_eq!(added(&f), sorted(third.clone()));

    // New collision for the metamodel alone does the same.
    let mesh = super::collision::mesh_from_metamodel(&f.game, &f.ws, stream, METAMODEL).unwrap();
    let kind = CollisionKind::Box;
    super::collision::plan(&f.game, &f.ws, &f.index, stream, METAMODEL, &mesh, kind)
        .unwrap()
        .commit(&mut f.ws, &f.game)
        .unwrap();
    let last = references(&f);
    assert!(last.iter().all(|id| !third.contains(id)));
    let mut last = sorted(last);
    last.dedup();
    assert_eq!(added(&f), last);
}

/// `parts` cuts the model of the file into convex pieces also when it is one
/// object: the opening between two posts stays open.
#[test]
fn parts_of_one_object_are_cut_where_it_is_not_convex() {
    use crate::resource::hkx::collision::CollisionKind;
    let mut f = Fixture::new();
    let mut file = objects(&[("gate", 1.0)]);
    let g = &mut file.parts[0].geometry;
    let count = g.positions.len();
    let other: Vec<_> = g
        .positions
        .iter()
        .map(|p| [p[0] + 5.0, p[1], p[2]])
        .collect();
    g.positions.extend(other);
    let other: Vec<_> = g
        .triangles
        .iter()
        .map(|t| t.map(|i| i + count as u32))
        .collect();
    g.triangles.extend(other);
    let uv = g.uv0.as_mut().unwrap();
    uv.extend_from_within(..);
    let options = ImportOptions {
        collision: Some(CollisionKind::Parts),
        ..Default::default()
    };
    let plan = f.plan(METAMODEL, &file, &options).unwrap();
    assert_eq!(plan.summary.collision.unwrap().pieces, Some(2));
}

/// Export of the metamodel, and the file imported again over it.
#[test]
fn an_exported_metamodel_comes_back_to_its_meshes() {
    use crate::export::metamodel::metamodel_scene;
    use crate::scene::{ModelFormat, read_file, write_file};
    let mut f = Fixture::new();
    let stream = f.game.find_stream(STREAM).unwrap();
    let file = objects(&[("pump", 2.0), ("p@S_broken", 3.0), ("p@S_far", 4.0)]);
    let plan = f.plan(METAMODEL, &file, &Default::default()).unwrap();
    plan.commit(&mut f.ws, &f.game).unwrap();
    let scene = metamodel_scene(&f.game, Some(&f.ws), stream, METAMODEL, &mut f.assets).unwrap();
    let names: Vec<&str> = scene.parts.iter().map(|p| p.object.as_str()).collect();
    assert_eq!(names, ["pump@S_broken", "pump@S_near", "pump@S_far"]);
    for format in [
        ModelFormat::Glb,
        ModelFormat::Fbx,
        ModelFormat::Obj,
        ModelFormat::Usda,
    ] {
        let path = f._dir.path().join(format!("pump.{}", format.extension()));
        write_file(&scene, &path, Some(format)).unwrap();
        let mut back = read_file(&path).unwrap();
        // The author makes the destroyed object bigger.
        for part in &mut back.parts {
            if part.object.contains("S_broken") {
                for p in &mut part.geometry.positions {
                    *p = p.map(|v| v * 2.0);
                }
            }
        }
        let since = f.ws.head();
        let plan = f.plan(METAMODEL, &back, &Default::default()).unwrap();
        assert_eq!(plan.summary.meshes.len(), 3, "{format:?}");
        plan.commit(&mut f.ws, &f.game).unwrap();
        for (now, wanted) in widths(&f).into_iter().zip([2.0, 4.0, 6.0]) {
            assert!((now - wanted).abs() < 1e-3, "{format:?} {now}");
        }
        f.ws.rollback(since).unwrap();
    }
}

/// A picture of one pixel value for a map of the file.
fn map(name: &str, pixel: [u8; 4]) -> SceneImage {
    SceneImage {
        name: name.into(),
        ..picture(8, 8, pixel)
    }
}

fn choices(texts: &[&str]) -> ImportOptions {
    ImportOptions {
        materials: texts
            .iter()
            .map(|t| super::materials::MaterialChoice::parse(t).unwrap())
            .collect(),
        ..Default::default()
    }
}

/// Texture of parameter `name` of the only new material of a plan.
fn texture_of(plan: &ImportPlan, name: &str) -> Texture {
    let materials = plan.new_materials();
    let hash = materials[0]
        .params
        .iter()
        .find_map(|p| match p.value {
            ParamValueOf::Texture(t) if p.name == name => Some(t),
            _ => None,
        })
        .unwrap_or_else(|| panic!("no {name}"));
    plan.new_textures()
        .into_iter()
        .find(|t| t.header.name_hash == hash)
        .unwrap_or_else(|| panic!("no texture {hash:08x} for {name}"))
}

#[test]
fn a_material_from_scratch_takes_the_maps_of_the_file() {
    let mut f = Fixture::new();
    let surface = SceneMaterial {
        normal: Some(map("bumps", [128, 128, 255, 255])),
        // Roughness 0.25, no metal.
        roughness_metal: Some(map("surface", [0, 64, 0, 255])),
        roughness: Some(1.0),
        metal: Some(1.0),
        emissive: Some(map("lamp", [255, 255, 0, 255])),
        emissive_factor: [1.0; 3],
        unused: vec!["occlusion".into()],
        ..painted("New Paint", picture(8, 8, [200, 30, 30, 255]))
    };
    let import = |f: &mut Fixture, options: &ImportOptions| {
        f.plan(FIRST_MESH, &scene(surface.clone()), options)
            .unwrap()
    };
    let plan = import(&mut f, &choices(&["gf_building"]));
    let made = &plan.new_materials()[0];
    assert_eq!(made.name, "New Paint");
    assert_eq!(made.name_hash, crc32(b"new paint"));
    assert_eq!(made.params.len(), 9);
    for (param, format, srgb) in [
        ("g_BaseSampler", Format::Dxt1c, true),
        ("g_materialNormalMap", Format::Dxt5Nm, false),
        ("g_GlossMapSampler", Format::Dxt1c, false),
        ("g_materialSpecMap", Format::Dxt1c, false),
    ] {
        let texture = texture_of(&plan, param);
        assert_eq!(texture.header.format(), format, "{param}");
        assert_eq!(texture.header.mip_count(), 4, "{param}");
        assert_eq!(texture.header.is_srgb(), srgb, "{param}");
    }
    assert_eq!(plan.summary.textures_imported, 3);
    let (_, _, gloss) = texture_of(&plan, "g_GlossMapSampler").rgba(0).unwrap();
    assert!(gloss[1] < 8 && gloss[2] > 200, "{:?}", &gloss[..4]);
    for words in ["emission", "occlusion", "approximation"] {
        assert!(warned(&plan, words), "{words}: {:?}", plan.summary.warnings);
    }
    // The records are drawn as the shader needs.
    assert_eq!(plan.mesh.records[0].u8_at(7), 1);
    plan.commit(&mut f.ws, &f.game).unwrap();
    let resources = f.ws.changes().filter(|c| c.is_added()).count();
    assert_eq!(resources, 7);

    // Again: the same material and textures with new contents.
    let again = import(&mut f, &choices(&["gf_building;g_BaseTintColor=1,0,0,1"]));
    assert_eq!(
        (again.summary.materials_new, again.summary.materials_updated),
        (0, 1)
    );
    again.commit(&mut f.ws, &f.game).unwrap();
    assert_eq!(f.ws.changes().filter(|c| c.is_added()).count(), resources);

    // A model of its own with a material of the same name: the first keeps
    // its look.
    let second = import(
        &mut f,
        &ImportOptions {
            new_name: Some("doctor second".into()),
            ..choices(&["gf_basic"])
        },
    );
    assert_eq!(second.new_materials()[0].name, "New Paint_2");
    assert_eq!(second.summary.materials_updated, 0);

    // Without a choice the material is a copy of the game's, as before.
    let mut f = Fixture::new();
    let copy = import(&mut f, &ImportOptions::default());
    assert_eq!(copy.new_materials()[0].params.len(), 3);
}

#[test]
fn a_shader_is_picked_by_the_maps_and_shows_transparency() {
    let mut f = Fixture::new();
    let holes = |blend| SceneMaterial {
        alpha: true,
        blend,
        ..painted("leaves", picture(8, 8, [20, 200, 30, 90]))
    };
    let mut made = |material: SceneMaterial, options: &ImportOptions| {
        let plan = f.plan(FIRST_MESH, &scene(material), options).unwrap();
        let m = plan.new_materials().remove(0);
        (plan, m)
    };
    let auto = choices(&["auto"]);
    let (plan, cutout) = made(holes(false), &auto);
    assert_eq!(cutout.shaders[1].0, crc32(b"gf_basic"));
    assert_eq!(cutout.flags, 1);
    assert_eq!(
        texture_of(&plan, "kAlphaTextureSampler").header.format(),
        Format::Dxt5
    );
    assert_eq!(plan.mesh.records[0].u8_at(7), 2, "the format of gf_basic");
    assert!(warned(&plan, "picked"), "{:?}", plan.summary);

    let (plan, glass) = made(holes(true), &auto);
    assert_eq!(glass.shaders[1].0, crc32(b"windowglass"));
    assert_eq!(plan.mesh.records[0].u32_at(8) & 8, 8, "sorted by depth");
    assert_eq!(plan.mesh.records[0].u8_at(7), 5);

    let shiny = SceneMaterial {
        roughness: Some(0.3),
        metal: Some(1.0),
        ..painted("chrome", picture(8, 8, [200, 200, 200, 255]))
    };
    let (_, chrome) = made(shiny, &auto);
    assert_eq!(chrome.shaders[1].0, crc32(b"gf_normal_spec_reflect"));

    // A window's light goes to its alpha and its light colour.
    let lamp = SceneMaterial {
        emissive_factor: [1.0, 0.5, 0.0],
        ..painted("lamp", picture(8, 8, [200, 200, 200, 255]))
    };
    let (plan, window) = made(lamp, &choices(&["WindowGlow"]));
    let light = window.floats("m_LightColor").unwrap();
    assert!(light[0] > light[1] && light[1] > light[2], "{light:?}");
    assert!(warned(&plan, "night"), "{:?}", plan.summary);

    // A material the game has under this name is not touched.
    let named = painted(MATERIAL_NAME, picture(8, 8, [1, 2, 3, 255]));
    let (_, other) = made(named, &choices(&["gf_basic"]));
    assert_eq!(other.name, format!("{MATERIAL_NAME}_2"));
}

#[test]
fn choices_name_materials_of_the_file_and_pictures_on_disk() {
    let mut f = Fixture::new();
    let surface = || painted("wall", picture(8, 8, [90, 90, 90, 255]));
    let e = f
        .plan(FIRST_MESH, &scene(surface()), &choices(&["door=gf_basic"]))
        .unwrap_err()
        .to_string();
    assert!(e.contains("door") && e.contains("`wall`"), "{e}");

    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("dirt.tga");
    let mut tga = vec![0u8; 18];
    (tga[2], tga[12], tga[14], tga[16], tga[17]) = (2, 4, 4, 24, 0x20);
    tga.extend([10, 20, 30].repeat(16));
    fs::write(&file, tga).unwrap();
    let choice = format!(
        "wall=gf_building_detail;mask=@{0};g_DetailSampler=@{0};g_MaskRangeScale=0.5",
        file.display()
    );
    let plan = f
        .plan(FIRST_MESH, &scene(surface()), &choices(&[&choice]))
        .unwrap();
    let made = &plan.new_materials()[0];
    assert_eq!(made.floats("g_MaskRangeScale"), Some(&[0.5][..]));
    assert!(!texture_of(&plan, "g_MaskSampler").header.is_srgb());
    assert!(texture_of(&plan, "g_DetailSampler").header.is_srgb());
    assert_ne!(
        texture_of(&plan, "g_MaskSampler").header.name_hash,
        texture_of(&plan, "g_DetailSampler").header.name_hash
    );
    // A missing file says which.
    let missing = choices(&["gf_building_detail;mask=@/no/such.png"]);
    let e = f.plan(FIRST_MESH, &scene(surface()), &missing).unwrap_err();
    assert!(e.to_string().contains("such.png"), "{e}");
}

#[test]
fn a_model_is_placed_and_measured_against_the_old_one() {
    use super::placement::{Pivot, Placement, UpAxis};
    let mut f = Fixture::new();
    let mut big = scene(SceneMaterial {
        name: MATERIAL_NAME.into(),
        ..Default::default()
    });
    for p in &mut big.parts[0].geometry.positions {
        *p = p.map(|v| v * 100.0);
    }
    let plan = f.plan(FIRST_MESH, &big, &ImportOptions::default()).unwrap();
    let sizes = plan.summary.sizes.unwrap();
    assert_eq!(sizes.suggested_scale, Some(0.01), "{sizes:?}");
    assert!(warned(&plan, "scale 0.01"), "{:?}", plan.summary.warnings);
    let options = ImportOptions {
        placement: Placement {
            scale: 0.01,
            up: UpAxis::Z,
            pivot: Pivot::Base,
            ..Default::default()
        },
        ..Default::default()
    };
    let plan = f.plan(FIRST_MESH, &big, &options).unwrap();
    let (low, high) = plan.summary.sizes.unwrap().new;
    for (got, wanted) in low
        .iter()
        .chain(&high)
        .zip([-0.5, 0.0, -0.5, 0.5, 0.0, 0.5])
    {
        assert!((got - wanted).abs() < 1e-4, "{low:?} {high:?}");
    }
    assert!(!warned(&plan, "scale"), "{:?}", plan.summary.warnings);
}

/// A second import over the same object is measured against, and lined up with,
/// the model of the game, not the first import.
#[test]
fn a_second_import_is_measured_against_the_model_of_the_game() {
    use super::placement::{Pivot, Placement};
    let mut f = Fixture::new();
    let mut model = scene(SceneMaterial {
        name: MATERIAL_NAME.into(),
        ..Default::default()
    });
    for p in &mut model.parts[0].geometry.positions {
        *p = p.map(|v| v + 7.0);
    }
    let first = f.plan(FIRST_MESH, &model, &ImportOptions::default());
    let first = first.unwrap();
    let old = first.summary.sizes.unwrap().old;
    let stream = f.game.find_stream(STREAM).unwrap();
    let before = f.ws.current_data(&f.game, stream, FIRST_MESH).unwrap();
    first.commit(&mut f.ws, &f.game).unwrap();
    assert_ne!(
        f.ws.current_data(&f.game, stream, FIRST_MESH).unwrap(),
        before
    );

    let options = ImportOptions {
        placement: Placement {
            pivot: Pivot::Model,
            ..Default::default()
        },
        ..Default::default()
    };
    let second = f.plan(FIRST_MESH, &model, &options).unwrap();
    let sizes = second.summary.sizes.unwrap();
    assert_eq!(sizes.old, old);
    for k in 0..3 {
        assert!(sizes.new.0[k] < 5.0, "{sizes:?}");
    }
}

/// States and levels of detail the target lacks.
#[path = "new_states_tests.rs"]
mod new_states;

/// `metamodel` with `ClientSpace` in the part of its reference `place`.
fn with_client_space(metamodel: &[u8], place: usize) -> Vec<u8> {
    let mut d = metamodel.to_vec();
    let word = |d: &[u8], at: usize| u32::from_le_bytes(d[at..at + 4].try_into().unwrap());
    let put = |d: &mut Vec<u8>, at: usize, v: usize| {
        d[at..at + 4].copy_from_slice(&(v as u32).to_le_bytes());
    };
    let (old, parts) = (word(&d, 0x40) as usize, word(&d, 0x48) as usize);
    let count = usize::from(d[0x5E]);
    // The properties once more at the end, with one more, and the lists.
    let table = d.len();
    d.extend_from_within(old..old + 0x18 * count);
    d.resize(table + 0x18 * (count + 1), 0);
    put(&mut d, 0x40, table);
    d[0x5E] += 1;
    let space = table + 0x18 * count;
    let name = d.len();
    d.extend_from_slice(b"ClientSpace\0");
    put(&mut d, space, 1);
    put(&mut d, space + 4, name);
    let class = word(&d, table + 0x18 * place + 8) as usize;
    put(&mut d, space + 8, class);
    put(&mut d, space + 0x14, 1);
    for i in 0..count {
        let list = d.len();
        put(&mut d, parts + 0x24 * i + 0x1C, list);
        d.extend_from_slice(&((table + 0x18 * i) as u32).to_le_bytes());
        if i == place {
            d.extend_from_slice(&(space as u32).to_le_bytes());
            d[parts + 0x24 * i + 0x20] = 2;
        }
    }
    let size = d.len();
    put(&mut d, 8, size);
    d
}

#[test]
fn new_collision_lies_in_the_space_of_the_model() {
    use crate::create::UsedIds;
    use crate::import::collision;
    use crate::resource::hkx::collision::{CollisionKind, CollisionMesh, DEFAULT_MATERIAL};
    use crate::resource::metamodel::{MetaModel, PropValue};

    let states: &[Shape<'_>] = &[
        ("near", &[], MESHES[0], Some(HKX[0])),
        ("broken", &[], MESHES[2], Some(HKX[1])),
    ];
    let game = with_client_space(&metamodel(0x3001, states), 1);
    let spaces = |data: &[u8]| -> Vec<PropValue> {
        let m = MetaModel::parse(data).unwrap();
        let all = m.properties.into_iter();
        all.filter(|p| p.name == "ClientSpace")
            .map(|p| p.value)
            .collect()
    };
    assert_eq!(spaces(&game), [PropValue::Bool(true)]);
    let (a, b) = ([0.0; 3], [1.0, 1.0, 0.0]);
    let mut mesh = CollisionMesh::default();
    mesh.append(
        &[a, b, [0.0, 0.0, 1.0], [1.0, 0.0, 0.0]],
        &[[0, 1, 2], [0, 1, 3]],
    );
    let attach = |id: u32| {
        let refs = [[id; 4]];
        let mut used = UsedIds::default();
        let kind = CollisionKind::Box;
        collision::attach_to(&game, &mesh, kind, DEFAULT_MATERIAL, &mut used, "t", &refs)
            .unwrap()
            .metamodel
    };
    // The other state's collision stays where the game has it.
    assert_eq!(spaces(&attach(HKX[1])), [PropValue::Bool(true)]);
    let new = attach(HKX[0]);
    assert_eq!(spaces(&new), [PropValue::Bool(false)]);
    // Taking the collision of the game back takes its space back.
    assert_eq!(collision::as_in_the_game(&new, &game).unwrap(), game);
}
