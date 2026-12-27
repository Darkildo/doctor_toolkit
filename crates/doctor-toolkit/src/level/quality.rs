//! Streaming limits of the three PC cities. Only the local, active
//! WorldGraphMetrics budgets and ordinary outdoor WGI cells are editable.
//! See docs/formats/wgi.md §4. A cell cap is experimental: it cannot
//! extend the game's hard-coded partition radius.

use crate::create::TYPE_SIMGROUP;
use crate::game::GameInstance;
use crate::resource::simgroup::{SimGroup, Value};
use crate::resource::wgi::{self, Cell, WorldGrid};
use crate::workspace::{Blob, ResourceEdit, StorageChoice, Workspace};
use crate::{Error, Result};
use serde::Serialize;

const METRICS: u32 = crate::hash::sdbm(b"worldgraphmetrics");
const MASKS: [i32; 3] = [17, 2, 4];
pub const CITIES: [&str; 3] = ["gf2/queens", "gf2/miami", "gf2/cuba"];
/// Distance in metres at priority 10 (90% of the partition radius).
pub const REQUEST: [u32; 3] = [180, 450, 1800];
pub const LODS: [&str; 3] = ["High", "Medium", "Low"];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Settings {
    /// MB, high, medium and low.
    pub mb: [u32; 3],
    /// Metres, same order. None preserves non-uniform caps; zero removes a cap.
    pub cap: [Option<u32>; 3],
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Preset {
    Stock,
    Economy,
    /// Lower budgets only. No experimental draw distance limits.
    LowMemory,
    /// A moderate increase for testing on a launch with extra address space.
    BalancedLaa,
    Detail,
}

impl Preset {
    pub fn named(name: &str) -> Result<Self> {
        match name {
            "stock" => Ok(Self::Stock),
            "economy" => Ok(Self::Economy),
            "low-memory" => Ok(Self::LowMemory),
            "balanced-laa" => Ok(Self::BalancedLaa),
            "detail" => Ok(Self::Detail),
            _ => Err(invalid(
                "preset must be stock, economy, low-memory, balanced-laa or detail",
            )),
        }
    }

    pub fn settings(self, city: &str) -> Settings {
        let low = if city == CITIES[0] { 8 } else { 10 };
        let (mb, cap) = match self {
            Self::Stock => ([25, 20, low], [0; 3]),
            Self::Economy => ([22, 18, low], [160, 400, 1600]),
            Self::LowMemory => ([20, 16, low - 1], [0; 3]),
            Self::BalancedLaa => ([28, 22, low + 1], [0; 3]),
            Self::Detail => ([30, 24, low + 2], [0; 3]),
        };
        Settings {
            mb,
            cap: cap.map(Some),
        }
    }
}

/// A preview binds the operation to the exact resources that were read.
#[derive(Debug, PartialEq, Eq, Serialize)]
pub struct Preview {
    pub city: String,
    pub current: Settings,
    pub outdoor: [usize; 3],
    pub stream_limit: [u32; 3],
    #[serde(skip)]
    sources: Vec<(usize, Blob)>,
}

fn invalid(s: impl Into<String>) -> Error {
    Error::InvalidArgument(s.into())
}

impl Preview {
    pub fn read(game: &GameInstance, ws: &Workspace, city: &str) -> Result<Self> {
        scan(game, ws, city, None).map(|p| p.0)
    }

    /// Keep a custom budget close to the PC defaults. These bounds are
    /// editor policy, not validated safe limits of the 32-bit process.
    pub fn budget_range(&self, lod: usize) -> std::ops::RangeInclusive<u32> {
        let mb = Preset::Stock.settings(&self.city).mb[lod];
        mb * 3 / 4..=mb * 3 / 2
    }

    pub fn warnings(&self, next: Settings) -> Vec<&'static str> {
        let mut notes = Vec::new();
        let stock = Preset::Stock.settings(&self.city);
        if next.mb.iter().zip(stock.mb).any(|(&n, m)| n > m) {
            notes.push("Above stock. Verify free address space and spare texture slots on a real drive. These settings cannot enable LAA.");
        }
        if next.mb.iter().zip(stock.mb).any(|(&n, m)| n < m) {
            notes.push("Lower budgets can trigger more frequent zone loads. Compare frame times along the same route.");
        }
        if next.cap != self.current.cap || next.cap.iter().any(|&v| v != Some(0)) {
            notes.push("WGI distance caps are experimental. A change affects an entire grid and may conflict with zone mods.");
        }
        notes
    }

    pub fn validate(&self, next: Settings) -> Result<()> {
        for (i, label) in LODS.iter().enumerate() {
            if next.mb[i] != self.current.mb[i] && !self.budget_range(i).contains(&next.mb[i]) {
                return Err(invalid(format!(
                    "{label}: choose a budget in {:?} MB",
                    self.budget_range(i)
                )));
            }
            if let Some(cap) = next.cap[i]
                && next.cap[i] != self.current.cap[i]
                && cap != 0
                && !(REQUEST[i] / 2..=REQUEST[i]).contains(&cap)
            {
                return Err(invalid(format!(
                    "{label}: choose 0 or {}–{} m",
                    REQUEST[i] / 2,
                    REQUEST[i]
                )));
            }
        }
        Ok(())
    }

    pub fn apply(
        &self,
        game: &GameInstance,
        ws: &mut Workspace,
        next: Settings,
    ) -> Result<Option<u64>> {
        self.validate(next)?;
        let (now, edits) = scan(game, ws, &self.city, Some(next))?;
        if self != &now {
            return Err(invalid(
                "the streaming settings changed. Read the city again",
            ));
        }
        if edits.is_empty() {
            return Ok(None);
        }
        let stream = game
            .find_stream(&self.city)
            .ok_or_else(|| invalid("missing city stream"))?;
        ws.set_resources(
            game,
            &format!("Streaming LOD — {}", self.city),
            stream,
            &edits,
        )
    }
}

