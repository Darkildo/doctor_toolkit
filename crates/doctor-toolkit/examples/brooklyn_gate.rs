//! Opens the airfield of New York to the street, so that a player can get to
//! the two roads to Brooklyn without a flight.
//!
//!   cargo run --release -p doctor-toolkit --example brooklyn_gate -- GAME WORKSPACE
//!
//! Beside the guard house by the north end of the terminal (X −489…−479,
//! Z −124) five sections of the fence of `airport_terrain_7` go out of the
//! model and of its collision: ten metres, enough for two cars. Every section
//! is a piece of its own there, so nothing has to be cut. The resources keep
//! their ids; the change goes into the workspace as one operation.
use doctor_toolkit::{
    Result,
    game::GameInstance,
    resource::{
        hkx::physics::{Physics, ShapeKind},
        mesh::{Model, volatile_for},
        mesh_image::{DataRef, MeshImage},
        simgroup::SimGroup,
    },
    workspace::{ResourceEdit, StorageChoice, Workspace},
};
use std::collections::HashMap;

const STREAM: &str = "gf2/queens/local/genna/high/airport_terrain_7";
const MESH: u32 = 0xba66_3bac;
const COLLISION: u32 = 0x74c7_5d39;
/// The object that shows both: its rotation (rows) and place.
const ROWS: [[f32; 3]; 3] = [
    [-0.825_366_1, 0.0, 0.564_597_96],
    [0.0, 1.0, 0.0],
    [-0.564_597_96, 0.0, -0.825_366_1],
];
const PLACE: [f32; 3] = [249.636_25, 29.657_393, 77.105_21];

/// The middle of a piece that goes, in the city: the fence and the bushes
/// behind it.
const X: [f32; 2] = [-488.965, -479.03];
const Z: [f32; 2] = [-128.0, -124.0];
/// The largest piece: bushes are 3.7 m wide, three joined sections 6 m.
const WIDTH: f32 = 6.2;

fn world(p: [f32; 3]) -> [f32; 3] {
    std::array::from_fn(|i| (0..3).map(|k| p[k] * ROWS[k][i]).sum::<f32>() + PLACE[i])
}

/// The triangles of a piece and the corners of its box.
type Piece = (Vec<usize>, [f32; 3], [f32; 3]);

/// The triangles of the pieces that go: pieces are joined by the places of
/// their vertices.
fn pieces(points: &[[f32; 3]], triangles: &[[u32; 3]]) -> Vec<usize> {
    let mut ids = HashMap::new();
    let id: Vec<usize> = points
        .iter()
        .map(|p| {
            let n = ids.len();
            *ids.entry(p.map(|v| (v * 1000.0).round() as i64))
                .or_insert(n)
        })
        .collect();
    let mut parent: Vec<usize> = (0..ids.len()).collect();
    fn root(parent: &mut [usize], mut i: usize) -> usize {
        while parent[i] != i {
            parent[i] = parent[parent[i]];
            i = parent[i];
        }
        i
    }
    for t in triangles {
        let a = root(&mut parent, id[t[0] as usize]);
        for &v in &t[1..] {
            let b = root(&mut parent, id[v as usize]);
            parent[b] = a;
        }
    }
    let mut found: HashMap<usize, Piece> = HashMap::new();
    for (i, t) in triangles.iter().enumerate() {
        let e = found
            .entry(root(&mut parent, id[t[0] as usize]))
            .or_insert((vec![], [f32::MAX; 3], [f32::MIN; 3]));
        e.0.push(i);
        for &v in t {
            let p = world(points[v as usize]);
            e.1 = std::array::from_fn(|k| e.1[k].min(p[k]));
            e.2 = std::array::from_fn(|k| e.2[k].max(p[k]));
        }
    }
    let mut out = vec![];
    for (list, lo, hi) in found.into_values() {
        let middle = |k: usize| (lo[k] + hi[k]) / 2.0;
        if hi[0] - lo[0] < WIDTH
            && hi[2] - lo[2] < WIDTH
            && (X[0]..=X[1]).contains(&middle(0))
            && (Z[0]..=Z[1]).contains(&middle(2))
        {
            out.extend(list);
        }
    }
    out.sort_unstable();
    out
}

