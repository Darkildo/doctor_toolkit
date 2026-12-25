//! Whether a man can stand at a place: ground under his feet, and no wall
//! around him.

use std::sync::Arc;

use serde::Serialize;

use crate::Result;
use crate::game::{GameInstance, ResourceIndex};
use crate::level::Location;
use crate::level::walk::Scene;
use crate::level::walk::build::Area;
use crate::level::walk::physics::{BodySize, Outcome, Owner, walk_to};
use crate::level::walk::{SceneOptions, middle};
use crate::workspace::Workspace;

/// The part of a man that must be free: thinner than he is and without his
/// feet and head, so that a step, a table edge or a low lamp is no wall.
const CORE: (f32, f32, f32) = (0.6, 1.5, 0.15);
/// Farther than this under his feet the ground is no ground to stand on;
/// the game drops a new character down to it.
pub const DROP: f32 = 2.5;
/// Deeper than this in the ground he is under it.
pub const UNDER: f32 = 0.5;

/// What is at a place a man is put to.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Stand {
    /// Metres from the place down to the ground; negative when he is under
    /// it. None without any ground.
    pub ground: Option<f32>,
    /// The place is inside a wall: the zone and the object.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub inside: Option<Inside>,
}

/// The object a place is inside of.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Inside {
    pub stream: String,
    pub object: usize,
    #[serde(skip)]
    pub at: Option<Location>,
}

/// The collision around some places near each other, to ask about them.
pub fn scene(
    game: &Arc<GameInstance>,
    index: &ResourceIndex,
    ws: Option<&Workspace>,
    streams: &[usize],
    places: &[[f32; 3]],
) -> Result<Scene> {
    let (centre, reach) = middle(places);
    let options = SceneOptions {
        ground: true,
        area: Some(Area {
            centre,
            radius: reach + 20.0,
        }),
    };
    Scene::load(game, index, ws, streams, &options)
}

/// Whether a man at `at` can take a step to any side.
fn can_leave(scene: &Scene, at: [f32; 3]) -> bool {
    const STEP: f32 = 1.2;
    let body = BodySize::default();
    (0..8).any(|k| {
        let a = k as f32 * std::f32::consts::FRAC_PI_4;
        let to = [at[0] + a.sin() * STEP, at[1], at[2] + a.cos() * STEP];
        let from = [at[0], at[1] + 0.05, at[2]];
        matches!(walk_to(&scene.world, &body, from, to).0, Outcome::Reached)
    })
}

/// Looks at one place.
pub fn stand(game: &GameInstance, scene: &Scene, at: [f32; 3]) -> Stand {
    let (bottom, top, radius) = CORE;
    let core = BodySize {
        height: top - bottom,
        radius,
        ..BodySize::default()
    };
    let inside = scene
        .world
        .overlapping(&core, [at[0], at[1] + bottom, at[2]])
        // Beside a crate or in a doorway he steps out of it.
        .filter(|_| !can_leave(scene, at))
        .map(|o: Owner| {
            let level = if o.layer == 0 {
                Some(&scene.level)
            } else {
                scene.ground.as_ref()
            };
            let place = level
                .and_then(|l| l.groups.get(o.object.0))
                .map(|g| g.location);
            Inside {
                stream: place.map_or_else(String::new, |l| game.streams()[l.stream].stream_name()),
                object: o.object.1,
                at: place,
            }
        });
    // From the height of the knees: a kerb or a floor drawn a little higher
    // than the place is still under him.
    const KNEES: f32 = 0.5;
    let below = |up: f32, reach: f32| {
        scene
            .world
            .below([at[0], at[1] + up, at[2]], reach)
            .map(|(d, _)| d - up)
    };
    Stand {
        ground: below(KNEES, 500.0).or_else(|| below(50.0, 50.0)),
        inside,
    }
}
