//! Read-only route measurements. Keep one point per polling turn. The first
//! point marks the start, so earlier frames do not enter the statistics.
//! The live protocol does not report external frame caps or window mode.
//! Those fields are explicitly declared by the operator.

use super::{
    Client, LinkError,
    proto::profile::{Stats, TEXTURES},
    quality::{Capture, FRAMES, Run},
};
use crate::game::GameInstance;
use crate::level::{quality::Preview, world_grid};
use crate::workspace::{Workspace, key::normalize_stream};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeSet, HashSet};

pub mod checkpoints;

/// One sample at the start, then about one per second. This limit for
/// recorders is independent of the number of named stops in the plan.
pub const MAX_SAMPLES: usize = 300;

/// Precomputed once before a run. Loaded stream names are measured, their
/// membership in the three WGI grids is inferred from local data.
pub struct Grid {
    city: String,
    names: [HashSet<String>; 3],
    limit: [u32; 3],
}

impl Grid {
    pub fn read(game: &GameInstance, ws: &Workspace, city: &str) -> crate::Result<Self> {
        let view = Preview::read(game, ws, city)?;
        let names = world_grid::stream_names(game, ws)?;
        let grids = world_grid::level_grids(game, ws, city)?;
        let mut sets: [HashSet<String>; 3] = Default::default();
        for (i, set) in sets.iter_mut().enumerate() {
            let grid = grids
                .iter()
                .find(|g| g.grid.main_lod_mask() == Some(1 << i))
                .ok_or_else(|| {
                    crate::Error::InvalidArgument(format!("missing LOD {i} of {city}"))
                })?;
            for cell in &grid.grid.cells {
                if let Some(name) = names.get(&cell.stream_hash.0) {
                    set.insert(normalize_stream(name));
                }
            }
        }
        Ok(Self {
            city: city.into(),
            names: sets,
            limit: view.stream_limit,
        })
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Display {
    #[default]
    Windowed,
    Fullscreen,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct Route {
    pub display: Display,
    pub uncapped_declared: bool,
    points: Vec<Point>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct Point {
    uptime_us: u64,
    presents: u64,
    // Only the intervals since the previous read. None marks a discontinuity.
    intervals_us: Option<Vec<u32>>,
    city: Option<String>,
    edition: String,
    position: Option<[f32; 3]>,
    yaw: Option<f32>,
    time_s: Option<u32>,
    time_rate: Option<f32>,
    resolution: Option<[u16; 2]>,
    vsync: Option<u8>,
    windowed_limiter: Option<u8>,
    fixed_step: Option<u8>,
    sim_hz: Option<f32>,
    committed_mib: Option<f64>,
    free_mib: Option<f64>,
    largest_free_mib: Option<f64>,
    inconsistent_memory: bool,
    textures: Option<usize>,
    streams: usize,
    /// None for files recorded before district tracking was available.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    districts: Option<BTreeSet<String>>,
    estimated_lod_streams: Option<[usize; 3]>,
    lod_limits: Option<[u32; 3]>,
}

#[derive(Debug, Default, Serialize)]
pub struct Summary {
    pub points: usize,
    pub duration_s: f64,
    pub vsync: Option<u8>,
    pub windowed_limiter: Option<u8>,
    pub uncapped_confirmed: bool,
    pub frames: usize,
    pub fps: Option<f64>,
    pub p50_ms: Option<f64>,
    pub p95_ms: Option<f64>,
    pub p99_ms: Option<f64>,
    pub frames_over_50_ms: Option<usize>,
    pub frames_over_100_ms: Option<usize>,
    pub max_ms: Option<f64>,
    pub peak_committed_mib: Option<f64>,
    pub min_free_mib: Option<f64>,
    pub min_largest_free_mib: Option<f64>,
    pub inconsistent_memory: bool,
    pub peak_textures: Option<usize>,
    pub texture_capacity: usize,
    pub spare_textures: Option<usize>,
    pub peak_streams: Option<usize>,
    pub estimated_lod_peaks: Option<[usize; 3]>,
    pub lod_limits: Option<[u32; 3]>,
    pub estimated_lod_spare: Option<[usize; 3]>,
    pub near_limit: bool,
}

#[derive(Debug, Serialize)]
pub struct Delta {
    pub fps: f64,
    pub p50_ms: f64,
    pub p95_ms: f64,
    pub p99_ms: f64,
    pub frames_over_50_ms: i64,
    pub frames_over_100_ms: i64,
    pub max_ms: f64,
    pub peak_streams: i64,
    pub peak_committed_mib: Option<f64>,
    pub min_free_mib: Option<f64>,
}

#[derive(Debug, Copy, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Mismatch {
    FrameCap,
    Display,
    Incomplete,
    City,
    Position,
    Time,
    Clock,
}

impl Route {
    pub fn new(display: Display, uncapped_declared: bool) -> Self {
        Self {
            display,
            uncapped_declared,
            points: vec![],
        }
    }

    pub fn count(&self) -> usize {
        self.points.len()
    }

    pub fn capture(&mut self, c: &mut Client, grids: &[Grid]) -> Result<(), LinkError> {
        if !c.hello().edition_ok || !c.has_profile() {
            return Err(LinkError::Unexpected(
                "route capture requires a supported game with live protocol 7+".into(),
            ));
        }
        let time = c.time_of_day()?;
        let raw = Capture::read(c, false)?;
        let run = Run::of(&raw);
        let profile = &raw.profile;
        let intervals_us = match self.points.last() {
            None => Some(Vec::new()),
            Some(previous) => profile
                .presents
                .checked_sub(previous.presents)
                .and_then(|n| usize::try_from(n).ok())
                .filter(|&n| {
                    profile.present_hooked
                        && profile.uptime_us > previous.uptime_us
                        && n <= profile.present_interval_us.len()
                })
                .map(|n| {
                    profile.present_interval_us[profile.present_interval_us.len() - n..].to_vec()
                }),
        };
        let grid = grids.iter().find(|g| run.city == Some(g.city.as_str()));
        self.points.push(Point {
            uptime_us: profile.uptime_us,
            presents: profile.presents,
            intervals_us,
            edition: run.edition,
            city: run.city.map(str::to_owned),
            position: run.position,
            yaw: raw.yaw,
            time_s: time
                .map(|t| u32::from(t.hour) * 3600 + u32::from(t.minute) * 60 + u32::from(t.second)),
            time_rate: time.map(|t| t.rate),
            resolution: run.clock.back_buffer,
            vsync: run.clock.vsync,
            windowed_limiter: run.clock.windowed_limiter,
            fixed_step: run.clock.fixed_step,
            sim_hz: run.clock.sim_hz,
            committed_mib: run.values[3],
            free_mib: run.values[4],
            largest_free_mib: run.values[5],
            inconsistent_memory: run.inconsistent_memory,
            textures: profile.textures.as_ref().map(|t| t.taken as usize),
            streams: raw.names.len(),
            districts: run.city.map(|city| {
                let prefix = format!("{city}/new/");
                raw.names
                    .iter()
                    .filter(|n| n.starts_with(&prefix))
                    .cloned()
                    .collect()
            }),
            estimated_lod_streams: grid.map(|g| {
                g.names
                    .each_ref()
                    .map(|set| set.intersection(&raw.names).count())
            }),
            lod_limits: grid.map(|g| g.limit),
        });
        Ok(())
    }

    pub fn summary(&self) -> Summary {
        self.segment(&self.points)
    }

    fn segment(&self, points: &[Point]) -> Summary {
        let mut s = Summary {
            points: points.len(),
            texture_capacity: TEXTURES,
            ..Default::default()
        };
        let Some(first) = points.first() else {
            return s;
        };
        let last = points.last().unwrap();
        s.vsync = first
            .vsync
            .filter(|&flag| points.iter().all(|p| p.vsync == Some(flag)));
        s.windowed_limiter = first
            .windowed_limiter
            .filter(|&flag| points.iter().all(|p| p.windowed_limiter == Some(flag)));
        // This is the game's limiter state flag, not proof it waits.
        // Its activation also depends on the sync interval (performance §1).
        s.uncapped_confirmed = self.uncapped_declared && s.vsync == Some(0);
        s.duration_s = last.uptime_us.saturating_sub(first.uptime_us) as f64 / 1e6;
        // The arrival interval of the first observation belongs to the previous leg.
        let intervals = &points[1..];
        let frames: Vec<_> = intervals
            .iter()
            .filter_map(|p| p.intervals_us.as_ref())
            .flatten()
            .copied()
            .collect();
        s.frames = frames.len();
        if s.frames >= FRAMES
            && intervals.iter().all(|p| p.intervals_us.is_some())
            && let Some(stats) = Stats::of(&frames)
            && stats.total_us > 0
        {
            s.fps = Some(stats.per_second());
            s.p50_ms = Some(f64::from(stats.p50_us) / 1000.);
            s.p95_ms = Some(f64::from(stats.p95_us) / 1000.);
            s.p99_ms = Some(f64::from(stats.p99_us) / 1000.);
            s.frames_over_50_ms = Some(frames.iter().filter(|&&t| t > 50_000).count());
            s.frames_over_100_ms = Some(frames.iter().filter(|&&t| t > 100_000).count());
            s.max_ms = Some(f64::from(stats.max_us) / 1000.);
        }
        // A missing value at a checkpoint could hide the peak.
        let extrema = |get: fn(&Point) -> Option<f64>, combine: fn(f64, f64) -> f64| {
            points
                .iter()
                .try_fold(get(first)?, |best, p| Some(combine(best, get(p)?)))
        };
        s.peak_committed_mib = extrema(|p| p.committed_mib, f64::max);
        s.min_free_mib = extrema(|p| p.free_mib, f64::min);
        s.min_largest_free_mib = extrema(|p| p.largest_free_mib, f64::min);
        s.inconsistent_memory = points.iter().any(|p| p.inconsistent_memory);
        s.peak_textures = points
            .iter()
            .try_fold(0usize, |best, p| Some(best.max(p.textures?)));
        s.spare_textures = s.peak_textures.map(|n| TEXTURES.saturating_sub(n));
        s.peak_streams = points.iter().map(|p| p.streams).max();
        s.near_limit = s.min_free_mib.is_some_and(|n| n < 256.)
            || s.min_largest_free_mib.is_some_and(|n| n < 64.)
            || s.peak_textures.is_some_and(|n| n > TEXTURES * 9 / 10);
        if let Some(limits) = first.lod_limits
            && points.iter().all(|p| {
                p.city == first.city
                    && p.lod_limits == Some(limits)
                    && p.estimated_lod_streams.is_some()
            })
        {
            let peaks = std::array::from_fn(|i| {
                points
                    .iter()
                    .map(|p| p.estimated_lod_streams.unwrap()[i])
                    .max()
                    .unwrap()
            });
            s.estimated_lod_peaks = Some(peaks);
            s.lod_limits = Some(limits);
            s.estimated_lod_spare = Some(std::array::from_fn(|i| {
                (limits[i] as usize).saturating_sub(peaks[i])
            }));
            s.near_limit |= (0..3).any(|i| peaks[i].saturating_mul(10) >= limits[i] as usize * 9);
        }
        s
    }

    /// Aligned checkpoints only. No timing delta for a different trip, a
    /// capped capture, missing frames, or an unknown mode or clock.
    pub fn compare(&self, b: &Self) -> Result<Delta, Mismatch> {
        use Mismatch::*;
        if self.points.len() != b.points.len() || self.points.len() < 2 {
            return Err(Incomplete);
        }
        if self.display != b.display {
            return Err(Display);
        }
        if !self.uncapped_declared || !b.uncapped_declared {
            return Err(FrameCap);
        }
        let start = &self.points[0];
        let other = &b.points[0];
        for (x, y) in self.points.iter().zip(&b.points) {
            if x.vsync != Some(0) || y.vsync != Some(0) {
                return Err(FrameCap);
            }
            if x.resolution.is_none()
                || x.resolution != y.resolution
                || x.resolution != start.resolution
                || x.edition != y.edition
                || x.edition != start.edition
            {
                return Err(Display);
            }
            if x.city.is_none() || x.city != y.city || x.city != start.city {
                return Err(City);
            }
            if x.sim_hz.is_none()
                || x.fixed_step.is_none()
                || x.sim_hz != y.sim_hz
                || x.fixed_step != y.fixed_step
                || x.sim_hz != start.sim_hz
                || x.fixed_step != start.fixed_step
                || x.windowed_limiter != y.windowed_limiter
                || x.windowed_limiter != start.windowed_limiter
            {
                return Err(Clock);
            }
            let distance = x.position.zip(y.position).map(|(a, b)| {
                a.into_iter()
                    .zip(b)
                    .map(|(x, y)| (x - y).powi(2))
                    .sum::<f32>()
            });
            if !distance.is_some_and(|n| n <= 25. * 25.)
                || !x
                    .yaw
                    .zip(y.yaw)
                    .is_some_and(|(a, b)| (a - b).cos() >= 15_f32.to_radians().cos())
            {
                return Err(Position);
            }
            let age = x.uptime_us.saturating_sub(start.uptime_us);
            let age_b = y.uptime_us.saturating_sub(other.uptime_us);
            if age.abs_diff(age_b) > 500_000
                || x.time_rate.is_none()
                || x.time_rate != y.time_rate
                || !x.time_s.zip(y.time_s).is_some_and(|(a, b)| {
                    let gap = a.abs_diff(b);
                    a < 86400 && b < 86400 && gap.min(86400 - gap) <= 60
                })
            {
                return Err(Time);
            }
        }
        let (a, b) = (self.summary(), b.summary());
        let diff = |a: Option<usize>, b: Option<usize>| -> Result<i64, Mismatch> {
            let as_i64 = |x: Option<usize>| x.and_then(|n| i64::try_from(n).ok()).ok_or(Incomplete);
            Ok(as_i64(b)? - as_i64(a)?)
        };
        Ok(Delta {
            peak_streams: diff(a.peak_streams, b.peak_streams)?,
            frames_over_50_ms: diff(a.frames_over_50_ms, b.frames_over_50_ms)?,
            frames_over_100_ms: diff(a.frames_over_100_ms, b.frames_over_100_ms)?,
            p50_ms: b.p50_ms.ok_or(Incomplete)? - a.p50_ms.ok_or(Incomplete)?,
            p99_ms: b.p99_ms.ok_or(Incomplete)? - a.p99_ms.ok_or(Incomplete)?,
            fps: b.fps.ok_or(Incomplete)? - a.fps.ok_or(Incomplete)?,
            p95_ms: b.p95_ms.ok_or(Incomplete)? - a.p95_ms.ok_or(Incomplete)?,
            max_ms: b.max_ms.ok_or(Incomplete)? - a.max_ms.ok_or(Incomplete)?,
            peak_committed_mib: b
                .peak_committed_mib
                .zip(a.peak_committed_mib)
                .map(|(b, a)| b - a),
            min_free_mib: b.min_free_mib.zip(a.min_free_mib).map(|(b, a)| b - a),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::live::{Config, fake::FakeGame};

    #[test]
    fn resume_in_queens_records_the_dock_bridge_and_port() {
        let game = FakeGame::start(Config {
            port: 0,
            token: "test".into(),
            writes: false,
            ..Default::default()
        })
        .unwrap();
        let mut client = Client::connect(
            &game.endpoint("test"),
            "route",
            std::time::Duration::from_secs(3),
        )
        .unwrap();
        let plan: checkpoints::Checkpoints = serde_json::from_str(include_str!(
            "../../../../examples/cities/brooklyn-route.json"
        ))
        .unwrap();
        let mut route = Route::new(Display::Windowed, false);
        let mut streams = vec![
            r"gf2\cuba.str",
            r"gf2\miami.str",
            r"gf2\queens.str",
            r"gf2\queens\global\dons_view\dv_zonestream.str",
            r"GF2\Queens\LOCAL.STR",
            r"gf2\queens\local\genna\low\zone2.str",
            r"gf2\queens\new\BK_PIER.str",
        ];
        for (i, position) in [
            [-779.98, 6.586, 133.99],
            [-780., 7.74, 162.],
            [-780., 6.2, 190.],
        ]
        .into_iter()
        .enumerate()
        {
            if i == 1 {
                streams.push("gf2/QUEENS/NEW/bk_port.STR");
            }
            let mut world = game.world.lock().unwrap();
            world.streams = streams.iter().map(|name| name.to_string()).collect();
            world.player.as_mut().unwrap().position = position;
            drop(world);
            route.capture(&mut client, &[]).unwrap();
        }
        let report = plan.evaluate(&route).unwrap();
        assert_eq!(report.visits.len(), 3);
        assert_eq!(report.visits[0].name, "North dock");
        assert_eq!(report.visits[1].district_loaded, Some(true));
        assert_eq!(report.visits[2].district_loaded, Some(true));
        assert_eq!(report.boundaries[0].entered, ["gf2/queens/new/bk_port"]);
        game.world
            .lock()
            .unwrap()
            .streams
            .push("gf2/miami/local".into());
        route.capture(&mut client, &[]).unwrap();
        assert_eq!(route.points[3].city, None);
        assert_eq!(route.points[3].districts, None);
    }

    #[test]
    fn captured_route_rejects_mismatches_and_distinguishes_spare_slots() {
        let game = FakeGame::start(Config {
            port: 0,
            token: "test".into(),
            writes: false,
            ..Default::default()
        })
        .unwrap();
        let mut client = Client::connect(
            &game.endpoint("test"),
            "route",
            std::time::Duration::from_secs(3),
        )
        .unwrap();
        let mut a = Route::new(Display::Windowed, false);
        a.capture(&mut client, &[]).unwrap();
        a.capture(&mut client, &[]).unwrap();
        assert_eq!(a.points[0].intervals_us, Some(vec![]));
        assert_eq!(a.summary().spare_textures, Some(TEXTURES - 5));
        assert_eq!(a.summary().estimated_lod_peaks, None);
        assert_eq!(a.compare(&a).unwrap_err(), Mismatch::FrameCap);
        a.uncapped_declared = true;
        assert_eq!(a.summary().windowed_limiter, Some(1));
        for p in &mut a.points {
            p.estimated_lod_streams = Some([1, 4, 8]);
            p.lod_limits = Some([2, 4, 12]);
            p.time_s = Some(86390);
            p.time_rate = Some(0.);
        }
        a.points[1].intervals_us = Some(vec![10000; FRAMES]);
        a.points[1].uptime_us = a.points[0].uptime_us + 1200000;
        a.points[1].presents = a.points[0].presents + FRAMES as u64;
        assert!(a.summary().near_limit);
        assert_eq!(a.summary().estimated_lod_spare, Some([1, 0, 4]));
        assert_eq!(a.summary().fps, Some(100.));
        let mut b: Route = serde_json::from_str(&serde_json::to_string(&a).unwrap()).unwrap();
        b.points[0].time_s = Some(10);
        b.points[1].intervals_us.as_mut().unwrap()[0] = 20000;
        assert_eq!(a.compare(&b).unwrap().max_ms, 10.);
        b.points[1].intervals_us.as_mut().unwrap()[..4]
            .copy_from_slice(&[50_000, 50_001, 100_000, 110_000]);
        let summary = b.summary();
        assert_eq!(summary.frames_over_50_ms, Some(3));
        assert_eq!(summary.frames_over_100_ms, Some(1));
        assert_eq!(summary.p50_ms, Some(10.));
        assert_eq!(summary.p99_ms, Some(100.));
        assert_eq!(a.compare(&b).unwrap().p99_ms, 90.);
        assert_eq!(b.compare(&a).unwrap().frames_over_50_ms, -3);
        b.points[1].time_s = Some(3600);
        assert_eq!(a.compare(&b).unwrap_err(), Mismatch::Time);
        b.points[1].time_s = Some(86390);
        b.points[1].position = None;
        assert_eq!(a.compare(&b).unwrap_err(), Mismatch::Position);
        b.points[1].position = a.points[1].position;
        b.points[1].intervals_us = None;
        assert_eq!(a.compare(&b).unwrap_err(), Mismatch::Incomplete);
        assert!(b.summary().frames_over_50_ms.is_none());
        assert!(b.summary().p99_ms.is_none());
        b.points[1].textures = None;
        assert!(b.summary().spare_textures.is_none());
        b.display = Display::Fullscreen;
        assert_eq!(a.compare(&b).unwrap_err(), Mismatch::Display);
    }
}
