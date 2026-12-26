//! The state of a project asked for again and again (the Project panel of
//! the editor), without writing into the project.

use std::path::Path;
use std::time::SystemTime;

use crate::Result;
use crate::workspace::Workspace;

use super::cache::BuildCache;
use super::{Project, ProjectStatus};

/// Keeps what [`Project::status`] would read again: the build cache, until
/// its file changes, and the hashes of the source files. Nothing is written,
/// so it can run while a build or a pull of the same project does: it sees
/// the state before or after it.
#[derive(Debug, Default)]
pub struct StatusWatch {
    seen: Option<(u64, SystemTime)>,
    cache: BuildCache,
}

impl StatusWatch {
    /// The state of `project`, as [`Project::status`] tells it.
    pub fn status(&mut self, project: &Project, ws: &Workspace) -> Result<ProjectStatus> {
        let now = stamp(project.root());
        if now.is_none() || now != self.seen {
            let files = std::mem::take(&mut self.cache.files);
            self.cache = BuildCache::read(project.root());
            // A hash is of a size and times: one that does not fit the file
            // any more is made again, whichever of the two it is.
            for (path, stamp) in files {
                let known = self.cache.files.get(&path);
                if known.is_none_or(|k| k.hashed_ns < stamp.hashed_ns) {
                    self.cache.files.insert(path, stamp);
                }
            }
            self.seen = now;
        }
        project.status_with(ws, &mut self.cache)
    }
}

fn stamp(root: &Path) -> Option<(u64, SystemTime)> {
    let metadata = std::fs::metadata(BuildCache::path(root)).ok()?;
    Some((metadata.len(), metadata.modified().ok()?))
}
