//! Where the game's `.viv` archives stand while an overlay archive is in the
//! game, and the renames that move them.
//!
//! The overlay takes the name `GODFATH0.viv`, and every archive of the game
//! moves one number up ([`super::files`]). A write that was killed leaves
//! the move half done; a store that "verifies" the game puts archives back
//! under their own names while the moved ones are still there. So what is to
//! be renamed is never taken from the record alone: it is worked out from the
//! record **and** the files as they stand.
//!
//! Two rules hold here, also with `force`:
//!
//! - an archive that has no overlay marker is an archive of the game, and
//!   nothing is ever written over it or deleted, except one of two copies
//!   compared byte by byte;
//! - a file is only renamed to a name nobody has.
//!
//! The names of `n` archives and the one name they move to are a row of
//! `n + 1` places. While the move is under way one place is empty: below it
//! the archives stand under their own names, above it one number up. Both
//! completing and undoing the move start from there ([`Shift::Partly`]). When no
//! place is empty and the first one holds no overlay, somebody else has put
//! an archive in ([`Shift::Full`]).

use std::collections::BTreeSet;
use std::fs::File;
use std::io::Read;
use std::path::Path;

use super::files::{AppliedFile, OVERLAY_MARKER};
use crate::container::big::{self, BigArchive, archive_number, find_archives, normalize_name};
use crate::game::GameWrite;
use crate::{Error, Result};

/// A rename: (the original name, the name one number up).
pub(super) type Pair = (String, String);

/// What a file name of an archive holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Slot {
    Free,
    /// An overlay archive written by the toolkit (any owner).
    Overlay,
    /// An archive without the overlay marker: the game's, or another program's.
    Archive,
    /// Not an archive that can be read.
    Damaged,
}

/// What stands under the name `rel`. A file that cannot be opened (another
/// program holds it) is an error, not a damaged archive.
pub(super) fn slot(root: &Path, rel: &str) -> Result<Slot> {
    let path = root.join(rel);
    if path.symlink_metadata().is_err() {
        return Ok(Slot::Free);
    }
    File::open(&path).map_err(|e| Error::io(&path, e))?;
    Ok(match BigArchive::open(&path) {
        Ok(archive) if has_marker(&archive) => Slot::Overlay,
        Ok(_) => Slot::Archive,
        Err(_) => Slot::Damaged,
    })
}

/// Whether the first entry of `archive` is the marker of an overlay.
pub(super) fn has_marker(archive: &BigArchive) -> bool {
    archive
        .entries
        .first()
        .is_some_and(|e| normalize_name(&e.name) == OVERLAY_MARKER)
}

/// How far the move of the archives of a record is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Shift {
    /// Every archive stands under its own name.
    Home,
    /// The overlay's place holds an overlay; every archive is one number up.
    Done,
    /// The move, there or back, did not finish, or the overlay is gone.
    Partly,
    /// Every archive is one number up, and the overlay's place holds
    /// something that is not an archive.
    Damaged,
    /// No name is free and none holds an overlay: another program put
    /// archives back under their own names.
    Full,
}

/// The names of the archives that stand in a row with the overlay's name
/// `rel`: `rel` first, then where its archive moves to, and so on.
fn row(rel: &str, shifted: &[Pair]) -> Vec<String> {
    let mut row = vec![rel.to_owned()];
    while let Some((_, to)) = shifted
        .iter()
        .find(|(from, _)| Some(from) == row.last())
        .filter(|(_, to)| !row.contains(to))
    {
        row.push(to.clone());
    }
    row
}

fn exists(root: &Path, rel: &str) -> bool {
    root.join(rel).symlink_metadata().is_ok()
}

/// Every name in `shifted`, as far as it exists.
fn present(root: &Path, shifted: &[Pair]) -> BTreeSet<String> {
    shifted
        .iter()
        .flat_map(|(from, to)| [from, to])
        .filter(|name| exists(root, name))
        .cloned()
        .collect()
}

/// How far the move `shifted` for an overlay at `rel` is.
pub(super) fn shift_state(root: &Path, rel: &str, shifted: &[Pair]) -> Result<Shift> {
    let first = slot(root, rel)?;
    if first == Slot::Overlay {
        return Ok(Shift::Done);
    }
    let there = present(root, shifted);
    // The names nobody had before the move.
    let mut added = shifted
        .iter()
        .map(|(_, to)| to)
        .filter(|to| !shifted.iter().any(|(from, _)| from == *to));
    if !added.any(|to| there.contains(to)) && shifted.iter().all(|(from, _)| there.contains(from)) {
        // An archive nobody recorded under the overlay's name is not ours.
        return Ok(Shift::Home);
    }
    if row(rel, shifted).iter().any(|name| !exists(root, name)) {
        return Ok(Shift::Partly);
    }
    Ok(match first {
        Slot::Damaged => Shift::Damaged,
        _ => Shift::Full,
    })
}

/// Whether [`Shift::Full`] looks like what a store leaves that put the
/// archives back: two neighbours of the same size. Quick, for a status;
/// [`duplicate`] compares them.
pub(super) fn may_have_duplicate(root: &Path, rel: &str, shifted: &[Pair]) -> bool {
    row(rel, shifted)
        .windows(2)
        .any(|pair| same_size(root, &pair[0], &pair[1]))
}

