//! Which zones a [`Scene`] is built from and what is asked of it, the same
//! for the MCP server and Python: zones by name or prefix, the world around
//! a place, the ground under a point and under objects that were moved.

use std::sync::Arc;

use super::build::Area;
use super::physics::{Owner, V3};
use super::{Scene, SceneOptions};
use crate::game::{GameInstance, ResourceIndex};
use crate::level::{Location, RowMatrix, TYPE_SIMGROUP};
use crate::workspace::Workspace;
use crate::{Error, Result};

/// Streams a collision world may be built from at once.
pub const MAX_STREAMS: usize = 60;
/// Collision farther than this from the place of interest is left out.
const AREA: f32 = 300.0;

/// Streams with SimGroups named by `texts`: exact names or prefixes.
pub fn zone_streams(
    game: &GameInstance,
    index: &ResourceIndex,
    texts: &[String],
) -> Result<Vec<usize>> {
    let bad = Error::InvalidArgument;
    let mut out: Vec<usize> = Vec::new();
    for text in texts {
        let want = text.trim().replace('\\', "/").to_ascii_lowercase();
        let want = want.trim_end_matches(".str").trim_end_matches('/');
        if want.is_empty() || want.contains("..") {
            return Err(bad(format!(
                "`{text}` is not a stream or a prefix of streams"
            )));
        }
        let exact = game.find_stream(want);
        let before = out.len();
        for e in &index.entries {
            if e.header.type_id != TYPE_SIMGROUP {
                continue;
            }
            let s = e.stream as usize;
            let matches = match exact {
                Some(x) => s == x,
                None => game.streams()[s]
                    .stream_name()
                    .to_ascii_lowercase()
                    .starts_with(&format!("{want}/")),
            };
            if matches && !out.contains(&s) {
                out.push(s);
            }
        }
        if out.len() == before && exact.is_none() {
            return Err(bad(format!("no stream with SimGroups at `{text}`")));
        }
    }
    if out.len() > MAX_STREAMS {
        return Err(bad(format!(
            "{} streams: narrow the zones to at most {MAX_STREAMS}",
            out.len()
        )));
    }
    Ok(out)
}

/// The ground under a point.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Under {
    pub ground: V3,
    /// How far the point is above it; negative when the point is below.
    pub height: f32,
    /// Nothing is below the point: this is the ground it is under.
    pub from_above: bool,
    pub owner: Option<Owner>,
}

impl Scene {
    /// The collision of `streams` and of the ground of their districts
    /// around `centre`, as far as `reach` metres and 300 more.
    pub fn around(
        game: &Arc<GameInstance>,
        index: &ResourceIndex,
        ws: Option<&Workspace>,
        streams: &[usize],
        centre: V3,
        reach: f32,
    ) -> Result<Self> {
        if streams.is_empty() {
            return Err(Error::InvalidArgument(
                "no zone to take the collision from: name the streams whose collision counts"
                    .into(),
            ));
        }
        let area = Some(Area {
            centre,
            radius: AREA + reach,
        });
        Self::load(
            game,
            index,
            ws,
            streams,
            &SceneOptions { ground: true, area },
        )
    }

    /// The ground straight below `point`, or — when nothing is below — the
    /// one it is under. `None` when there is no collision on the vertical.
    pub fn under(&self, point: V3) -> Option<Under> {
        let [x, y, z] = point;
        let found = |(toi, owner): (f32, Option<Owner>), raised: f32| Under {
            ground: [x, y - (toi - raised), z],
            height: toi - raised,
            from_above: raised > 1.0,
            owner,
        };
        self.world
            .below([x, y + 0.05, z], 2000.0)
            .map(|hit| found(hit, 0.05))
            .or_else(|| {
                self.world
                    .below([x, y + 1000.0, z], 2000.0)
                    .map(|hit| found(hit, 1000.0))
            })
    }

    /// Puts objects on the ground at the places they are moved to
    /// ([`Self::drop_height`]): `moves` are the SimGroup in the game files
    /// (when it is there) with the object, its matrix now and the new one,
    /// which gets the height. Returns the numbers of the moves without
    /// ground.
    pub fn put_on_ground(&self, moves: &mut [GroundMove]) -> Vec<usize> {
        let mut without = Vec::new();
        for (i, (at, current, new)) in moves.iter_mut().enumerate() {
            let in_level = at.and_then(|(l, o)| self.object(l, o));
            let place = |m: &RowMatrix| [m[3][0], m[3][1], m[3][2]];
            match self.drop_height(in_level, place(current), place(new)) {
                Some(dy) => new[3][1] += dy,
                None => without.push(i),
            }
        }
        without
    }
}

/// An object to put on the ground ([`Scene::put_on_ground`]).
pub type GroundMove = (Option<(Location, usize)>, RowMatrix, RowMatrix);

/// The middle of `points` and how far the farthest one is from it on the
/// plan: what [`Scene::around`] takes for several objects.
pub fn middle(points: &[V3]) -> (V3, f32) {
    let n = points.len().max(1) as f32;
    let mut centre = [0.0f32; 3];
    for p in points {
        for k in 0..3 {
            centre[k] += p[k] / n;
        }
    }
    let reach = points
        .iter()
        .map(|p| ((p[0] - centre[0]).powi(2) + (p[2] - centre[2]).powi(2)).sqrt())
        .fold(0.0f32, f32::max);
    (centre, reach)
}
