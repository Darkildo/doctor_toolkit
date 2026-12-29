//! A fourth city, as small as the game takes one: an island with its own
//! `City`, its own world grids and its own `local` stream, in the root
//! stream of New York, which every game loads.
//!
//!   cargo run --release -p doctor-toolkit --example fourth_city -- GAME WORKSPACE [--apply]
//!
//! - Root `gf2/queens`: `City` "island", four `WorldGraphPartition` with a
//!   `wgi` each that knows only the streams of the island, a `PlayerSpawn`.
//! - `gf2/island/local`: a copy of `gf2/queens/local` (sky, light, people,
//!   traffic, travel) whose `DemographicRegion` names the new city.
//! - `gf2/island/sky`, `gf2/island/ocean`: copies too, always loaded.
//! - `gf2/island/high/land`: the ground, a district of its own. The other
//!   two grids get an empty stream each.
//! - `gf2/queens/local`: a relay for the message `tele_to_ISLAND`.
//!
//! The coordinates are those of New York: the grids are switched, not the
//! place. The change goes into the workspace as one operation.
use std::sync::Arc;

use doctor_toolkit::{
    Error, Result,
    container::ustream::ResourceHeader,
    create::{self, IdForm},
    game::{GameInstance, ResourceIndex},
    hash::sdbm,
    level::{
        Location, TYPE_SIMGROUP,
        copy_zone::{ZoneCopy, copy_zone},
        edit::{self, GroupAt, as_one, current_group_at, new_guid, set_group},
        new_district::{self, DistrictPlan},
        world_grid,
    },
    logic_graph::schema::LogicSchema,
    resource::{
        simgroup::{Guid, Hash32, SimGroup, Value},
        wgi::{self, GridStream, NewCell},
    },
    text::{self, NewString},
    toc::guid_hash,
    workspace::{ApplyOptions, NewResourceEdit, ResourceKey, StorageChoice, Workspace},
    zone_ops::{self, NewStreamParams},
};

const ROOT: &str = "gf2/queens";
const LOCAL: &str = "gf2/queens/local";
const CITY: &str = "island";
const NEW_LOCAL: &str = "gf2/island/local";
const LAND: &str = "gf2/island/high/land";
/// The stream of New York and its copy.
const SKY: (&str, &str) = ("gf2/queens/local/sky/sky", "gf2/island/sky");
const OCEAN: (&str, &str) = ("gf2/queens/local/ocean/ocean", "gf2/island/ocean");
/// Flag of a cell that is loaded wherever the player is.
const ALWAYS: u8 = 0x01;
const MESSAGE: &str = "tele_to_ISLAND";
/// Where the player comes to, on the land below.
const PLACE: [f32; 3] = [0.0, 12.3, 30.0];
const HEIGHT: f32 = 12.0;

fn class(name: &str) -> u32 {
    sdbm(name.to_ascii_lowercase().as_bytes())
}

fn missing(what: &str) -> Error {
    Error::InvalidArgument(format!("no {what}: another edition of the game"))
}

fn find(g: &SimGroup, name: &str) -> Result<usize> {
    let class = class(name);
    g.objects
        .iter()
        .position(|o| o.class == class)
        .ok_or_else(|| missing(name))
}

fn group_of(game: &GameInstance, stream: &str) -> Result<GroupAt> {
    let stream = game.find_stream(stream).ok_or_else(|| missing(stream))?;
    let resource = game
        .open_stream(stream)?
        .layout()
        .resources
        .iter()
        .position(|r| r.header.type_id == TYPE_SIMGROUP)
        .ok_or_else(|| missing("SimGroup"))?;
    Ok(GroupAt::Game(Location { stream, resource }))
}

fn put(g: &mut SimGroup, o: usize, name: &str, index: u16, value: Value) -> Result<()> {
    g.set_class_attr(o, class(name), index, Some(value))?;
    Ok(())
}

/// The object stands upright at [`PLACE`].
fn stand(g: &mut SimGroup, o: usize) -> Result<()> {
    let mut m = [[0.0f32; 4]; 4];
    for (k, row) in m.iter_mut().enumerate() {
        row[k] = 1.0;
    }
    m[3][..3].copy_from_slice(&PLACE);
    g.set_transform(o, m)?;
    Ok(())
}

