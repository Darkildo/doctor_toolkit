//! Streaming profile capture and like-for-like comparison for the editor and MCP.
//! Reads counters without a reset or game writes. Estimated resource and LOD
//! counts match loaded stream names against local game data.

use super::{Client, LinkError, proto};
use crate::game::{GameInstance, ResourceIndex};
use crate::level::{
    quality::{CITIES, Preview},
    world_grid,
};
use crate::workspace::{Workspace, key::normalize_stream};
use proto::profile::{Profile, Stats, TEXTURES};
use std::collections::HashSet;

/// Minimum number of recent present intervals needed for a frame measurement.
pub const FRAMES: usize = 120;

/// Network reads only on the link thread. No pause, sampling or writes.
pub struct Capture {
    pub second: bool,
    position: Option<[f32; 3]>,
    pub(super) yaw: Option<f32>,
    pub(super) names: HashSet<String>,
    pub(super) profile: Profile,
    edition: String,
}

impl Capture {
    pub fn read(client: &mut Client, second: bool) -> Result<Self, LinkError> {
        let player = client.player()?;
        let position = player.as_ref().map(|p| p.position);
        let yaw = player.map(|p| p.yaw());
        let names = client
            .streams()?
            .into_iter()
            .map(|s| normalize_stream(&s.name))
            .collect();
        let profile = client.profile(false, true, 0)?;
        Ok(Self {
            second,
            yaw,
            position,
            names,
            profile,
            edition: client.hello().edition.clone(),
        })
    }

    pub fn summary(
        &self,
        game: Option<&GameInstance>,
        index: Option<&ResourceIndex>,
        ws: Option<&Workspace>,
    ) -> Run {
        let mut run = Run::of(self);
        if let (Some(game), Some(index)) = (game, index) {
            let streams: HashSet<_> = game
                .streams()
                .iter()
                .enumerate()
                .filter_map(|(i, f)| self.names.contains(&f.stream_name()).then_some(i as u32))
                .collect();
            if !streams.is_empty() {
                run.values[8] = Some(
                    index
                        .entries
                        .iter()
                        .filter(|e| streams.contains(&e.stream))
                        .count() as f64,
                );
            }
            if let Some(city) = run.city
                && let Some(ws) = ws
                && let Ok(view) = Preview::read(game, ws, city)
                && let Ok(names) = world_grid::stream_names(game, ws)
                && let Ok(grids) = world_grid::level_grids(game, ws, city)
            {
                for (i, limit) in view.stream_limit.into_iter().enumerate() {
                    if let Some(grid) = grids
                        .iter()
                        .find(|g| g.grid.main_lod_mask() == Some(1 << i))
                    {
                        let n = grid
                            .grid
                            .cells
                            .iter()
                            .filter_map(|c| names.get(&c.stream_hash.0))
                            .filter(|s| self.names.contains(&normalize_stream(s)))
                            .count();
                        run.values[9 + i] = Some(n as f64);
                        run.near_limit |= n * 10 >= limit as usize * 9;
                    }
                }
            }
        }
        run
    }
}

#[derive(Debug, Default)]
pub struct Run {
    pub city: Option<&'static str>,
    pub position: Option<[f32; 3]>,
    pub edition: String,
    pub clock: proto::profile::Clock,
    pub values: [Option<f64>; 12],
    pub near_limit: bool,
    pub inconsistent_memory: bool,
}

/// Live names are normalized at capture. Resume keeps all three city
/// roots resident, but only the active city supplies the local world.
/// A custom district can contradict this evidence during a transition.
/// It cannot select a city by itself.
fn active_city(names: &HashSet<String>) -> Option<&'static str> {
    let mut local = None;
    let mut district = None;
    for city in CITIES {
        for name in names {
            let Some(path) = name.strip_prefix(city) else {
                continue;
            };
            let marker = if path == "/local" || path.starts_with("/local/") {
                &mut local
            } else if path.starts_with("/new/") {
                &mut district
            } else {
                continue;
            };
            if marker.replace(city).is_some_and(|other| other != city) {
                return None;
            }
        }
    }
    let city = local.or_else(|| {
        // Direct -stream starts can expose just one root.
        let mut roots = CITIES.into_iter().filter(|city| names.contains(*city));
        roots.next().filter(|_| roots.next().is_none())
    })?;
    (names.contains(city) && district.is_none_or(|d| d == city)).then_some(city)
}

impl Run {
    pub(super) fn of(c: &Capture) -> Self {
        let profile = &c.profile;
        let mut r = Self {
            city: active_city(&c.names),
            position: c.position,
            edition: c.edition.clone(),
            clock: profile.clock,
            ..Self::default()
        };
        let frames = &profile.present_interval_us;
        if profile.present_hooked
            && frames.len() >= FRAMES
            && let Some(s) = Stats::of(&frames[frames.len() - FRAMES..])
            && s.total_us > 0
        {
            r.values[0] = Some(s.per_second());
            r.values[1] = Some(f64::from(s.p95_us) / 1000.);
            r.values[2] = Some(f64::from(s.max_us) / 1000.);
        }
        if let Some(m) = profile.memory.filter(|m| m.finished) {
            r.values[3] = Some(m.committed as f64 / 1048576.);
            // Wine may count almost all free space as reserved. If the
            // two queries disagree substantially, do not infer fragmentation
            // from VirtualQuery (docs/analysis/performance.md §5).
            r.inconsistent_memory =
                m.total_virtual > 0 && m.free.abs_diff(m.avail_virtual) > 64 << 20;
            let free = if m.total_virtual > 0 {
                m.avail_virtual
            } else {
                m.free
            };
            r.values[4] = Some(free as f64 / 1048576.);
            r.near_limit |= free < 256 << 20;
            if !r.inconsistent_memory {
                r.values[5] = Some(m.largest_free as f64 / 1048576.);
                r.near_limit |= m.largest_free < 64 << 20;
            }
        }
        if let Some(t) = &profile.textures {
            r.values[6] = Some(f64::from(t.taken));
            r.near_limit |= t.taken as usize * 10 >= TEXTURES * 9;
        }
        r.values[7] = Some(c.names.len() as f64);
        r
    }

