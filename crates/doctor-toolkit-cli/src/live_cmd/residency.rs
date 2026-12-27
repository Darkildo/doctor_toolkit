//! Read-only probes of camera clipping, streaming and the game's resource
//! table. The measurements deliberately distinguish a stream from a model,
//! a table entry from a file read, and a sampled peak from a memory limit.
use super::LinkArgs;
use anyhow::{Context, Result, bail};
use clap::Args;
use doctor_toolkit::{
    game::GameInstance,
    level::{TYPE_MATERIAL, TYPE_MESH, TYPE_METAMODEL, reach::check::level_of},
    live::{
        Client,
        proto::{Loaded, Pose},
    },
    resource::{
        texture::{TYPE_TG4D, TYPE_TG4H},
        wgi::{self, Cell, WorldGrid},
    },
    workspace::key::normalize_stream,
};
use serde_json::{Value, json};
use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

#[derive(Args)]
pub struct Probe {
    /// Zone to watch (exact stream name).
    #[arg(long)]
    stream: String,
    /// Optional game assets to index instead of --game, e.g. a clean reference copy.
    #[arg(long)]
    data: Option<PathBuf>,
    /// List the WGI cells and automatic resource selection without connecting.
    #[arg(long)]
    plan: bool,
    /// Sample 1..4 resources per type. Prefer local meshes and widely shared textures/materials.
    #[arg(long,default_value_t=2,value_parser=clap::value_parser!(u32).range(1..=4))]
    per_kind: u32,
    /// Number of observations of the running game.
    #[arg(long,default_value_t=10,value_parser=clap::value_parser!(u32).range(1..=300))]
    samples: u32,
    /// Minimum time between the starts of two observations.
    #[arg(long,default_value_t=1000,value_parser=clap::value_parser!(u64).range(250..=60_000))]
    interval_ms: u64,
    /// Walk the process address space too (can take two seconds per sample).
    #[arg(long)]
    memory: bool,
    #[command(flatten)]
    link: LinkArgs,
}

type Id = [u32; 4];
type Point = [f32; 3];

struct Asset {
    kind: &'static str,
    ids: Id,
    bytes: u32,
    sources: BTreeSet<String>,
    conflicting: bool,
}

impl Asset {
    fn geometry(&self) -> bool {
        matches!(self.kind, "mesh" | "metamodel")
    }
    fn describe(&self) -> Value {
        json!({"kind":self.kind,"ids":self.ids.map(|v|format!("{v:08x}")).join("."),
            "source_streams":self.sources.len(),"examples":self.sources.iter().take(4).collect::<Vec<_>>(),
            "file_data_bytes":self.bytes})
    }
}

struct Plan {
    stream: String,
    assets: Vec<Asset>,
    cells: Vec<Cell>,
    conflicts: usize,
    unreadable: usize,
}

const KINDS: [(u32, &str); 5] = [
    (TYPE_MESH, "mesh"),
    (TYPE_METAMODEL, "metamodel"),
    (TYPE_TG4H, "tg4h"),
    (TYPE_TG4D, "tg4d"),
    (TYPE_MATERIAL, "material"),
];

fn cells(game: &GameInstance, name: &str) -> Result<Vec<Cell>> {
    let Some(hash) = game.stream_hash(name)? else {
        return Ok(vec![]);
    };
    let Some(root) = game.find_stream(&level_of(name)) else {
        return Ok(vec![]);
    };
    let file = game.open_stream(root)?;
    let mut found = Vec::new();
    for (i, r) in file.layout().resources.iter().enumerate() {
        if r.header.type_id == wgi::TYPE_WGI {
            let grid = WorldGrid::parse(&file.resource_data(i)?)?;
            found.extend(grid.cells.into_iter().filter(|c| c.stream_hash.0 == hash));
        }
    }
    Ok(found)
}

