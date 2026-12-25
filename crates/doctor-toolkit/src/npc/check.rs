//! Is a character complete: his parts, animations and texts, the stream of
//! his place, the ground under it, his conversation.

use std::sync::Arc;

use serde::Serialize;

use super::{class, find_character, global_groups, guid, look, string, word};
use crate::character::{Character, MeshLocator, ShownMeshes};
use crate::game::{GameInstance, ResourceIndex};
use crate::level::edit::{self, GroupAt};
use crate::level::{Location, Overrides, Side, TYPE_SIMGROUP};
use crate::resource::lh2::StringTable;
use crate::resource::simgroup::{Guid, SimGroup};
use crate::workspace::Workspace;
use crate::workspace::key::normalize_stream;
use crate::{Result, text};

/// How one thing stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    Ok,
    Problem,
    /// It could not be looked at here; the text says why.
    NotChecked,
}

/// One thing looked at.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct CheckItem {
    /// `look`, `animation`, `name`, `stream`, `ground`, `way` (he walks by
    /// the navigation graphs, to where he is sent), `conversation`,
    /// `talk` (something at the place keeps the player from talking to him).
    pub what: &'static str,
    pub status: Status,
    pub text: String,
}

/// What [`check`] found.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Checked {
    pub designer_name: String,
    pub template: String,
    pub sim_npc: String,
    /// No item is a problem.
    pub ok: bool,
    pub items: Vec<CheckItem>,
}

/// A spawn point of the character.
struct Spot {
    /// The `SpawnPoint`.
    object: crate::resource::simgroup::Guid,
    stream: String,
    position: [f32; 3],
    /// Message the requester waits for.
    request: Option<String>,
    appeared: Option<String>,
}