fn same_size(root: &Path, a: &str, b: &str) -> bool {
    let len = |rel: &str| std::fs::metadata(root.join(rel)).map(|m| m.len());
    matches!((len(a), len(b)), (Ok(a), Ok(b)) if a == b)
}

/// The name of an archive that is a second copy of its neighbour in the row:
/// the archive back under its own name and still one number up.
fn duplicate(root: &Path, rel: &str, shifted: &[Pair]) -> Result<Option<String>> {
    for pair in row(rel, shifted).windows(2) {
        if same_size(root, &pair[0], &pair[1])
            && same_contents(&root.join(&pair[0]), &root.join(&pair[1]))?
        {
            return Ok(Some(pair[1].clone()));
        }
    }
    Ok(None)
}

fn same_contents(a: &Path, b: &Path) -> Result<bool> {
    let open = |path: &Path| File::open(path).map_err(|e| Error::io(path, e));
    let (mut fa, mut fb) = (open(a)?, open(b)?);
    let (mut ba, mut bb) = (vec![0u8; 1 << 20], vec![0u8; 1 << 20]);
    loop {
        let n = fa.read(&mut ba).map_err(|e| Error::io(a, e))?;
        if n == 0 {
            return Ok(fb.read(&mut bb).map_err(|e| Error::io(b, e))? == 0);
        }
        match fb.read_exact(&mut bb[..n]) {
            Ok(()) if ba[..n] == bb[..n] => {}
            Ok(()) => return Ok(false),
            Err(e) if e.kind() == std::io::ErrorKind::UnexpectedEof => return Ok(false),
            Err(e) => return Err(Error::io(b, e)),
        }
    }
}

/// Renames that move the game's archives one number up, highest first.
fn shift_plan(root: &Path) -> Result<Vec<Pair>> {
    let ext = super::files::archive_extension(root)?;
    let mut numbered: Vec<(usize, String)> = super::files::original_archives(root)?
        .iter()
        .filter_map(|p| Some((archive_number(p)?, p.file_name()?.to_str()?.to_owned())))
        .collect();
    numbered.sort();
    let existing: Vec<String> = find_archives(root)?
        .iter()
        .filter_map(|p| Some(p.file_name()?.to_str()?.to_owned()))
        .collect();
    let mut plan: Vec<Pair> = Vec::new();
    for (n, name) in numbered.into_iter().rev() {
        if n + 1 >= big::MAX_ARCHIVES {
            return Err(Error::InvalidArgument(format!(
                "cannot rename {name}: the game opens GODFATH0..{}.VIV only",
                big::MAX_ARCHIVES - 1
            )));
        }
        let to = format!("GODFATH{}.{ext}", n + 1);
        // The target is free, or is itself renamed before (highest first).
        let taken = existing.iter().any(|e| e.eq_ignore_ascii_case(&to))
            && !plan.iter().any(|(from, _)| from.eq_ignore_ascii_case(&to));
        if taken {
            return Err(Error::InvalidArgument(format!(
                "cannot rename {name} to {to}: {to} exists"
            )));
        }
        plan.push((name, to));
    }
    Ok(plan)
}

/// What is to be done to the archives before an overlay is written, or to
/// take one away.
#[derive(Debug, Default)]
pub(super) struct Moves {
    /// A second copy of an archive that is still there ([`duplicate`]).
    delete: Option<String>,
    /// (from, to), in order.
    renames: Vec<Pair>,
    /// The overlay's place is cleared first: `Some(true)` keeps what was there.
    clear: Option<bool>,
    /// The move as the record is to have it.
    pub shifted: Vec<Pair>,
    /// What was found, for the report.
    pub warnings: Vec<String>,
}

/// Said when the archives are as another program left them.
fn foreign(rel: &str) -> String {
    format!(
        "{rel} was changed outside the toolkit: an archive of the game stands where the \
         toolkit's own archive was"
    )
}

