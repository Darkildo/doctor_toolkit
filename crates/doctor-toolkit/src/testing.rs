//! A miniature game for the tests of programs built on the library (feature
//! `testing`): a few streams with a texture, a material, a mesh that uses
//! them, a SimGroup, a parts database, a rig and string tables; on demand a
//! level with a world grid and a zone that places a prop with collision
//! ([`write_town`]).

mod car;
pub mod cars;
pub mod dialogue;
pub mod person;
pub mod venue;

pub use car::park_car;

use std::fs;
use std::path::Path;

use crate::container::ustream::{FileHeader, ResourceHeader, Storage, StreamLayout, StreamWriter};
use crate::hash::{crc32, sdbm};
use crate::io::Endian;
use crate::resource::lh2::StringTable;
use crate::resource::mesh_build::{BuildOptions, PartGeometry, build};
use crate::resource::partsdb::PartsDb;
use crate::resource::simgroup::Hash32;
use crate::resource::tg4::{PARAM_DATA_SIZE, PARAM_FORMAT, ParamValue, Tg4Header};
use crate::toc::{self, Toc};
use crate::{Error, Result};

/// Stream of the level: the resources below, in this order.
pub const LEVEL: &str = "gf2/level";
/// A text stream with one string table.
pub const TEXT: &str = "gf2/text/abcd";
pub const TEX_HEADER: usize = 0;
pub const TEX_DATA: usize = 1;
pub const MATERIAL: usize = 2;
pub const MESH: usize = 3;
pub const SIMGROUP: usize = 4;
pub const STRINGS: usize = 5;
pub const PARTSDB: usize = 6;
/// A rig with a skeleton of two bones, `m_root` and `l_wrist`.
pub const RIG: usize = 7;
/// Name hash of the texture (`wall`, 4×4 DXT1).
pub const TEXTURE_HASH: u32 = 0x55;
/// Name of the material of the mesh.
pub const MATERIAL_NAME: &str = "brick_wall";
/// Id of the mesh (`ids[3]`).
pub const MESH_ID: u32 = 0x3333;
/// GUID of the object of the SimGroup.
pub const OBJECT_GUID: &str = "01020304050607084348524953543432";

pub(crate) fn header(tag: &[u8], ids: [u32; 4]) -> ResourceHeader {
    ResourceHeader {
        mem_policy: sdbm(b"default"),
        alignment: 0x10,
        type_id: sdbm(tag),
        ids,
        data_size: 0,
    }
}

/// A string table with one language and two strings (hashes 1 and 2).
pub fn sample_table(words: [&str; 2]) -> StringTable {
    StringTable {
        version: 1,
        flags: 0x4000,
        languages: Vec::new(),
        hashes: vec![1, 2],
        strings: vec![words.iter().map(|w| w.to_string()).collect()],
    }
}

/// A table of contents listing `streams` (name, data size) without dependencies.
pub fn toc_bytes(streams: &[(&str, u64)]) -> Vec<u8> {
    let count = streams.len();
    let names_start = 0x10 + count * 20;
    let pool_start = names_start + count * 8;
    let mut out = Vec::new();
    out.extend_from_slice(&toc::MAGIC.to_le_bytes());
    out.extend_from_slice(&10u32.to_le_bytes());
    for value in [count as u16, count as u16, 0, 0] {
        out.extend_from_slice(&value.to_le_bytes());
    }
    for (i, (_, size)) in streams.iter().enumerate() {
        out.extend_from_slice(&((names_start + i * 8) as u32).to_le_bytes());
        out.extend_from_slice(&(*size as u32).to_le_bytes());
        out.extend_from_slice(&[0u8; 4]);
        out.extend_from_slice(&0u32.to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes());
    }
    let mut string_offset = pool_start + 1;
    for (i, (name, _)) in streams.iter().enumerate() {
        out.extend_from_slice(&(0x100 + i as u32).to_le_bytes());
        out.extend_from_slice(&(string_offset as u32).to_le_bytes());
        string_offset += name.len() + 1;
    }
    out.push(0);
    for (name, _) in streams {
        out.extend_from_slice(name.replace('/', "\\").as_bytes());
        out.push(0);
    }
    out.resize(toc::PADDING, 0);
    out
}

/// A material named `name` with one colour texture and one colour parameter.
pub fn material(name: &str, texture: u32) -> Vec<u8> {
    use crate::resource::material::{Param, ParamValue};
    let param = |name: &str, value: ParamValue, source: &str| Param {
        hash: crc32(name.to_ascii_lowercase().as_bytes()),
        name: name.into(),
        source: source.into(),
        value,
    };
    crate::resource::material_table::NewMaterial {
        name: name.into(),
        name_hash: crc32(name.to_ascii_lowercase().as_bytes()),
        flags: 0,
        passes: [
            (0, 0, 0),
            (0, 0, 0),
            (crc32(b"gf_basic"), 0, 2),
            (0, 2, 0),
            (0, 2, 0),
        ],
        params: vec![
            param(
                "g_BaseSampler",
                ParamValue::Texture(texture),
                "textures/wall.tga",
            ),
            param(
                "g_Color",
                ParamValue::Floats(vec![0.5, 0.25, 1.0, 1.0]),
                "(null)",
            ),
        ],
    }
    .to_bytes()
    .expect("a small material")
}

/// A mesh of one quad with material `material`: the mesh and its volatile data.
pub fn quad_mesh(name: &str, material: &str) -> Result<(Vec<u8>, Vec<u8>)> {
    let part = PartGeometry {
        name: name.into(),
        material_hash: crc32(material.to_ascii_lowercase().as_bytes()),
        positions: vec![
            [0.0, 0.0, 0.0],
            [1.0, 0.0, 0.0],
            [0.0, 1.0, 0.0],
            [1.0, 1.0, 0.0],
        ],
        uv0: Some(vec![[0.0, 0.0], [1.0, 0.0], [0.0, 1.0], [1.0, 1.0]]),
        triangles: vec![[0, 1, 2], [2, 1, 3]],
        ..Default::default()
    };
    let options = BuildOptions {
        name: name.into(),
        ..Default::default()
    };
    let (image, _) = build(&[part], &options)?;
    image.encode()
}

/// The texture header of `wall`: 4×4 DXT1, one mip level.
pub fn texture_header() -> Tg4Header {
    let mut tex = Tg4Header {
        version: 3,
        budget_hash: 0,
        package: "pkg".into(),
        name_hash: TEXTURE_HASH,
        name: "wall".into(),
        data_size: 8,
        width: 4,
        height: 4,
        padding: 0,
        surface_count: 1,
        params: Vec::new(),
    };
    tex.set_param(PARAM_FORMAT, ParamValue::Str("DXT1c".into()));
    tex.set_param(PARAM_DATA_SIZE, ParamValue::Int(8));
    tex
}

/// A parts database `db` whose `head` part shows the mesh of the level.
pub fn parts_db() -> PartsDb {
    let mut db = crate::resource::partsdb::sample_db();
    db.parts[0].models[0] = Hash32(MESH_ID);
    db
}

/// A binary glTF with one triangle moved by `offset` along X, with a
/// material named `material`. `skinned` binds it to the two bones of the
/// rig of the miniature game (`m_root`, `l_wrist`).
pub fn triangle_glb(offset: f32, material: &str, skinned: bool) -> Vec<u8> {
    use serde_json::json;
    let mut bin: Vec<u8> = Vec::new();
    let mut views = Vec::new();
    let mut push = |bin: &mut Vec<u8>, bytes: &[u8]| {
        while !bin.len().is_multiple_of(4) {
            bin.push(0);
        }
        views.push(json!({"buffer": 0, "byteOffset": bin.len(), "byteLength": bytes.len()}));
        bin.extend_from_slice(bytes);
        views.len() - 1
    };
    let floats = |v: &[f32]| v.iter().flat_map(|f| f.to_le_bytes()).collect::<Vec<u8>>();
    let positions = [offset, 0.0, 0.0, offset + 1.0, 0.0, 0.0, offset, 1.0, 0.0];
    let p = push(&mut bin, &floats(&positions));
    let i = push(&mut bin, &[0, 0, 1, 0, 2, 0]);
    let mut accessors = vec![
        json!({"bufferView": p, "componentType": 5126, "count": 3, "type": "VEC3",
               "min": [offset, 0.0, 0.0], "max": [offset + 1.0, 1.0, 0.0]}),
        json!({"bufferView": i, "componentType": 5123, "count": 3, "type": "SCALAR"}),
    ];
    let mut attributes = json!({"POSITION": 0});
    let mut nodes = vec![json!({"name": "triangle", "mesh": 0})];
    let mut doc = json!({});
    if skinned {
        let j = push(&mut bin, &[0, 1, 0, 0, 0, 1, 0, 0, 1, 0, 0, 0]);
        let w = push(
            &mut bin,
            &floats(&[0.5, 0.5, 0.0, 0.0, 0.5, 0.5, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0]),
        );
        let identity = [
            1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0f32,
        ];
        let mut ibm = identity.to_vec();
        ibm.extend_from_slice(&identity);
        let m = push(&mut bin, &floats(&ibm));
        accessors.push(json!({"bufferView": j, "componentType": 5121, "count": 3, "type": "VEC4"}));
        accessors.push(json!({"bufferView": w, "componentType": 5126, "count": 3, "type": "VEC4"}));
        accessors.push(json!({"bufferView": m, "componentType": 5126, "count": 2, "type": "MAT4"}));
        attributes = json!({"POSITION": 0, "JOINTS_0": 2, "WEIGHTS_0": 3});
        nodes[0]["skin"] = json!(0);
        nodes.push(json!({"name": "m_root", "children": [2]}));
        nodes.push(json!({"name": "l_wrist", "translation": [0.0, 1.0, 0.0]}));
        doc["skins"] = json!([{"joints": [1, 2], "inverseBindMatrices": 4}]);
    }
    let roots: Vec<usize> = if skinned { vec![0, 1] } else { vec![0] };
    doc["asset"] = json!({"version": "2.0"});
    doc["scene"] = json!(0);
    doc["scenes"] = json!([{"nodes": roots}]);
    doc["nodes"] = json!(nodes);
    doc["materials"] = json!([{"name": material}]);
    doc["meshes"] = json!([{"name": "triangle", "primitives": [
        {"attributes": attributes, "indices": 1, "material": 0}
    ]}]);
    doc["accessors"] = json!(accessors);
    doc["bufferViews"] = json!(views);
    while !bin.len().is_multiple_of(4) {
        bin.push(0);
    }
    doc["buffers"] = json!([{"byteLength": bin.len()}]);
    let mut text = serde_json::to_vec(&doc).unwrap_or_default();
    while !text.len().is_multiple_of(4) {
        text.push(b' ');
    }
    let mut out = Vec::new();
    out.extend_from_slice(b"glTF");
    out.extend_from_slice(&2u32.to_le_bytes());
    out.extend_from_slice(&((12 + 8 + text.len() + 8 + bin.len()) as u32).to_le_bytes());
    out.extend_from_slice(&(text.len() as u32).to_le_bytes());
    out.extend_from_slice(b"JSON");
    out.extend_from_slice(&text);
    out.extend_from_slice(&(bin.len() as u32).to_le_bytes());
    out.extend_from_slice(b"BIN\0");
    out.extend_from_slice(&bin);
    out
}

