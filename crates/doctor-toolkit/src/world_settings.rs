//! Rebuild a city profile from the unmodified installation each time.
//! No stacking relative multipliers, and no use of the editor's open project.
use crate::car::density::{self, Caps, Period};
use crate::create::TYPE_SIMGROUP;
use crate::game::GameInstance;
use crate::level::quality::{self, Settings};
use crate::resource::{
    simgroup::{SimGroup, Value},
    wgi::TYPE_WGI,
};
use crate::workspace::{Change, ResourceEdit, StorageChoice, Workspace};
use crate::{Error, Result, mods};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Default, Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Request {
    pub city: String,
    pub quality: Option<Settings>,
    pub cars: Option<i32>,
    pub pedestrians: Option<i32>,
    /// Percentage of explicit PC pedestrian and moving car distances.
    pub range_percent: Option<u32>,
}

/// Positive distances in metres for one manager. Pairs contain original
/// and proposed values. Missing and inherited values remain unset.
#[derive(Clone, Debug, PartialEq)]
pub struct TrafficDistances {
    pub cars: bool,
    /// Hidden min/max, visible min/max, hidden removal.
    pub metres: [Option<[f32; 2]>; 5],
}

#[derive(Clone, Debug, PartialEq)]
pub struct Report {
    pub request: Request,
    pub current: Settings,
    pub outdoor: [usize; 3],
    pub stream_limit: [u32; 3],
    pub districts: usize,
    pub changed_periods: usize,
    pub distances: Vec<TrafficDistances>,
    pub resources: usize,
    pub car_range: Option<[i32; 2]>,
    pub pedestrian_range: Option<[i32; 2]>,
    root: PathBuf,
    recipe: String,
    changes: Vec<Change>,
}

fn invalid(s: &str) -> Error {
    Error::InvalidArgument(s.into())
}

pub fn mod_id(city: &str) -> Result<String> {
    if !quality::CITIES.contains(&city) {
        return Err(invalid("unknown city"));
    }
    Ok(format!("dt-world-{}", &city[4..]))
}

fn valid(req: &Request) -> bool {
    if mod_id(&req.city).is_err()
        || req
            .cars
            .is_some_and(|n| !(1..=density::CAR_CAP).contains(&n))
        || req
            .pedestrians
            .is_some_and(|n| !(1..=density::PEDESTRIAN_CAP).contains(&n))
        || req.range_percent.is_some_and(|n| !(75..=125).contains(&n))
    {
        return false;
    }
    let stock = quality::Preset::Stock.settings(&req.city);
    req.quality.is_none_or(|q| {
        (0..3).all(|i| {
            let mb = stock.mb[i];
            let max = quality::REQUEST[i];
            (mb * 3 / 4..=mb * 3 / 2).contains(&q.mb[i])
                && q.cap[i].is_none_or(|v| v == 0 || (max / 2..=max).contains(&v))
        })
    })
}

const MARKER: &str = "Doctor Toolkit world settings v1\n";

/// Metadata is only a recipe. Never use payloads from the installed ZIP as
/// input to the next build, even if the package looks like our own.
pub fn installed_request(m: &mods::ModManifest) -> Option<Request> {
    let req: Request = serde_json::from_str(m.description.strip_prefix(MARKER)?).ok()?;
    let local = format!("{}/local", req.city);
    let child = format!("{local}/");
    (valid(&req)
        && m.id == mod_id(&req.city).ok()?
        && m.native.is_none()
        && m.files.is_empty()
        && m.streams.is_empty()
        && m.variants.is_empty()
        && m.script_texts.is_empty()
        && m.messages.is_empty()
        && !m.resources.is_empty()
        && m.resources.iter().all(|r| {
            let k = &r.key;
            r.added.is_none()
                && !r.removed
                && ((k.stream == req.city && matches!(k.type_id, TYPE_SIMGROUP | TYPE_WGI))
                    || (k.type_id == TYPE_SIMGROUP
                        && (k.stream == local || k.stream.starts_with(&child))))
        }))
    .then_some(req)
}

const TRAFFIC: u32 = crate::hash::sdbm(b"trafficmanager");
const CARS: u32 = crate::hash::sdbm(b"cartrafficmanager");
const PEDS: u32 = crate::hash::sdbm(b"pedtrafficmanager");