/// Looks at character `name` (designer name or GUID of the template) as the
/// workspace has him. His places are looked for in the SimGroups the
/// workspace changes and in those of `streams`.
pub fn check(
    game: &Arc<GameInstance>,
    index: &ResourceIndex,
    ws: &Workspace,
    name: &str,
    streams: &[String],
) -> Result<Checked> {
    let groups = global_groups(game, ws)?;
    let (k, npc, sim) = find_character(&groups, name)?;
    let g = &groups[k].1;
    let o = &g.objects[npc];
    let sim_guid = g.objects[sim].guid;
    let mut items = Vec::new();
    let mut say = |what, status, text: String| items.push(CheckItem { what, status, text });

    // The look: every part has its mesh.
    match look::appearance(game, index, ws, g, o) {
        Err(e) => say("look", Status::Problem, e.to_string()),
        Ok(a) => {
            let set = &a.db.sets[a.set].name;
            let wrong_item = a
                .item
                .as_deref()
                .filter(|i| !a.items().iter().any(|n| n.eq_ignore_ascii_case(i)));
            let shown = Overrides::of(game, Some(ws), Side::Edited, &[], None, |_| None);
            let meshes = MeshLocator::new(index).without(&shown);
            let ids = a.db.parts.iter().flat_map(|p| p.mesh_ids());
            let extra = ShownMeshes::of(game, &meshes, &shown, a.location.0, ids).models;
            let loaded = Character::load_with(
                game,
                &meshes,
                a.location.0,
                &a.db,
                a.set,
                &a.selection(),
                0,
                &extra,
            );
            match loaded {
                Err(e) => say("look", Status::Problem, format!("set {set}: {e}")),
                Ok(c) if !c.missing.is_empty() => {
                    let names: Vec<String> = c
                        .missing
                        .iter()
                        .map(|(part, id)| format!("{part} ({id:08x})"))
                        .collect();
                    say(
                        "look",
                        Status::Problem,
                        format!("set {set}: no mesh for {}", names.join(", ")),
                    );
                }
                Ok(_) if wrong_item.is_some() => say(
                    "look",
                    Status::Problem,
                    format!(
                        "set {set} may not use the item `{}` the template names",
                        wrong_item.unwrap_or_default()
                    ),
                ),
                Ok(c) => say(
                    "look",
                    Status::Ok,
                    format!("set {set}: {} part(s), every mesh is there", c.parts.len()),
                ),
            }
        }
    }

    // The metamodel, the rig and the animation graph.
    let has = |id: u32| {
        index.entries.iter().any(|e| e.header.ids[3] == id)
            || ws.changes().any(|c| c.is_added() && c.key.ids[3] == id)
    };
    let mut wanted: Vec<(String, u32)> = look::animation_resources(g, o)
        .into_iter()
        .map(|(i, id)| (format!("Animated.{i}"), id))
        .collect();
    if let Some(id) = g.model(o) {
        wanted.push(("the model".into(), id));
    }
    let missing: Vec<String> = wanted
        .iter()
        .filter(|(_, id)| !has(*id))
        .map(|(what, id)| format!("{what} ({id:08x})"))
        .collect();
    if missing.is_empty() {
        say(
            "animation",
            Status::Ok,
            format!(
                "the model, the rig and the animation graph are in the game ({} reference(s))",
                wanted.len()
            ),
        );
    } else {
        say(
            "animation",
            Status::Problem,
            format!("not in the game: {}", missing.join(", ")),
        );
    }

    name_item(game, index, ws, word(g, o, class::NPC, 18), &mut say);

    // His places.
    let (spots, requests) = spots(game, index, ws, sim_guid, streams)?;
    if spots.is_empty() {
        say(
            "stream",
            Status::NotChecked,
            if requests == 0 {
                "nothing looked at puts him into the world: the changed SimGroups and the streams named here \
                 have no SpecificNpcRequester for him"
                    .into()
            } else {
                "a requester asks for him, but no spawn point belongs to it".into()
            },
        );
    }
    for spot in &spots {
        let ancestors = game.stream_ancestors(&spot.stream)?;
        let found = available(game, ws, &spot.stream, &ancestors);
        let when = match &spot.request {
            Some(message) => format!("by the message `{message}`"),
            None => "when the stream loads".into(),
        };
        match found {
            Ok(()) => say(
                "stream",
                Status::Ok,
                format!("{}: he appears {when}", spot.stream),
            ),
            Err(problem) => say("stream", Status::Problem, problem),
        }
        let (status, text) = ground(game, index, ws, spot);
        say("ground", status, text);
        way(game, index, ws, spot, &mut say)?;
        if conversation(game, ws, g, npc, spot, &mut say)? {
            for o in super::obstacles(game, index, ws, &spot.stream, spot.position)? {
                say("talk", Status::Problem, o.text());
            }
        }
    }
    Ok(Checked {
        designer_name: string(g, o, class::NPC, 2).unwrap_or("").to_owned(),
        template: o.guid.to_string(),
        sim_npc: sim_guid.to_string(),
        ok: items.iter().all(|i| i.status != Status::Problem),
        items,
    })
}