/// A binary glTF of a document and its buffer.
#[cfg(test)]
pub(crate) fn glb(document: serde_json::Value, bin: &[u8]) -> Vec<u8> {
    let mut text = serde_json::to_vec(&document).unwrap_or_default();
    text.resize(text.len().next_multiple_of(4), b' ');
    let mut out = b"glTF".to_vec();
    out.extend_from_slice(&2u32.to_le_bytes());
    out.extend_from_slice(&((12 + 8 + text.len() + 8 + bin.len()) as u32).to_le_bytes());
    out.extend_from_slice(&(text.len() as u32).to_le_bytes());
    out.extend_from_slice(b"JSON");
    out.extend_from_slice(&text);
    out.extend_from_slice(&(bin.len() as u32).to_le_bytes());
    out.extend_from_slice(b"BIN\0");
    out.extend_from_slice(bin);
    out
}

/// A binary glTF with a box `size` (metres; standing on y = 0, centred on X
/// and Z) of eight corners and twelve triangles, with a material named
/// `material`: a wall or a crate to import with collision.
pub fn box_glb(size: [f32; 3], material: &str) -> Vec<u8> {
    use serde_json::json;
    let [x, y, z] = [size[0] / 2.0, size[1], size[2] / 2.0];
    let corners: [[f32; 3]; 8] = [
        [-x, 0.0, -z],
        [x, 0.0, -z],
        [x, 0.0, z],
        [-x, 0.0, z],
        [-x, y, -z],
        [x, y, -z],
        [x, y, z],
        [-x, y, z],
    ];
    let triangles: [[u16; 3]; 12] = [
        [0, 1, 2],
        [0, 2, 3],
        [4, 6, 5],
        [4, 7, 6],
        [0, 4, 5],
        [0, 5, 1],
        [1, 5, 6],
        [1, 6, 2],
        [2, 6, 7],
        [2, 7, 3],
        [3, 7, 4],
        [3, 4, 0],
    ];
    let mut bin: Vec<u8> = corners
        .iter()
        .flatten()
        .flat_map(|f| f.to_le_bytes())
        .collect();
    let positions = bin.len();
    bin.extend(triangles.iter().flatten().flat_map(|i| i.to_le_bytes()));
    let indices = bin.len() - positions;
    while !bin.len().is_multiple_of(4) {
        bin.push(0);
    }
    let doc = json!({
        "asset": {"version": "2.0"},
        "scene": 0,
        "scenes": [{"nodes": [0]}],
        "nodes": [{"name": "box", "mesh": 0}],
        "materials": [{"name": material}],
        "meshes": [{"name": "box", "primitives": [
            {"attributes": {"POSITION": 0}, "indices": 1, "material": 0}
        ]}],
        "accessors": [
            {"bufferView": 0, "componentType": 5126, "count": 8, "type": "VEC3",
             "min": [-x, 0.0, -z], "max": [x, y, z]},
            {"bufferView": 1, "componentType": 5123, "count": 36, "type": "SCALAR"},
        ],
        "bufferViews": [
            {"buffer": 0, "byteOffset": 0, "byteLength": positions},
            {"buffer": 0, "byteOffset": positions, "byteLength": indices},
        ],
        "buffers": [{"byteLength": bin.len()}],
    });
    let mut text = serde_json::to_vec(&doc).unwrap_or_default();
    while !text.len().is_multiple_of(4) {
        text.push(b' ');
    }
    let mut out = Vec::new();
    out.extend_from_slice(b"glTF");
    out.extend_from_slice(&2u32.to_le_bytes());
    out.extend_from_slice(&((12 + 8 + text.len() + 8 + bin.len()) as u32).to_le_bytes());
    out.extend_from_slice(&(text.len() as u32).to_le_bytes());
    out.extend_from_slice(b"JSON");
    out.extend_from_slice(&text);
    out.extend_from_slice(&(bin.len() as u32).to_le_bytes());
    out.extend_from_slice(b"BIN\0");
    out.extend_from_slice(&bin);
    out
}

/// Writes the miniature game into `root` (which must exist): `godfather2.exe`,
/// [`LEVEL`] with the resources of the constants above, [`TEXT`] and a table
/// of contents for both.
pub fn write_game(root: &Path) -> Result<()> {
    let io = |path: &Path, e| Error::io(path, e);
    let mut level = StreamWriter::new(&FileHeader::GF2_PC, Endian::Little);
    let tg4h = texture_header().to_bytes()?;
    level.push_resource(
        &header(b"tg4h", [0, sdbm(b"tg4h"), 7, TEXTURE_HASH]),
        &tg4h,
        Storage::Raw,
    )?;
    level.push_resource(
        &header(b"tg4d", [0, sdbm(b"tg4d"), 7, TEXTURE_HASH]),
        &[0u8; 8],
        Storage::RefPack,
    )?;
    let hash = crc32(MATERIAL_NAME.as_bytes());
    level.push_resource(
        &header(b"material", [hash; 4]),
        &material(MATERIAL_NAME, TEXTURE_HASH),
        Storage::Raw,
    )?;
    let (mesh, volatile) = quad_mesh("wall_quad", MATERIAL_NAME)?;
    level.push_resource(&header(b"mesh", [MESH_ID; 4]), &mesh, Storage::RefPack)?;
    level.push_resource(
        &header(b"simgroup", [4; 4]),
        &crate::resource::simgroup::sample_group(),
        Storage::RefPack,
    )?;
    level.push_resource(
        &header(b"lh2", [9; 4]),
        &sample_table(["Hello", "World"]).to_bytes()?,
        Storage::Raw,
    )?;
    level.push_resource(
        &header(b"partsdb", [6; 4]),
        &parts_db().encode()?,
        Storage::Raw,
    )?;
    level.push_resource(
        &header(b"rcb", [8; 4]),
        &crate::resource::rcb::sample_rig(),
        Storage::Raw,
    )?;
    if !volatile.is_empty() {
        level.push_resource(
            &header(b"meshvolatile", [!MESH_ID; 4]),
            &volatile,
            Storage::Raw,
        )?;
    }
    let level = level.finish();

    let mut text = StreamWriter::new(&FileHeader::GF2_PC, Endian::Little);
    text.push_resource(
        &header(b"lh2", [2; 4]),
        &sample_table(["Yes", "No"]).to_bytes()?,
        Storage::Raw,
    )?;
    let text = text.finish();

    let size = |data: &[u8]| StreamLayout::parse(data).map(|l| l.total_data_size());
    fs::create_dir_all(root.join("gf2/text")).map_err(|e| io(root, e))?;
    let write = |rel: &str, data: &[u8]| {
        let path = root.join(rel);
        fs::write(&path, data).map_err(|e| io(&path, e))
    };
    write("godfather2.exe", b"MZ fake")?;
    write("gf2/level.str", &level)?;
    write("gf2/text/abcd.str", &text)?;
    let table = Toc::parse(&toc_bytes(&[(LEVEL, size(&level)?), (TEXT, size(&text)?)]))?;
    write("gf2/level.toc", &table.to_bytes()?)?;
    Ok(())
}

/// Gives the miniature game of [`write_game`] its list of languages: an
/// `lhr` resource in [`TEXT`] that names that stream as the table of `en`,
/// so that [`crate::text::language_tables`] finds one table. (Call it
/// before [`write_extra_streams`], which lists the streams again.)
pub fn write_languages(root: &Path) -> Result<()> {
    let mut text = StreamWriter::new(&FileHeader::GF2_PC, Endian::Little);
    text.push_resource(
        &header(b"lh2", [2; 4]),
        &sample_table(["Yes", "No"]).to_bytes()?,
        Storage::Raw,
    )?;
    let languages = format!("1\r\nen\r\n{}\r\n0\r\n", TEXT.replace('/', "\\"));
    text.push_resource(&header(b"lhr", [3; 4]), languages.as_bytes(), Storage::Raw)?;
    let text = text.finish();
    let path = root.join(format!("{TEXT}.str"));
    fs::write(&path, &text).map_err(|e| Error::io(&path, e))?;
    let size = |rel: &str| -> Result<u64> {
        let path = root.join(format!("{rel}.str"));
        let data = fs::read(&path).map_err(|e| Error::io(&path, e))?;
        Ok(StreamLayout::parse(&data)?.total_data_size())
    };
    let table = Toc::parse(&toc_bytes(&[(LEVEL, size(LEVEL)?), (TEXT, size(TEXT)?)]))?;
    let path = root.join("gf2/level.toc");
    fs::write(&path, table.to_bytes()?).map_err(|e| Error::io(&path, e))?;
    Ok(())
}

/// Name and hash of the variable [`write_variables`] puts into the game.
pub const VARIABLE: (&str, u32) = ("bridge_open", 0x0200_0000);

/// Adds a variable dictionary with [`VARIABLE`] and `yard_timer` to the end
/// of [`LEVEL`] of the miniature game of [`write_game`].
pub fn write_variables(root: &Path) -> Result<()> {
    use crate::resource::variabledictionary::{VERSION, Variable, VariableDictionary};
    let variable = |name: &str, hash, kind, value| Variable {
        name: name.to_owned(),
        hash: crate::resource::simgroup::Hash32(hash),
        kind,
        value,
        name_offset: 0,
    };
    let data = VariableDictionary {
        version: VERSION,
        variables: vec![
            variable("yard_timer", 0x0100_0000, 0, 0),
            variable(VARIABLE.0, VARIABLE.1, 1, 1),
        ],
    }
    .encode();
    let path = root.join(format!("{LEVEL}.str"));
    let old = fs::read(&path).map_err(|e| Error::io(&path, e))?;
    let layout = StreamLayout::parse(&old)?;
    let new = crate::container::ustream::rebuild_with(
        &old,
        &layout,
        &[],
        &[crate::container::ustream::Insertion {
            before: layout.resources.len(),
            header: header(b"variabledictionary", [0; 4]),
            data: &data,
            storage: Storage::Raw,
        }],
    )?;
    fs::write(&path, new).map_err(|e| Error::io(&path, e))?;
    rewrite_toc(root)
}

/// Stream with a navigation graph, added by [`write_extra_streams`].
pub const NAV: &str = "gf2/nav";

/// The stream that holds the game's `LuaAudioScript` objects (the template
/// of scripts made from graphs), added by [`write_extra_streams`].
pub const GLOBALS: &str = "gf2/globals_global";

/// GUID of the navigation graph of [`NAV`].
pub const GRAPH_GUID: [u32; 4] = [0x6e61_7601, 0x6772_6170, 0x6831_3233, 0x3435_3637];

