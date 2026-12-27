//! The disposable folder a transfer is made in, beside its destination. A
//! killed program leaves it there. The next transfer names it and removes
//! nothing: the user may have opened the copy in it since.
use super::*;

const PREFIX: &str = ".transfer-";
const LOCK: &str = "transfer.lock";
/// The copy itself.
pub(super) const PROJECT: &str = "project";

pub(super) struct Staging {
    /// Held while the folder is in use. It goes before the folder does:
    /// Windows removes no open file.
    _lock: fs::File,
    dir: tempfile::TempDir,
}

impl Staging {
    pub(super) fn new(parent: &Path) -> Result<Self> {
        let dir = tempfile::Builder::new()
            .prefix(PREFIX)
            .tempdir_in(parent)
            .map_err(|e| Error::io(parent, e))?;
        let path = dir.path().join(LOCK);
        let lock = fs::File::create_new(&path).map_err(|e| Error::io(&path, e))?;
        lock.try_lock()
            .map_err(|_| invalid("the folder of the transfer is in use"))?;
        Ok(Self { _lock: lock, dir })
    }

    pub(super) fn path(&self) -> &Path {
        self.dir.path()
    }
}

/// A folder an interrupted transfer left. The project it was made of and
/// both snapshots were only read, so nothing is lost with it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Leftover {
    pub path: PathBuf,
    pub bytes: u64,
}

impl std::fmt::Display for Leftover {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "an interrupted transfer left {} ({} MiB): the source project has everything that is \
             in it, delete the folder if you did not work in it",
            self.path.display(),
            self.bytes.div_ceil(1 << 20)
        )
    }
}

/// What interrupted transfers left in the folder `parent`. Folders of
/// transfers under way, in this program or another, are not among them.
/// Best effort: what cannot be read is no reason to stop a transfer.
pub fn leftovers(parent: &Path) -> Vec<Leftover> {
    let is_dir = |path: &Path| fs::symlink_metadata(path).is_ok_and(|m| m.is_dir());
    let mut found: Vec<_> = fs::read_dir(parent)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|entry| {
            entry
                .file_name()
                .to_str()
                .and_then(|name| name.strip_prefix(PREFIX))
                .is_some_and(|rest| {
                    rest.len() == 6 && rest.bytes().all(|c| c.is_ascii_alphanumeric())
                })
        })
        .map(|entry| entry.path())
        .filter(|path| is_dir(path))
        .filter(|path| match fs::File::open(path.join(LOCK)) {
            Ok(lock) => lock.try_lock_shared().is_ok(),
            // A version that did not lock it made it, or something else did.
            Err(_) => is_dir(&path.join(PROJECT)),
        })
        .map(|path| Leftover {
            bytes: weight(&path),
            path,
        })
        .collect();
    found.sort_by(|a, b| a.path.cmp(&b.path));
    found
}

fn weight(dir: &Path) -> u64 {
    let mut total = 0;
    let mut pending = vec![dir.to_owned()];
    while let Some(dir) = pending.pop() {
        for entry in fs::read_dir(&dir).into_iter().flatten().flatten() {
            match entry.metadata() {
                Ok(meta) if meta.is_dir() => pending.push(entry.path()),
                Ok(meta) => total += meta.len(),
                Err(_) => {}
            }
        }
    }
    total
}