/// Attributes that name a partition of New York name the island's.
fn switch(g: &mut SimGroup, o: usize, parts: &[(Guid, Guid)]) -> Result<()> {
    let mut sets = Vec::new();
    for (slot, &p) in g.objects[o].packets.iter().enumerate() {
        for a in &g.packets[p].attrs {
            if let Value::Guid(old) = a.value
                && let Some((_, new)) = parts.iter().find(|(q, _)| *q == old)
            {
                sets.push((slot, a.index, *new));
            }
        }
    }
    for (slot, index, new) in sets {
        g.set_attr(o, slot, index, Some(Value::Guid(new)))?;
    }
    Ok(())
}

fn build(
    game: &Arc<GameInstance>,
    index: &ResourceIndex,
    ws: &mut Workspace,
    taken: &dyn Fn(&Guid) -> bool,
) -> Result<Guid> {
    // The copy first: the land draws itself on the maps of New York, and
    // the small map of the island is that of the city without it.
    let copied = copy_zone(
        game,
        index,
        ws,
        &ZoneCopy {
            from: vec![LOCAL.into()],
            to: NEW_LOCAL.into(),
            parent: ROOT.into(),
            level: ROOT.into(),
            offset: [0.0; 3],
            venue: None,
            prefix: None,
            also: Vec::new(),
            owner: None,
            follow: Vec::new(),
        },
        taken,
    )?;
    println!("{}: {} objects", copied.stream, copied.objects);

    // Its own sky and sea: those of New York would bring its `local` along.
    for (from, to) in [SKY, OCEAN] {
        copy_zone(
            game,
            index,
            ws,
            &ZoneCopy {
                from: vec![from.into()],
                to: to.into(),
                parent: NEW_LOCAL.into(),
                level: ROOT.into(),
                offset: [0.0; 3],
                venue: None,
                prefix: None,
                also: Vec::new(),
                owner: None,
                follow: Vec::new(),
            },
            taken,
        )?;
        println!("{to}");
        world_grid::remove_stream_cell(game, ws, ROOT, to)?;
    }
    let tables = text::language_tables(game, index)?;
    let name = text::plan_add(
        game,
        ws,
        index,
        &tables,
        &NewString {
            name: "CITY_ISLAND".into(),
            text: "The Island".into(),
            ..Default::default()
        },
    )?;
    let title = name.added.hash;
    name.commit(ws, game)?;

    let plan: DistrictPlan = serde_json::from_value(serde_json::json!({
        "level": ROOT, "id": "island", "stream": LAND,
        "land": [{ "min": [-100, -100], "max": [100, 100], "height": HEIGHT }],
        "roads": [{ "points": [[-80, -60], [80, -60], [80, 0], [-80, 0]], "closed": true }],
    }))
    .map_err(|e| Error::InvalidArgument(e.to_string()))?;
    let land = new_district::create(game, index, ws, &plan, taken)?;
    println!("{}: {} triangles", land.stream, land.triangles);
    world_grid::remove_stream_cell(game, ws, ROOT, LAND)?;
    let mut stream = ws.new_stream(LAND).ok_or_else(|| missing(LAND))?.clone();
    stream.parent = NEW_LOCAL.into();
    ws.put_stream(game, stream)?;

    for lod in ["medium", "low"] {
        let name = format!("gf2/{CITY}/{lod}/empty");
        zone_ops::add_stream(
            game,
            ws,
            &NewStreamParams {
                name: name.clone(),
                parent: NEW_LOCAL.into(),
                ..Default::default()
            },
        )?;
        // Not an empty group: the game creates the first object of a group
        // without asking whether there is one (0x00447712).
        let made = edit::add_group(game, index, ws, &name, None, taken)?;
        let at = GroupAt::Added(made.key);
        let mut group = current_group_at(game, ws, &at)?;
        let c = class("TriggerAuto");
        let layout = LogicSchema::gf2()
            .layout(c)
            .ok_or_else(|| missing("layout of TriggerAuto"))?;
        let guid = new_guid(ws, &group, &format!("{CITY}/{lod}"), taken);
        let o = group.push_object(c, guid, layout)?;
        let message = Value::String(format!("{CITY}_{lod}_loaded"));
        put(&mut group, o, "TriggerAuto", 0, message)?;
        set_group(game, ws, &at, &group, "One object for the empty group")?;
    }

    // The grids: every stream New York knows, the island's `local`, and only
    // the island's cells.
    let guid_of = |ws: &Workspace, name: &str| -> Result<[u8; 16]> {
        create::parse_guid(&ws.new_stream(name).ok_or_else(|| missing(name))?.guid)
    };
    let local = guid_of(ws, NEW_LOCAL)?;
    let queens = game.stream_hash(LOCAL)?.ok_or_else(|| missing(LOCAL))?;
    let root_stream = game.find_stream(ROOT).ok_or_else(|| missing(ROOT))?;
    let layout = game.open_stream(root_stream)?.layout().clone();
    let before = layout
        .resources
        .iter()
        .find(|r| r.header.type_id == TYPE_SIMGROUP)
        .map(|r| ResourceKey::new(ROOT, &r.header));
    let mut used = ws.used_ids(index);
    let mut grids = Vec::new();
    let mut added = Vec::new();
    for old in world_grid::level_grids(game, ws, ROOT)? {
        let mut grid = old.grid;
        let mask = grid.main_lod_mask().ok_or_else(|| missing("grid"))?;
        // the island's `local` needs what that of New York needs
        let needs = grid.find_stream(queens).and_then(|k| grid.streams[k].needs);
        grid.streams.push(GridStream {
            guid: Guid(local),
            needs,
        });
        let name = match mask {
            wgi::lod::HIGH => Some(LAND.to_owned()),
            wgi::lod::MEDIUM => Some(format!("gf2/{CITY}/medium/empty")),
            wgi::lod::LOW => Some(format!("gf2/{CITY}/low/empty")),
            _ => None,
        };
        // the grid of the map keeps the map of New York
        if let Some(name) = name {
            grid.cells.clear();
            grid.add_cell(&NewCell {
                guid: guid_of(ws, &name)?,
                box_min: [-100.0, -2.0, -100.0],
                box_max: [100.0, 42.0, 100.0],
                kind: wgi::KIND_WORLD,
                flags: 0,
                lod_mask: mask,
                name: None,
                needs: Some(guid_hash(&local)),
            })?;
        }
        if mask == wgi::lod::HIGH {
            for ((_, name), lod_mask) in [(SKY, wgi::lod::LOW), (OCEAN, wgi::lod::HIGH)] {
                grid.add_cell(&NewCell {
                    guid: guid_of(ws, name)?,
                    box_min: [-2000.0, -60.0, -2000.0],
                    box_max: [2000.0, 280.0, 2000.0],
                    kind: wgi::KIND_WORLD,
                    flags: ALWAYS,
                    lod_mask,
                    name: None,
                    needs: Some(guid_hash(&local)),
                })?;
            }
        }
        let from = &layout.resources[old.resource].header;
        let ids = used.new_ids(
            IdForm::for_type(wgi::TYPE_WGI),
            wgi::TYPE_WGI,
            &[0; 4],
            &format!("{CITY}:wgi:{mask}"),
        );
        println!(
            "wgi {:08x}: mask {mask}, {} cell(s)",
            ids[3],
            grid.cells.len()
        );
        added.push(NewResourceEdit {
            stream: ROOT.into(),
            header: ResourceHeader { ids, ..*from },
            data: grid.to_bytes()?,
            storage: StorageChoice::Refpack,
            before: before.clone(),
        });
        grids.push((old.id, ids[0]));
    }
    ws.add_resources(game, "World grids of the island", &added)?;

    let root_at = group_of(game, ROOT)?;
    let mut root = current_group_at(game, ws, &root_at)?;
    let source = root.clone();
    let mut parts: Vec<(Guid, Guid)> = Vec::new();
    for (o, object) in source.objects.iter().enumerate() {
        if object.class != class("WorldGraphPartition") {
            continue;
        }
        let guid = new_guid(ws, &root, &format!("{CITY}/partition/{o}"), taken);
        let new = root.duplicate_object(o, guid)?;
        let (old, id) = grids
            .iter()
            .find(|(old, _)| object.links.contains(&Guid::from_resource_id(*old)))
            .ok_or_else(|| missing("grid of a partition"))?;
        let link = object
            .links
            .iter()
            .position(|l| *l == Guid::from_resource_id(*old))
            .expect("found above");
        root.set_link(new, link, Guid::from_resource_id(*id))?;
        parts.push((object.guid, guid));
    }
    if parts.len() != 4 {
        return Err(missing("four partitions"));
    }
    let guid = new_guid(ws, &root, &format!("{CITY}/city"), taken);
    let city = root.duplicate_object(find(&source, "City")?, guid)?;
    put(&mut root, city, "City", 0, Value::String(CITY.into()))?;
    for (k, v) in [-150.0, 150.0, -150.0, 150.0].into_iter().enumerate() {
        put(&mut root, city, "City", k as u16 + 1, Value::Float(v))?;
    }
    put(&mut root, city, "City", 5, Value::Hash(Hash32(title)))?;
    put(&mut root, city, "City", 8, Value::String(MESSAGE.into()))?;
    switch(&mut root, city, &parts)?;
    // Kind 1: only `-playerspawn` picks it.
    let spawn = new_guid(ws, &root, &format!("{CITY}/spawn"), taken);
    let o = root.duplicate_object(find(&source, "PlayerSpawn")?, spawn)?;
    put(&mut root, o, "PlayerSpawn", 0, Value::Int(1))?;
    switch(&mut root, o, &parts)?;
    stand(&mut root, o)?;
    set_group(game, ws, &root_at, &root, "The city in the root stream")?;

    // Travel: the relay stands in the `local` of both cities.
    let relay = |ws: &Workspace, g: &mut SimGroup, seed: &str| -> Result<()> {
        let from = (0..g.objects.len())
            .find(|&o| {
                g.objects[o].class == class("PlayerTeleportRelay")
                    && g.attr(&g.objects[o], class("PlayerTeleportRelay"), 1)
                        .is_some_and(|v| matches!(v, Value::String(s) if s == "tele_to_NY"))
            })
            .ok_or_else(|| missing("relay to New York"))?;
        let guid = new_guid(ws, g, seed, taken);
        let o = g.duplicate_object(from, guid)?;
        put(
            g,
            o,
            "PlayerTeleportRelay",
            1,
            Value::String(MESSAGE.into()),
        )?;
        put(
            g,
            o,
            "PlayerTeleportRelay",
            2,
            Value::String("tele_arrived_in_ISLAND".into()),
        )?;
        switch(g, o, &parts)?;
        stand(g, o)
    };
    let local_at = group_of(game, LOCAL)?;
    let mut group = current_group_at(game, ws, &local_at)?;
    relay(ws, &mut group, "island/relay/queens")?;
    set_group(game, ws, &local_at, &group, "The way to the island")?;

    let key = ws
        .changes()
        .find(|c| c.key.stream == NEW_LOCAL && c.key.type_id == TYPE_SIMGROUP)
        .map(|c| c.key.clone())
        .ok_or_else(|| missing("group of the island"))?;
    let at = GroupAt::Added(key);
    let mut group = current_group_at(game, ws, &at)?;
    relay(ws, &mut group, "island/relay/island")?;
    for o in 0..group.objects.len() {
        let c = group.objects[o].class;
        if c == class("DemographicRegion") {
            let hash = Value::Hash(Hash32(sdbm(CITY.as_bytes())));
            put(&mut group, o, "DemographicRegion", 1, hash)?;
        } else if c == class("PlayerSpawn") || c == class("LoadSpawnPoint") {
            switch(&mut group, o, &parts)?;
            stand(&mut group, o)?;
        }
    }
    set_group(game, ws, &at, &group, "The island's own logic")?;
    Ok(spawn)
}