/// Adds two streams to the miniature game of [`write_game`]: [`NAV`] with
/// one navigation graph of three nodes in a row along X (0, 10 and 20 m),
/// linked both ways, and [`GLOBALS`] with a SimGroup of one
/// `LuaAudioScript` object; all four streams go into the table of contents.
pub fn write_extra_streams(root: &Path) -> Result<()> {
    use crate::resource::graph::{Graph, graph_flags};
    use crate::resource::simgroup::Guid;
    let mut bytes = [0u8; 16];
    for (i, part) in GRAPH_GUID.iter().enumerate() {
        bytes[i * 4..i * 4 + 4].copy_from_slice(&part.to_le_bytes());
    }
    let mut graph = Graph::new(Guid(bytes), graph_flags::GROUND_PATHING);
    for x in [0.0, 10.0, 20.0] {
        graph.add_node([x, 0.0, 0.0], 0.5)?;
    }
    for (a, b) in [(0, 1), (1, 0), (1, 2), (2, 1)] {
        graph.add_link(a, b, 0)?;
    }
    graph.rebuild_rtree();
    let mut nav = StreamWriter::new(&FileHeader::GF2_PC, Endian::Little);
    nav.push_resource(
        &header(b"graph", GRAPH_GUID),
        &graph.to_bytes()?,
        Storage::Raw,
    )?;
    let nav = nav.finish();
    let path = root.join(format!("{NAV}.str"));
    fs::write(&path, &nav).map_err(|e| Error::io(&path, e))?;
    let mut scripts = crate::resource::simgroup::SimGroup::empty();
    scripts.push_object(
        crate::script::deploy::CLASS_LUA_AUDIO_SCRIPT,
        Guid(*b"LUASCRIPTTEMPL01"),
        &[(crate::script::deploy::CLASS_LUA_AUDIO_SCRIPT, 4)],
    )?;
    let mut globals = StreamWriter::new(&FileHeader::GF2_PC, Endian::Little);
    globals.push_resource(
        &header(b"simgroup", [0x61; 4]),
        &scripts.encode(),
        Storage::RefPack,
    )?;
    let globals = globals.finish();
    let path = root.join(format!("{GLOBALS}.str"));
    fs::write(&path, &globals).map_err(|e| Error::io(&path, e))?;
    let size = |rel: &str| -> Result<u64> {
        let path = root.join(format!("{rel}.str"));
        let data = fs::read(&path).map_err(|e| Error::io(&path, e))?;
        Ok(StreamLayout::parse(&data)?.total_data_size())
    };
    let table = Toc::parse(&toc_bytes(&[
        (LEVEL, size(LEVEL)?),
        (TEXT, size(TEXT)?),
        (NAV, size(NAV)?),
        (GLOBALS, size(GLOBALS)?),
    ]))?;
    let path = root.join("gf2/level.toc");
    fs::write(&path, table.to_bytes()?).map_err(|e| Error::io(&path, e))?;
    Ok(())
}

/// The folder stream of the cut-scene added by [`write_cutscene`].
pub const CUTSCENE: &str = "gf2/igc99/igc99_folderstream";

/// GUID of the actor of [`sample_shot`].
pub const CUTSCENE_ACTOR: [u8; 16] = *b"\x01\x02\x03\x04\x05\x06\x07\x08DOCTORTK";

/// A shot of two seconds: an actor created at x = 1 and walking from x = 0
/// to x = 4 between 1 and 2 s, a camera moving from x = 0 to x = 10 between
/// 0 and 2 s with a focal length of 50 mm.
pub fn sample_shot() -> crate::resource::trinity::SeqMaster {
    use crate::resource::trinity::{
        Command, CurveKey, FixedText, Guid, PositionKey, RotationKey, SeqBlock, SeqMaster,
    };
    let actor = Guid(CUTSCENE_ACTOR);
    let identity = [0.0, 0.0, 0.0, 1.0];
    SeqMaster {
        path: FixedText::new("x:\\assets\\igcs\\igc99\\source\\igc99_s01.xml"),
        blocks: vec![SeqBlock {
            version: 4,
            hash: 0,
            transform: [-0.0, -0.0, -0.0, 1.0, 0.0, 0.0, 0.0, 1.0, 0.0],
            name: FixedText::new("trSeq_igc99_s01"),
            duration: 2.0,
            commands: vec![
                Command::ActorCreate {
                    actor,
                    name: FixedText::new("igc99_hero"),
                    flags: [0; 3],
                    position: [1.0, 0.0, 0.0],
                    reserved: 0,
                },
                Command::CameraCreate {
                    camera: 0,
                    flags: 0,
                    aspect: 16.0 / 9.0,
                },
                Command::CameraCurves {
                    camera: 0,
                    curves: std::array::from_fn(|i| match i {
                        0 => vec![CurveKey::flat(0.0, 0.0), CurveKey::flat(2.0, 10.0)],
                        1 => vec![CurveKey::flat(0.0, 1.7)],
                        2 => vec![CurveKey::flat(0.0, 8.0)],
                        _ => vec![CurveKey::flat(0.0, 0.0)],
                    }),
                },
                Command::CameraFov {
                    camera: 0,
                    keys: vec![CurveKey::flat(0.0, 50.0)],
                },
                Command::Wait { seconds: 1.0 },
                Command::ActorTransform {
                    actor,
                    positions: vec![
                        PositionKey {
                            time: 0.0,
                            position: [0.0, 0.0, 0.0],
                        },
                        PositionKey {
                            time: 1.0,
                            position: [4.0, 0.0, 0.0],
                        },
                    ],
                    rotations: vec![
                        RotationKey {
                            time: 0.0,
                            rotation: identity,
                        },
                        RotationKey {
                            time: 1.0,
                            rotation: identity,
                        },
                    ],
                },
                Command::Wait { seconds: 1.0 },
            ],
        }],
    }
}

/// Adds the folder stream [`CUTSCENE`] to the miniature game of
/// [`write_game`]: the shot of [`sample_shot`] and the SimGroup of the
/// level stream (so that a level of it loads); the table of contents lists
/// every stream of the game written so far.
pub fn write_cutscene(root: &Path) -> Result<()> {
    use crate::resource::trinity::{SeqMaster, TYPE_TRINITY_SEQ_MASTER};
    let shot = sample_shot();
    let id = SeqMaster::id_for_path(&shot.path.text);
    let mut stream = StreamWriter::new(&FileHeader::GF2_PC, Endian::Little);
    let mut h = header(b"trinity_seq_master", [id; 4]);
    h.type_id = TYPE_TRINITY_SEQ_MASTER;
    stream.push_resource(&h, &shot.to_bytes()?, Storage::Raw)?;
    stream.push_resource(
        &header(b"simgroup", [0x99; 4]),
        &crate::resource::simgroup::sample_group(),
        Storage::RefPack,
    )?;
    let data = stream.finish();
    let path = root.join(format!("{CUTSCENE}.str"));
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir).map_err(|e| Error::io(dir, e))?;
    }
    fs::write(&path, &data).map_err(|e| Error::io(&path, e))?;
    let mut streams = Vec::new();
    for rel in [LEVEL, TEXT, NAV, GLOBALS, CUTSCENE, SOUND, "gf2/import"] {
        let path = root.join(format!("{rel}.str"));
        if let Ok(data) = fs::read(&path) {
            streams.push((rel, StreamLayout::parse(&data)?.total_data_size()));
        }
    }
    let table = Toc::parse(&toc_bytes(&streams))?;
    let path = root.join("gf2/level.toc");
    fs::write(&path, table.to_bytes()?).map_err(|e| Error::io(&path, e))?;
    Ok(())
}

// [`SOUND`] is also the stream [`write_sound`] writes (in a game folder of
// its own): a speech bank (`smb`), the speech event table (`get`), the
// audio configuration (`auc`) and a mixer snapshot (`mix`), in this order.
/// The speech file of the archive of [`write_sound`]: half a second at
/// 32 kHz with subtitles (`EN`: "Hello there.").
pub const SPEECH_ENTRY: &str = "audiostreams\\d_one\\d_one.exa.snu";
/// The streamed sound without subtitles of the archive of [`write_sound`].
pub const MUSIC_ENTRY: &str = "audiostreams\\music\\theme.exa.snu";
/// The speech event with a record in the table of [`write_sound`].
pub const SPEECH_EVENT: &str = "F2F_HELLO";
/// The mixer snapshot of [`write_sound`]: one channel, `DIALOG` at 0.5.
pub const MIX_NAME: &str = "occlusion.mix";

/// A tone of `seconds` at `rate`, mono.
pub fn tone(seconds: f64, rate: u32) -> crate::resource::video::input::Pcm {
    let n = (seconds * f64::from(rate)) as usize;
    crate::resource::video::input::Pcm {
        channels: 1,
        sample_rate: rate,
        samples: (0..n)
            .map(|i| ((i as f64 * 0.3).sin() * 12_000.0) as i16)
            .collect(),
    }
}

