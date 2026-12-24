//! The placed objects of zones as a list: what the MCP tool
//! `level_objects` and `Workspace.objects` of Python give.

use std::collections::BTreeSet;

use super::edit::GroupAt;
use super::{Location, TYPE_SIMGROUP};
use crate::game::{GameInstance, ResourceIndex};
use crate::logic_graph::{LogicSchema, scope};
use crate::resource::simgroup::{Guid, SimGroup};
use crate::workspace::Workspace;
use crate::{Error, Result};

/// Which objects to list.
#[derive(Debug, Clone, Default)]
pub struct Query {
    /// A stream, or a prefix of streams (`gf2/miami/local/bonita`).
    pub stream: String,
    /// Part of the class or of the name, any case.
    pub filter: Option<String>,
    /// Only objects within so many metres of a point, the nearest first.
    pub near: Option<([f32; 3], f32)>,
    /// Most streams with SimGroups the prefix may cover.
    pub max_streams: usize,
}

/// One object.
#[derive(Debug, Clone, PartialEq)]
pub struct Row {
    pub group: GroupAt,
    pub object: usize,
    pub class: String,
    pub name: String,
    pub guid: Guid,
    /// The translation of its matrix; `None` for an object without a place.
    pub position: Option<[f32; 3]>,
    /// Id of its metamodel.
    pub model: Option<u32>,
    /// Metres from the point of [`Query::near`].
    pub distance: Option<f32>,
}

/// What [`list`] found.
#[derive(Debug, Clone, Default)]
pub struct Listed {
    pub rows: Vec<Row>,
    /// Streams with SimGroups the query covers.
    pub streams: usize,
    /// Every SimGroup read, with the number of its objects.
    pub groups: Vec<(GroupAt, usize)>,
    /// SimGroups that could not be read.
    pub unreadable: usize,
}

/// The objects of the SimGroups of the zones `query` names, as the workspace
/// has them, those it added and that are not in the game files yet included.
pub fn list(
    game: &GameInstance,
    index: &ResourceIndex,
    ws: Option<&Workspace>,
    query: &Query,
) -> Result<Listed> {
    let want = query.stream.trim().replace('\\', "/").to_ascii_lowercase();
    let want = want.trim_end_matches(".str").trim_end_matches('/');
    if want.is_empty() || want.contains("..") {
        return Err(Error::InvalidArgument(
            "give a stream or a prefix of streams, e.g. gf2/miami/local/bonita".into(),
        ));
    }
    let below = |name: &str| name == want || name.starts_with(&format!("{want}/"));
    let exact = game.find_stream(want);
    let mut at: Vec<Location> = Vec::new();
    let mut streams = BTreeSet::new();
    for e in &index.entries {
        let s = e.stream as usize;
        if e.header.type_id == TYPE_SIMGROUP
            && match exact {
                Some(x) => s == x,
                None => below(&game.streams()[s].stream_name().to_ascii_lowercase()),
            }
        {
            streams.insert(s);
            at.push(Location {
                stream: s,
                resource: e.resource as usize,
            });
        }
    }
    if streams.len() > query.max_streams {
        return Err(Error::InvalidArgument(format!(
            "`{}` covers {} streams with SimGroups; narrow it to at most {}",
            query.stream,
            streams.len(),
            query.max_streams
        )));
    }
    let (loaded, errors) = scope::load(game, ws, &at);
    let mut groups: Vec<(GroupAt, SimGroup)> = Vec::new();
    for g in loaded {
        groups.push((GroupAt::Game(g.location), g.group));
    }
    // SimGroups the workspace added that `game` does not have as files.
    for c in ws.iter().flat_map(|w| w.changes()) {
        if c.is_added()
            && c.key.type_id == TYPE_SIMGROUP
            && below(&c.key.stream.to_ascii_lowercase())
            && !in_files(game, &c.key)?
            && let Some(data) = ws.map(|w| w.data(&c.key)).transpose()?.flatten()
            && let Ok(g) = SimGroup::parse(&data)
        {
            groups.push((GroupAt::Added(c.key.clone()), g));
        }
    }
    if groups.is_empty() && errors.is_empty() {
        let text = match exact {
            Some(_) => format!("the stream `{}` has no SimGroups", query.stream),
            None => format!("no SimGroups in `{}` or below it", query.stream),
        };
        return Err(Error::InvalidArgument(text));
    }
    let schema = LogicSchema::gf2();
    let filter = query.filter.as_deref().map(str::to_lowercase);
    let mut rows = Vec::new();
    for (at, group) in &groups {
        for (i, o) in group.objects.iter().enumerate() {
            let class = o
                .class_name()
                .or_else(|| schema.class_name(o.class))
                .map_or_else(|| format!("{:08x}", o.class), str::to_owned);
            let name = group.object_name(o).unwrap_or_default();
            if let Some(f) = &filter
                && !class.to_lowercase().contains(f)
                && !name.to_lowercase().contains(f)
            {
                continue;
            }
            let position = group.transform(o).map(|m| [m[3][0], m[3][1], m[3][2]]);
            let distance = match (query.near, position) {
                (Some((centre, radius)), Some(p)) => {
                    let d = (0..3)
                        .map(|k| (p[k] - centre[k]).powi(2))
                        .sum::<f32>()
                        .sqrt();
                    if d > radius {
                        continue;
                    }
                    Some(d)
                }
                (Some(_), None) => continue,
                (None, _) => None,
            };
            rows.push(Row {
                group: at.clone(),
                object: i,
                class,
                name: name.to_string(),
                guid: o.guid,
                position,
                model: group.model(o),
                distance,
            });
        }
    }
    if query.near.is_some() {
        rows.sort_by(|a, b| {
            a.distance
                .unwrap_or_default()
                .total_cmp(&b.distance.unwrap_or_default())
        });
    }
    Ok(Listed {
        rows,
        streams: streams.len(),
        groups: groups
            .into_iter()
            .map(|(at, g)| (at, g.objects.len()))
            .collect(),
        unreadable: errors.len(),
    })
}

/// Whether the resource `key` is in a file of `game` (staged ones included).
fn in_files(game: &GameInstance, key: &crate::workspace::ResourceKey) -> Result<bool> {
    let Some(stream) = game.find_stream(&key.stream) else {
        return Ok(false);
    };
    Ok(key.find_in(game.open_stream(stream)?.layout()).is_some())
}
