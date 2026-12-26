//! States, levels of detail and morph targets on the models of the game.

use std::collections::BTreeSet;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use rayon::prelude::*;

use doctor_toolkit::game::{GameAssets, GameInstance};
use doctor_toolkit::import::model::{self, ImportOptions};
use doctor_toolkit::import::new_states::NewStates;
use doctor_toolkit::import::objects;
use doctor_toolkit::level::TYPE_METAMODEL;
use doctor_toolkit::project;
use doctor_toolkit::resource::mesh::{self, TYPE_MESH};
use doctor_toolkit::resource::metamodel::MetaModel;
use doctor_toolkit::resource::names::{morph_hash, morph_names};
use doctor_toolkit::scene::{self, ModelFormat};
use doctor_toolkit::workspace::Workspace;

/// The gas pump of a venue of Havana: an intact and a destroyed state.
const PUMP: (&str, u32) = ("gf2/cuba/local/vic/high/venue_127", 0xC06E_926C);
const HEADS: &str = "gf2/globalfolder/characters/allcharacters";

/// A destructible object without levels gets a damaged state and a far
/// model, the project of the mod builds the same, and undo takes it back.
#[test]
fn a_pump_gets_a_damaged_state_and_a_far_level() {
    let Some(dir) = super::game_dir() else { return };
    let game = Arc::new(GameInstance::open(&dir).unwrap());
    let (index, _) = game.build_index(|_| {});
    let stream = game.find_stream(PUMP.0).unwrap();
    let mut assets = GameAssets::new(game.clone(), &index);
    let temp = tempfile::tempdir().unwrap();
    let mut ws = Workspace::for_game(&game, Some(&temp.path().join("ws"))).unwrap();
    let file = game.open_stream(stream).unwrap();
    let at = (file.layout().resources.iter())
        .position(|r| r.header.type_id == TYPE_METAMODEL && r.header.ids[3] == PUMP.1)
        .unwrap();
    let states = |ws: &Workspace| {
        MetaModel::parse(&ws.current_data(&game, stream, at).unwrap())
            .unwrap()
            .states
            .len()
    };
    let export = |ws: &Workspace, assets: &mut GameAssets| {
        let mut assets = doctor_toolkit::workspace::EditedAssets::new(ws, assets);
        doctor_toolkit::export::metamodel::metamodel_scene(&game, Some(ws), stream, at, &mut assets)
            .unwrap()
    };
    let before = states(&ws);
    let mut own = export(&ws, &mut assets);
    // The intact object again, lower, as the damaged one.
    let low: Vec<_> = (own.parts.iter())
        .filter(|p| {
            objects::tag_of(&p.object).is_none_or(|t| !t.to_ascii_lowercase().contains("destroy"))
        })
        .cloned()
        .map(|mut p| {
            p.object = format!("{}@damaged", objects::untagged(&p.object));
            p.name.clone_from(&p.object);
            for v in &mut p.geometry.positions {
                v[1] *= 0.6;
            }
            p
        })
        .collect();
    assert!(!low.is_empty());
    own.parts.extend(low);
    let refused = model::plan(
        &game,
        &ws,
        &index,
        &mut assets,
        stream,
        at,
        &own,
        &ImportOptions::default(),
    );
    assert!(refused.is_err());
    let options = ImportOptions {
        new_states: NewStates::parse(true, &[], &["lod1=25".into()]).unwrap(),
        ..Default::default()
    };
    let plan = model::plan(&game, &ws, &index, &mut assets, stream, at, &own, &options).unwrap();
    let s = &plan.summary;
    eprintln!("{s:#?}");
    assert_eq!(s.new_states.len(), 2);
    plan.commit(&mut ws, &game).unwrap();
    assert!(states(&ws) >= before + 2);
    let params = doctor_toolkit::validate::Params::default();
    let report = doctor_toolkit::validate::validate(&game, &index, &ws, &params).unwrap();
    assert!(report.errors.is_empty(), "{:#?}", report.errors);

    // The model of the workspace has the new objects by name.
    let back = export(&ws, &mut assets);
    let tags: BTreeSet<String> = (back.parts.iter())
        .filter_map(|p| objects::tag_of(&p.object))
        .collect();
    assert!(
        tags.iter().any(|t| t == "State_damaged") && tags.iter().any(|t| t == "State_lod1"),
        "{tags:?}"
    );
    // And comes back over itself, with nothing to say yes to.
    let again = scene::read(
        &scene::to_bytes(&back, ModelFormat::Glb).unwrap(),
        ModelFormat::Glb,
        None,
        "pump",
    )
    .unwrap();
    let plan = model::plan(
        &game,
        &ws,
        &index,
        &mut assets,
        stream,
        at,
        &again,
        &ImportOptions::default(),
    )
    .unwrap();
    assert!(plan.summary.new_states.iter().all(|s| s.updated));

    // The sources of a project build the same resources.
    let nav = doctor_toolkit::navigation::GameIndex::build(&game, &|_, _| {});
    let new = project::NewDocument {
        name: "pump".into(),
        ..Default::default()
    };
    let root = temp.path().join("project");
    let mut sources = project::create_document(&game, &root, &new).unwrap();
    let report = sources.export_workspace(&game, &ws, Some(&nav)).unwrap();
    assert!(report.notes.is_empty(), "{:#?}", report.notes);
    let mut built = Workspace::for_game(&game, Some(&temp.path().join("built"))).unwrap();
    let report = sources
        .build(&game, &mut built, &project::BuildOptions::default())
        .unwrap();
    assert!(report.errors.is_empty(), "{:#?}", report.errors);
    assert_eq!(states(&built), states(&ws));
    let keys =
        |ws: &Workspace| -> BTreeSet<String> { ws.changes().map(|c| c.key.to_string()).collect() };
    assert_eq!(keys(&built), keys(&ws));

    ws.undo().unwrap();
    assert_eq!(ws.len(), 0);
}