/// Adds sound to the miniature game of [`write_game`]: the archive
/// `GODFATH0.viv` with [`SPEECH_ENTRY`] and [`MUSIC_ENTRY`], and the stream
/// [`SOUND`] with a speech bank of one entry (the speech file), an event
/// table with [`SPEECH_EVENT`], an audio configuration with the categories
/// `DIALOG` and `CHATTER` and the mix [`MIX_NAME`]; the table of contents
/// lists every stream of the game written so far.
pub fn write_sound(root: &Path) -> Result<()> {
    use crate::resource::auc::{AudioConfig, BankPool, Category, Duck};
    use crate::resource::audio_encode::{SampleSpec, build_snu};
    use crate::resource::get::{SpeechEvent, SpeechEventTable};
    use crate::resource::mix::{Mix, MixChannel};
    use crate::resource::smb::{self, SpeechBank, SpeechBankEntry};
    use crate::resource::speech;

    let spec = |rate| SampleSpec {
        channels: 1,
        sample_rate: rate,
        kind: 1,
        loop_start: None,
    };
    let speech_file = build_snu(&tone(0.5, 32_000), &spec(32_000), None)?;
    let table = speech::new_table("d_one", &[("EN".to_owned(), "Hello there.".to_owned())])?;
    let speech_file = speech::attach_subtitles(&speech_file, &table)?;
    let music = build_snu(&tone(1.0, 44_100), &spec(44_100), None)?;
    let archive = crate::container::big::build_archive(&[
        (SPEECH_ENTRY.to_owned(), speech_file),
        (MUSIC_ENTRY.to_owned(), music),
    ])?;
    let path = root.join("GODFATH0.viv");
    fs::write(&path, archive).map_err(|e| Error::io(&path, e))?;

    let bank = SpeechBank {
        version: smb::VERSION,
        entries: vec![SpeechBankEntry {
            tag: smb::ENTRY_TAG,
            flags: 0x49,
            id: [0x0900_0001; 4],
            reserved: 0,
            settings: [3.0, 45.0, 0.0, 0.0, 0.056, 1.219],
            level: 80,
            category: crate::hash::string_id("CHATTER"),
            category2: crate::hash::string_id("DIALOG"),
            duck: 0,
            file: "d_one.exa".into(),
            extra: 0,
            name_hash: smb::name_hash("d_one.exa"),
        }],
    };
    let mut events = SpeechEventTable {
        version: 3,
        events: Vec::new(),
    };
    events.insert(SpeechEvent::new(SPEECH_EVENT));
    let category = |name: &str, parent: &str| Category {
        name: name.into(),
        second: String::new(),
        parent: parent.into(),
        value: 0,
    };
    let config = AudioConfig {
        version: crate::resource::auc::VERSION,
        categories: vec![category("DIALOG", "DIALOG"), category("CHATTER", "DIALOG")],
        pools: vec![BankPool {
            name: "audio_bank_00".into(),
            size: 1536,
            kind: 1,
        }],
        ducks: vec![Duck {
            levels: [95, 50],
            filler: *b"rsion='1",
            name: "WEAPON_DUCK".into(),
            mix: "combine_weapon_duck.mix".into(),
        }],
        chains: 0,
        tail: Vec::new(),
    };
    let mix = Mix {
        stamp: 0x7C90_EE18,
        name: MIX_NAME.into(),
        version: crate::resource::mix::VERSION,
        flags: 0,
        channels: vec![MixChannel {
            category: crate::hash::string_id("DIALOG"),
            levels: [-1.0, -1.0, 1.0, 0.5, 0.0, -1.0, 0.25, 0.25],
            frequency: 6000,
        }],
    };
    let mut stream = StreamWriter::new(&FileHeader::GF2_PC, Endian::Little);
    for (tag, id, data) in [
        (&b"smb"[..], 0x51, bank.to_bytes()?),
        (b"get", 0x52, events.to_bytes()?),
        (b"auc", 0x53, config.to_bytes()?),
        (b"mix", 0x54, mix.to_bytes()?),
    ] {
        stream.push_resource(&header(tag, [id; 4]), &data, Storage::Raw)?;
    }
    let path = root.join(format!("{SOUND}.str"));
    fs::write(&path, stream.finish()).map_err(|e| Error::io(&path, e))?;
    let mut streams = Vec::new();
    for rel in [LEVEL, TEXT, NAV, GLOBALS, CUTSCENE, SOUND, "gf2/import"] {
        let path = root.join(format!("{rel}.str"));
        if let Ok(data) = fs::read(&path) {
            streams.push((rel, StreamLayout::parse(&data)?.total_data_size()));
        }
    }
    let table = Toc::parse(&toc_bytes(&streams))?;
    let path = root.join("gf2/level.toc");
    fs::write(&path, table.to_bytes()?).map_err(|e| Error::io(&path, e))?;
    Ok(())
}

/// Rewrites the table of contents to list every stream of the miniature
/// game written so far.
pub(crate) fn rewrite_toc(root: &Path) -> Result<()> {
    let mut streams = Vec::new();
    for rel in [
        LEVEL,
        TEXT,
        NAV,
        GLOBALS,
        CUTSCENE,
        SOUND,
        CITY,
        "gf2/import",
    ] {
        let path = root.join(format!("{rel}.str"));
        if let Ok(data) = fs::read(&path) {
            streams.push((rel, StreamLayout::parse(&data)?.total_data_size()));
        }
    }
    let table = Toc::parse(&toc_bytes(&streams))?;
    let path = root.join("gf2/level.toc");
    fs::write(&path, table.to_bytes()?).map_err(|e| Error::io(&path, e))
}

/// Adds to [`GLOBALS`] (after [`write_extra_streams`]) the SimGroup the
/// curated game parameters name (`gf2/globals_global:simgroup:00000000`)
/// with the four pistols of `weapons.pistol.damage` as `Gun` objects:
/// damage 25, 26, 27 and 28 (attribute 6), clip size 8 (attribute 7); and
/// the resources of the incomes and prices: `push_economy`.
pub fn write_tunable_globals(root: &Path) -> Result<()> {
    use crate::resource::simgroup::{Guid, SimGroup, Value};
    let path = root.join(format!("{GLOBALS}.str"));
    let old = fs::read(&path).map_err(|e| Error::io(&path, e))?;
    let layout = StreamLayout::parse(&old)?;
    let mut stream = StreamWriter::new(&FileHeader::GF2_PC, Endian::Little);
    for (index, resource) in layout.resources.iter().enumerate() {
        stream.push_resource(
            &resource.header,
            &layout.resource_data(&old, index)?,
            Storage::RefPack,
        )?;
    }
    let pistols = crate::tunables::by_id("weapons.pistol.damage")?;
    let gun = pistols.class;
    let mut group = SimGroup::empty();
    for (n, text) in pistols.objects.iter().enumerate() {
        let mut guid = [0u8; 16];
        for (i, byte) in guid.iter_mut().enumerate() {
            *byte = u8::from_str_radix(&text[2 * i..2 * i + 2], 16)
                .map_err(|_| Error::InvalidArgument(format!("bad GUID {text}")))?;
        }
        let o = group.push_object(gun, Guid(guid), &[(gun, 100)])?;
        group.set_class_attr(o, gun, 6, Some(Value::Float(25.0 + n as f32)))?;
        group.set_class_attr(o, gun, 7, Some(Value::Int(8)))?;
    }
    stream.push_resource(
        &header(b"simgroup", [0; 4]),
        &group.encode(),
        Storage::RefPack,
    )?;
    push_economy(&mut stream)?;
    fs::write(&path, stream.finish()).map_err(|e| Error::io(&path, e))?;
    rewrite_toc(root)
}

/// Number of the racket of the miniature strategy table ([`push_economy`]).
pub const RACKET: i32 = 115;
/// Number of its business outside of the crime rings.
pub const FRONT: i32 = 15;

/// Number of a venue that is not in the strategy table.
pub const PLAIN_VENUE: i32 = 300;

/// The table of the strategy game (`trb`): the Corleone family, racket
/// [`RACKET`] (income 550) and business [`FRONT`] (income 340) of Carmine
/// Rosato, crime rings 4 (one racket) and 3; and a `score` document with the
/// price of a bribe (250) and of the first Heart skill (1000); and a venue
/// table with the two and venue [`PLAIN_VENUE`], which has no such settings.
fn push_economy(stream: &mut StreamWriter) -> Result<()> {
    use crate::resource::trb::{Row, Section, TrbTable, VenueRow};
    let row = |section: Section, first: u32| {
        let mut words = vec![0; section.row_size() / 4];
        words[0] = first;
        Row(words)
    };
    let mut table = TrbTable {
        version: 20,
        families: vec![row(Section::Family, sdbm(b"corleone"))],
        rackets: Vec::new(),
        fronts: Vec::new(),
        rings: vec![row(Section::Ring, 4), row(Section::Ring, 3)],
        globals: vec![40.0, 18.0],
    };
    let racket = VenueRow {
        id: RACKET,
        income: 550,
        ring: Some(4),
        owner: sdbm(b"rosato_carmine"),
        city: sdbm(b"newyork"),
        guards: 3,
        max_guards: 10,
        placed_guards: 7,
        neighbours: [7, 16, 114],
        extra: 0,
        weight: 1.0,
    };
    table.put_venue(&racket);
    table.put_venue(&VenueRow {
        id: FRONT,
        income: 340,
        ring: None,
        extra: 0.05f32.to_bits(),
        ..racket
    });
    table.recount_rings();
    let score = crate::resource::score::sample(&[
        ("POLICE_BRIBE_AMOUNT_COST", 250.0),
        ("SCORE_UPGRADE_COST_HEART_LEVEL_1", 1000.0),
    ]);
    let venues = [(RACKET, 1), (FRONT, 0), (PLAIN_VENUE, 9)].map(|(id, kind)| {
        crate::resource::bricknmortar::Venue {
            guid: format!("931bc932{id:08x}52454953444f5246"),
            owner: sdbm(b"rosato_carmine"),
            id,
            city: sdbm(b"newyork"),
            flags: 0,
            kind,
            unknown_24: 0,
            unknown_28: 20,
            position: [1.0, 2.0, 3.0],
            point_b: [0.0; 3],
            point_c: [0.0; 3],
            values: [8.0, 22.0],
            effects: Default::default(),
        }
    });
    let venues = crate::resource::bricknmortar::VenueTable {
        venues: venues.to_vec(),
    };
    for (tag, id, data) in [
        (&b"bricknmortarres"[..], 0, venues.to_bytes()?),
        (&b"trb"[..], 0x391d_7b47, table.to_bytes()?),
        (&b"score"[..], 0x84b3_3acd, score),
    ] {
        stream.push_resource(&header(tag, [id; 4]), &data, Storage::RefPack)?;
    }
    Ok(())
}

/// The root stream of a city, added by [`write_city`]: a variable dictionary
/// (resource 0) and a SimGroup with two checkpoints, 104 and 109 (resource 1).
pub const CITY: &str = "gf2/queens";
/// GUID of the pistol [`write_city`] puts into [`GLOBALS`]: the one of the
/// game that missions hand out.
pub const PISTOL_GUID: &str = crate::mission::WEAPONS[0].0;

/// Adds what a mission needs to the miniature game (after
/// [`write_languages`] and [`write_extra_streams`]): [`CITY`], and a SimGroup
/// with the `Item` of money and a pistol in [`GLOBALS`].
pub fn write_city(root: &Path) -> Result<()> {
    use crate::hash::string_id;
    use crate::resource::simgroup::{Guid, SimGroup, Value};
    use crate::resource::variabledictionary::{VERSION, VariableDictionary};
    let mut dict = VariableDictionary {
        version: VERSION,
        variables: Vec::new(),
    };
    dict.insert("queens_visited", 0x1234_5678, 1, 0)?;
    let mut city = SimGroup::empty();
    let class = string_id("Checkpoint");
    let layout = crate::logic_graph::LogicSchema::gf2()
        .layout(class)
        .ok_or_else(|| Error::InvalidArgument("no layout of Checkpoint".into()))?;
    for (n, number) in [104, 109].into_iter().enumerate() {
        let mut guid = *b"0CHECKPOINTTESTS";
        guid[0] += n as u8;
        let o = city.push_object(class, Guid(guid), layout)?;
        let set = |city: &mut SimGroup, index, value| {
            city.set_class_attr(o, class, index, Some(value))
                .map(|_| ())
        };
        set(&mut city, 0, Value::String(format!("Story {number}")))?;
        set(&mut city, 1, Value::Int(number))?;
        set(&mut city, 3, Value::Int(4 + n as i32))?;
        for (index, what) in [
            (7, "load"),
            (8, "loaded"),
            (9, "started"),
            (10, "restarted"),
        ] {
            let message = format!("checkpoint_{number}_{what}");
            set(&mut city, index, Value::String(message))?;
        }
    }
    let mut stream = StreamWriter::new(&FileHeader::GF2_PC, Endian::Little);
    stream.push_resource(
        &header(b"variabledictionary", [0, 0, 0, 5]),
        &dict.encode(),
        Storage::RefPack,
    )?;
    stream.push_resource(
        &header(b"simgroup", [0; 4]),
        &city.encode(),
        Storage::RefPack,
    )?;
    let path = root.join(format!("{CITY}.str"));
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| Error::io(parent, e))?;
    }
    fs::write(&path, stream.finish()).map_err(|e| Error::io(&path, e))?;

    let path = root.join(format!("{GLOBALS}.str"));
    let old = fs::read(&path).map_err(|e| Error::io(&path, e))?;
    let layout = StreamLayout::parse(&old)?;
    let mut stream = StreamWriter::new(&FileHeader::GF2_PC, Endian::Little);
    for (index, resource) in layout.resources.iter().enumerate() {
        stream.push_resource(
            &resource.header,
            &layout.resource_data(&old, index)?,
            Storage::RefPack,
        )?;
    }
    let mut items = SimGroup::empty();
    let (item, gun) = (string_id("Item"), string_id("Gun"));
    let cash = items.push_object(item, Guid(*b"CASHITEMTESTTEST"), &[(item, 15)])?;
    items.set_class_attr(cash, item, 0, Some(Value::String("Cash".into())))?;
    items.set_class_attr(cash, item, 4, Some(Value::Int(100)))?;
    items.push_object(gun, crate::mission::parse_guid(PISTOL_GUID)?, &[(gun, 100)])?;
    stream.push_resource(
        &header(b"simgroup", [0x62; 4]),
        &items.encode(),
        Storage::RefPack,
    )?;
    fs::write(&path, stream.finish()).map_err(|e| Error::io(&path, e))?;
    rewrite_toc(root)
}