fn distances(
    game: &GameInstance,
    ws: &mut Workspace,
    local: &str,
    percent: u32,
) -> Result<Vec<TrafficDistances>> {
    let stream = game
        .find_stream(local)
        .ok_or_else(|| invalid("missing local stream"))?;
    let file = game.open_stream(stream)?;
    let mut edits = Vec::new();
    let mut rows = Vec::new();
    for (index, r) in file.layout().resources.iter().enumerate() {
        if r.header.type_id != TYPE_SIMGROUP {
            continue;
        }
        crate::work::check()?;
        let mut g = SimGroup::parse(&ws.current_data(game, stream, index)?)?;
        let mut dirty = false;
        for o in 0..g.objects.len() {
            if !matches!(g.objects[o].class, CARS | PEDS) {
                continue;
            }
            let mut metres = [None; 5];
            // Hidden and visible spawn intervals, then hidden removal distance.
            // Leave parking, chase, delays, separation and scripted actors alone.
            for (slot, attr) in [1, 2, 3, 4, 7].into_iter().enumerate() {
                let Some(value) = g.attr(&g.objects[o], TRAFFIC, attr) else {
                    continue;
                };
                let Value::Float(v) = *value else {
                    return Err(invalid("invalid traffic distance type"));
                };
                let next = v * (percent as f32 / 100.);
                if !next.is_finite() {
                    return Err(invalid("invalid traffic distance"));
                }
                if v <= 0. {
                    continue;
                }
                metres[slot] = Some([v, next]);
                if next != v {
                    dirty |= g.set_class_attr(o, TRAFFIC, attr, Some(Value::Float(next)))?;
                }
            }
            if metres.iter().any(Option::is_some) {
                rows.push(TrafficDistances {
                    cars: g.objects[o].class == CARS,
                    metres,
                });
            }
        }
        if dirty {
            edits.push(ResourceEdit {
                index,
                data: g.encode(),
                storage: StorageChoice::Keep,
            });
        }
    }
    if percent != 100 && rows.is_empty() {
        return Err(invalid("no local traffic distances found"));
    }
    if !edits.is_empty() {
        ws.set_resources(game, "Traffic distances", stream, &edits)?;
    }
    Ok(rows)
}

fn clean(game: &GameInstance) -> Result<()> {
    mods::ensure_mods_not_in_game(game)?;
    mods::ensure_workspace_not_in_game(game)
}

fn stage(game: &GameInstance, req: &Request, path: &Path) -> Result<(Report, Workspace)> {
    if !valid(req) {
        return Err(invalid("invalid city or world settings"));
    }
    clean(game)?;
    let mut ws = Workspace::create(path.join("profile"), game)?;
    let view = quality::Preview::read(game, &ws, &req.city)?;
    if let Some(q) = req.quality {
        view.apply(game, &mut ws, q)?;
    }
    let local = format!("{}/local", req.city);
    let caps = Caps {
        cars: req.cars,
        pedestrians: req.pedestrians,
    };
    let rows = density::districts(
        game,
        &mut ws,
        &local,
        None,
        &Period::ALL,
        caps,
        caps != Caps::default(),
    )?
    .districts;
    let distances = distances(game, &mut ws, &local, req.range_percent.unwrap_or(100))?;
    let range = |get: fn(&density::District) -> i32| {
        let values = rows.iter().map(get).filter(|n| *n > 0);
        Some([values.clone().min()?, values.max()?])
    };
    let changes: Vec<_> = ws.changes().cloned().collect();
    Ok((
        Report {
            request: req.clone(),
            current: view.current,
            outdoor: view.outdoor,
            stream_limit: view.stream_limit,
            districts: rows.len() / Period::ALL.len(),
            changed_periods: rows.iter().filter(|d| d.before != d.after).count(),
            distances,
            resources: changes.len(),
            car_range: range(|r| r.before.cars.max),
            pedestrian_range: range(|r| r.before.pedestrians.max),
            root: game.root().to_path_buf(),
            recipe: format!(
                "{MARKER}{}",
                serde_json::to_string(req).map_err(|_| invalid("invalid settings"))?
            ),
            changes,
        },
        ws,
    ))
}

fn temp() -> Result<tempfile::TempDir> {
    tempfile::tempdir().map_err(|e| Error::io(std::env::temp_dir(), e))
}