/// The moves that make room for an overlay at `rel`, whose file (when it has
/// one) is replaced afterwards. `ours`: the overlay there, if any, is as it
/// was written. `None`: what stands there needs `force`.
pub(super) fn make_room(
    root: &Path,
    rel: &str,
    record: Option<&AppliedFile>,
    ours: bool,
    force: bool,
) -> Result<Option<Moves>> {
    let state = match record {
        Some(record) => shift_state(root, rel, &record.shifted)?,
        None if slot(root, rel)? == Slot::Overlay => {
            return Err(Error::InvalidArgument(format!(
                "{rel} is an overlay archive of another owner (the mod manager?)"
            )));
        }
        None => Shift::Home,
    };
    let recorded = record.map_or(&[][..], |r| &r.shifted);
    let mut moves = Moves {
        shifted: recorded.to_vec(),
        ..Moves::default()
    };
    let mut there = present(root, recorded);
    match state {
        Shift::Home => {
            moves.shifted = shift_plan(root)?;
            there = present(root, &moves.shifted);
        }
        Shift::Partly => {}
        Shift::Done if ours => {}
        Shift::Done | Shift::Damaged => {
            if !force {
                return Ok(None);
            }
            moves.clear = Some(true);
        }
        Shift::Full => match duplicate(root, rel, recorded)? {
            Some(copy) => {
                there.remove(&copy);
                moves.delete = Some(copy);
            }
            None if !force => return Ok(None),
            None => {
                // Every archive there is one of the game's now.
                moves.warnings.push(foreign(rel));
                moves.shifted = shift_plan(root)?;
                there = present(root, &moves.shifted);
            }
        },
    }
    if state != Shift::Done {
        for (from, to) in &moves.shifted {
            if there.contains(from) && !there.contains(to) {
                there.remove(from);
                there.insert(to.clone());
                moves.renames.push((from.clone(), to.clone()));
            }
        }
        if there.contains(rel) && moves.clear.is_none() {
            return Err(Error::InvalidArgument(format!(
                "{} and no name is free to move it to; nothing is written over it. Verify the \
                 game files with the store (Steam: Verify integrity of game files), then \
                 restore the originals",
                foreign(rel)
            )));
        }
    }
    Ok(Some(moves))
}

/// The moves that take the overlay of `record` at `rel` away and give the
/// archives their own names back. `ours`: the overlay is as it was written.
/// `None`: what stands there needs `force`.
pub(super) fn take_away(
    root: &Path,
    rel: &str,
    shifted: &[Pair],
    ours: bool,
    force: bool,
) -> Result<Option<Moves>> {
    let state = shift_state(root, rel, shifted)?;
    let mut there = present(root, shifted);
    let mut moves = Moves::default();
    match state {
        Shift::Home => return Ok(Some(moves)),
        Shift::Partly => {}
        Shift::Done | Shift::Damaged => {
            if !force && !ours {
                return Ok(None);
            }
            moves.clear = Some(!ours);
            there.remove(rel);
        }
        Shift::Full => match duplicate(root, rel, shifted)? {
            Some(copy) => {
                there.remove(&copy);
                moves.delete = Some(copy);
            }
            None if !force => return Ok(None),
            None => {
                moves.warnings.push(format!(
                    "{}. The archives are left as they are; {} may be left over from the \
                     toolkit: verify the game files with the store",
                    foreign(rel),
                    row(rel, shifted).last().expect("the row is not empty")
                ));
                return Ok(Some(moves));
            }
        },
    }
    for (from, to) in shifted.iter().rev() {
        if there.contains(to) && !there.contains(from) {
            there.remove(to);
            there.insert(from.clone());
            moves.renames.push((to.clone(), from.clone()));
        }
    }
    for (from, _) in shifted {
        if !there.contains(from) {
            moves.warnings.push(format!(
                "{from} is missing: verify the game files with the store (Steam: Verify \
                 integrity of game files)"
            ));
        }
    }
    Ok(Some(moves))
}

/// The renames that take an overlay without a record away: every archive of
/// the game goes one number down where the name is free, lowest first.
pub(super) fn shifted_without_record(root: &Path, overlay: &str) -> Result<Vec<Pair>> {
    let ext = super::files::archive_extension(root)?;
    let mut numbered: Vec<(usize, String)> = super::files::original_archives(root)?
        .iter()
        .filter_map(|p| Some((archive_number(p)?, p.file_name()?.to_str()?.to_owned())))
        .collect();
    numbered.sort();
    let mut free: BTreeSet<String> = BTreeSet::from([overlay.to_ascii_lowercase()]);
    let mut pairs = Vec::new();
    for (n, name) in &numbered {
        let Some(below) = n.checked_sub(1) else {
            continue;
        };
        let to = format!("GODFATH{below}.{ext}");
        if free.contains(&to.to_ascii_lowercase()) || !exists(root, &to) {
            free.remove(&to.to_ascii_lowercase());
            free.insert(name.to_ascii_lowercase());
            pairs.push((to, name.clone()));
        }
    }
    // As a record has them: the highest first.
    pairs.reverse();
    Ok(pairs)
}

impl Moves {
    /// Adds the moves to `write`. `overlay` is the new overlay for `rel`,
    /// or `None` to leave the place empty (for the renames to fill).
    pub(super) fn stage(
        &mut self,
        write: &mut GameWrite<'_>,
        rel: &str,
        overlay: Option<&[u8]>,
    ) -> Result<()> {
        if let Some(copy) = &self.delete {
            write.delete(copy)?;
        }
        if overlay.is_none() && self.clear.is_some() {
            write.delete(rel)?;
        }
        for (from, to) in &self.renames {
            write.rename(from, to)?;
        }
        if let Some(overlay) = overlay {
            write.create(rel, overlay)?;
        }
        if self.clear == Some(true) {
            let place = write.keep_aside(rel);
            self.warnings
                .push(format!("the {rel} found in the game is kept as {place}"));
        }
        Ok(())
    }

    /// The original names the archives get back.
    pub(super) fn back(&self) -> impl Iterator<Item = &String> {
        self.renames.iter().map(|(_, to)| to)
    }
}