/// Designer names of the characters added by [`write_characters`]: a recruit
/// of the player's family, a soldier and a citizen.
pub const CHARACTERS: [&str; 3] = ["NPC_CRW_0001", "NPC_CCR_0001", "NPC_LWD_0001"];

/// Adds to [`GLOBALS`] (after [`write_extra_streams`] and before
/// [`write_town`], which lists the streams again) what new characters
/// are made after: a parts database `player` (sets `guy`, with a preset of
/// the items `plain` and `fancy`, and `mobface`, which uses the same preset)
/// and a SimGroup with the templates [`CHARACTERS`], their `SimNpc` objects,
/// a level-1 pistol and the items "Cash" and "Health Pack".
///
/// The stream also gets the interface files `shared` and `hud` with the
/// portrait of the first one ([`portraits`]).
pub fn write_characters(root: &Path) -> Result<()> {
    use crate::logic_graph::LogicSchema;
    use crate::npc::{HEALTH_PACK, class};
    use crate::resource::partsdb::{MaterialSwap, PresetItem};
    use crate::resource::simgroup::{Guid, SimGroup, Value};
    let path = root.join(format!("{GLOBALS}.str"));
    let old = fs::read(&path).map_err(|e| Error::io(&path, e))?;
    let layout = StreamLayout::parse(&old)?;
    let mut stream = StreamWriter::new(&FileHeader::GF2_PC, Endian::Little);
    for (index, resource) in layout.resources.iter().enumerate() {
        stream.push_resource(
            &resource.header,
            &layout.resource_data(&old, index)?,
            Storage::RefPack,
        )?;
    }

    let mut db = parts_db();
    db.name = "player".into();
    let swap = |from, to| MaterialSwap {
        from: Hash32(from),
        to: Hash32(to),
        damaged: Hash32(0),
    };
    db.presets[0].name = "guy".into();
    db.presets[0].items = [("plain", 0x10), ("fancy", 0x20)]
        .map(|(name, to)| PresetItem {
            name: name.into(),
            blender: None,
            swaps: (1..=4).map(|k| swap(k, to + k)).collect(),
        })
        .to_vec();
    db.sets[0].name = "guy".into();
    db.sets[0].presets[0].items = vec![0, 1];
    // No part without a mesh of the game.
    db.sets[0].choices[0].variants = vec![2];
    db.variants[2].name = "bald".into();
    db.variants[2].parts = vec![0];
    db.parts[1].models = [Hash32(MESH_ID), Hash32(0), Hash32(0), Hash32(0), Hash32(0)];
    db.sets[0].choices.truncate(1);
    let mut portrait = db.sets[0].clone();
    portrait.name = "mobface".into();
    db.sets.push(portrait);
    stream.push_resource(
        &header(b"partsdb", [0x62; 4]),
        &db.encode()?,
        Storage::RefPack,
    )?;

    let schema = LogicSchema::gf2();
    let mut group = SimGroup::empty();
    let add = |group: &mut SimGroup, class: u32, guid: Guid| {
        let layout = schema.layout(class).ok_or_else(|| {
            Error::InvalidArgument(format!("the schema has no layout of class {class:08x}"))
        })?;
        group.push_object(class, guid, layout)
    };
    let text = |s: &str| Some(Value::String(s.into()));
    let pistol = crate::tunables::by_id("weapons.pistol.damage")?.objects[0].parse::<Guid>()?;
    for (k, name) in CHARACTERS.iter().enumerate() {
        let mut guid = *b"\0NPCTEMPLATE\0TST";
        guid[0] = k as u8 + 1;
        let npc = add(&mut group, class::COMMON_NPC, Guid(guid))?;
        for (packet, index, value) in [
            (class::NPC, 2, text(name)),
            (class::NPC, 18, Some(Value::Hash(Hash32(1)))),
            (class::PARTED, 0, text("guy")),
            (class::PARTED, 1, text("plain")),
            (class::PARTED, 2, text("guy")),
            (class::HEALTH, 0, Some(Value::Float(2000.0))),
            (class::CREW, 0, Some(Value::Int(0x105))),
        ] {
            group.set_class_attr(npc, packet, index, value)?;
        }
        let mut sim_guid = *b"\0SIMNPC\0\0\0\0\0\0TST";
        sim_guid[0] = k as u8 + 1;
        let sim = add(&mut group, class::SIM_NPC, Guid(sim_guid))?;
        group.set_class_attr(sim, class::SIM_NPC, 1, Some(Value::Guid(Guid(guid))))?;
        group.set_class_attr(sim, class::SIM_NPC, 0, Some(Value::Int(3)))?;
    }
    let gun = add(&mut group, class::GUN, pistol)?;
    group.set_class_attr(gun, class::ITEM, 0, text("weapon_pistol_level_01"))?;
    for (guid, name) in [(crate::npc::CASH, "Cash"), (HEALTH_PACK, "Health Pack")] {
        let item = add(&mut group, class::ITEM, guid.parse()?)?;
        group.set_class_attr(item, class::ITEM, 0, text(name))?;
        group.set_class_attr(item, class::ITEM, 4, Some(Value::Int(100)))?;
    }
    stream.push_resource(
        &header(b"simgroup", [0x63; 4]),
        &group.encode(),
        Storage::RefPack,
    )?;
    let whole: &[_] = &[[0.0, 0.0, 256.0, 332.0]];
    let halves: &[_] = &[[20.0, 0.0, 40.0, 40.0], [0.0, 0.0, 20.0, 40.0]];
    for (id, title, places) in [(0x64, "shared", whole), (0x65, "hud", halves)] {
        stream.push_resource(
            &header(b"apx", [id; 4]),
            &portraits(title, places)?.to_bytes()?,
            Storage::RefPack,
        )?;
    }
    fs::write(&path, stream.finish()).map_err(|e| Error::io(&path, e))?;
    rewrite_toc(root)
}

/// The label of the portrait of [`CHARACTERS`]: their names' texts have the
/// hash 1.
pub const PORTRAIT: &str = "p1";

/// An interface file with a clip of portraits per place of `places` (left,
/// top, right, bottom), each with two frames: one without a name, and that of
/// [`PORTRAIT`]. It has two embedded textures, `1` and `2`, and the text
/// reference `$menu_start`.
pub fn portraits(title: &str, places: &[[f32; 4]]) -> Result<crate::resource::apx::AptFile> {
    use crate::resource::apx::{AptFile, Block};
    use crate::resource::tg4::{self, Param, ParamValue};
    const SIGNATURE: u32 = 0x0987_6543;
    let mut movie = b"Apt Data:6\x1a\0".to_vec();
    let push = |movie: &mut Vec<u8>, words: &[u32]| -> u32 {
        movie.resize(movie.len().next_multiple_of(4), 0);
        let at = movie.len() as u32;
        movie.extend(words.iter().flat_map(|w| w.to_le_bytes()));
        at
    };
    let name = push(&mut movie, &[]);
    movie.extend_from_slice(PORTRAIT.as_bytes());
    movie.push(0);
    let mut characters = vec![0];
    let mut geometry = Vec::new();
    for bounds in places {
        let id = characters.len() as u32;
        let [l, t, r, b] = bounds.map(f32::to_bits);
        characters.push(push(&mut movie, &[1, SIGNATURE, l, t, r, b, id]));
        let half = 0.5f32.to_bits();
        let one = 1f32.to_bits();
        let mut record = vec![id, 0x68, 0x60, half, half, half, one];
        record.extend([(1.0 / 256f32).to_bits(), 0, 0, one]);
        record.extend([0, (1.0 / 332f32).to_bits(), 0, one]);
        record.extend([1, 0, 4, r, b, l, b, r, t, l, t]);
        geometry.extend(record.iter().flat_map(|w| w.to_le_bytes()));
        let mut frames = Vec::new();
        for frame in 0..2u32 {
            let stop = push(&mut movie, &[7]);
            let mut items = vec![push(&mut movie, &[1, stop])];
            if frame == 1 {
                items.push(push(&mut movie, &[2, name, 0x70000, frame]));
            }
            let flags = if frame == 0 { 6 } else { 3 };
            let tint = u32::MAX;
            items.push(push(
                &mut movie,
                &[
                    3, flags, 1, id, one, 0, 0, one, 0, 0, tint, 0, 0, 0, tint, 0,
                ],
            ));
            let at = push(&mut movie, &items);
            frames.extend([items.len() as u32, at]);
        }
        let at = push(&mut movie, &frames);
        characters.push(push(&mut movie, &[5, SIGNATURE, 2, at, 0]));
    }
    let frames = push(&mut movie, &[0, 0]);
    let count = characters.len() as u32;
    let list = movie.len() as u32 + 60;
    let root = push(
        &mut movie,
        &[
            9, SIGNATURE, 1, frames, 0, count, list, 640, 480, 83, 0, 0, 0, 0, 0,
        ],
    );
    characters[0] = root;
    push(&mut movie, &characters);
    let mut constants = b"Apt constant file\x1a\0\0".to_vec();
    constants.extend([root, 0, 32].iter().flat_map(|w: &u32| w.to_le_bytes()));
    constants.extend_from_slice(b"\0$menu_start\0");
    let package = format!("ui_{title}");
    let headers: Vec<Tg4Header> = (1..=2)
        .map(|n: u32| Tg4Header {
            version: 3,
            budget_hash: 0x27FF_46B0,
            package: package.clone(),
            name_hash: crate::hash::crc32(format!("{package}{n}").as_bytes()),
            name: n.to_string(),
            data_size: 64,
            width: 8,
            height: 8,
            padding: 0,
            surface_count: 1,
            params: vec![
                Param {
                    name_hash: tg4::PARAM_FORMAT,
                    value: ParamValue::Str("DXT5".into()),
                },
                Param {
                    name_hash: tg4::PARAM_DATA_SIZE,
                    value: ParamValue::Int(64),
                },
            ],
        })
        .collect();
    let block = |tag: &[u8; 4], data: Vec<u8>| Block { tag: *tag, data };
    let mut title = title.as_bytes().to_vec();
    title.push(0);
    let mut file = AptFile {
        blocks: vec![
            block(b"titl", title),
            block(b"apti", movie),
            block(b"cons", constants),
            block(b"rubi", geometry),
            block(b"tx4h", tg4::set_to_bytes(&headers)?),
            block(b"tx4t", vec![0x11; 64]),
            block(b"tx4t", vec![0x22; 64]),
        ],
    };
    file.align_blocks();
    Ok(file)
}

