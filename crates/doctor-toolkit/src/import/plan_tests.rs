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

use crate::resource::material::{Material, TextureRole};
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

/// A state of [`metamodel`]: name, conditions (variable, operator, value)
/// and mesh id.
type Shape<'a> = (&'a str, &'a [(usize, u32, f32)], u32);

/// A metamodel whose states show a mesh each, with the variables `health`
/// and `distance`.
fn metamodel(id: u32, shapes: &[Shape<'_>]) -> Vec<u8> {
    let n = shapes.len();
    let conditions: Vec<_> = shapes.iter().flat_map(|s| s.1).collect();
    let strings_at = 0x70;
    let mut strings = b"\0State\0ModelPart\0Model\0health\0distance\0".to_vec();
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
    let states = room(0x30 * n);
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
    put(0x58, two(n, n));
    put(0x5C, two(2, n));
    put(0x60, two(conditions.len(), n));
    for (i, name) in ["health", "distance"].iter().enumerate() {
        put(variables + 0xC * i, s(name));
        put(variables + 0xC * i + 8, 4);
    }
    let mut next = 0;
    for (i, (name, when, mesh)) in shapes.iter().enumerate() {
        let r = resources + 0x20 * i;
        put(r, 0x1234);
        put(r + 4, *mesh);
        put(r + 8, sdbm(b"mesh"));
        for k in 0..4 {
            put(r + 0xC + 4 * k, *mesh);
        }
        let state = states + 0x30 * i;
        put(state, 0xFE60_4109);
        put(state + 4, s("State"));
        put(state + 8, s(name));
        put(state + 0xC, i as u32 + 1);
        put(state + 0x24, (part_lists + 4 * i) as u32);
        put(state + 0x28, (condition_lists + 4 * next) as u32);
        put(state + 0x2C, two(1, when.len()));
        for (variable, operator, value) in *when {
            let c = condition_table + 0xC * next;
            put(c, value.to_bits());
            put(c + 4, (variables + 0xC * variable) as u32);
            put(c + 8, *operator);
            put(condition_lists + 4 * next, c as u32);
            next += 1;
        }
        let p = properties + 0x18 * i;
        put(p, r as u32);
        put(p + 4, s("Model"));
        put(p + 8, s("ModelPart"));
        put(p + 0xC, 1);
        put(p + 0x14, 0x10);
        let part = parts + 0x24 * i;
        put(part + 4, s("ModelPart"));
        put(part + 8, s(name));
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
        ("S_broken", &[(0, OP_LE, 0.0)], MESHES[2]),
        ("S_near", &[(0, OP_GT, 0.0), (1, OP_LE, 40.0)], MESHES[0]),
        ("S_far", &[(0, OP_GT, 0.0), (1, OP_GT, 40.0)], MESHES[1]),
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