    pub fn comparable(&self, b: &Self) -> bool {
        self.city.is_some()
            && self.city == b.city
            && self.edition == b.edition
            && self.clock.back_buffer.is_some()
            && self.clock.back_buffer == b.clock.back_buffer
            && self.clock.vsync == b.clock.vsync
            && self.clock.windowed_limiter == b.clock.windowed_limiter
            && self.clock.fixed_step == b.clock.fixed_step
            && self.clock.sim_hz == b.clock.sim_hz
            && self.position.zip(b.position).is_some_and(|(a, b)| {
                a.into_iter()
                    .zip(b)
                    .map(|(x, y)| (x - y).powi(2))
                    .sum::<f32>()
                    <= 25. * 25.
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::live;
    use proto::profile::{Clock, MemoryMap, TextureUse};

    #[test]
    fn capture_reads_memory_and_streams_without_writes_or_reset() {
        let game = live::fake::FakeGame::start(live::Config {
            port: 0,
            token: "test".into(),
            writes: false,
            ..Default::default()
        })
        .unwrap();
        let mut client = Client::connect(
            &game.endpoint("test"),
            "quality",
            std::time::Duration::from_secs(5),
        )
        .unwrap();
        let a = Capture::read(&mut client, false).unwrap();
        let b = Capture::read(&mut client, true).unwrap();
        assert_eq!(a.profile.reset_at_us, b.profile.reset_at_us);
        let sample = Run::of(&a);
        assert!(sample.values[3].is_some());
        assert_eq!(sample.values[6], Some(5.));
        assert_eq!(
            sample.values[7],
            Some(client.streams().unwrap().len() as f64)
        );
    }

    #[test]
    fn root_only_direct_launch_and_ambiguous_menu_or_transition() {
        let city =
            |paths: &[&str]| active_city(&paths.iter().map(|p| normalize_stream(p)).collect());
        for root in CITIES {
            assert_eq!(city(&[root]), Some(root));
            let subtree = format!("{root}/local/sky/sky.str");
            assert_eq!(
                city(&[CITIES[0], CITIES[1], CITIES[2], &subtree]),
                Some(root)
            );
        }
        let mixed = [r"GF2\Cuba.str", "gf2/MIAMI", "GF2/Queens.STR"];
        assert_eq!(city(&mixed), None);
        let mut names = mixed.to_vec();
        names.extend([
            "gf2/queens/global/dons_view",
            "gf2/miami/localized",
            "gf2/cuba_global",
        ]);
        assert_eq!(city(&names), None);
        names.push("gf2/queens/new/bk_pier");
        assert_eq!(city(&names), None);
        names.push(r"GF2\QUEENS\LOCAL.str");
        assert_eq!(city(&names), Some("gf2/queens"));
        names.push("gf2/cuba/local/ocean/ocean");
        assert_eq!(city(&names), None);
        assert_eq!(city(&["gf2/miami", "gf2/cuba/local"]), None);
        assert_eq!(city(&["gf2/miami", "gf2/cuba/new/stale"]), None);
        assert_eq!(city(&["gf2/miami/local"]), None);
    }

    #[test]
    fn only_complete_samples_count_and_runs_must_match() {
        let mut c = Capture {
            second: false,
            yaw: None,
            edition: "PC".into(),
            position: Some([0.; 3]),
            names: HashSet::from(["gf2/queens".into()]),
            profile: Profile {
                present_hooked: true,
                present_interval_us: vec![20000; FRAMES - 1],
                memory: Some(MemoryMap::default()),
                clock: Clock {
                    back_buffer: Some([1920, 1080]),
                    ..Default::default()
                },
                ..Default::default()
            },
        };
        let empty = Run::of(&c);
        assert!(empty.values[..7].iter().all(Option::is_none));
        assert!(!empty.near_limit);
        c.profile.memory = Some(MemoryMap {
            finished: true,
            total_virtual: 2047 << 20,
            avail_virtual: 1577 << 20,
            free: 6 << 20,
            largest_free: 1 << 20,
            ..Default::default()
        });
        let wine = Run::of(&c);
        assert!(wine.inconsistent_memory && !wine.near_limit);
        assert_eq!(wine.values[4], Some(1577.));
        assert_eq!(wine.values[5], None);
        c.profile.present_interval_us.push(20000);
        c.profile.textures = Some(TextureUse {
            taken: 3700,
            ..Default::default()
        });
        let a = Run::of(&c);
        assert!(a.near_limit);
        assert_eq!(a.values[0], Some(50.));
        assert_eq!(a.values[2], Some(20.));
        c.position = Some([25., 0., 0.]);
        assert!(a.comparable(&Run::of(&c)));
        c.position = Some([26., 0., 0.]);
        assert!(!a.comparable(&Run::of(&c)));
        c.position = a.position;
        c.profile.clock.back_buffer = None;
        assert!(!a.comparable(&Run::of(&c)));
        c.profile.clock = a.clock;
        c.names = HashSet::from(["gf2/cuba".into()]);
        assert!(!a.comparable(&Run::of(&c)));
        c.names.insert("gf2/queens".into());
        assert!(!a.comparable(&Run::of(&c)));
    }
}