/// Adds to [`GLOBALS`] (after [`write_characters`] and before
/// [`write_town`]) what actors of new cut-scenes need: the bank of the moves
/// people share with the looping clip `idle` of four frames, a speech bank
/// of one entry, and the rig of [`LEVEL`] as that of every character.
pub fn write_cast(root: &Path) -> Result<()> {
    use crate::npc::class;
    use crate::resource::anim::BoneTrack;
    use crate::resource::anim_encode::{EncodeOptions, encode_clip};
    use crate::resource::anim_graph::sample_bank;
    use crate::resource::anim_image::{Block, ClipImage};
    use crate::resource::simgroup::{Guid, SimGroup, Value};
    let frames = 4;
    let track = BoneTrack {
        bone: 1,
        rotations: (0..frames)
            .map(|f| {
                let (s, c) = (0.1 * f as f32).sin_cos();
                [0.0, 0.0, s, c]
            })
            .collect(),
        translations: vec![[0.0, 1.0, 0.0]; frames],
    };
    let encoded = encode_clip(&[track], frames, &EncodeOptions::default())?;
    let mut bank = sample_bank();
    bank.entries.clear();
    bank.clips.clear();
    bank.graph = Block::default();
    bank.node_count = 0;
    let record = ClipImage::new_record(sdbm(b"idle"), 0, 0xBEEF, encoded.format);
    let clip = bank.add_clip(record, &encoded)?;
    bank.clips[clip].set_looping(true);
    bank.add_entry(
        "idle",
        clip,
        0,
        crate::resource::anim_image::SHARED_PROPORTIONS,
    )?;

    let path = root.join(format!("{GLOBALS}.str"));
    let old = fs::read(&path).map_err(|e| Error::io(&path, e))?;
    let layout = StreamLayout::parse(&old)?;
    let mut stream = StreamWriter::new(&FileHeader::GF2_PC, Endian::Little);
    for (index, resource) in layout.resources.iter().enumerate() {
        let mut data = layout.resource_data(&old, index)?.to_vec();
        if resource.header.type_id == sdbm(b"simgroup") {
            let mut group = SimGroup::parse(&data)?;
            for o in 0..group.objects.len() {
                if group.objects[o].class == class::COMMON_NPC {
                    let rig = Value::Guid(Guid(crate::create::guid_bytes(&[8; 4])));
                    group.set_class_attr(o, sdbm(b"animated"), 2, Some(rig))?;
                }
            }
            data = group.encode();
        }
        stream.push_resource(&resource.header, &data, Storage::RefPack)?;
    }
    stream.push_resource(
        &header(b"bnk", [0xC0E2_841D; 4]),
        &bank.encode()?,
        Storage::RefPack,
    )?;
    fs::write(&path, stream.finish()).map_err(|e| Error::io(&path, e))?;
    rewrite_toc(root)
}

/// The stream of sound, animation and interface data added by
/// [`write_sound_stream`]; its resources are in the order of the constants
/// below.
pub const SOUND: &str = "gf2/sound";
/// The chatter set of the one speaker: event `F2F_HELLO` with one line.
pub const SOUND_CHV: usize = 0;
/// The speech bank with the entry of that line (`d_one.exa`).
pub const SOUND_SMB: usize = 1;
/// The speech event table with the record of `F2F_HELLO`.
pub const SOUND_GET: usize = 2;
/// The audio configuration: categories DIALOG and CHATTER.
pub const SOUND_AUC: usize = 3;
/// The mixer snapshot `occlusion.mix` with channels CHATTER and DIALOG.
pub const SOUND_MIX: usize = 4;
/// A sound bank of two emitters, `a.emx` (two variations) and `b.emx`.
pub const SOUND_SBK: usize = 5;
/// An animation bank of two clips (hashes 0x10 and 0x20; the first has a
/// `footstep` event) and the entry `idle`: a sequence of a random choice of
/// the two.
pub const SOUND_BNK: usize = 6;
/// An interface file `hud` with a movie that names `$menu_start`, and constants.
pub const SOUND_APX: usize = 7;

/// Adds the stream [`SOUND`] to the miniature game (after [`write_game`]).
pub fn write_sound_stream(root: &Path) -> Result<()> {
    use crate::hash::string_id;
    use crate::resource::apx::{AptFile, Block};
    use crate::resource::chv::ChatterSet;
    use crate::resource::get::{SpeechEvent, SpeechEventTable};
    use crate::resource::mix::{Mix, MixChannel};
    use crate::resource::smb::{ENTRY_TAG, SpeechBank, SpeechBankEntry, VERSION, name_hash};
    let sound = 0x0900_0001;
    let mut set = ChatterSet {
        version: 3,
        events: Vec::new(),
    };
    set.add_line("F2F_HELLO", sound, string_id("one"), 1.0)?;
    let bank = SpeechBank {
        version: VERSION,
        entries: vec![SpeechBankEntry {
            tag: ENTRY_TAG,
            flags: 0x49,
            id: [sound; 4],
            reserved: 0,
            settings: [3.0, 45.0, 0.0, 0.0, 0.056, 1.219],
            level: 80,
            category: string_id("CHATTER"),
            category2: 0x3504_8678,
            duck: 0,
            file: "d_one.exa".into(),
            extra: 0,
            name_hash: name_hash("d_one.exa"),
        }],
    };
    let mut events = SpeechEventTable {
        version: 3,
        events: Vec::new(),
    };
    events.insert(SpeechEvent::new("F2F_HELLO"));
    let channel = |name: &str, volume: f32| MixChannel {
        category: string_id(name),
        levels: [-1.0, -1.0, 1.0, volume, 0.0, -1.0, 2.0, 2.0],
        frequency: 6000,
    };
    let mix = Mix {
        stamp: 0x7C90_EE18,
        name: "occlusion.mix".into(),
        version: crate::resource::mix::VERSION,
        flags: 0,
        channels: vec![channel("CHATTER", 0.6), channel("DIALOG", 0.6)],
    };
    let block = |tag: &[u8; 4], data: &[u8]| Block {
        tag: *tag,
        data: data.to_vec(),
    };
    let mut apx = AptFile {
        blocks: vec![
            block(b"titl", b"hud\0"),
            block(b"apti", b"Apt Data:\x1a\0$menu_start\0\0\0\0\0"),
            block(b"cons", b"Apt constant file\x1a\0"),
        ],
    };
    apx.align_blocks();
    let mut animations = crate::resource::anim_graph::sample_bank();
    animations.set_events(
        0,
        &[crate::resource::anim::ClipEvent {
            frame: 1.0,
            name: "footstep".into(),
            signature: 0x0300_0000,
            args: vec![
                crate::resource::anim::EventArg::Text("step.emx".into()),
                crate::resource::anim::EventArg::Int(3),
            ],
        }],
    )?;
    let mut stream = StreamWriter::new(&FileHeader::GF2_PC, Endian::Little);
    for (tag, id, data) in [
        (&b"chv"[..], 0x18C7_062Eu32, set.to_bytes()?),
        (b"smb", 0x51, bank.to_bytes()?),
        (b"get", 0x52, events.to_bytes()?),
        (b"auc", 0x53, crate::resource::auc::sample().to_bytes()?),
        (b"mix", 0x54, mix.to_bytes()?),
        (
            b"sbk",
            0x55,
            crate::resource::sbk::samples::bank().to_bytes(),
        ),
        (b"bnk", 0x56, animations.encode()?),
        (b"apx", 0x57, apx.to_bytes()?),
    ] {
        stream.push_resource(&header(tag, [id; 4]), &data, Storage::Raw)?;
    }
    let path = root.join(format!("{SOUND}.str"));
    fs::write(&path, stream.finish()).map_err(|e| Error::io(&path, e))?;
    rewrite_toc(root)
}

/// Root stream of the level added by [`write_town`]: its world grid (`wgi`,
/// resource 0) has one cell, of [`YARD`].
pub const TOWN: &str = "gf2/town";
/// A zone of [`TOWN`], added by [`write_town`]: a crate (resources
/// [`YARD_MESH`], [`YARD_HKX`], [`YARD_MODEL`]) placed by the one object of
/// its SimGroup ([`YARD_SIMGROUP`]).
pub const YARD: &str = "gf2/town/yard";
pub const YARD_MESH: usize = 0;
pub const YARD_HKX: usize = 1;
pub const YARD_MODEL: usize = 2;
pub const YARD_SIMGROUP: usize = 3;
/// Id of the metamodel of the crate.
pub const CRATE_MODEL_ID: u32 = 0x7001_0001;
/// Id of the mesh of the crate.
pub const CRATE_MESH_ID: u32 = 0x7001_0002;
/// Where the crate stands.
pub const CRATE_POSITION: [f32; 3] = [4.0, 0.0, 6.0];

