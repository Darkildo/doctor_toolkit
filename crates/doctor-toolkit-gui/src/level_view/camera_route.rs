//! Reproducible, offscreen captures of the static level. A route has its
//! own camera, visibility and scene, leaving the interactive view alone.
use super::{
    Filter, FlyCamera, LevelView, LodMode, ObjRef, Scene, Side, TINY_PIXELS, Viewport, scene,
};
use crate::render::SceneOptions;
use doctor_toolkit::{
    project::camera_run::{MAX_FRAMES, SIZES},
    time_of_day,
};
use doctor_toolkit_mods::i18n::tr;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeSet, HashMap, HashSet};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct Visibility {
    meshes: bool,
    trees: bool,
    points: bool,
    markers: bool,
    hidden_classes: BTreeSet<u32>,
    zones: BTreeSet<String>,
    classes: BTreeSet<(String, u32)>,
    objects: BTreeSet<(String, [u8; 16])>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct Route {
    pub cameras: Vec<(String, FlyCamera)>,
    pub size: [u32; 2],
    streams: BTreeSet<String>,
    visibility: Visibility,
    finest: bool,
    hide_tiny: bool,
    options: SceneOptions,
    hours: f32,
    city: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(crate) struct Metrics {
    pub objects: usize,
    pub triangles: usize,
    pub draws: usize,
    pub cpu_submit_ns: u64,
    /// The renderer samples recent frames asynchronously. This is not a
    /// timestamp for the requested image.
    pub recent_gpu_ns: Option<u64>,
    pub estimated_mesh_bytes: u64,
    pub estimated_texture_bytes: u64,
}

impl Metrics {
    pub(crate) fn cpu_ms(&self) -> f64 {
        self.cpu_submit_ns as f64 / 1e6
    }
}

pub(crate) struct Pass {
    filter: Filter,
    scene: Scene,
    viewport: Viewport,
    pub edited: bool,
    pub revision: u64,
    pub route: Route,
}

fn stale() -> String {
    tr("camera_route.stale").into()
}

impl LevelView {
    pub(crate) fn camera_route(
        &self,
        cameras: Vec<(String, FlyCamera)>,
        size: [u32; 2],
    ) -> Result<Route, String> {
        let level = self.level().ok_or_else(stale)?;
        let game = &level.source.game;
        let name = |group: usize| game.streams()[level.groups[group].location.stream].stream_name();
        let hidden = &self.filter.hidden;
        let visibility = Visibility {
            meshes: self.filter.meshes,
            trees: self.filter.trees,
            points: self.filter.points,
            markers: self.markers_shown(),
            hidden_classes: self.filter.hidden_classes.iter().copied().collect(),
            zones: hidden
                .groups
                .iter()
                .filter(|&&g| g < level.groups.len())
                .map(|&g| name(g))
                .collect(),
            classes: hidden
                .classes
                .iter()
                .filter(|&&(g, _)| g < level.groups.len())
                .map(|&(g, c)| (name(g), c))
                .collect(),
            objects: hidden
                .objects
                .iter()
                .filter_map(|&r| self.object(r).map(|object| (name(r.group), object.guid.0)))
                .collect(),
        };
        let mut options = self.scene.options;
        options.game = None;
        let streams = level
            .streams
            .iter()
            .map(|&i| game.streams()[i].stream_name())
            .collect();
        let city = crate::render::game_look()
            .then(|| {
                level.streams.iter().find_map(|&i| {
                    time_of_day::city_of(&game.streams()[i].stream_name()).map(str::to_owned)
                })
            })
            .flatten()
            .filter(|name| crate::game_light::city(game, name).is_some());
        Ok(Route {
            cameras,
            size,
            streams,
            visibility,
            finest: self.filter.lod == LodMode::Finest,
            hide_tiny: self.hide_tiny,
            options,
            hours: self.hours,
            city,
        })
    }
}

impl Route {
    pub(crate) fn differences(&self, other: &Self) -> Vec<&'static str> {
        let mut different = vec![];
        for (changed, key) in [
            (self.cameras != other.cameras, "camera_route.poses"),
            (self.size != other.size, "camera_route.resolution"),
            (
                self.visibility != other.visibility || self.streams != other.streams,
                "camera_route.visibility",
            ),
            (
                self.finest != other.finest || self.hide_tiny != other.hide_tiny,
                "camera_route.detail",
            ),
            (
                self.options != other.options
                    || self.city != other.city
                    || self.hours != other.hours,
                "camera_route.shading",
            ),
        ] {
            if changed {
                different.push(tr(key));
            }
        }
        different
    }

    pub(crate) fn begin(&self, view: &LevelView) -> Result<Pass, String> {
        let level = view.level().ok_or_else(stale)?;
        let game = &level.source.game;
        if !SIZES.contains(&self.size)
            || !(1..=MAX_FRAMES).contains(&self.cameras.len())
            || self.cameras.iter().any(|(_, c)| !c.valid())
            || level
                .streams
                .iter()
                .map(|&i| game.streams()[i].stream_name())
                .collect::<BTreeSet<_>>()
                != self.streams
        {
            return Err(stale());
        }
        let v = &self.visibility;
        let mut filter = Filter {
            meshes: v.meshes,
            trees: v.trees,
            points: v.points,
            markers: v.markers,
            hidden_classes: v.hidden_classes.iter().copied().collect(),
            lod: if self.finest {
                LodMode::Finest
            } else {
                LodMode::Distance
            },
            ..Default::default()
        };
        // Check the identity of every hidden object. A duplicate GUID in one
        // group must not compensate for a missing object in another.
        let mut hidden = HashMap::<_, HashMap<_, bool>>::new();
        for (stream, guid) in &v.objects {
            hidden
                .entry(stream.as_str())
                .or_default()
                .insert(*guid, false);
        }
        for (g, group) in level.groups.iter().enumerate() {
            let stream = game.streams()[group.location.stream].stream_name();
            if v.zones.contains(&stream) {
                filter.hidden.groups.insert(g);
            }
            for (s, c) in &v.classes {
                if *s == stream {
                    filter.hidden.classes.insert((g, *c));
                }
            }
            if let Some(targets) = hidden.get_mut(stream.as_str()) {
                for obj in &group.objects {
                    if let Some(found) = targets.get_mut(&obj.guid.0) {
                        if *found {
                            return Err(stale());
                        }
                        *found = true;
                        filter.hidden.objects.insert(ObjRef {
                            group: g,
                            object: obj.index,
                        });
                    }
                }
            }
        }
        if filter.hidden.objects.len() != v.objects.len() {
            return Err(stale());
        }
        let mut scene = Scene {
            options: self.options,
            ..Default::default()
        };
        if let Some(name) = &self.city {
            let city = crate::game_light::city(game, name).ok_or_else(stale)?;
            let look = crate::render::GameLook::from_look(
                &city.at(crate::game_light::seconds(self.hours)),
            );
            if scene.options.lamps {
                scene.lights = scene::scene_lights(&view.lights, look.night);
            }
            scene.options.game = Some(look);
        }
        Ok(Pass {
            scene,
            filter,
            viewport: Viewport::default(),
            edited: view.side == Side::Edited,
            revision: view.revision(),
            route: self.clone(),
        })
    }
}

impl Pass {
    pub(crate) fn capture(
        &mut self,
        level: &LevelView,
        index: usize,
    ) -> Result<(Metrics, Vec<u8>), String> {
        if self.revision != level.revision()
            || self.edited != (level.side == Side::Edited)
            || level.busy()
            || !level.preview.is_empty()
            || level.drag.is_some()
            || level.walk.active
        {
            return Err(stale());
        }
        let Some(gpu) = &level.gpu else {
            return Err(tr("camera_route.no_gpu").into());
        };
        let size = self.route.size;
        let camera = &self.route.cameras.get(index).ok_or_else(stale)?.1;
        let view = camera.view(size[0] as f32 / size[1] as f32);
        self.filter.min_angle = if self.route.hide_tiny {
            TINY_PIXELS * camera.fov_y / size[1] as f32
        } else {
            0.
        };
        let visible = scene::fill(
            &mut self.scene,
            &level.items,
            camera.lod_eye(),
            &self.filter,
            &|k| level.spheres.get(&k).copied(),
        );
        let mut indices = vec![];
        let mut renderer = gpu.lock();
        renderer.render_tracked(
            &mut self.viewport,
            size,
            &self.scene,
            &view,
            Some(&mut indices),
        );
        let stats = renderer.stats;
        let pixels = renderer
            .read_pixels(&self.viewport)
            .ok_or_else(|| tr("camera_route.no_gpu").to_owned())?
            .2;
        let metrics = Metrics {
            objects: indices
                .iter()
                .filter_map(|&i| level.items.get(*visible.get(i as usize)?)?.object)
                .collect::<HashSet<_>>()
                .len(),
            triangles: stats.triangles,
            draws: stats.draw_calls,
            cpu_submit_ns: stats.cpu_time.as_nanos() as u64,
            recent_gpu_ns: stats.gpu_time.map(|t| t.as_nanos() as u64),
            estimated_mesh_bytes: renderer.mesh_bytes(),
            estimated_texture_bytes: renderer.texture_bytes() as u64,
        };
        Ok((metrics, pixels))
    }
}
