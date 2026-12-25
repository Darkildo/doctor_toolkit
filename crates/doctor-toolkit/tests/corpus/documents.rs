//! Resources as documents ([`doctor_toolkit::resource::doc`]): every one of
//! the types that have a document, over the whole game.

use std::collections::{BTreeMap, HashMap};
use std::sync::atomic::AtomicBool;
use std::time::Instant;

use rayon::prelude::*;

use doctor_toolkit::game::GameInstance;
use doctor_toolkit::import::file::FileTarget;
use doctor_toolkit::navigation::{GameIndex, unpack};
use doctor_toolkit::project::{self, BuildOptions, CreateOptions, Kind, Project, SourceForm};
use doctor_toolkit::resource::doc::ops::Change;
use doctor_toolkit::resource::doc::{self, TreeEdit};
use doctor_toolkit::resource::hkx::TYPE_HKX;
use doctor_toolkit::resource::names::type_tags;
use doctor_toolkit::resource::texture::TYPE_TG4H;
use doctor_toolkit::resource::tg4::Tg4Header;
use doctor_toolkit::validate;
use doctor_toolkit::workspace::Workspace;
use doctor_toolkit::workspace::store::sha256_hex;

/// The different data of the resources of the type: how many resources have
/// it and where one of them is.
pub(super) fn different(
    game: &GameInstance,
    type_id: u32,
) -> HashMap<String, (Vec<u8>, usize, String)> {
    let lists: Vec<Vec<(String, Vec<u8>, String)>> = (0..game.streams().len())
        .into_par_iter()
        .map(|s| {
            let file = game.open_stream(s).unwrap();
            let mut out = Vec::new();
            for (r, res) in file.layout().resources.iter().enumerate() {
                if res.header.type_id == type_id {
                    let data = file.resource_data(r).unwrap();
                    out.push((
                        sha256_hex(&data),
                        data.to_vec(),
                        format!("{}:{:08x}", game.streams()[s].rel_path, res.header.ids[3]),
                    ));
                }
            }
            out
        })
        .collect();
    let mut all: HashMap<String, (Vec<u8>, usize, String)> = HashMap::new();
    for (sha, data, at) in lists.into_iter().flatten() {
        all.entry(sha).or_insert((data, 0, at)).1 += 1;
    }
    all
}

#[test]
fn every_document_gives_its_resource_back() {
    let Some(dir) = super::game_dir() else { return };
    let game = GameInstance::open(&dir).unwrap();
    for type_id in doc::TYPES {
        let all = different(&game, type_id);
        // The check of edits says nothing about the game's own data.
        for (data, _, at) in all.values() {
            assert_eq!(doc::problem(type_id, data, None), None, "{at}");
        }
        type Written = std::result::Result<(Vec<u8>, usize), (String, String)>;
        let results: Vec<Written> = all
            .values()
            .collect::<Vec<_>>()
            .par_iter()
            .map(|(data, _, at)| match doc::to_text(type_id, data) {
                Ok(text) => Ok((text, data.len())),
                Err(e) => Err((e.to_string(), at.clone())),
            })
            .collect();
        let mut kept: BTreeMap<String, Vec<String>> = BTreeMap::new();
        let (mut texts, mut from, mut hashes) = (0, 0, 0);
        for result in results {
            match result {
                Ok((text, size)) => {
                    texts += text.len();
                    from += size;
                    hashes += text
                        .windows(3)
                        .filter(|w| w == b"\"#0" || w == b"\"#f")
                        .count();
                }
                Err((why, at)) => kept.entry(why).or_default().push(at),
            }
        }
        let raw: usize = kept.values().map(Vec::len).sum();
        println!(
            "{}: {} different, {raw} raw, {from} bytes of data, {texts} of text, {hashes} bits",
            type_tags().display(type_id),
            all.len(),
        );
        for (why, at) in &kept {
            println!("  {} x {why}: {}", at.len(), at[0]);
        }
        if let Some(out) = std::env::var_os("DOCTOR_DOCUMENTS_DIR") {
            let out = std::path::Path::new(&out).join(type_tags().display(type_id));
            std::fs::create_dir_all(&out).unwrap();
            for (sha, (data, _, _)) in &all {
                if let Ok(text) = doc::to_text(type_id, data) {
                    std::fs::write(out.join(format!("{}.json", &sha[..16])), text).unwrap();
                }
            }
        }
        // Scenes of the modelling program and a ragdoll among the collision.
        let left = if type_id == TYPE_HKX { 25 } else { 0 };
        assert_eq!(raw, left, "{}", type_tags().display(type_id));
    }
}