fn plan(root: &Path, stream: &str, per_kind: usize) -> Result<Plan> {
    let game = GameInstance::open(root)?;
    let zone = game
        .find_stream(&normalize_stream(stream))
        .context("no such stream in the asset copy")?;
    let stream = game.streams()[zone].stream_name();
    let cells = cells(&game, &stream)?;
    let (index, errors) = game.build_index(|_| {});
    if errors.iter().any(|(s, _)| *s == zone) {
        bail!("cannot read the target stream");
    }
    // Live resource lookups use only the four IDs. Do not equate references
    // of different types or sizes just because their IDs match.
    let mut candidates = HashMap::new();
    for e in index.entries.iter().filter(|e| e.stream as usize == zone) {
        let Some(&(_, kind)) = KINDS.iter().find(|(t, _)| *t == e.header.type_id) else {
            continue;
        };
        let ids = e.header.ids;
        if ids == [0; 4] {
            continue;
        }
        candidates.insert(
            ids,
            Asset {
                kind,
                ids,
                bytes: e.header.data_size,
                sources: BTreeSet::new(),
                conflicting: false,
            },
        );
    }
    for e in &index.entries {
        if let Some(a) = candidates.get_mut(&e.header.ids) {
            if !KINDS
                .iter()
                .any(|(t, k)| *t == e.header.type_id && *k == a.kind)
                || a.bytes != e.header.data_size
            {
                a.conflicting = true;
            }
            a.sources
                .insert(game.streams()[e.stream as usize].stream_name());
        }
    }
    let conflicts = candidates.values().filter(|a| a.conflicting).count();
    let mut candidates: Vec<_> = candidates
        .into_values()
        .filter(|a| !a.conflicting)
        .collect();
    candidates.sort_by_key(|a| {
        let sources = if a.geometry() {
            a.sources.len()
        } else {
            usize::MAX - a.sources.len()
        };
        (a.kind, sources, std::cmp::Reverse(a.bytes), a.ids)
    });
    let mut counts = HashMap::new();
    candidates.retain(|a| {
        let count = counts.entry(a.kind).or_insert(0usize);
        *count += 1;
        *count <= per_kind
    });
    Ok(Plan {
        stream,
        assets: candidates,
        cells,
        conflicts,
        unreadable: errors.len(),
    })
}

// Confirmed view pool and offsets: docs/analysis/live-link.md §12.2.
// The active view is not a fixed slot. A moving or ambiguous camera must
// yield "unknown", not the planes of another view or a shadow pass.
const VIEW_POOL: u32 = 0x0120_6bb0;
const VIEW_SIZE: usize = 0x180;
const VIEW_COUNT: usize = 16;

fn planes(pool: &[u8], camera: Pose) -> Option<(f32, f32)> {
    if pool.len() != VIEW_SIZE * VIEW_COUNT {
        return None;
    }
    let mut found = None;
    for view in pool.chunks_exact(VIEW_SIZE) {
        let at = |i: usize| f32::from_le_bytes(view[i..i + 4].try_into().unwrap());
        let matches = [camera.right, camera.up, camera.forward, camera.position]
            .into_iter()
            .enumerate()
            .all(|(i, row)| {
                row.iter()
                    .enumerate()
                    .all(|(k, v)| (at(0x40 + i * 16 + k * 4) - v).abs() <= 0.001)
            });
        if !matches {
            continue;
        }
        let (near, far) = (at(0x144), at(0x148));
        // Fullscreen Queens can keep two copies of the active view. Only
        // report the pair when all matching copies agree exactly.
        if found.is_some_and(|pair| pair != (near, far))
            || !(near > 0. && far > near && far.is_finite())
        {
            return None;
        }
        found = Some((near, far));
    }
    found
}

fn distance(a: Point, b: Point) -> f32 {
    (a[0] - b[0]).hypot(a[1] - b[1]).hypot(a[2] - b[2])
}

fn stock_radius(c: &Cell) -> Option<u32> {
    if c.kind != wgi::KIND_WORLD || c.flags != 0 || c.min_distance != 0. {
        return None;
    }
    match c.lod_mask {
        wgi::lod::HIGH => Some(200),
        wgi::lod::MEDIUM => Some(500),
        wgi::lod::LOW => Some(2000),
        _ => None,
    }
}

