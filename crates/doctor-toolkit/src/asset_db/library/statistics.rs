//! Library storage versus logical contents. A placement is one complete
//! asset in one stream of one snapshot. A mesh and its volatile data, or
//! a texture header and its pixels, share one placement and one digest.
use super::{MARKER, SnapshotInfo, lock, names, open_snapshot, sizes};
use crate::{
    Error, Result,
    asset_catalog::Catalog,
    game::{GameInstance, cache},
    work,
};
use std::collections::{BTreeMap, HashSet};
use std::fs;
use std::path::Path;

#[derive(Debug, Default, PartialEq, Eq, Clone, Copy)]
pub struct Counts {
    pub placements: u64,
    pub logical_bytes: u64,
    pub unique: u64,
    pub unique_bytes: u64,
}

impl Counts {
    fn add(&mut self, placements: u64, bytes: u64, first: bool) {
        self.placements += placements;
        self.logical_bytes += placements * bytes;
        if first {
            self.unique += 1;
            self.unique_bytes += bytes;
        }
    }
}

#[derive(Debug, Default)]
pub struct Breakdown {
    pub total: Counts,
    /// Primary type ID to complete assets of that type.
    pub by_type: BTreeMap<u32, Counts>,
}

impl Breakdown {
    fn add(&mut self, kind: u32, placements: u64, bytes: u64, first: bool) {
        self.by_type
            .entry(kind)
            .or_default()
            .add(placements, bytes, first);
        self.total.add(placements, bytes, first);
    }
}

#[derive(Debug, Default)]
pub struct Statistics {
    pub snapshots: Vec<(SnapshotInfo, Breakdown)>,
    pub all: Breakdown,
    /// Length of shared pack files, including uncollected data.
    pub packs: u64,
    pub indices: u64,
    /// Lengths of the installed user's local navigation and catalog files.
    /// The shared preview cache is owned and measured by the GUI separately.
    pub cache: u64,
}

/// Count each pack once and deduplicate complete assets across snapshots.
/// A single shared lock keeps the snapshot set stable during the scan. Drop
/// each catalog before opening the next one and retain no reader locks.
pub fn statistics(dir: &Path) -> Result<Statistics> {
    let dir = fs::canonicalize(dir).map_err(|e| Error::io(dir, e))?;
    let _guard = lock(&dir, MARKER, true)?;
    let mut result = Statistics {
        packs: sizes(&dir)?.iter().sum(),
        ..Default::default()
    };
    let mut seen = HashSet::new();
    let mut caches = HashSet::new();
    for name in names(&dir)? {
        work::check()?;
        let db = open_snapshot(&dir, &name)?;
        let info = SnapshotInfo::read(&name, &db)?;
        result.indices += info.index_bytes;
        let game = GameInstance::from_database(db);
        let catalog = Catalog::build(&game, None)?;
        let mut current = Breakdown::default();
        for group in catalog.groups {
            work::check()?;
            let kind = group.placements[0].key.type_id;
            let n = group.placements.len() as u64;
            current.add(kind, n, group.bytes, true);
            result
                .all
                .add(kind, n, group.bytes, seen.insert(group.digest));
        }
        result.snapshots.push((info, current));
        caches.extend(cache::index_paths(&game));
    }
    for path in caches {
        match fs::symlink_metadata(&path) {
            Ok(meta) if meta.is_file() => result.cache += meta.len(),
            Ok(_) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(Error::io(path, e)),
        }
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{asset_db::library, testing as mini};

    #[test]
    fn two_snapshots_count_identical_contents_once_and_all_placements() -> Result<()> {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("game");
        let dir = temp.path().join("library");
        mini::write_game(&root)?;
        let game = GameInstance::open(&root)?;
        library::create(&dir, "first", &game)?;
        fs::copy(root.join("gf2/level.str"), root.join("gf2/alias.str")).unwrap();
        library::add(&dir, "second", &GameInstance::open(&root)?)?;
        let counts = statistics(&dir)?;
        let (snapshots, packs) = library::overview(&dir)?;
        assert_eq!(counts.packs, packs);
        assert_eq!(
            counts.indices,
            snapshots.iter().map(|s| s.index_bytes).sum::<u64>()
        );
        let first = &counts.snapshots[0].1.total;
        let second = &counts.snapshots[1].1.total;
        assert!(second.placements > first.placements);
        assert_eq!(first.unique, counts.all.total.unique);
        assert_eq!(first.unique_bytes, counts.all.total.unique_bytes);
        assert_eq!(
            first.logical_bytes + second.logical_bytes,
            counts.all.total.logical_bytes
        );
        assert_eq!(
            first.placements + second.placements,
            counts.all.total.placements
        );
        let kind = crate::resource::texture::TYPE_TG4H;
        let textures = &counts.all.by_type[&kind];
        assert_eq!((textures.placements, textures.unique), (3, 1));
        assert_eq!(textures.logical_bytes, textures.unique_bytes * 3);
        assert!(
            !counts
                .all
                .by_type
                .contains_key(&crate::resource::texture::TYPE_TG4D)
        );
        let logical = counts
            .all
            .by_type
            .values()
            .map(|c| c.logical_bytes)
            .sum::<u64>();
        assert_eq!(logical, counts.all.total.logical_bytes);
        library::check_idle(&dir)?;
        Ok(())
    }

    /// Developer measurement on a local read-only QA library.
    #[test]
    #[ignore = "set DOCTOR_TEST_LIBRARY to a local snapshot library"]
    fn measure_library() -> Result<()> {
        let path = std::env::var_os("DOCTOR_TEST_LIBRARY").expect("missing DOCTOR_TEST_LIBRARY");
        let summary = statistics(Path::new(&path))?;
        for (snapshot, breakdown) in &summary.snapshots {
            println!("{} {:?}", snapshot.name, breakdown.total);
        }
        println!(
            "all {:?}, packs {}, indices {}, cache {}",
            summary.all.total, summary.packs, summary.indices, summary.cache
        );
        assert_eq!(
            summary.all.total.logical_bytes,
            summary
                .snapshots
                .iter()
                .map(|(_, b)| b.total.logical_bytes)
                .sum::<u64>()
        );
        Ok(())
    }
}
