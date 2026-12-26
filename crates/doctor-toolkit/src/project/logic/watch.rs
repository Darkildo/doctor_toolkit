//! A project may acquire its first patch or first shared source while the
//! search window is open. Watch the root before reading any manifests and
//! keep notifications arriving during a refresh for the following one.

use std::collections::BTreeSet;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use notify::{EventKind, RecommendedWatcher, RecursiveMode, Watcher};

use super::super::{PATCH_DIR, PROJECT_FILE, SHARED_DIR, SOURCE_DIR, manifest, paths};

const SETTLE: Duration = Duration::from_millis(100);
const MAX_PATHS: usize = 2048;

#[derive(Default)]
pub struct SourceChanges {
    pub(crate) paths: BTreeSet<String>,
    /// A manifest, an unknown directory, or an overflow requires a new index.
    pub reload: bool,
}

impl SourceChanges {
    pub(crate) fn includes(&self, file: &str) -> bool {
        #[cfg(windows)]
        let file = file.to_ascii_lowercase();
        Path::new(&file)
            .ancestors()
            .any(|ancestor| ancestor.to_str().is_some_and(|s| self.paths.contains(s)))
    }

    fn add(&mut self, path: &str) -> bool {
        if path != PROJECT_FILE
            && !matches!(
                path.split('/').next(),
                Some(SOURCE_DIR | SHARED_DIR | PATCH_DIR)
            )
        {
            return false;
        }
        let name = path.rsplit('/').next().unwrap_or_default();
        if matches!(
            name,
            PROJECT_FILE | manifest::STREAM_MANIFEST | manifest::SHARED_MANIFEST
        ) || self.paths.len() >= MAX_PATHS
        {
            self.reload = true;
        } else {
            self.paths.insert(path.to_owned());
        }
        true
    }
}

#[derive(Default)]
struct Pending {
    changes: SourceChanges,
    since: Option<Instant>,
}

pub struct SourceWatch {
    _watch: RecommendedWatcher,
    pending: Arc<Mutex<Pending>>,
}

impl SourceWatch {
    /// Wake the UI after the last in a burst of writes has settled.
    pub fn new(root: &Path, wake: impl Fn(Duration) + Send + 'static) -> notify::Result<Self> {
        let pending = Arc::new(Mutex::new(Pending::default()));
        let target = pending.clone();
        let base = paths::real_path(root);
        let watched = base.clone();
        let mut watcher =
            notify::recommended_watcher(move |event: notify::Result<notify::Event>| {
                let Ok(mut state) = target.lock() else {
                    return;
                };
                match event {
                    Ok(event) if !event.need_rescan() && !event.paths.is_empty() => {
                        // Ignore the reads performed by indexing itself.
                        if matches!(event.kind, EventKind::Access(_)) {
                            return;
                        }
                        let mut relevant = false;
                        for path in event.paths {
                            let path = paths::plain_path(path);
                            let Some(rel) = path.strip_prefix(&watched).ok().and_then(Path::to_str)
                            else {
                                state.changes.reload = true;
                                break;
                            };
                            let rel = rel.replace('\\', "/");
                            if cfg!(windows) {
                                relevant |= state.changes.add(&rel.to_ascii_lowercase());
                            } else {
                                relevant |= state.changes.add(&rel);
                            }
                        }
                        if !relevant && !state.changes.reload {
                            return;
                        }
                    }
                    _ => state.changes.reload = true,
                }
                if state.changes.reload || !state.changes.paths.is_empty() {
                    state.since = Some(Instant::now());
                    drop(state);
                    wake(SETTLE);
                }
            })?;
        watcher.watch(&base, RecursiveMode::Recursive)?;
        Ok(Self {
            _watch: watcher,
            pending,
        })
    }

    pub fn take(&self) -> Option<SourceChanges> {
        let mut pending = self.pending.lock().ok()?;
        if pending.since?.elapsed() < SETTLE {
            return None;
        }
        pending.since = None;
        Some(std::mem::take(&mut pending.changes))
    }

    /// Time left until the debounce interval expires. A GUI frame earlier
    /// than the scheduled one must not swallow a pending update.
    pub fn remaining(&self) -> Option<Duration> {
        let pending = self.pending.lock().ok()?;
        Some(SETTLE.saturating_sub(pending.since?.elapsed()))
    }
}