fn main() -> Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [game, ws] = &args[..] else {
        eprintln!("brooklyn_gate GAME WORKSPACE");
        std::process::exit(2);
    };
    let game = GameInstance::open(game)?;
    let mut ws = Workspace::open_or_create(ws, &game)?;
    let index = game.find_stream(STREAM).expect("the airfield");
    let stream = game.open_stream(index)?;
    let layout = stream.layout();
    let find = |id: u32| {
        layout
            .resources
            .iter()
            .position(|r| r.header.ids[3] == id)
            .unwrap_or_else(|| panic!("{STREAM} has no {id:08x}: another edition of the game"))
    };
    let edit = |index: usize, data: Vec<u8>| ResourceEdit {
        index,
        data,
        storage: StorageChoice::default(),
    };

    // The object must stand where this was measured.
    let group = layout
        .resources
        .iter()
        .position(|r| r.header.type_id == doctor_toolkit::level::TYPE_SIMGROUP)
        .expect("the objects of the zone");
    let group = SimGroup::parse(&stream.resource_data(group)?)?;
    let at = group.placement(0)?[3];
    assert!(
        (0..3).all(|k| (at[k] - PLACE[k]).abs() < 0.01),
        "the zone stands elsewhere: {at:?}"
    );

    // What is drawn: every vertex of a piece goes to one point, which leaves
    // nothing to draw and keeps the buffers, strips and grids as they are.
    let mesh = find(MESH);
    let volatile = volatile_for(layout, mesh);
    let bytes = stream.resource_data(mesh)?;
    let extra = match volatile {
        Some(v) => stream.resource_data(v)?,
        None => vec![],
    };
    let model = Model::parse(&bytes, &extra)?;
    let mut image = MeshImage::parse(&bytes, &extra)?;
    let mut drawn = 0;
    for (n, record) in model.records.iter().enumerate() {
        let points = model.vertices(record)?.positions;
        let triangles = model.triangles(record)?;
        let gone = pieces(&points, &triangles);
        if gone.is_empty() {
            continue;
        }
        drawn += gone.len();
        println!("{} {}: {} triangle(s)", n, record.name, gone.len());
        let DataRef::Buffer { buffer, offset } = image.records[n].vertices else {
            panic!("record {n} has no vertex buffer");
        };
        let stride = record.stride0 as usize;
        let data = &mut image.vertex_buffers[buffer].data;
        let first = triangles[gone[0]][0] as usize;
        let to = points[first];
        let mut raw = [0u8; 12];
        let from = offset as usize + first * stride;
        raw.copy_from_slice(&data[from..from + 12]);
        assert_eq!(
            raw,
            std::array::from_fn(|i| to[i / 4].to_le_bytes()[i % 4]),
            "positions are not three floats"
        );
        for v in gone.iter().flat_map(|&t| triangles[t]) {
            let at = offset as usize + v as usize * stride;
            data[at..at + 12].copy_from_slice(&raw);
        }
    }

    // What stops the player: the triangles become copies of one of the same
    // body far from here. The search tree still names them by the fence, and
    // the game then finds nothing to touch.
    let hkx = find(COLLISION);
    let mut physics = Physics::parse(&stream.resource_data(hkx)?)?;
    let mut solid = 0;
    for body in physics.systems.iter_mut().flat_map(|s| &mut s.bodies) {
        let ShapeKind::Mopp { child, .. } = &mut body.shape.kind else {
            continue;
        };
        let ShapeKind::ExtendedMesh(mesh) = &mut child.kind else {
            continue;
        };
        for part in &mut mesh.triangle_subparts {
            let points: Vec<[f32; 3]> = part.vertices.iter().map(|v| [v[0], v[1], v[2]]).collect();
            let triangles: Vec<[u32; 3]> =
                part.indices.iter().map(|t| [t[0], t[1], t[2]]).collect();
            let gone = pieces(&points, &triangles);
            if gone.is_empty() {
                continue;
            }
            let far = (0..triangles.len())
                .max_by(|&a, &b| {
                    let away = |t: usize| {
                        let p = world(points[triangles[t][0] as usize]);
                        (p[0] + 484.0).hypot(p[2] + 124.5)
                    };
                    away(a).total_cmp(&away(b))
                })
                .expect("triangles");
            solid += gone.len();
            for t in gone {
                part.indices[t] = part.indices[far];
            }
        }
    }
    assert!(drawn > 0 && solid > 0, "the fence is not there");

    let (new, new_extra) = image.encode()?;
    assert_eq!(new.len(), bytes.len());
    let mut changes = vec![edit(mesh, new), edit(hkx, physics.to_bytes()?)];
    if let Some(v) = volatile
        && new_extra != extra
    {
        changes.push(edit(v, new_extra));
    }
    ws.set_resources(
        &game,
        "Open the airfield fence for Brooklyn",
        index,
        &changes,
    )?;
    println!("{drawn} drawn and {solid} solid triangle(s) of the fence are gone");
    Ok(())
}