/// A metamodel with id `id` that shows mesh `mesh` and, with `hkx`, has
/// collision in the `hkx` resource of that id: two resource references, one
/// state and one `ModelPart` whose `Model` property is the mesh.
pub fn prop_metamodel(id: u32, mesh: u32, hkx: Option<u32>) -> Vec<u8> {
    const SIZE: usize = 0x240;
    const T0: u32 = 0x200;
    let mut d = vec![0u8; SIZE];
    let put = |d: &mut Vec<u8>, at: usize, v: u32| d[at..at + 4].copy_from_slice(&v.to_le_bytes());
    let put16 =
        |d: &mut Vec<u8>, at: usize, v: u16| d[at..at + 2].copy_from_slice(&v.to_le_bytes());
    put(&mut d, 0, crate::resource::metamodel::MAGIC);
    put(&mut d, 4, 14);
    put(&mut d, 8, SIZE as u32);
    for k in 0..4 {
        put(&mut d, 0x10 + 4 * k, id);
    }
    // Tables: resources, states, variables, properties, conditions, parts.
    let resources = if hkx.is_some() { 2 } else { 1 };
    for (i, (at, n)) in [
        (T0, resources),
        (0x88, 1),
        (0xB8, 1),
        (0xC4, 2),
        (0xF4, 1),
        (0x100, 1),
    ]
    .into_iter()
    .enumerate()
    {
        put(&mut d, 0x34 + 4 * i, at);
        put16(&mut d, 0x58 + 2 * i, n);
    }
    let strings = b"\0State\0S0\0health\0Model\0ModelPart\0CMD_LoadMatrix\0CSystemCommands\0P0\0";
    d[0x150..0x150 + strings.len()].copy_from_slice(strings);
    let s = |name: &str| {
        let pos = strings
            .windows(name.len() + 2)
            .position(|w| {
                w[0] == 0 && &w[1..=name.len()] == name.as_bytes() && w[name.len() + 1] == 0
            })
            .expect("a string of the table");
        0x151 + pos as u32
    };
    // Resource references: the GUID is the id four times, as in the game.
    let reference = |d: &mut Vec<u8>, at: usize, type_id: u32, id: u32| {
        put(d, at, 0x1234);
        put(d, at + 4, id);
        put(d, at + 8, type_id);
        for k in 0..4 {
            put(d, at + 0xC + 4 * k, id);
        }
    };
    reference(&mut d, T0 as usize, sdbm(b"mesh"), mesh);
    if let Some(hkx) = hkx {
        reference(
            &mut d,
            T0 as usize + 0x20,
            crate::resource::hkx::TYPE_HKX,
            hkx,
        );
    }
    // The state: property list at 0x130, part list at 0x134, conditions at 0x138.
    put(&mut d, 0x88, 0xFE60_4109);
    put(&mut d, 0x8C, s("State"));
    put(&mut d, 0x90, s("S0"));
    d[0x94..0xA4].copy_from_slice(b"\x01\x02\x03\x04\x05\x06\x07\x08MMOPTIMI");
    put(&mut d, 0xA4, 0x130);
    put16(&mut d, 0xA8, 1);
    put16(&mut d, 0xAA, 1);
    put(&mut d, 0xAC, 0x134);
    put(&mut d, 0xB0, 0x138);
    put16(&mut d, 0xB4, 1);
    put16(&mut d, 0xB6, 0);
    put(&mut d, 0xB8, s("health"));
    put(&mut d, 0xC0, 4);
    // Properties: a matrix (identity, at 0x1C0) and the mesh of the part.
    put(&mut d, 0xC4, 0x1C0);
    put(&mut d, 0xC8, s("CMD_LoadMatrix"));
    put(&mut d, 0xCC, s("CSystemCommands"));
    put(&mut d, 0xD0, 1);
    put(&mut d, 0xD8, 0x20);
    put(&mut d, 0xDC, T0);
    put(&mut d, 0xE0, s("Model"));
    put(&mut d, 0xE4, s("ModelPart"));
    put(&mut d, 0xE8, 1);
    put(&mut d, 0xF0, 0x10);
    put(&mut d, 0xF4, 50f32.to_bits());
    put(&mut d, 0xF8, 0xB8);
    put(&mut d, 0xFC, 3);
    put(&mut d, 0x104, s("ModelPart"));
    put(&mut d, 0x108, s("P0"));
    put(&mut d, 0x11C, 0x13C);
    put16(&mut d, 0x120, 1);
    put16(&mut d, 0x122, 2);
    put(&mut d, 0x130, 0xC4);
    put(&mut d, 0x134, 0x100);
    put(&mut d, 0x138, 0xF4);
    put(&mut d, 0x13C, 0xDC);
    for k in 0..4 {
        put(&mut d, 0x1C0 + 20 * k, 1f32.to_bits());
    }
    d
}

/// Adds a level to the miniature game of [`write_game`]: [`TOWN`] with a
/// world grid and its zone [`YARD`] with a crate that has a mesh, Havok
/// collision and a metamodel, placed by an object at [`CRATE_POSITION`].
/// Every stream of the miniature game goes into the table of contents.
pub fn write_town(root: &Path) -> Result<()> {
    write_town_inner(root, false)
}

/// The town with an active collision part, in addition to the HKX reference
/// present in the basic model import fixture. Walking needs both.
pub fn write_walkable_town(root: &Path) -> Result<()> {
    write_town_inner(root, true)
}

fn write_town_inner(root: &Path, walkable: bool) -> Result<()> {
    use crate::resource::hkx::collision::{self, CollisionKind, CollisionMesh};
    use crate::resource::simgroup::{CLASS_ENTITY, CLASS_SYSTEM_COMMANDS, Guid, SimGroup};
    use crate::resource::wgi::{self, NewCell, WorldGrid};
    let io = |path: &Path, e| Error::io(path, e);
    let yard_guid = *b"\x21\x22\x23\x24\x25\x26\x27\x28DOCTORTK";
    let mut grid = WorldGrid {
        streams: Vec::new(),
        cells: Vec::new(),
        pool: Vec::new(),
    };
    grid.add_cell(&NewCell {
        guid: yard_guid,
        box_min: [0.0, -1.0, 0.0],
        box_max: [20.0, 10.0, 20.0],
        kind: wgi::KIND_WORLD,
        flags: 0,
        lod_mask: wgi::lod::HIGH,
        name: None,
        needs: None,
    })?;
    let mut town = StreamWriter::new(&FileHeader::GF2_PC, Endian::Little);
    town.push_resource(
        &ResourceHeader {
            type_id: wgi::TYPE_WGI,
            ..header(b"wgi", [0x77; 4])
        },
        &grid.to_bytes()?,
        Storage::Raw,
    )?;
    let town = town.finish();

    let (mesh, volatile) = quad_mesh("crate", MATERIAL_NAME)?;
    let mut shape = CollisionMesh::default();
    shape.append(
        &[
            [0.0, 0.0, 0.0],
            [1.0, 0.0, 0.0],
            [0.0, 1.0, 0.0],
            [1.0, 1.0, 0.0],
            [0.0, 0.0, 1.0],
            [1.0, 0.0, 1.0],
            [0.0, 1.0, 1.0],
            [1.0, 1.0, 1.0],
        ],
        &[[0, 1, 2], [2, 1, 3], [4, 6, 5], [5, 6, 7]],
    );
    let (hkx, _) = collision::build(
        &shape,
        CollisionKind::Box,
        collision::DEFAULT_MATERIAL,
        "crate",
    )?;
    let hkx_id = 0x7001_0003;
    let mut group = SimGroup::empty();
    let object = group.push_object(
        CLASS_ENTITY,
        Guid(*b"\x31\x32\x33\x34\x35\x36\x37\x38DOCTORTK"),
        &[(CLASS_SYSTEM_COMMANDS, 4), (CLASS_ENTITY, 4)],
    )?;
    let mut matrix = [[0.0f32; 4]; 4];
    for (k, row) in matrix.iter_mut().enumerate() {
        row[k] = 1.0;
    }
    matrix[3][..3].copy_from_slice(&CRATE_POSITION);
    group.set_transform(object, matrix)?;
    group.set_model(object, Some(CRATE_MODEL_ID))?;
    let mut yard = StreamWriter::new(&FileHeader::GF2_PC, Endian::Little);
    yard.push_resource(
        &header(b"mesh", [CRATE_MESH_ID; 4]),
        &mesh,
        Storage::RefPack,
    )?;
    yard.push_resource(&header(b"hkx", [hkx_id; 4]), &hkx, Storage::RefPack)?;
    let mut model = prop_metamodel(CRATE_MODEL_ID, CRATE_MESH_ID, Some(hkx_id));
    if walkable {
        use crate::resource::metamodel::{MetaModel, PropValue};
        let mut mm = MetaModel::parse(&model)?;
        let mut part = mm.parts[0].clone();
        part.type_name = "CollisionHavok4Part".into();
        part.name = "Collision".into();
        let mut property = mm.properties[part.properties[0]].clone();
        property.class = part.type_name.clone();
        property.name = "CollisionModel".into();
        property.value = PropValue::Resource(1);
        part.properties = vec![mm.properties.len()];
        mm.properties.push(property);
        mm.states[0].parts.push(mm.parts.len());
        mm.parts.push(part);
        model = mm.encode()?;
    }
    yard.push_resource(
        &header(b"metamodel", [CRATE_MODEL_ID; 4]),
        &model,
        Storage::RefPack,
    )?;
    yard.push_resource(
        &header(b"simgroup", [0x72; 4]),
        &group.encode(),
        Storage::RefPack,
    )?;
    if !volatile.is_empty() {
        yard.push_resource(
            &header(b"meshvolatile", [!CRATE_MESH_ID; 4]),
            &volatile,
            Storage::Raw,
        )?;
    }
    let yard = yard.finish();

    fs::create_dir_all(root.join(TOWN)).map_err(|e| io(root, e))?;
    for (name, data) in [(TOWN, &town), (YARD, &yard)] {
        let path = root.join(format!("{name}.str"));
        fs::write(&path, data).map_err(|e| io(&path, e))?;
    }
    let mut listed = Vec::new();
    for name in [LEVEL, TEXT, NAV, GLOBALS, CUTSCENE, TOWN, YARD] {
        let path = root.join(format!("{name}.str"));
        if let Ok(data) = fs::read(&path) {
            listed.push((name, StreamLayout::parse(&data)?.total_data_size()));
        }
    }
    let table = Toc::parse(&toc_bytes(&listed))?;
    let path = root.join("gf2/level.toc");
    fs::write(&path, table.to_bytes()?).map_err(|e| io(&path, e))
}

/// The sound track of the cut-scene added by [`write_cutscene_sound`].
pub const CUTSCENE_SOUND: &str = "audiostreams\\igc99\\aud_igc99.exa.snu";

/// A streamed sound of three seconds whose subtitle table has two lines
/// (at 0.5 s for 0.4 s and at 1 s for 0.8 s) and whose sound data is `sound`.
pub fn cutscene_sound(sound: &[u8]) -> Vec<u8> {
    use crate::resource::tob::{Tob, TobEntry, TobGroup};
    let table = Tob {
        version: 1,
        movie_hash: sdbm(b"igc99"),
        groups: vec![TobGroup {
            name_hash: sdbm(b"subtitles"),
            name: Some("subtitles"),
            entries: vec![
                TobEntry {
                    string: 0x1111,
                    start_ms: 500,
                    duration_ms: 400,
                },
                TobEntry {
                    string: 0x2222,
                    start_ms: 1000,
                    duration_ms: 800,
                },
            ],
        }],
    }
    .to_bytes();
    let mut snu = vec![3u8, 4, 0, 2];
    snu.extend_from_slice(&3000u32.to_le_bytes());
    let blocks = (0x20 + table.len()).div_ceil(16) * 16;
    snu.extend_from_slice(&(blocks as u32).to_le_bytes());
    snu.resize(0x20, 0);
    snu.extend_from_slice(&table);
    snu.resize(blocks, 0);
    snu.extend_from_slice(sound);
    snu
}

/// Adds the archive `GODFATH1.viv` with the sound track of the cut-scene of
/// [`write_cutscene`]: [`cutscene_sound`] with the sound data `sound`.
pub fn write_cutscene_sound_with(root: &Path, sound: &[u8]) -> Result<()> {
    let archive = crate::container::big::build_archive(&[(
        CUTSCENE_SOUND.to_owned(),
        cutscene_sound(sound),
    )])?;
    let path = root.join("GODFATH1.viv");
    fs::write(&path, archive).map_err(|e| Error::io(&path, e))?;
    Ok(())
}