/// The morph targets of the game have names, and a mesh that goes out as
/// glTF or FBX and in again has the same targets with the same moves.
#[test]
fn every_morph_target_is_named_and_comes_back() {
    let Some(dir) = super::game_dir() else { return };
    let game = Arc::new(GameInstance::open(&dir).unwrap());
    let (records, unnamed) = (AtomicUsize::new(0), AtomicUsize::new(0));
    (0..game.streams().len()).into_par_iter().for_each(|s| {
        let file = game.open_stream(s).unwrap();
        for (i, r) in file.layout().resources.iter().enumerate() {
            if r.header.type_id != TYPE_MESH {
                continue;
            }
            let Ok(model) = mesh::load(&file, i) else {
                continue;
            };
            for record in model.records.iter().filter(|r| r.morph_count > 0) {
                records.fetch_add(1, Ordering::Relaxed);
                for m in model.morphs(record).unwrap() {
                    if morph_names().get(m.hash).is_none() {
                        assert!(model.name.starts_with("coat_classic_dbop01_lod"));
                        unnamed.fetch_add(1, Ordering::Relaxed);
                    }
                }
            }
        }
    });
    eprintln!("{records:?} records with morph targets");
    // The coat with buttons `coat_classic_dbop01` has the four body types
    // under names of its own, which nothing in the game gives a weight to.
    assert_eq!((records.into_inner(), unnamed.into_inner()), (519, 12));

    let (index, _) = game.build_index(|_| {});
    let stream = game.find_stream(HEADS).unwrap();
    let file = game.open_stream(stream).unwrap();
    let mut assets = GameAssets::new(game.clone(), &index);
    let temp = tempfile::tempdir().unwrap();
    let ws = Workspace::for_game(&game, Some(&temp.path().join("ws"))).unwrap();
    // The bodies and heads with the most targets.
    let mut found: Vec<(usize, usize)> = (file.layout().resources.iter().enumerate())
        .filter(|(_, r)| r.header.type_id == TYPE_MESH)
        .filter_map(|(i, _)| {
            let model = mesh::load(&file, i).ok()?;
            let n: usize = model.records.iter().map(|r| r.morph_count as usize).sum();
            (n > 0).then_some((n, i))
        })
        .collect();
    found.sort_unstable();
    found.reverse();
    let chosen: Vec<usize> = (found.iter().step_by((found.len() / 6).max(1)))
        .map(|f| f.1)
        .collect();
    // Targets with the points they move, to a tenth of a millimetre.
    type Moves = BTreeSet<(u32, [i32; 3], [i32; 3])>;
    let moves = |model: &mesh::Model| -> Moves {
        let round = |v: [f32; 3]| v.map(|x| (x * 1e4).round() as i32);
        let mut out = Moves::new();
        for r in &model.records {
            let positions = model.vertices(r).unwrap().positions;
            for m in model.morphs(r).unwrap() {
                for (v, d) in m.deltas {
                    if round(d) != [0; 3] {
                        out.insert((m.hash, round(positions[v as usize]), round(d)));
                    }
                }
            }
        }
        out
    };
    for at in chosen {
        let original = mesh::load(&file, at).unwrap();
        let want = moves(&original);
        for format in [ModelFormat::Glb, ModelFormat::Fbx] {
            let out = scene::game::model_scene(&original, &mut assets).unwrap();
            let own = scene::read(
                &scene::to_bytes(&out, format).unwrap(),
                format,
                None,
                "head",
            );
            let options = ImportOptions::default();
            let plan = model::plan(
                &game,
                &ws,
                &index,
                &mut assets,
                stream,
                at,
                &own.unwrap(),
                &options,
            )
            .unwrap();
            let morph_words = ["morph targets", "shape key"];
            let warned =
                (plan.summary.warnings.iter()).any(|w| morph_words.iter().any(|m| w.contains(m)));
            assert!(!warned, "{:#?}", plan.summary.warnings);
            let got = moves(&plan.preview().unwrap());
            // The points may round either way.
            let near = |a: &Moves, b: &Moves| {
                a.iter()
                    .filter(|m| {
                        !b.contains(*m)
                            && !b
                                .range((m.0, [m.1[0] - 1; 3], [i32::MIN; 3])..)
                                .take_while(|o| o.0 == m.0 && o.1[0] <= m.1[0] + 1)
                                .any(|o| {
                                    (0..3).all(|k| {
                                        (o.1[k] - m.1[k]).abs() <= 1 && (o.2[k] - m.2[k]).abs() <= 1
                                    })
                                })
                    })
                    .count()
            };
            let (lost, extra) = (near(&want, &got), near(&got, &want));
            eprintln!(
                "{} {format:?}: {} moves, {lost} lost, {extra} extra",
                original.name,
                want.len()
            );
            assert_eq!((lost, extra), (0, 0));
        }
    }
    assert_eq!(morph_hash("EyeSize"), morph_hash("eyesize"));
}
