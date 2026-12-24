//! Links to the files of the game for a staged copy ([`super::overlay`])
//! and the mirror of Large Address Aware ([`super::render`]).
//!
//! A symbolic link is the first choice: the staged copy may be on another
//! disk, and what the game writes through it goes where it always goes. On
//! Windows making one needs Developer Mode or administrator rights, which
//! most players do not have; then a **hard link** does, when the staged copy
//! is on the disk of the game. A hard link is a second name of the same
//! file, so it is safe only for files replaced as a whole, never written in
//! place: the toolkit replaces every file by a rename ([`crate::atomic`]),
//! and the game only reads its data and programs. Files the game, its
//! modules or DXVK may write in place ([`written_in_place`]: settings, logs,
//! caches) are copied instead.
//!
//! Which way works is found out by trying ([`usable`]), before anything is
//! staged, so that "Play" can offer to write into the game instead.

use std::path::Path;
use std::sync::atomic::{AtomicU32, Ordering};

/// How a file of the game appears in a staged copy.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LinkKind {
    Symbolic,
    Hard,
}

/// The kinds in the order they are tried.
pub(crate) const KINDS: [LinkKind; 2] = [LinkKind::Symbolic, LinkKind::Hard];

/// What the game and its modules only read: data and programs. A name
/// without one of these extensions may be a log, a cache or settings.
const ONLY_READ: &[&str] = &["str", "toc", "viv", "big", "vp6", "exe", "dll", "asi"];

/// In the toolkit's own folders everything is replaced as a whole except
/// what modules in the game append to; payloads there have no extension.
const TOOLKIT_WRITTEN: &[&str] = &["log", "txt", "json", "cfg", "toml", "lock", "holder"];

/// No settings, log or cache is this large: such a file (an archive someone
/// keeps in the game folder) is linked rather than copied for every launch.
const LARGEST_COPY: u64 = 64 << 20;

/// Whether the file `rel` of the game folder, `size` bytes long, may be
/// written in place while the game runs, so that a hard link to it would
/// let the game change the original.
pub(crate) fn written_in_place(rel: &str, size: u64) -> bool {
    let extension = Path::new(rel)
        .extension()
        .map(|e| e.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default();
    let has = |list: &[&str]| list.contains(&extension.as_str());
    let toolkit = rel
        .split('/')
        .next()
        .is_some_and(|top| super::overlay::TOOLKIT_DIRS.contains(&top));
    size <= LARGEST_COPY
        && if toolkit {
            has(TOOLKIT_WRITTEN)
        } else {
            !has(ONLY_READ)
        }
}

/// Makes `at` a link of `kind` to the file `target`.
pub(crate) fn make(kind: LinkKind, target: &Path, at: &Path) -> std::io::Result<()> {
    match kind {
        LinkKind::Hard => {
            // The file itself, not a link to it that the game folder holds.
            if std::fs::symlink_metadata(target)?.is_symlink() {
                std::fs::hard_link(std::fs::canonicalize(target)?, at)
            } else {
                std::fs::hard_link(target, at)
            }
        }
        #[cfg(unix)]
        LinkKind::Symbolic => std::os::unix::fs::symlink(target, at),
        #[cfg(windows)]
        LinkKind::Symbolic => {
            std::os::windows::fs::symlink_file(target, at)?;
            // Wine says it made one and did not.
            std::fs::symlink_metadata(at).map(drop)
        }
        #[cfg(not(any(unix, windows)))]
        LinkKind::Symbolic => Err(std::io::Error::other("no symbolic links here")),
    }
}

/// The first kind of link `attempt` can make; else why neither works and
/// what to do about it.
pub(crate) fn choose(
    mut attempt: impl FnMut(LinkKind) -> std::io::Result<()>,
) -> Result<LinkKind, String> {
    let mut errors = Vec::new();
    for kind in KINDS {
        match attempt(kind) {
            Ok(()) => return Ok(kind),
            Err(error) => errors.push(error),
        }
    }
    Err(format!(
        "the files of the game cannot be linked: symbolic links ({}) need Developer Mode of \
         Windows or administrator rights, hard links ({}) need the toolkit's cache folder on the \
         disk of the game (DOCTOR_TOOLKIT_CACHE_DIR names another folder)",
        errors[0], errors[1]
    ))
}

/// The kind of link to `sample`, a file of the game, that can be made in
/// the folder `dir`: tried with a file of its own, removed again.
pub(crate) fn usable(sample: &Path, dir: &Path) -> Result<LinkKind, String> {
    static NEXT: AtomicU32 = AtomicU32::new(0);
    std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let at = dir.join(format!(
        ".link-probe-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    choose(|kind| {
        make(kind, sample, &at)?;
        let read = std::fs::File::open(&at).map(drop);
        let _ = std::fs::remove_file(&at);
        read
    })
}

/// Whether `a` and `b` are two names of one file (`false` when either is
/// not there).
pub(crate) fn same_file(a: &Path, b: &Path) -> bool {
    same_file::is_same_file(a, b).unwrap_or(false)
}

/// Whether `a` and `b` hold the same bytes.
pub(crate) fn same_contents(a: &Path, b: &Path) -> bool {
    let len = |p: &Path| std::fs::metadata(p).map(|m| m.len()).ok();
    len(a).is_some() && len(a) == len(b) && std::fs::read(a).ok() == std::fs::read(b).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn refused() -> std::io::Error {
        std::io::Error::other("refused")
    }

    /// What Windows does without Developer Mode, played through here.
    #[test]
    fn the_kind_that_works_is_chosen() {
        assert_eq!(choose(|_| Ok(())), Ok(LinkKind::Symbolic));
        assert_eq!(
            choose(|k| if k == LinkKind::Hard {
                Ok(())
            } else {
                Err(refused())
            }),
            Ok(LinkKind::Hard)
        );
        let why = choose(|_| Err(refused())).unwrap_err();
        assert!(
            why.contains("Developer Mode") && why.contains("DOCTOR_TOOLKIT_CACHE_DIR"),
            "{why}"
        );
    }

    #[test]
    fn trying_leaves_nothing_behind() {
        let dir = tempfile::tempdir().unwrap();
        let sample = dir.path().join("godfather2.exe");
        std::fs::write(&sample, "MZ").unwrap();
        let cache = dir.path().join("cache/toolkit");
        assert!(usable(&sample, &cache).is_ok());
        assert_eq!(std::fs::read_dir(&cache).unwrap().count(), 0);
        assert!(usable(&dir.path().join("absent"), &cache).is_err());
        assert_eq!(std::fs::read_dir(&cache).unwrap().count(), 0);
    }

    #[test]
    fn what_may_be_written_is_copied() {
        for rel in [
            "GF2_Hook.txt",
            "godfather2.dxvk-cache",
            "imgui.ini",
            "scripts/doctor_render.cfg",
            "scripts/doctor_live.log",
            "no_extension",
            "_doctor_toolkit/mods/registry.json",
        ] {
            assert!(written_in_place(rel, 100), "{rel}");
        }
        for rel in [
            "gf2/cuba.STR",
            "GODFATH0.viv",
            "godfather2.exe",
            "scripts/doctor_live.asi",
            "_doctor_toolkit/mods/x/payload/0baea3e1",
        ] {
            assert!(!written_in_place(rel, 100), "{rel}");
        }
        assert!(!written_in_place("copy of the game.zip", 8 << 30));
    }
}