pub fn preview(game: &GameInstance, request: &Request) -> Result<Report> {
    let dir = temp()?;
    stage(game, request, dir.path()).map(|p| p.0)
}

pub fn build(game: &GameInstance, preview: &Report, version: &str, out: &Path) -> Result<()> {
    let dir = temp()?;
    let (now, ws) = stage(game, &preview.request, dir.path())?;
    if now != *preview || now.resources == 0 {
        return Err(invalid("empty or outdated world settings preview"));
    }
    let info = mods::ModInfo {
        id: mod_id(&now.request.city)?,
        name: format!("World settings — {}", now.request.city),
        version: version.into(),
        description: now.recipe,
        ..Default::default()
    };
    let parent = out
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let path = tempfile::NamedTempFile::new_in(parent)
        .map_err(|e| Error::io(parent, e))?
        .into_temp_path();
    mods::build_from_workspace(&ws, &info, None, None, &path)?;
    let mut archive = mods::ModArchive::open(&path)?;
    archive.verify()?;
    if installed_request(archive.manifest()).as_ref() != Some(&preview.request) {
        return Err(invalid("invalid world settings archive"));
    }
    drop(archive);
    clean(game)?;
    crate::work::check()?;
    path.persist_noclobber(out)
        .map_err(|e| Error::io(out, e.error))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn invalid_settings_cannot_be_restored() {
        let mut req = Request {
            city: quality::CITIES[0].into(),
            cars: Some(13),
            pedestrians: Some(30),
            range_percent: Some(75),
            quality: Some(quality::Preset::Detail.settings(quality::CITIES[0])),
        };
        assert!(valid(&req));
        for n in [0, 74, 126, u32::MAX] {
            req.range_percent = Some(n);
            assert!(!valid(&req));
        }
        req.range_percent = None;
        req.cars = Some(-1);
        assert!(!valid(&req));
        req.cars = None;
        req.pedestrians = Some(31);
        assert!(!valid(&req));
        req.pedestrians = None;
        req.quality.as_mut().unwrap().cap[0] = Some(999);
        assert!(!valid(&req));
        for city in ["gf2/queens/local", "gf2/../miami", "", "gf2"] {
            assert!(mod_id(city).is_err());
        }
    }

    #[test]
    #[ignore = "requires DOCTOR_TOOLKIT_TEST_GAME with the stock PC cities"]
    fn stock_city_profiles() {
        let game =
            GameInstance::open(std::env::var_os("DOCTOR_TOOLKIT_TEST_GAME").unwrap()).unwrap();
        let dir = temp().unwrap();
        for city in quality::CITIES {
            let mut req = Request {
                city: city.into(),
                ..Default::default()
            };
            let base = preview(&game, &req).unwrap();
            assert_eq!(base.resources, 0);
            req.quality = Some(quality::Preset::Detail.settings(city));
            req.cars = Some(5);
            req.pedestrians = Some(9);
            req.range_percent = Some(80);
            let mut report = preview(&game, &req).unwrap();
            eprintln!(
                "{city} managers={} districts={} changes={} resources={} cars={:?} peds={:?}",
                report.distances.len(),
                report.districts,
                report.changed_periods,
                report.resources,
                report.car_range,
                report.pedestrian_range
            );
            assert!(
                report.distances.len() >= 2 && report.changed_periods > 0 && report.resources >= 2
            );
            for manager in &report.distances {
                assert!(
                    manager
                        .metres
                        .iter()
                        .all(|m| m.is_some_and(|[old, new]| old > 0. && new == old * 0.8))
                );
            }
            let out = dir.path().join(format!("{}.zip", mod_id(city).unwrap()));
            build(&game, &report, "1.0.0", &out).unwrap();
            let archive = mods::ModArchive::open(&out).unwrap();
            let mut manifest = archive.manifest().clone();
            assert_eq!(installed_request(&manifest), Some(req));
            manifest.resources[0].key.stream = "gf2/frontend".into();
            assert_eq!(installed_request(&manifest), None);
            drop(archive);
            assert!(build(&game, &report, "1.0.1", &out).is_err());
            std::fs::remove_file(&out).unwrap();
            report.request.cars = Some(4);
            assert!(build(&game, &report, "1.0.1", &out).is_err());
            assert!(!out.exists());
        }
    }
}