/// [`write_cutscene_sound_with`] the sound data `SOUND DATA`.
pub fn write_cutscene_sound(root: &Path) -> Result<()> {
    write_cutscene_sound_with(root, b"SOUND DATA")
}

/// The list of the radio of Miami in [`write_music`].
pub const RADIO_LIST: &str = "mus_radio_car_content_mia:radioPlaylists[1].day[1]";

/// Adds music to [`GLOBALS`] (after [`write_languages`] and
/// [`write_extra_streams`]): the script `mus_radio_car_content_mia` with one
/// station of two songs, the script `mus_underscore_content_mia` with places
/// where `song_one` may change, a bank of streamed sounds with the songs, a
/// subtitle table of the movie `fmv01`; and the archive `GODFATH0.viv` with
/// the songs: four channels of 1 and 2 s.
pub fn write_music(root: &Path) -> Result<()> {
    use crate::hash::string_id;
    use crate::resource::audio_encode::{SampleSpec, build_snu};
    use crate::resource::smb::{self, SpeechBank, SpeechBankEntry};
    use crate::resource::tob::{Tob, TobEntry, TobGroup};
    use crate::resource::video::input::Pcm;
    let mut files = Vec::new();
    let mut entries = Vec::new();
    for (name, seconds) in [("song_one", 1.0), ("song_two", 2.0)] {
        let mono = tone(seconds, 32_000);
        let pcm = Pcm {
            channels: 4,
            sample_rate: mono.sample_rate,
            samples: mono.samples.iter().flat_map(|&s| [s; 4]).collect(),
        };
        let spec = SampleSpec {
            channels: 4,
            sample_rate: 32_000,
            kind: 1,
            loop_start: None,
        };
        let entry = SpeechBankEntry {
            tag: smb::ENTRY_TAG,
            flags: 0x44,
            id: [string_id(name); 4],
            reserved: 0,
            settings: [2.0, 45.0, 0.0, 1.0, 0.0, -1.0],
            level: 90,
            category: string_id("MUSIC_RADIO"),
            category2: 0,
            duck: 0,
            file: format!("{name}.exa"),
            extra: 0,
            name_hash: smb::name_hash(&format!("{name}.exa")),
        };
        files.push((entry.stream_path(None), build_snu(&pcm, &spec, None)?));
        entries.push(entry);
    }
    let archive = crate::container::big::build_archive(&files)?;
    let path = root.join("GODFATH0.viv");
    fs::write(&path, archive).map_err(|e| Error::io(&path, e))?;
    let mut bank = SpeechBank {
        version: smb::VERSION,
        entries: Vec::new(),
    };
    for entry in entries {
        bank.insert(entry)?;
    }
    let radio = "radioPlaylists = {\n\t{ \"undefined\", day = { { { \"song_one\", 1000 }, \
                 { \"song_two\", 2000, 0.5 } } }, night = { { { \"song_two\", 2000 } } } }\n}\n";
    let fights = "cueMarkerList = {\n\tsong_one = { { 0, 250, 500, 1000 }, { 500 } }\n}\n";
    let script = |name: &str, text: &str| {
        crate::resource::lua::compile_for_game(
            text.as_bytes(),
            format!(r"@x:\assets\{name}.lua").as_bytes(),
        )
    };
    let subtitles = Tob {
        version: 1,
        movie_hash: sdbm(b"fmv01"),
        groups: vec![TobGroup {
            name_hash: sdbm(b"titles"),
            name: Some("titles"),
            entries: vec![TobEntry {
                string: 2,
                start_ms: 100,
                duration_ms: 200,
            }],
        }],
    };
    let path = root.join(format!("{GLOBALS}.str"));
    let old = fs::read(&path).map_err(|e| Error::io(&path, e))?;
    let layout = StreamLayout::parse(&old)?;
    let mut stream = StreamWriter::new(&FileHeader::GF2_PC, Endian::Little);
    for (i, r) in layout.resources.iter().enumerate() {
        stream.push_resource(&r.header, &layout.resource_data(&old, i)?, Storage::Raw)?;
    }
    for (tag, id, data) in [
        (
            &b"lua"[..],
            0x71,
            script("mus_radio_car_content_mia", radio)?,
        ),
        (b"lua", 0x72, script("mus_underscore_content_mia", fights)?),
        (b"smb", 0x73, bank.to_bytes()?),
        (b"tob", 0x74, subtitles.to_bytes()),
    ] {
        stream.push_resource(&header(tag, [id; 4]), &data, Storage::Raw)?;
    }
    fs::write(&path, stream.finish()).map_err(|e| Error::io(&path, e))?;
    rewrite_toc(root)
}

/// Adds the interface to [`GLOBALS`] (after [`write_extra_streams`]): the
/// movies `basescreen` (opens the screens `slct` and `hudd`), `hud`, `shared`
/// (a button) and a SimGroup with one hint (`UIHudTutorial`).
pub fn write_interface(root: &Path) -> Result<()> {
    use crate::resource::flash::Flash;
    use crate::resource::flash::ops::Edit;
    use crate::resource::simgroup::{Guid, SimGroup};
    let movie = |title: &str, edits: &str| -> Result<Vec<u8>> {
        let mut flash = Flash::empty(title, 1)?;
        let edits: Vec<Edit> = serde_json::from_str(edits)
            .map_err(|e| Error::InvalidArgument(format!("{title}: {e}")))?;
        for edit in &edits {
            flash.apply(edit, &mut |name| {
                Err(Error::InvalidArgument(format!("no picture {name}")))
            })?;
        }
        flash.to_bytes()
    };
    let movies = [
        movie(
            "basescreen",
            r#"[{"op": "script", "code": "var mFileMap = {};\nmFileMap.slct = { mFile: \"selectmenu\", mDepth: 20, mPause: true };\nmFileMap.hudd = { mFile: \"hud\", mDepth: 3, mPause: false };\nfunction ShowScreen(tag) { shown = tag; }\nfunction HideScreen(tag) { shown = \"\"; }\nfunction OpenScreen(tag) { ShowScreen(tag); }\nfunction CloseScreen(tag) { HideScreen(tag); }"}]"#,
        )?,
        movie(
            "hud",
            r#"[{"op": "clip", "export": "money", "at": {"name": "money", "x": 30, "y": 12}},
                {"op": "text", "at": {"clip": "money", "name": "value"}, "text": "$yes", "size": [80, 20]},
                {"op": "script", "code": "function ShowTutorial() { money._visible = true; }\nfunction UpdateMoneyValue(value) { money.value = value; }"}]"#,
        )?,
        movie(
            "shared",
            r##"[{"op": "clip", "export": "mc_button", "frames": 2},
                {"op": "box", "at": {"clip": "mc_button"}, "size": [92, 20], "colour": "#C06000"},
                {"op": "label", "clip": "mc_button", "name": "off"},
                {"op": "label", "clip": "mc_button", "frame": 2, "name": "on"}]"##,
        )?,
    ];
    let mut group = SimGroup::empty();
    group.push_object(
        0x3CA8_2421,
        Guid(*b"HUDTUTORIALSAMPL"),
        &[(0x8A15_7691, 1), (0xFFD2_E5B1, 1), (0x3CA8_2421, 5)],
    )?;
    let path = root.join(format!("{GLOBALS}.str"));
    let old = fs::read(&path).map_err(|e| Error::io(&path, e))?;
    let layout = StreamLayout::parse(&old)?;
    let mut stream = StreamWriter::new(&FileHeader::GF2_PC, Endian::Little);
    for (index, resource) in layout.resources.iter().enumerate() {
        let data = layout.resource_data(&old, index)?;
        stream.push_resource(&resource.header, &data, Storage::RefPack)?;
    }
    for (n, data) in movies.iter().enumerate() {
        let ids = [0x7100 + n as u32; 4];
        stream.push_resource(&header(b"apx", ids), data, Storage::RefPack)?;
    }
    let ids = [0x72; 4];
    stream.push_resource(&header(b"simgroup", ids), &group.encode(), Storage::RefPack)?;
    fs::write(&path, stream.finish()).map_err(|e| Error::io(&path, e))?;
    rewrite_toc(root)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::game::{GameAssets, GameInstance};

    #[test]
    fn the_mini_game_opens_and_its_model_finds_its_texture() {
        let dir = tempfile::tempdir().unwrap();
        write_game(dir.path()).unwrap();
        let game = std::sync::Arc::new(GameInstance::open(dir.path()).unwrap());
        let level = game.find_stream(LEVEL).unwrap();
        let (index, errors) = game.build_index(|_| {});
        assert!(errors.is_empty(), "{errors:?}");
        let mut assets = GameAssets::new(game.clone(), &index);
        let locator = crate::character::MeshLocator::new(&index);
        let meshes = crate::retexture::meshes_of(&game, &locator, (level, MESH)).unwrap();
        assert_eq!(meshes, [(level, MESH)]);
        let textures =
            crate::retexture::textures_of(&game, &index, &mut assets, &meshes, &Default::default())
                .unwrap();
        assert_eq!(textures.len(), 1);
        let t = &textures[0];
        assert_eq!(
            (t.hash, t.name.as_str(), t.size),
            (TEXTURE_HASH, "wall", (4, 4))
        );
        assert_eq!(t.role, crate::resource::material::TextureRole::Diffuse);
        assert_eq!(t.materials, [MATERIAL_NAME]);
        assert_eq!(t.copies, [(level, TEX_HEADER)]);
        assert_eq!(t.pairs(&game).unwrap()[0].1.data, TEX_DATA);
        let file = game.open_stream(level).unwrap();
        let db = PartsDb::parse(&file.resource_data(PARTSDB).unwrap()).unwrap();
        assert_eq!(db.parts[0].models[0], Hash32(MESH_ID));
    }

    #[test]
    fn the_triangles_import_over_the_mesh() {
        use crate::import::{gltf, model};
        let dir = tempfile::tempdir().unwrap();
        write_game(dir.path()).unwrap();
        let game = std::sync::Arc::new(GameInstance::open(dir.path()).unwrap());
        let level = game.find_stream(LEVEL).unwrap();
        let index = game.build_index(|_| {}).0;
        let mut assets = GameAssets::new(game.clone(), &index);
        let ws = crate::workspace::Workspace::for_game(&game, None).unwrap();
        for skinned in [false, true] {
            let glb = triangle_glb(2.0, "new_cloth", skinned);
            let parsed = gltf::read(&glb, None).unwrap();
            let options = model::ImportOptions {
                new_name: Some("outfit".into()),
                ..Default::default()
            };
            let plan = model::plan(
                &game,
                &ws,
                &index,
                &mut assets,
                level,
                MESH,
                &parsed,
                &options,
            )
            .unwrap();
            assert_eq!(plan.summary.skeleton.is_some(), skinned);
            assert_eq!(plan.mesh_ids().len(), 1);
            assert_ne!(plan.mesh_ids()[0], MESH_ID);
            assert_eq!(plan.new_materials().len(), 1, "{:?}", plan.summary);
        }
    }
}