#[derive(Default)]
struct History {
    previous: Option<Loaded>,
    present: u32,
    returns: u32,
    changes: u32,
    ref_increases: u64,
    peak_refs: u32,
    peak_bytes: u32,
}
impl History {
    fn observe(&mut self, now: Option<Loaded>) {
        if let Some(l) = now {
            if let Some(prev) = self.previous {
                if (l.record, l.data) != (prev.record, prev.data) {
                    self.changes += 1;
                } else {
                    self.ref_increases += u64::from(l.refs.saturating_sub(prev.refs));
                }
            } else if self.present > 0 {
                self.returns += 1;
            }
            self.present += 1;
            self.peak_refs = self.peak_refs.max(l.refs);
            self.peak_bytes = self.peak_bytes.max(l.size);
        }
        self.previous = now;
    }
    fn summary(&self) -> Value {
        json!({"samples_present":self.present,"returns_after_miss":self.returns,
            "record_or_data_changes":self.changes,"positive_ref_deltas":self.ref_increases,
            "peak_refs":self.peak_refs,"peak_record_bytes":self.peak_bytes})
    }
}

fn describe(plan: &Plan) -> Value {
    let cells: Vec<_> = plan
        .cells
        .iter()
        .map(|c| {
            let radius = stock_radius(c);
            json!({"centre":c.centre,"lod_mask":c.lod_mask,"flags":c.flags,"kind":c.kind,
            "cell_cap_m":c.max_distance,"stock_radius_m":radius,
            "stock_request_m":radius.map(|r|r*9/10),"stock_hold_m":radius.map(|r|r*19/20)})
        })
        .collect();
    json!({"stream":plan.stream,"cells":cells,"assets":plan.assets.iter().map(Asset::describe).collect::<Vec<_>>(),
        "conflicting_ids_excluded":plan.conflicts,"unreadable_streams":plan.unreadable})
}

fn sample(
    client: &mut Client,
    plan: &Plan,
    history: &mut [History],
    memory: bool,
) -> Result<Value> {
    let begin = Instant::now();
    let player = client.player()?.map(|p| p.position);
    let camera = client.camera()?;
    let clip = if let Some(camera) = camera {
        let pool = client.peek(VIEW_POOL, (VIEW_SIZE * VIEW_COUNT) as u16)?;
        planes(&pool, camera.pose)
    } else {
        None
    };
    let eye = camera.map(|c| c.pose.position);
    let streams = client.streams()?;
    let incomplete =
        streams.len() >= 1024 || streams.iter().any(|s| s.name.starts_with("? (record "));
    let loaded: HashSet<_> = streams.iter().map(|s| normalize_stream(&s.name)).collect();
    let listed = loaded.contains(&plan.stream);
    let mut assets = Vec::new();
    let mut local_mesh = false;
    let mut registered = false;
    for (a, h) in plan.assets.iter().zip(history) {
        let l = client.loaded_resource(a.ids)?;
        h.observe(l);
        if a.kind == "mesh"
            && a.sources.len() == 1
            && plan.unreadable == 0
            && let Some(record) = l
            && record.refs > 0
            && record.size == a.bytes
        {
            // A GPU mesh may keep a record even when the CPU pointer is null.
            registered = true;
            local_mesh |= record.data != 0;
        }
        assets.push(json!({"refs":l.map(|r|r.refs),"bytes":l.map(|r|r.size),
            "has_data":l.map(|r|r.data!=0),"listed_source_streams":a.sources.iter().filter(|name|loaded.contains(*name)).count()}));
    }
    let cells = plan
        .cells
        .iter()
        .map(|c| {
            let d = player.map(|p| distance(p, c.centre));
            let v = eye.map(|p| distance(p, c.centre));
            json!({"player_m":d,"camera_m":v,
            "beyond_stock_radius":d.zip(stock_radius(c)).map(|(d,r)|d>r as f32)})
        })
        .collect::<Vec<_>>();
    // Only the virtual stream driver knows exact reads of a particular
    // stream. Ordinary disk streams have no corresponding per-file counter.
    let virtual_io = client
        .resources()?
        .streams
        .into_iter()
        .find(|r| normalize_stream(&r.from) == plan.stream)
        .map(|r| json!({"opens":r.opens,"failed":r.failed,"bytes_read":r.bytes_read}));
    let profile = client.profile(false, memory, 0)?;
    let io = profile
        .reads_hooked
        .then(|| profile.io.iter().map(|r| r.bytes).sum::<u64>());
    Ok(json!({
        "uptime_us":profile.uptime_us,"sample_ms":begin.elapsed().as_millis(),
        "player":player,"camera":eye,"forward":camera.map(|c|c.pose.forward),"fov":camera.and_then(|c|c.fov),
        "near_m":clip.map(|p|p.0),"far_m":clip.map(|p|p.1),
        "stream_listed":if listed || !incomplete {Some(listed)}else{None},
        "stream_count":streams.len(),"stream_list_incomplete":incomplete,
        "local_mesh_registered":registered, "local_mesh_observed":local_mesh,"cells":cells,"assets":assets,
        "virtual_stream_io":virtual_io,
        "read_bytes_since_reset":io,"last_reset_us":profile.reset_at_us,
        "textures":profile.textures.as_ref().map(|t|json!({"entries":t.taken,"created":t.created,"estimated_bytes":t.bytes})),
        "memory":profile.memory.as_ref().filter(|m|m.finished).map(|m|{
            let inconsistent = m.total_virtual > 0 && m.free.abs_diff(m.avail_virtual) > 64 << 20;
            json!({"committed":m.committed,"free":if m.total_virtual > 0 {m.avail_virtual} else {m.free},
                "inconsistent":inconsistent,"largest_free":(!inconsistent).then_some(m.largest_free)})
        })
    }))
}