/// Whether the graphs take him up, and lead to where he is sent.
fn way(
    game: &GameInstance,
    index: &ResourceIndex,
    ws: &Workspace,
    spot: &Spot,
    say: &mut impl FnMut(&'static str, Status, String),
) -> Result<()> {
    use crate::level::reach::check::{LevelPeople, level_of};
    let people = LevelPeople::load(game, index, Some(ws), &level_of(&spot.stream))?;
    if people.nets.is_empty() {
        say(
            "way",
            Status::NotChecked,
            "the level has no navigation graphs".into(),
        );
        return Ok(());
    }
    let lost = people.not_reached(spot.object);
    for (errand, reach) in &lost {
        let what = match errand {
            crate::level::reach::people::Errand::Post => "his post",
            crate::level::reach::people::Errand::Scene => "the scene point he is sent to",
        };
        say(
            "way",
            Status::Problem,
            format!("he does not get to {what}: {}", reach.text()),
        );
    }
    if lost.is_empty() {
        // Guards of the game stand on roofs no graph reaches: no fault.
        let text = match people.place(spot.position).reach {
            None => "he can walk from the place by the navigation graphs".to_owned(),
            Some(r) => format!("he stays where he appears: {}", r.text()),
        };
        say("way", Status::Ok, text);
    }
    Ok(())
}

fn name_item(
    game: &GameInstance,
    index: &ResourceIndex,
    ws: &Workspace,
    hash: Option<u32>,
    say: &mut impl FnMut(&'static str, Status, String),
) {
    let Some(hash) = hash.filter(|h| *h != 0) else {
        say("name", Status::Ok, "he has no name of his own".into());
        return;
    };
    let tables = text::language_tables(game, index).unwrap_or_default();
    let mut without = Vec::new();
    let mut shown = None;
    for t in &tables {
        let table = ws
            .current_data(game, t.stream, t.resource)
            .and_then(|d| StringTable::parse(&d));
        match table {
            Ok(table) => match table.find(hash) {
                Some(k) => {
                    let first = table.strings.first().and_then(|c| c.get(k));
                    shown = shown.or_else(|| first.cloned());
                }
                None => without.push(game.streams()[t.stream].stream_name()),
            },
            Err(_) => without.push(game.streams()[t.stream].stream_name()),
        }
    }
    let (status, text) = match (tables.is_empty(), without.is_empty()) {
        (true, _) => (
            Status::NotChecked,
            "the game has no list of languages".to_owned(),
        ),
        (_, true) => (
            Status::Ok,
            format!("`{}` in every language table", shown.unwrap_or_default()),
        ),
        _ => (
            Status::Problem,
            format!("no text {hash:08x} in {}", without.join(", ")),
        ),
    };
    say("name", status, text);
}

/// The spawn points of `SimNpc` `sim`, and how many requesters ask for him.
fn spots(
    game: &GameInstance,
    index: &ResourceIndex,
    ws: &Workspace,
    sim: Guid,
    streams: &[String],
) -> Result<(Vec<Spot>, usize)> {
    let named: Vec<String> = streams.iter().map(|s| normalize_stream(s)).collect();
    let mut at: Vec<(String, GroupAt)> = Vec::new();
    for e in &index.entries {
        if e.header.type_id != TYPE_SIMGROUP {
            continue;
        }
        let stream = game.streams()[e.stream as usize].stream_name();
        let key = crate::workspace::ResourceKey::new(&stream, &e.header);
        if named.contains(&stream) || ws.change(&key).is_some() {
            at.push((
                stream,
                GroupAt::Game(Location {
                    stream: e.stream as usize,
                    resource: e.resource as usize,
                }),
            ));
        }
    }
    for c in ws.changes() {
        if c.is_added() && c.key.type_id == TYPE_SIMGROUP {
            at.push((c.key.stream.clone(), GroupAt::Added(c.key.clone())));
        }
    }
    let mut out = Vec::new();
    let mut requests = 0;
    for (stream, at) in at {
        let g = edit::current_group_at(game, ws, &at)?;
        let asks: Vec<_> = g
            .objects
            .iter()
            .filter(|o| {
                o.class == class::REQUESTER && guid(&g, o, class::REQUESTER, 1) == Some(sim)
            })
            .collect();
        requests += asks.len();
        for ask in asks {
            for point in &g.objects {
                if point.class == class::SPAWN
                    && guid(&g, point, class::SPAWN, 0) == Some(ask.guid)
                    && let Some(m) = g.transform(point)
                {
                    out.push(Spot {
                        object: point.guid,
                        stream: stream.clone(),
                        position: [m[3][0], m[3][1], m[3][2]],
                        request: string(&g, ask, class::REQUESTER, 0).map(str::to_owned),
                        appeared: string(&g, point, class::SPAWN, 6).map(str::to_owned),
                    });
                }
            }
        }
    }
    Ok((out, requests))
}

/// Whether the game can have stream `name` loaded: a table of contents or
/// the workspace lists it with what it needs.
fn available(
    game: &GameInstance,
    ws: &Workspace,
    name: &str,
    ancestors: &[String],
) -> std::result::Result<(), String> {
    if ws.new_stream(name).is_some() {
        return Ok(());
    }
    if game.stream_hash(name).ok().flatten().is_none() {
        return Err(format!(
            "no table of contents lists {name}: the game never loads it, and he never appears"
        ));
    }
    match ancestors
        .iter()
        .find(|a| game.find_stream(a).is_none() && ws.new_stream(a).is_none())
    {
        Some(lost) => Err(format!(
            "{name} needs the stream {lost}, which is not there"
        )),
        None => Ok(()),
    }
}

/// How high above the ground (or how deep under it) a character may be put.
#[cfg(feature = "walk")]
const ABOVE: f32 = 0.5;
#[cfg(feature = "walk")]
const BELOW: f32 = 0.3;

/// Ground under the place, in the zones near it.
#[cfg(feature = "walk")]
fn ground(
    game: &Arc<GameInstance>,
    index: &ResourceIndex,
    ws: &Workspace,
    spot: &Spot,
) -> (Status, String) {
    match ground_height(game, index, ws, &spot.stream, spot.position, &|_| false) {
        Err(why) => (Status::NotChecked, why),
        Ok(None) => (
            Status::Problem,
            "there is no ground under the place: he hangs in the air".into(),
        ),
        Ok(Some(height)) => match spot.position[1] - height {
            d if (-BELOW..=ABOVE).contains(&d) => (
                Status::Ok,
                format!("he stands on the ground ({:.2} m from the point)", d.abs()),
            ),
            d if d > 0.0 => (
                Status::Problem,
                format!("the ground is {d:.2} m below the place: put him at height {height:.2}"),
            ),
            _ => (
                Status::Problem,
                format!("the place is under the ground: put him at height {height:.2}"),
            ),
        },
    }
}

/// `game` with the streams the workspace makes, and their index: new land is
/// ground too. None when `game` has them already or there are none.
#[cfg(feature = "walk")]
pub(crate) fn with_new_land(
    game: &GameInstance,
    index: &ResourceIndex,
    ws: &Workspace,
) -> std::result::Result<Option<(Arc<GameInstance>, ResourceIndex)>, String> {
    if game.has_staged() || ws.new_streams().next().is_none() {
        return Ok(None);
    }
    let staged = ws
        .stage(game)
        .map_err(|e| format!("the new streams cannot be read: {e}"))?;
    let index = staged.staged_index(index);
    Ok(Some((Arc::new(staged), index)))
}

/// Height of the ground at `at`, a place of the level of `stream`: under the
/// point, else above it within 50 m; none when there is no ground. The land
/// of new streams counts, but for those of `but` (a building is not its own
/// ground). The error says why nobody can tell.
#[cfg(feature = "walk")]
pub(crate) fn ground_height(
    game: &Arc<GameInstance>,
    index: &ResourceIndex,
    ws: &Workspace,
    stream: &str,
    at: [f32; 3],
    but: &dyn Fn(&str) -> bool,
) -> std::result::Result<Option<f32>, String> {
    let staged = with_new_land(game, index, ws)?;
    let (game, index) = staged.as_ref().map_or((game, index), |(g, i)| (g, i));
    let mut zones = super::talk::near_zones(game, index, ws, stream, at);
    zones.retain(|&s| !but(&game.streams()[s].stream_name()));
    ground_of(game, index, ws, &zones, at)
}

/// Height of the ground of the city's own zones of `level` at a point: not of
/// the stream `but`, nor of streams the workspace makes.
#[cfg(feature = "walk")]
pub(crate) fn city_ground(
    game: &Arc<GameInstance>,
    index: &ResourceIndex,
    ws: &Workspace,
    level: &str,
    at: [f32; 3],
    but: &str,
) -> std::result::Result<Option<f32>, String> {
    let mut zones = super::talk::near_zones(game, index, ws, level, at);
    zones.retain(|&s| !game.is_staged(s) && game.streams()[s].stream_name() != but);
    ground_of(game, index, ws, &zones, at)
}

#[cfg(not(feature = "walk"))]
pub(crate) fn city_ground(
    _: &Arc<GameInstance>,
    _: &ResourceIndex,
    _: &Workspace,
    _: &str,
    _: [f32; 3],
    _: &str,
) -> std::result::Result<Option<f32>, String> {
    Err("the ground is checked in the editor and by the MCP server".into())
}

#[cfg(feature = "walk")]
fn ground_of(
    game: &Arc<GameInstance>,
    index: &ResourceIndex,
    ws: &Workspace,
    zones: &[usize],
    at: [f32; 3],
) -> std::result::Result<Option<f32>, String> {
    use crate::level::walk::build::Area;
    use crate::level::walk::{Scene, SceneOptions};
    let options = SceneOptions {
        ground: true,
        area: Some(Area {
            centre: at,
            radius: 30.0,
        }),
    };
    let scene = Scene::load(game, index, Some(ws), zones, &options)
        .map_err(|e| format!("the ground cannot be read: {e}"))?;
    let below = |up: f32, reach: f32| {
        scene
            .world
            .below([at[0], at[1] + up, at[2]], reach)
            .map(|(d, _)| at[1] + up - d)
    };
    match below(BELOW, 2000.0).or_else(|| below(50.0, 50.0)) {
        Some(height) => Ok(Some(height)),
        None if zones.is_empty() || scene.stats.built == 0 => {
            Err("no zone with collision is known at the place".into())
        }
        None => Ok(None),
    }
}

#[cfg(not(feature = "walk"))]
pub(crate) fn ground_height(
    _: &Arc<GameInstance>,
    _: &ResourceIndex,
    _: &Workspace,
    _: &str,
    _: [f32; 3],
    _: &dyn Fn(&str) -> bool,
) -> std::result::Result<Option<f32>, String> {
    Err("the ground is checked in the editor and by the MCP server".into())
}

#[cfg(not(feature = "walk"))]
fn ground(_: &Arc<GameInstance>, _: &ResourceIndex, _: &Workspace, _: &Spot) -> (Status, String) {
    (
        Status::NotChecked,
        "the ground is checked in the editor and by the MCP server".into(),
    )
}

/// The dialogue stream he speaks with: that of the settings that listen to
/// his spawn point, else that of the template. Whether the player is to talk to him.
fn conversation(
    game: &GameInstance,
    ws: &Workspace,
    globals: &SimGroup,
    npc: usize,
    spot: &Spot,
    say: &mut impl FnMut(&'static str, Status, String),
) -> Result<bool> {
    let mut path = None;
    // One who sells is to be talked to whatever he says.
    let mut sells = false;
    if let (Some(stream), Some(appeared)) = (game.find_stream(&spot.stream), &spot.appeared) {
        let file = game.open_stream(stream)?;
        for (resource, e) in file.layout().resources.iter().enumerate() {
            if e.header.type_id != TYPE_SIMGROUP {
                continue;
            }
            let g = edit::current_group(game, ws, Location { stream, resource })?;
            for o in g.objects.iter().filter(|o| {
                o.class == class::SETTINGS
                    && string(&g, o, class::SETTINGS, 0)
                        .is_some_and(|m| m.eq_ignore_ascii_case(appeared))
            }) {
                sells |= string(&g, o, class::SETTINGS, 3).is_some();
                path = path.or_else(|| string(&g, o, class::SETTINGS, 27).map(str::to_owned));
            }
        }
    }
    let own = path.is_some();
    let path =
        path.or_else(|| string(globals, &globals.objects[npc], class::NPC, 5).map(str::to_owned));
    let Some(path) = path else {
        return Ok(sells);
    };
    let name = normalize_stream(&path);
    let there = game.find_stream(&name).is_some() || ws.new_stream(&name).is_some();
    let whose = if own { "his own" } else { "that of the base" };
    if there {
        say("conversation", Status::Ok, format!("{name} ({whose})"));
    } else {
        say(
            "conversation",
            Status::Problem,
            format!("no stream {name} ({whose})"),
        );
    }
    Ok(true)
}