fn eligible(c: &Cell, lod: usize) -> bool {
    c.kind == wgi::KIND_WORLD && c.flags == 0 && c.lod_mask == 1 << lod && c.min_distance == 0.0
}

fn metrics(g: &mut SimGroup, preview: &mut Preview, next: Option<Settings>) -> Result<bool> {
    let mut dirty = false;
    for o in 0..g.objects.len() {
        let object = &g.objects[o];
        if object.class != METRICS || object.flags2 & 1 == 0 {
            continue;
        }
        let scalar = |field| match g.attr(object, METRICS, field) {
            Some(Value::Int(n)) if *n > 0 => Ok(*n),
            _ => Err(invalid(format!("invalid WorldGraphMetrics.{field}"))),
        };
        let mask = scalar(0)?;
        let Some(i) = MASKS.iter().position(|&m| m == mask) else {
            continue;
        };
        if preview.current.mb[i] != 0 {
            return Err(invalid("ambiguous WorldGraphMetrics mask"));
        }
        preview.current.mb[i] = scalar(4)? as u32;
        preview.stream_limit[i] = scalar(6)? as u32;
        if let Some(settings) = next
            && settings.mb[i] != preview.current.mb[i]
        {
            dirty |= g.set_class_attr(o, METRICS, 4, Some(Value::Int(settings.mb[i] as i32)))?;
        }
    }
    Ok(dirty)
}

fn cap_cells(grid: &mut WorldGrid, preview: &mut Preview, next: Option<Settings>) -> Result<bool> {
    let Some(mask) = grid.main_lod_mask() else {
        return Ok(false);
    };
    let Some(i) = [1, 2, 4].iter().position(|&m| m == mask) else {
        return Ok(false);
    };
    if preview.outdoor[i] != 0 {
        return Err(invalid("multiple WGI grids for the same LOD"));
    }
    let mut uniform = None;
    let mut dirty = false;
    for c in grid.cells.iter_mut().filter(|c| eligible(c, i)) {
        let old = c.max_distance;
        if !old.is_finite() || old < 0.0 {
            return Err(invalid("invalid WGI maximum distance"));
        }
        let cap = (old.fract() == 0.0 && old <= REQUEST[i] as f32).then_some(old as u32);
        if preview.outdoor[i] == 0 {
            uniform = cap;
        } else if uniform != cap {
            uniform = None;
        }
        preview.outdoor[i] += 1;
        if let Some(value) = next.and_then(|s| s.cap[i])
            && old != value as f32
        {
            c.max_distance = value as f32;
            dirty = true;
        }
    }
    preview.current.cap[i] = uniform;
    Ok(dirty)
}