/// Every material, collision, effect and table of cover points of the game
/// as a project: made, built, turned into raw data and back.
#[test]
fn documents_of_the_whole_game_build_the_same_data() {
    let Some(dir) = super::game_dir() else { return };
    let game = GameInstance::open(&dir).unwrap();
    let temp = tempfile::tempdir().unwrap();
    let index = GameIndex::build(&game, &|_, _| {});
    let selection = unpack::select(&game, &[], &doc::TYPES).unwrap();
    let total: usize = selection.iter().map(|(_, l)| l.len()).sum();
    let mut ws = Workspace::for_game(&game, Some(&temp.path().join("workspace"))).unwrap();
    let started = Instant::now();
    let (mut project, report) = project::create(
        &game,
        &ws,
        Some(&index),
        &temp.path().join("project"),
        &CreateOptions {
            name: "Documents".into(),
            id: None,
            author: String::new(),
            selection,
            settings: Default::default(),
        },
        &|_, _| {},
        &AtomicBool::new(false),
    )
    .unwrap();
    assert_eq!(report.resources, total);
    let raw = |p: &Project| p.entries().filter(|(_, e, _)| e.kind == Kind::Raw).count();
    println!(
        "{} entries of {total} resources in {:.0} s, {} raw",
        report.entries,
        started.elapsed().as_secs_f64(),
        raw(&project)
    );
    assert!(report.notes.iter().all(|n| n.contains(":hkx:")));
    assert_eq!(raw(&project), report.notes.len());

    let build = |project: &Project, ws: &mut Workspace, what: &str| {
        let started = Instant::now();
        let options = BuildOptions {
            force: true,
            ..BuildOptions::default()
        };
        let built = project.build(&game, ws, &options).unwrap();
        println!("{what}: {:.1} s", started.elapsed().as_secs_f64());
        assert!(built.errors.is_empty(), "{:#?}", built.errors);
        assert_eq!(built.built.len(), report.entries);
        let changed: Vec<_> = (built.built.iter())
            .flat_map(|b| &b.changed)
            .take(5)
            .collect();
        assert!(changed.is_empty(), "{changed:?}");
    };
    build(&project, &mut ws, "documents built");
    let left = raw(&project);
    for form in [SourceForm::Raw, SourceForm::Document] {
        let started = Instant::now();
        let converted = project.convert(Some(&game), form, &[]).unwrap();
        println!("converted: {:.1} s", started.elapsed().as_secs_f64());
        assert_eq!(converted.converted.len(), report.entries - left);
        assert_eq!(project.status(&ws).unwrap().to_build(), 0);
        if form == SourceForm::Raw {
            build(&project, &mut ws, "raw data built");
        }
    }
    assert_eq!(raw(&project), left);
}

/// The check of edits knows every texture and effect the effects of the game
/// name, and tells a name nothing has.
#[test]
fn names_an_effect_uses_are_checked() {
    let Some(dir) = super::game_dir() else { return };
    let game = GameInstance::open(&dir).unwrap();
    let index = game.build_index(|_| {}).0;
    let temp = tempfile::tempdir().unwrap();
    let mut ws = Workspace::for_game(&game, Some(&temp.path().join("workspace"))).unwrap();
    let vfx = doc::effect::TYPE_VFX;
    let at = |name: &str| {
        let is = |e: &&doctor_toolkit::game::IndexEntry| {
            e.header.type_id == vfx
                && game
                    .open_stream(e.stream as usize)
                    .and_then(|f| f.resource_data(e.resource as usize).map(|d| d.to_vec()))
                    .is_ok_and(|d| doc::effect::name(&d).as_deref() == Some(name))
        };
        let e = index.entries.iter().find(is).unwrap();
        FileTarget::game(&game, e.stream as usize, e.resource as usize).unwrap()
    };
    let candles = at("candles");
    let edit = |ws: &mut Workspace, texture: &str| {
        let edit = TreeEdit::parse(&format!("blocks/0/texture={texture}")).unwrap();
        let change = Change::Edits(std::slice::from_ref(&edit));
        doc::ops::change(&game, ws, candles.clone(), change, false, None).unwrap();
        validate::validate(&game, &index, ws, &validate::Params::default())
            .unwrap()
            .warnings
            .into_iter()
            .map(|w| w.what)
            .filter(|w| w.contains("the effect"))
            .collect::<Vec<_>>()
    };
    assert_eq!(edit(&mut ws, "fire64bw"), Vec::<String>::new());
    let told = edit(&mut ws, "no_such_smoke");
    assert!(
        told.len() == 1 && told[0].contains("no_such_smoke"),
        "{told:?}"
    );

    // All the effects as they are: every name is there.
    let mut known = doc::effect::Uses::default();
    let mut used = doc::effect::Uses::default();
    for (data, ..) in different(&game, vfx).values() {
        let uses = doc::effect::uses(data).unwrap();
        used.textures.extend(uses.textures);
        used.effects.extend(uses.effects);
        known
            .effects
            .extend(doc::effect::name(data).map(|n| n.to_ascii_lowercase()));
    }
    for (data, ..) in different(&game, TYPE_TG4H).values() {
        let header = Tg4Header::parse(data).unwrap();
        known.textures.insert(header.name.to_ascii_lowercase());
    }
    let missing: Vec<_> = (used.textures.difference(&known.textures))
        .chain(used.effects.difference(&known.effects))
        .collect();
    assert!(missing.is_empty(), "{missing:?}");
}