fn main() -> Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let (game, ws, apply) = match &args[..] {
        [game, ws] => (game, ws, false),
        [game, ws, flag] if flag == "--apply" => (game, ws, true),
        _ => {
            eprintln!("fourth_city GAME WORKSPACE [--apply]");
            std::process::exit(2);
        }
    };
    let game = Arc::new(GameInstance::open(game)?);
    let (index, _) = game.build_index(|_| {});
    let mut ws = Workspace::open_or_create(ws, &game)?;
    let guids = edit::game_guids(&game, &index);
    let spawn = as_one(
        &mut ws,
        |ws| build(&game, &index, ws, &|g| guids.contains(g)),
        |_| format!("A fourth city: {CITY}"),
    )?;
    let b = spawn.0;
    println!(
        "city {:08x}\n-playerspawn {{{:08X}-{:04X}-{:04X}-{}-{}}}",
        sdbm(CITY.as_bytes()),
        u32::from_le_bytes([b[0], b[1], b[2], b[3]]),
        u16::from_le_bytes([b[4], b[5]]),
        u16::from_le_bytes([b[6], b[7]]),
        b[8..10]
            .iter()
            .map(|b| format!("{b:02X}"))
            .collect::<String>(),
        b[10..]
            .iter()
            .map(|b| format!("{b:02X}"))
            .collect::<String>(),
    );
    if apply {
        let report = ws.apply(&game, ApplyOptions::default())?;
        for warning in &report.warnings {
            println!("warning: {warning}");
        }
        println!("written into the game");
    }
    Ok(())
}