fn scan(
    game: &GameInstance,
    ws: &Workspace,
    city: &str,
    next: Option<Settings>,
) -> Result<(Preview, Vec<ResourceEdit>)> {
    if !CITIES.contains(&city) {
        return Err(invalid(format!("expected a city in {CITIES:?}")));
    }
    let stream = game
        .find_stream(city)
        .ok_or_else(|| invalid(format!("no stream {city}")))?;
    let file = game.open_stream(stream)?;
    let mut preview = Preview {
        city: city.to_owned(),
        current: Settings {
            mb: [0; 3],
            cap: [None; 3],
        },
        outdoor: [0; 3],
        stream_limit: [0; 3],
        sources: Vec::new(),
    };
    let mut edits = Vec::new();
    for (index, r) in file.layout().resources.iter().enumerate() {
        let ty = r.header.type_id;
        if !matches!(ty, TYPE_SIMGROUP | wgi::TYPE_WGI) {
            continue;
        }
        let data = ws.current_data(game, stream, index)?;
        preview.sources.push((index, Blob::of(&data)));
        let data = if ty == TYPE_SIMGROUP {
            let mut g = SimGroup::parse(&data)?;
            if !metrics(&mut g, &mut preview, next)? {
                continue;
            }
            g.encode()
        } else {
            let mut grid = WorldGrid::parse(&data)?;
            if !cap_cells(&mut grid, &mut preview, next)? {
                continue;
            }
            grid.to_bytes()?
        };
        edits.push(ResourceEdit {
            index,
            data,
            storage: StorageChoice::Keep,
        });
    }
    if preview.current.mb.contains(&0) || preview.outdoor.contains(&0) {
        return Err(invalid(format!(
            "{city}: missing WorldGraphMetrics or outdoor WGI cells"
        )));
    }
    Ok((preview, edits))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        container::ustream::{FileHeader, Storage, StreamWriter},
        io::Endian,
        resource::simgroup_edit::new_object_guid,
        testing,
    };

    fn city(root: &std::path::Path) -> GameInstance {
        let mut writer = StreamWriter::new(&FileHeader::GF2_PC, Endian::Little);
        let mut group = SimGroup::empty();
        for (i, mask) in [17, 2, 4, 8].into_iter().enumerate() {
            let o = group
                .push_object(
                    METRICS,
                    new_object_guid(&format!("metrics-{i}"), |_| false),
                    &[(METRICS, 7)],
                )
                .unwrap();
            for (field, n) in [(0, mask), (4, [25, 20, 8, 8][i]), (6, 64)] {
                group
                    .set_class_attr(o, METRICS, field, Some(Value::Int(n)))
                    .unwrap();
            }
            let mut grid = WorldGrid {
                streams: vec![],
                cells: vec![],
                pool: vec![],
            };
            for (seed, kind, flags) in [(1, 0, 0), (2, 0, wgi::FLAG_ALWAYS), (3, 5, 0)] {
                let mut guid = [0; 16];
                guid[0] = seed;
                grid.add_cell(&wgi::NewCell {
                    guid,
                    box_min: [0.; 3],
                    box_max: [5.; 3],
                    kind,
                    flags,
                    lod_mask: 1 << i,
                    name: None,
                    needs: None,
                })
                .unwrap();
            }
            writer
                .push_resource(
                    &testing::header(b"wgi", [mask as u32; 4]),
                    &grid.to_bytes().unwrap(),
                    Storage::Raw,
                )
                .unwrap();
        }
        writer
            .push_resource(
                &testing::header(b"simgroup", [0; 4]),
                &group.encode(),
                Storage::Raw,
            )
            .unwrap();
        std::fs::create_dir(root.join("gf2")).unwrap();
        std::fs::write(root.join("godfather2.exe"), b"MZ").unwrap();
        std::fs::write(root.join("gf2/queens.str"), writer.finish()).unwrap();
        GameInstance::open(root).unwrap()
    }

    #[test]
    fn address_space_profiles_are_reproducible_and_undo_restores_custom_values() {
        let temp = tempfile::tempdir().unwrap();
        let game = city(temp.path());
        let mut ws = Workspace::for_game(&game, None).unwrap();
        let read = |ws: &Workspace| Preview::read(&game, ws, CITIES[0]).unwrap();
        let view = read(&ws);
        let mut custom = view.current;
        custom.mb[0] = 24;
        custom.cap[1] = Some(377);
        view.apply(&game, &mut ws, custom).unwrap();
        for (name, mb) in [("low-memory", [20, 16, 7]), ("balanced-laa", [28, 22, 9])] {
            let current = read(&ws);
            let next = Preset::named(name).unwrap().settings(CITIES[0]);
            assert_eq!(next.mb, mb);
            assert_eq!(next.cap, [Some(0); 3]);
            assert!(!current.warnings(next).is_empty());
            current.apply(&game, &mut ws, next).unwrap();
            assert_eq!(read(&ws).current, next);
            assert!(read(&ws).apply(&game, &mut ws, next).unwrap().is_none());
            ws.undo().unwrap();
            assert_eq!(read(&ws).current, custom);
        }
        assert!(Preset::named("typo").is_err());
    }

    #[test]
    fn only_outdoor_cells_and_pc_budgets_are_changed_in_one_operation() {
        let temp = tempfile::tempdir().unwrap();
        let game = city(temp.path());
        let mut ws = Workspace::for_game(&game, None).unwrap();
        let read = |ws: &Workspace| Preview::read(&game, ws, CITIES[0]).unwrap();
        let view = read(&ws);
        let stock = Preset::Stock.settings(CITIES[0]);
        assert_eq!(view.current, stock);
        assert_eq!(view.outdoor, [1; 3]);
        let mut next = Preset::Economy.settings(CITIES[0]);
        next.cap[1] = Some(9999);
        assert!(view.apply(&game, &mut ws, next).is_err());
        next.cap[1] = Some(380);
        view.apply(&game, &mut ws, next).unwrap();
        assert_eq!(ws.operations().len(), 1);
        assert_eq!(read(&ws).current, next);
        assert!(view.apply(&game, &mut ws, stock).is_err());
        let grids = super::super::world_grid::level_grids(&game, &ws, CITIES[0]).unwrap();
        assert_eq!(grids[1].grid.cells[0].max_distance, 380.);
        assert_eq!(grids[1].grid.cells[1].max_distance, 0.);
        assert_eq!(grids[1].grid.cells[2].max_distance, 0.);
        assert_eq!(grids[3].grid.cells[0].max_distance, 0.);
        ws.undo().unwrap();
        assert_eq!(read(&ws), view);
        view.apply(&game, &mut ws, next).unwrap();
        read(&ws).apply(&game, &mut ws, stock).unwrap();
        assert_eq!(read(&ws), view);
    }
}