fn distance_evidence(samples: &[Value], i: usize) -> Value {
    let observed = |s: &&Value| s["stream_listed"] == true && s["local_mesh_observed"] == true;
    let peak = |key: &str| {
        samples
            .iter()
            .filter(observed)
            .filter_map(|s| s["cells"][i][key].as_f64())
            .reduce(f64::max)
    };
    let beyond = samples
        .iter()
        .filter(observed)
        .filter(|s| s["cells"][i]["beyond_stock_radius"] == true)
        .count();
    json!({
        "samples_zone_and_local_record": samples.iter().filter(|s| s["stream_listed"] == true && s["local_mesh_registered"] == true).count(),
        "samples_zone_and_local_mesh": samples.iter().filter(observed).count(),
        "max_player_m": peak("player_m"),
        "max_camera_m": peak("camera_m"),
        "beyond_stock_samples": beyond,
    })
}

pub(super) fn run(p: Probe) -> Result<()> {
    let dir = p
        .data
        .as_deref()
        .or_else(|| p.link.game_dir())
        .context("give --game DIR or --data DIR for the resource index")?;
    let plan = plan(dir, &p.stream, p.per_kind as usize)?;
    let mut report = describe(&plan);
    if !p.plan {
        let mut client = p.link.connect()?;
        if !client.has_resources() {
            bail!("live residency requires protocol 9 or later");
        }
        let mut history: Vec<_> = plan.assets.iter().map(|_| History::default()).collect();
        let mut observations = Vec::new();
        let interval = Duration::from_millis(p.interval_ms);
        for i in 0..p.samples {
            doctor_toolkit::work::check()?;
            let start = Instant::now();
            let measurement = sample(&mut client, &plan, &mut history, p.memory)?;
            if !p.link.json {
                out!(
                    "{}: stream {}, local mesh {}, clip far {} m, texture bytes {}, committed {}",
                    i + 1,
                    measurement["stream_listed"],
                    measurement["local_mesh_observed"],
                    measurement["far_m"],
                    measurement["textures"]["estimated_bytes"],
                    measurement["memory"]["committed"]
                );
            }
            observations.push(measurement);
            if i + 1 < p.samples {
                std::thread::sleep(interval.saturating_sub(start.elapsed()));
            }
        }
        let max = |section: &str, key: &str| {
            observations
                .iter()
                .filter_map(|s| s[section][key].as_u64())
                .max()
        };
        report["sampled_peaks"] = json!({"texture_bytes":max("textures","estimated_bytes"),"committed":max("memory","committed")});
        report["distance_evidence"] = Value::Array(
            (0..plan.cells.len())
                .map(|i| distance_evidence(&observations, i))
                .collect(),
        );
        report["history"] = json!(history.iter().map(History::summary).collect::<Vec<_>>());
        report["samples"] = Value::Array(observations);
        report["edition"] = json!(client.hello().edition);
        report["protocol"] = json!(client.version());
        report["interval_ms"] = json!(p.interval_ms);
        report["limits"] = json!(
            "Sequential snapshots. A table miss can be transient. Returns and ref deltas are not disk reads. The far clip and resource presence do not prove a draw. I/O and memory counters cover the whole game."
        );
    }
    if p.link.json {
        out!("{report}");
    } else {
        if let Some(fields) = report.as_object_mut() {
            fields.remove("samples");
        }
        out!("{}", serde_json::to_string_pretty(&report)?);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn residency_tracks_returns_separately_from_new_references() {
        let mut h = History::default();
        let entry = |record, refs| {
            Some(Loaded {
                record,
                data: 12,
                size: 2048,
                refs,
                flags: 0,
            })
        };
        for state in [
            None,
            entry(1, 1),
            entry(1, 4),
            entry(1, 2),
            entry(2, 5),
            None,
            None,
            entry(2, 1),
        ] {
            h.observe(state);
        }
        assert_eq!(
            (
                h.present,
                h.returns,
                h.changes,
                h.ref_increases,
                h.peak_refs
            ),
            (5, 1, 1, 3, 5)
        );
        assert_eq!(h.peak_bytes, 2048);
    }

    #[test]
    fn residency_needs_both_local_geometry_and_a_listed_zone() {
        let sample = |listed: bool, mesh: bool, d: f32| {
            json!({
                "stream_listed":listed, "local_mesh_observed":mesh,
                "cells":[{"player_m":d, "camera_m":d*2., "beyond_stock_radius":d>200.}]
            })
        };
        let result = distance_evidence(
            &[
                sample(true, true, 210.),
                sample(true, false, 450.),
                sample(false, true, 510.),
            ],
            0,
        );
        assert_eq!(result["max_player_m"], 210.);
        assert_eq!(result["max_camera_m"], 420.);
        assert_eq!(result["beyond_stock_samples"], 1);
    }

    #[test]
    fn residency_accepts_identical_view_copies_but_rejects_conflicting_planes() {
        let camera = Pose {
            position: [3., 4., 5.],
            right: [1., 0., 0.],
            up: [0., 1., 0.],
            forward: [0., 0., 1.],
        };
        let mut pool = vec![0u8; VIEW_SIZE * VIEW_COUNT];
        let put =
            |pool: &mut [u8], i: usize, v: f32| pool[i..i + 4].copy_from_slice(&v.to_le_bytes());
        for (i, p) in [camera.right, camera.up, camera.forward, camera.position]
            .into_iter()
            .enumerate()
        {
            for (k, v) in p.into_iter().enumerate() {
                put(&mut pool, 0x40 + i * 16 + k * 4, v);
            }
        }
        put(&mut pool, 0x144, 0.2);
        put(&mut pool, 0x148, 1200.);
        assert_eq!(planes(&pool, camera), Some((0.2, 1200.)));
        pool.copy_within(0..VIEW_SIZE, VIEW_SIZE);
        assert_eq!(planes(&pool, camera), Some((0.2, 1200.)));
        put(&mut pool, VIEW_SIZE + 0x148, 800.);
        assert!(planes(&pool, camera).is_none());
        assert!(planes(&pool[..VIEW_SIZE], camera).is_none());
    }
}
