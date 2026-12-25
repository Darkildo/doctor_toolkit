//! What a model needs goes with it into another stream, and what an
//! earlier edit left out is added (`doctor_toolkit::missing`): a model of
//! Havana in a zone of Miami, where none of its collision, effects and
//! materials are. Reads the game; the edits go to workspaces in temporary
//! folders and are never applied.

use doctor_toolkit::create::{self, CloneOptions, TYPE_MATERIAL, TYPE_METAMODEL, TYPE_SIMGROUP};
use doctor_toolkit::game::{GameAssets, GameInstance, ResourceIndex};
use doctor_toolkit::import::model::{self, ImportOptions};
use doctor_toolkit::missing;
use doctor_toolkit::resource::metamodel;
use doctor_toolkit::scene::{self, ModelFormat};
use doctor_toolkit::validate::{self, Check, Finding, Params};
use doctor_toolkit::workspace::{NewResourceEdit, ResourceKey, StorageChoice, Workspace};

use super::game_dir;

const FROM: &str = "gf2/cuba/local/vic/high/venue_127";
const INTO: &str = "gf2/miami/local/conan/high/terrain020";
/// Collision only streams of other places hold.
const COLLISION: u32 = 0x703a_a9bc;

fn errors(game: &GameInstance, index: &ResourceIndex, ws: &Workspace) -> Vec<Finding> {
    let report = validate::validate(game, index, ws, &Params::default()).unwrap();
    for e in &report.errors {
        eprintln!("{}: {}", e.place(), e.what);
    }
    report.errors
}

/// The metamodel of the stream with that collision.
fn template(game: &GameInstance) -> (usize, usize) {
    let stream = game.find_stream(FROM).expect("a stream of the game");
    let file = game.open_stream(stream).unwrap();
    let resource = (0..file.layout().resources.len())
        .find(|&i| {
            file.layout().resources[i].header.type_id == TYPE_METAMODEL
                && metamodel::resource_refs(&file.resource_data(i).unwrap())
                    .unwrap()
                    .iter()
                    .any(|r| r.guid() == [COLLISION; 4])
        })
        .expect("a model with the collision");
    (stream, resource)
}

#[test]
fn what_a_model_needs_is_added_to_its_stream() {
    let Some(root) = game_dir() else { return };
    let game = GameInstance::open(&root).unwrap();
    let (index, _) = game.build_index(|_| {});
    let (stream, resource) = template(&game);
    let tmp = tempfile::tempdir().unwrap();
    let mut ws = Workspace::create(tmp.path().join("ws"), &game).unwrap();

    // The model and its meshes under new ids, as the import made them.
    let file = game.open_stream(stream).unwrap();
    let mut set = vec![resource];
    for r in metamodel::resource_refs(&file.resource_data(resource).unwrap()).unwrap() {
        set.extend(
            file.layout()
                .resources
                .iter()
                .position(|o| o.header.ids == r.guid() && o.header.type_id == create::TYPE_MESH),
        );
    }
    let mut used = ws.used_ids(&index);
    let options = CloneOptions {
        seed: "missing".into(),
        rewrite_references: true,
        storage: None,
    };
    let (mut clones, _) = create::clone_resources(&file, &set, &mut used, &options).unwrap();
    clones.sort_by_key(|r| r.header.type_id == TYPE_METAMODEL);
    let target = game.open_stream(game.find_stream(INTO).unwrap()).unwrap();
    let before = target
        .layout()
        .resources
        .iter()
        .find(|r| r.header.type_id == TYPE_SIMGROUP)
        .map(|r| ResourceKey::new(INTO, &r.header));
    let edits: Vec<NewResourceEdit> = clones
        .into_iter()
        .map(|r| NewResourceEdit {
            stream: INTO.into(),
            header: r.header,
            data: r.data,
            storage: StorageChoice::Keep,
            before: before.clone(),
        })
        .collect();
    ws.add_resources(&game, "a model without what it needs", &edits)
        .unwrap();

    let found = errors(&game, &index, &ws);
    let is_reference = |f: &&Finding| matches!(f.check, Check::Reference(_));
    assert!(found.iter().filter(is_reference).count() >= 3);
    assert!(found.iter().all(missing::can_bring), "only what is missing");
    let brought = missing::bring(&game, &index, &mut ws, &found).unwrap();
    eprintln!("{brought:?}");
    assert_eq!(brought.streams, [INTO]);
    assert!(brought.left.is_empty());
    // Nothing is missing any more, materials come before the meshes, and
    // the copies are those of the game.
    assert_eq!(errors(&game, &index, &ws), []);
    let materials = ws.changes().filter(|c| c.key.type_id == TYPE_MATERIAL);
    assert!(materials.count() > 0);
    // One operation: taken back as it came.
    ws.undo().unwrap();
    assert_eq!(ws.changes().count(), edits.len());
    // A second time there is nothing to do.
    ws.redo().unwrap();
    let again = missing::bring(&game, &index, &mut ws, &[]).unwrap();
    assert_eq!(again, missing::Brought::default());
}

#[test]
fn a_model_put_into_another_stream_takes_what_it_shares() {
    let Some(root) = game_dir() else { return };
    let game = GameInstance::open(&root).unwrap();
    let (index, _) = game.build_index(|_| {});
    let (stream, resource) = template(&game);
    let tmp = tempfile::tempdir().unwrap();
    let mut ws = Workspace::create(tmp.path().join("ws"), &game).unwrap();
    let game = std::sync::Arc::new(game);
    let mut assets = GameAssets::new(game.clone(), &index);
    let options = ImportOptions {
        new_name: Some("doctor_missing".into()),
        ..Default::default()
    };
    let scene = scene::read(
        b"v 0 0 0\nv 1 0 0\nv 0 1 0\nv 0 0 1\nvt 0 0\nf 1/1 3/1 2/1\nf 1/1 2/1 4/1\nf 2/1 3/1 4/1\nf 1/1 4/1 3/1\n",
        ModelFormat::Obj,
        None,
        "piece",
    )
    .unwrap();
    let mut plan = model::plan(
        &game,
        &ws,
        &index,
        &mut assets,
        stream,
        resource,
        &scene,
        &options,
    )
    .unwrap();
    plan.put_into(&game, &ws, INTO).unwrap();
    eprintln!("{:#?}", plan.summary);
    assert!(!plan.summary.shared.is_empty());
    let id = plan.new_metamodel().unwrap();
    plan.commit(&mut ws, &game).unwrap();
    assert!(ws.changes().any(|c| c.key.ids == [id; 4]));
    assert_eq!(errors(&game, &index, &ws), []);
}
