//! Previews of the Content Browser: thumbnails of models and textures made
//! on worker threads, kept in memory up to a budget and on disk.
//!
//! - The browser asks for the previews of the tiles it draws
//!   ([`Previews::get`]); the requests of a frame go to the queue at its end
//!   ([`Previews::end_frame`]). Each frame replaces queued requests and
//!   cancels work for tiles that have scrolled away. Selected and hovered
//!   tiles are served before the other visible tiles.
//! - A worker hashes the stored bytes of the resource (or takes the SHA-256
//!   of the workspace's version), looks for a checked entry in the disk cache
//!   and makes the image only when it is not there ([`super::thumb`]).
//! - Images become textures of the window; the least recently drawn go
//!   when they take more than [`MEMORY_BUDGET`].
//!
//! The disk cache is `<cache dir>/doctor-toolkit/previews/v<RENDER_VERSION>/`
//! (the cache dir of the game index: `$DOCTOR_TOOLKIT_CACHE_DIR`,
//! `$XDG_CACHE_HOME`, `~/.cache`, `%LOCALAPPDATA%`). A new
//! [`RENDER_VERSION`] leaves the old images behind; they are removed with
//! the oldest files when the cache grows over [`DISK_BUDGET`].

#[cfg(test)]
mod bench;
mod disk;
#[cfg(test)]
mod queue_tests;
pub use disk::DiskCache;
use sha2::{Digest, Sha256};
use std::collections::{HashMap, VecDeque};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, SyncSender, sync_channel};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant};

use doctor_toolkit::game::GameAssets;
use doctor_toolkit::game::{GameInstance, ResourceIndex, StreamFile};
use doctor_toolkit::level::{LevelSource, Lookup, Overrides, ShownAssets, Side};
use doctor_toolkit::resource::texture::{TYPE_TG4D, TYPE_TG4H};
use doctor_toolkit::work::Work;
use doctor_toolkit::workspace::{Blob, PayloadStore, ResourceKey, Workspace};

use super::thumb::{self, GpuSlot, Thumbnail};
use crate::nav::Location;

/// Changes when the look of the previews changes: older images are not used.
pub const RENDER_VERSION: u32 = 4;
const DECODER_VERSION: u32 = 1;
/// Previews in memory, in bytes of their pixels.
pub const MEMORY_BUDGET: usize = 256 << 20;
/// Previews on disk; over it, the oldest go until three quarters are left.
pub const DISK_BUDGET: u64 = 1 << 30;
/// Waiting work holds identifiers only. Running work includes decoded
/// images waiting to be uploaded, so workers cannot flood the UI thread.
const MAX_WAITING: usize = 128;
const MAX_IN_FLIGHT: usize = 8;
/// Also bound small and failed entries which cost few or no pixel bytes.
const MAX_ENTRIES: usize = 2048;
/// Stream contexts (scope, materials) kept for model previews.
const LEVEL_CONTEXTS: usize = 6;

/// What a preview shows: a resource in one version.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct PreviewId {
    pub key: ResourceKey,
    /// SHA-256 of the workspace's data, when the workspace changes it.
    pub version: Option<String>,
}

/// How a preview is made.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Texture,
    Model,
}

/// A preview to make.
#[derive(Debug, Clone, PartialEq)]
pub struct PreviewJob {
    pub id: PreviewId,
    /// The resource in the game files; `None` for one the workspace adds.
    pub at: Option<Location>,
    pub kind: Kind,
}

/// The state of a preview, for drawing a tile.
pub enum Shown<'a> {
    Ready(&'a egui::TextureHandle),
    Pending,
    Failed(&'a str),
}

/// Counters for the status line and the log.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Stats {
    /// Previews made by the renderer.
    pub made: usize,
    /// Time spent making them.
    pub made_time: Duration,
    /// Of them, models and the time spent on models.
    pub models: usize,
    pub models_time: Duration,
    /// Previews read from the disk cache.
    pub from_disk: usize,
    pub failed: usize,
}

/// SHA-256 for persisted entries. The shorter token compares model
/// dependency versions in the in-memory preview list.
#[derive(Default)]
pub struct DataHash(Sha256);

impl DataHash {
    pub fn write(&mut self, bytes: &[u8]) {
        self.0.update(bytes);
    }
    pub fn word(&mut self, w: u64) {
        self.write(&w.to_le_bytes());
    }
    pub fn finish(self) -> u64 {
        u64::from_le_bytes(self.digest()[..8].try_into().unwrap())
    }
    pub fn digest(self) -> disk::Key {
        self.0.finalize().into()
    }
}

/// Texture pixels depend on the pair, not the project's stream or ids.
/// Model lookups also depend on stream scope and the object identifier.
fn cache_key(id: &PreviewId, kind: Kind, data: disk::Key, version: u32) -> disk::Key {
    let mut h = DataHash::default();
    h.write(b"preview");
    h.word(version as u64);
    h.word(DECODER_VERSION as u64);
    h.word(thumb::SIZE as u64);
    h.word(kind as u64);
    if kind == Kind::Model {
        h.word(id.key.type_id as u64);
        for i in id.key.ids {
            h.word(i as u64);
        }
        h.write(id.key.stream.as_bytes());
    }
    h.write(&data);
    h.digest()
}

/// What the workers read: the game, its index, the workspace's versions
/// of the resources previews show.
pub struct PreviewSource {
    pub game: Arc<GameInstance>,
    pub index: Arc<ResourceIndex>,
    /// Snapshots of workspace addresses only. The UI never reads payloads.
    pub ws: HashMap<ResourceKey, Blob>,
    store: Option<PayloadStore>,
    workspace: Option<PathBuf>,
    shown: doctor_toolkit::level::Shown,
    overrides: OnceLock<Overrides>,
    work: Work,
    bytes: AtomicU64,
    pub cache: Option<DiskCache>,
    /// What of the game was read: an edit does not change it.
    read: Arc<Read>,
    levels: Mutex<Vec<(usize, Arc<LevelContext>)>>,
    making: Mutex<()>,
}

/// What the workers have read of the game, for every version of the
/// workspace.
#[derive(Default)]
struct Read {
    model_scope: OnceLock<disk::Key>,
    lookup: OnceLock<Arc<Lookup>>,
    parents: OnceLock<Arc<HashMap<String, Vec<String>>>>,
    streams: Mutex<HashMap<usize, Arc<StreamFile>>>,
    /// Materials and textures across the game, made on first use.
    assets: Mutex<Option<GameAssets>>,
}

/// A stream's scope, for model previews: the meshes of a metamodel are
/// found as the level finds them.
pub struct LevelContext {
    pub source: LevelSource,
    materials: OnceLock<doctor_toolkit::level::LevelAssets>,
}

impl LevelContext {
    pub(super) fn materials(&self) -> &doctor_toolkit::level::LevelAssets {
        self.materials
            .get_or_init(|| doctor_toolkit::level::LevelAssets::new(&self.source))
    }
}

impl PreviewSource {
    pub fn new(
        game: Arc<GameInstance>,
        index: Arc<ResourceIndex>,
        ws: Option<&Workspace>,
        cache: Option<DiskCache>,
        before: Option<&Self>,
    ) -> Self {
        let mut data = HashMap::new();
        for change in ws.iter().flat_map(|ws| ws.changes()) {
            if !change.removed && [TYPE_TG4H, TYPE_TG4D].contains(&change.key.type_id) {
                data.insert(change.key.clone(), change.payload.clone());
            }
        }
        let workspace = ws.map(|w| w.dir().to_owned());
        let before = before.filter(|b| {
            Arc::ptr_eq(&b.game, &game) && Arc::ptr_eq(&b.index, &index) && b.workspace == workspace
        });
        let shown = doctor_toolkit::level::Shown::of(
            &game,
            ws,
            Side::Edited,
            before.and_then(|b| b.overrides.get()),
        );
        Self {
            game,
            index,
            ws: data,
            shown,
            overrides: OnceLock::new(),
            store: ws.map(|w| w.store().clone()),
            workspace,
            work: Work::new(),
            bytes: AtomicU64::default(),
            cache,
            read: before.map_or_else(Arc::default, |b| b.read.clone()),
            levels: Mutex::default(),
            making: Mutex::default(),
        }
    }

    pub(super) fn bytes(&self) -> u64 {
        self.bytes.load(Ordering::Relaxed)
    }

    pub(super) fn check(&self) -> Result<(), String> {
        self.work
            .check()
            .and_then(|_| doctor_toolkit::work::check())
            .map_err(|e| e.to_string())
    }

    /// Models can read materials and textures from other streams. Bind
    /// these dependencies to the snapshot, or the native game file stamps.
    fn model_scope(&self) -> disk::Key {
        *self.read.model_scope.get_or_init(|| {
            let mut h = DataHash::default();
            if let Some(db) = self.game.database() {
                h.write(db.snapshot_sha256().as_bytes());
            } else {
                h.write(self.game.root().as_os_str().as_encoded_bytes());
            }
            for file in self.game.streams().iter().chain(self.game.tocs()) {
                if self
                    .game
                    .database()
                    .is_some_and(|db| db.entry(&file.rel_path).is_some())
                {
                    continue;
                }
                h.write(file.rel_path.as_bytes());
                h.word(file.len);
                if let Ok(when) = std::fs::metadata(&file.path).and_then(|m| m.modified())
                    && let Ok(age) = when.duration_since(std::time::UNIX_EPOCH)
                {
                    h.word(age.as_secs());
                    h.word(age.subsec_nanos() as u64);
                }
            }
            h.digest()
        })
    }

    pub(super) fn overrides(&self) -> &Overrides {
        self.overrides
            .get_or_init(|| self.shown.overrides(&self.game, &[], |_| None))
    }

    /// Only reconstruct the selected blocks in an indexed database. Native
    /// and staged files keep using their read-only memory maps.
    pub(super) fn resource(
        &self,
        stream: usize,
        resource: usize,
    ) -> Result<(Arc<StreamFile>, usize), String> {
        self.check()?;
        if let Some(part) = self
            .game
            .packed_resource(stream, resource)
            .map_err(|e| e.to_string())?
        {
            self.bytes.fetch_add(
                (part.data().len() - doctor_toolkit::container::ustream::FILE_HEADER_SIZE) as u64,
                Ordering::Relaxed,
            );
            return Ok((Arc::new(part), 0));
        }
        let file = self.stream(stream)?;
        let r = file
            .layout()
            .resources
            .get(resource)
            .ok_or("no such resource")?;
        let first = file.layout().blocks[r.header_block].offset;
        let last = file.layout().blocks[r.blocks.end - 1];
        self.bytes
            .fetch_add((last.offset + last.size - first) as u64, Ordering::Relaxed);
        Ok((file, resource))
    }

    /// A stream file, opened once.
    pub fn stream(&self, index: usize) -> Result<Arc<StreamFile>, String> {
        let mut open = lock(&self.read.streams);
        if let Some(s) = open.get(&index) {
            return Ok(s.clone());
        }
        let stream = Arc::new(self.game.open_stream(index).map_err(|e| e.to_string())?);
        // In the fallback path an unindexed snapshot owns the entire STR.
        let limit = 128 << 20;
        if open.len() >= 32
            || open.values().map(|s| s.data().len()).sum::<usize>() + stream.data().len() > limit
        {
            open.clear();
        }
        if stream.data().len() <= limit {
            open.insert(index, stream.clone());
        }
        Ok(stream)
    }

    /// Closes the stream files (before the game files are replaced).
    pub fn close(&self) {
        lock(&self.read.streams).clear();
        lock(&self.levels).clear();
        *lock(&self.read.assets) = None;
    }

    /// The scope of a stream (made by one worker at a time).
    pub fn level(&self, stream: usize) -> Arc<LevelContext> {
        let _making = lock(&self.making);
        if let Some((_, l)) = lock(&self.levels).iter().find(|(s, _)| *s == stream) {
            return l.clone();
        }
        let lookup = self
            .read
            .lookup
            .get_or_init(|| Arc::new(Lookup::new(&self.index)))
            .clone();
        let parents = self
            .read
            .parents
            .get_or_init(|| Arc::new(self.game.stream_parents().unwrap_or_default()));
        let scope = doctor_toolkit::level::Scope::new(&self.game, parents, &[stream]);
        let source = LevelSource::new(self.game.clone(), lookup, self.overrides().clone(), scope);
        let context = Arc::new(LevelContext {
            source,
            materials: OnceLock::new(),
        });
        let mut levels = lock(&self.levels);
        if levels.len() >= LEVEL_CONTEXTS {
            levels.remove(0);
        }
        levels.push((stream, context.clone()));
        context
    }

    /// Calls `f` with the materials and textures of a model of `stream`, as
    /// the model viewer finds them: the workspace's, then the game's (the
    /// materials are read on first use).
    pub fn with_assets<T>(&self, stream: usize, f: impl FnOnce(&mut ShownAssets) -> T) -> T {
        let mut assets = lock(&self.read.assets);
        let game = assets.get_or_insert_with(|| GameAssets::new(self.game.clone(), &self.index));
        f(&mut ShownAssets::new(self.overrides(), game, Some(stream)))
    }

    /// The workspace's data of a resource.
    pub fn ws_data(&self, key: &ResourceKey) -> Result<Option<Vec<u8>>, String> {
        self.check()?;
        let Some(blob) = self.ws.get(key) else {
            return Ok(None);
        };
        let bytes = self
            .store
            .as_ref()
            .ok_or("no payload store")?
            .get(blob)
            .map_err(|e| e.to_string())?;
        self.bytes.fetch_add(bytes.len() as u64, Ordering::Relaxed);
        Ok(Some(bytes))
    }
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// A finished preview.
struct Done {
    generation: u64,
    id: PreviewId,
    result: Result<Made, String>,
    /// The edits it was made with ([`Previews::edits`]).
    edits: u64,
    elapsed: Duration,
}

#[derive(Default)]
struct Queue {
    waiting: VecDeque<Asked>,
    running: HashMap<PreviewId, Work>,
    source: Option<Arc<PreviewSource>>,
    generation: u64,
    edits: u64,
    closed: bool,
}

impl Queue {
    fn reset(&mut self) {
        self.generation += 1;
        self.waiting.clear();
        for (_, work) in self.running.drain() {
            work.cancel();
        }
    }

    fn next(&mut self) -> Option<(Asked, Work)> {
        if self.running.len() >= MAX_IN_FLIGHT {
            return None;
        }
        let asked = self.waiting.pop_front()?;
        let work = Work::new();
        self.running.insert(asked.job.id.clone(), work.clone());
        Some((asked, work))
    }
}

/// A visible tile and the look of the image that is shown meanwhile.
struct Asked {
    job: PreviewJob,
    have: Option<u64>,
}

/// What a worker made of a request.
enum Made {
    New {
        image: Thumbnail,
        from_disk: bool,
        look: u64,
    },
    /// The image that is there shows the model as it is now.
    Same,
}

struct Shared {
    queue: Mutex<Queue>,
    wake: Condvar,
    gpu: Mutex<GpuSlot>,
}

enum State {
    Ready {
        texture: egui::TextureHandle,
        bounds: Option<[[f32; 3]; 2]>,
    },
    Pending,
    Failed(String),
}

struct Entry {
    state: State,
    bytes: usize,
    used: u64,
    /// [`thumb::look`] of the image.
    look: u64,
    /// The edits the image was last checked against.
    edits: u64,
}

/// The preview service of the editor (one for every Content Browser).
pub struct Previews {
    ctx: egui::Context,
    shared: Arc<Shared>,
    tx: SyncSender<Done>,
    rx: Receiver<Done>,
    workers: usize,
    entries: HashMap<PreviewId, Entry>,
    /// Requests of this frame.
    wanted: VecDeque<PreviewJob>,
    bytes: usize,
    frame: u64,
    /// Counts the changes of what the workspace shows.
    edits: u64,
    cache_root: Option<PathBuf>,
    pruned: bool,
    pub stats: Stats,
}

impl Drop for Previews {
    fn drop(&mut self) {
        let mut queue = lock(&self.shared.queue);
        queue.closed = true;
        queue.reset();
        if let Some(source) = queue.source.take() {
            source.work.cancel();
        }
        drop(queue);
        self.shared.wake.notify_all();
    }
}

impl Previews {
    pub fn new(ctx: &egui::Context) -> Self {
        let (tx, rx) = sync_channel(MAX_IN_FLIGHT);
        Self {
            ctx: ctx.clone(),
            shared: Arc::new(Shared {
                queue: Mutex::default(),
                wake: Condvar::new(),
                gpu: Mutex::default(),
            }),
            tx,
            rx,
            workers: 0,
            entries: HashMap::new(),
            wanted: VecDeque::new(),
            bytes: 0,
            frame: 0,
            edits: 0,
            // Tests keep the user's cache as it is.
            cache_root: if cfg!(test) {
                None
            } else {
                DiskCache::default_root()
            },
            pruned: false,
            stats: Stats::default(),
        }
    }

    /// Where the disk cache is; `None` for none.
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn set_cache_root(&mut self, root: Option<PathBuf>) {
        self.cache_root = root;
        self.pruned = false;
    }

    /// The renderer's device, for model previews (or a device of its own,
    /// made when the first model is drawn, when the window has none).
    pub fn set_gpu(&mut self, context: Option<crate::render::GpuContext>) {
        let mut gpu = lock(&self.shared.gpu);
        *gpu = GpuSlot::new(context, !cfg!(test));
    }

    /// A game was opened, or the workspace changed: what the workers read.
    pub fn set_source(
        &mut self,
        game: Arc<GameInstance>,
        index: Arc<ResourceIndex>,
        ws: Option<&Workspace>,
    ) {
        let cache = self
            .cache_root
            .clone()
            .map(|root| DiskCache::new(root, RENDER_VERSION));
        if !self.pruned
            && let Some(cache) = cache.clone()
        {
            self.pruned = true;
            std::thread::spawn(move || {
                let (removed, left) = cache.prune(DISK_BUDGET);
                if removed > 0 {
                    eprintln!(
                        "previews: {removed} cached image(s) removed, {} MiB left",
                        left >> 20
                    );
                }
            });
        }
        let before = lock(&self.shared.queue).source.clone();
        let source = Arc::new(PreviewSource::new(
            game,
            index,
            ws,
            cache,
            before.as_deref(),
        ));
        let new_game = before
            .as_ref()
            .is_none_or(|old| !Arc::ptr_eq(&old.read, &source.read));
        self.edits += 1;
        let mut queue = lock(&self.shared.queue);
        if let Some(old) = queue.source.replace(source) {
            old.work.cancel();
        }
        queue.reset();
        self.wanted.clear();
        queue.edits = self.edits;
        drop(queue);
        if new_game {
            self.forget();
        } else {
            self.entries
                .retain(|_, entry| !matches!(entry.state, State::Pending));
        }
    }

    /// Closes the files the workers have open, before the game files are
    /// replaced.
    pub fn release(&mut self) {
        if let Some(source) = &lock(&self.shared.queue).source {
            source.close();
        }
    }

    /// The game files changed: previews are made again.
    pub fn files_changed(&mut self) {
        let mut queue = lock(&self.shared.queue);
        queue.reset();
        if let Some(source) = queue.source.take() {
            source.work.cancel();
        }
        drop(queue);
        self.forget();
    }

    fn forget(&mut self) {
        self.entries.clear();
        self.wanted.clear();
        self.stats = Stats::default();
        self.bytes = 0;
    }

    /// The preview of `job` for a tile drawn this frame.
    pub fn get(&mut self, job: &PreviewJob, priority: bool) -> Shown<'_> {
        let frame = self.frame;
        let entry = self.entries.entry(job.id.clone()).or_insert(Entry {
            state: State::Pending,
            bytes: 0,
            used: u64::MAX,
            look: 0,
            edits: 0,
        });
        let repeated = entry.used == frame;
        entry.used = frame;
        // A model is made anew when a mesh, material or texture on it was
        // edited; the old image stays until then.
        let old = job.kind == Kind::Model && entry.edits != self.edits;
        if old || matches!(entry.state, State::Pending) {
            if priority {
                if repeated {
                    self.wanted.retain(|p| p.id != job.id);
                }
                self.wanted.push_front(job.clone());
                self.wanted.truncate(MAX_WAITING);
            } else if !repeated && self.wanted.len() < MAX_WAITING {
                self.wanted.push_back(job.clone());
            }
        }
        match &self.entries[&job.id].state {
            State::Ready { texture, .. } => Shown::Ready(texture),
            State::Pending => Shown::Pending,
            State::Failed(why) => Shown::Failed(why),
        }
    }

    pub fn failed(&self, job: &PreviewJob) -> bool {
        self.entries
            .get(&job.id)
            .is_some_and(|entry| matches!(entry.state, State::Failed(_)))
    }

    /// Requeue just this failed version. Never clear a healthy texture or
    /// lose a previous successful result while retrying another tile.
    pub fn retry(&mut self, job: &PreviewJob) {
        if let Some(entry) = self.entries.get_mut(&job.id)
            && matches!(entry.state, State::Failed(_))
        {
            entry.state = State::Pending;
            self.get(job, true);
            self.ctx.request_repaint();
        }
    }

    /// Immutable snapshot for the architecture inspector worker.
    pub(super) fn snapshot(&self) -> Option<Arc<PreviewSource>> {
        lock(&self.shared.queue).source.clone()
    }

    /// The preview of a resource (in any version) that is ready.
    pub fn ready(&self, key: &ResourceKey) -> Option<&egui::TextureHandle> {
        self.entries
            .iter()
            .filter(|(id, _)| id.key == *key)
            .find_map(|(_, e)| match &e.state {
                State::Ready { texture, .. } => Some(texture),
                _ => None,
            })
    }

    /// The bounds of a model whose preview is ready.
    pub fn bounds_of(&self, key: &ResourceKey) -> Option<[[f32; 3]; 2]> {
        self.entries
            .iter()
            .filter(|(id, _)| id.key == *key)
            .find_map(|(_, e)| match &e.state {
                State::Ready { bounds, .. } => *bounds,
                _ => None,
            })
    }

    /// Whether previews are being made.
    pub fn busy(&self) -> bool {
        let queue = lock(&self.shared.queue);
        !queue.waiting.is_empty() || !queue.running.is_empty() || !self.wanted.is_empty()
    }

    /// Takes the finished previews, queues the requests of the frame and
    /// forgets the previews drawn least recently when over the budget.
    pub fn end_frame(&mut self) {
        let frame = self.frame;
        self.frame += 1;
        let mut done = Vec::new();
        {
            let mut queue = lock(&self.shared.queue);
            // Do not wait for stale work to time out. Pending completions
            // belong to the same budget as workers still decoding.
            queue.waiting.clear();
            for (id, work) in &queue.running {
                if self.entries.get(id).is_none_or(|entry| entry.used != frame) {
                    work.cancel();
                }
            }
            while let Ok(result) = self.rx.try_recv() {
                if result.generation == queue.generation
                    && let Some(work) = queue.running.remove(&result.id)
                    && !work.is_cancelled()
                {
                    done.push(result);
                }
            }
        }
        for result in done {
            self.finish(result);
        }
        let mut queue = lock(&self.shared.queue);
        if queue.source.is_some() {
            for job in self.wanted.drain(..) {
                let Some(entry) = self.entries.get(&job.id) else {
                    continue;
                };
                let pending = matches!(entry.state, State::Pending);
                let old = job.kind == Kind::Model && entry.edits != self.edits;
                if !(pending || old) || queue.running.contains_key(&job.id) {
                    continue;
                }
                let have = matches!(entry.state, State::Ready { .. }).then_some(entry.look);
                queue.waiting.push_back(Asked { job, have });
            }
        } else {
            self.wanted.clear();
        }
        let waiting = !queue.waiting.is_empty();
        drop(queue);
        if waiting {
            self.shared.wake.notify_all();
            self.start_workers();
        }
        self.evict();
    }

    fn finish(&mut self, d: Done) {
        let Some(entry) = self.entries.get_mut(&d.id) else {
            return;
        };
        entry.edits = d.edits;
        match d.result {
            Ok(Made::Same) => {}
            Ok(Made::New {
                image,
                from_disk,
                look,
            }) => {
                if from_disk {
                    self.stats.from_disk += 1;
                } else {
                    self.stats.made += 1;
                    self.stats.made_time += d.elapsed;
                    if image.bounds.is_some() {
                        self.stats.models += 1;
                        self.stats.models_time += d.elapsed;
                    }
                }
                let size = [image.width as usize, image.height as usize];
                let color = egui::ColorImage::from_rgba_unmultiplied(size, &image.rgba);
                let options = egui::TextureOptions::LINEAR
                    .with_mipmap_mode(Some(egui::TextureFilter::Linear));
                let texture =
                    self.ctx
                        .load_texture(format!("preview {}", d.id.key), color, options);
                self.bytes -= entry.bytes;
                entry.look = look;
                entry.bytes = image.rgba.len() * 4 / 3;
                self.bytes += entry.bytes;
                entry.state = State::Ready {
                    texture,
                    bounds: image.bounds,
                };
            }
            Err(error) => {
                self.stats.failed += 1;
                self.bytes -= std::mem::take(&mut entry.bytes);
                entry.state = State::Failed(error);
            }
        }
    }

    fn evict(&mut self) {
        self.entries.retain(|_, entry| {
            entry.used + 1 == self.frame || !matches!(entry.state, State::Pending)
        });
        if self.bytes <= MEMORY_BUDGET && self.entries.len() <= MAX_ENTRIES {
            return;
        }
        let target = if self.bytes > MEMORY_BUDGET {
            MEMORY_BUDGET / 4 * 3
        } else {
            MEMORY_BUDGET
        };
        let mut oldest: Vec<_> = self
            .entries
            .iter()
            .map(|(id, e)| (e.used, id.clone()))
            .collect();
        oldest.sort_unstable_by_key(|(used, _)| *used);
        for (used, id) in oldest {
            // Prefer a small margin below budget but do not evict a visible
            // tile unless that is the only way to respect a hard limit.
            let goal = if used + 1 == self.frame {
                MEMORY_BUDGET
            } else {
                target
            };
            if self.bytes <= goal && self.entries.len() <= MAX_ENTRIES {
                break;
            }
            if let Some(e) = self.entries.remove(&id) {
                self.bytes -= e.bytes;
            }
        }
    }

    /// Encoded source bytes selected by preview requests, excluding model
    /// dependencies and operating system buffering.
    pub fn read_bytes(&self) -> u64 {
        lock(&self.shared.queue)
            .source
            .as_ref()
            .map_or(0, |source| source.bytes())
    }

    /// Bytes of the previews in memory.
    pub fn memory(&self) -> usize {
        self.bytes
    }

    fn start_workers(&mut self) {
        let count = std::thread::available_parallelism()
            .map_or(2, |n| n.get() / 4)
            .clamp(2, 4);
        while self.workers < count {
            self.workers += 1;
            let (shared, tx, ctx) = (self.shared.clone(), self.tx.clone(), self.ctx.clone());
            let spawned = std::thread::Builder::new()
                .name(format!("preview {}", self.workers))
                .spawn(move || worker(&shared, &tx, &ctx));
            if spawned.is_err() {
                break;
            }
        }
    }
}

fn worker(shared: &Shared, tx: &SyncSender<Done>, ctx: &egui::Context) {
    loop {
        let (Asked { job, have }, work, source, generation, edits) = {
            let mut queue = lock(&shared.queue);
            loop {
                if queue.closed {
                    return;
                }
                if let Some(source) = queue.source.clone()
                    && let Some((asked, work)) = queue.next()
                {
                    break (asked, work, source, queue.generation, queue.edits);
                }
                queue = shared
                    .wake
                    .wait_timeout(queue, Duration::from_millis(500))
                    .map(|(q, _)| q)
                    .unwrap_or_else(|e| e.into_inner().0);
            }
        };
        let started = Instant::now();
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            work.run(|| {
                source.check()?;
                let look = thumb::look(&source, &job);
                if have == Some(look) {
                    return Ok(Made::Same);
                }
                let (image, from_disk) = make_as(&source, &job, &shared.gpu, look)?;
                Ok(Made::New {
                    image,
                    from_disk,
                    look,
                })
            })
        }))
        .unwrap_or_else(|_| Err("the preview failed".to_owned()));
        if source.work.is_cancelled() {
            continue;
        }
        let done = Done {
            generation,
            edits,
            id: job.id,
            result,
            elapsed: started.elapsed(),
        };
        if tx.send(done).is_err() {
            return;
        }
        ctx.request_repaint();
    }
}

/// The preview of a job: from the disk cache, or made and cached. The
/// second value tells whether it came from the cache.
#[cfg_attr(not(test), allow(dead_code))]
pub fn make(
    source: &PreviewSource,
    job: &PreviewJob,
    gpu: &Mutex<GpuSlot>,
) -> Result<(Thumbnail, bool), String> {
    make_as(source, job, gpu, thumb::look(source, job))
}

fn make_as(
    source: &PreviewSource,
    job: &PreviewJob,
    gpu: &Mutex<GpuSlot>,
    look: u64,
) -> Result<(Thumbnail, bool), String> {
    let started = std::time::Instant::now();
    source.check()?;
    let inputs = thumb::Inputs::read(source, job)?;
    let scope = (job.kind == Kind::Model).then(|| source.model_scope());
    let data = inputs.data_hash(look, scope);
    let key = cache_key(&job.id, job.kind, data, RENDER_VERSION);
    if let Some(cache) = &source.cache
        && let Some(image) = cache.get(key)
    {
        crate::profile::record("preview: from the disk cache", started.elapsed());
        return Ok((image, true));
    }
    source.check()?;
    let image = match job.kind {
        Kind::Texture => thumb::texture(inputs)?,
        Kind::Model => thumb::model(source, job, gpu)?,
    };
    crate::profile::record(
        match job.kind {
            Kind::Texture => "preview: make texture",
            Kind::Model => "preview: make model",
        },
        started.elapsed(),
    );
    source.check()?;
    if let Some(cache) = &source.cache
        && let Err(error) = cache.put(key, &image)
    {
        eprintln!("previews: cannot write the cache: {error}");
    }
    Ok((image, false))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn image(seed: u8) -> Thumbnail {
        Thumbnail {
            width: 4,
            height: 2,
            rgba: (0..32).map(|i| i as u8 ^ seed).collect(),
            bounds: Some([[0.0, 1.0, 2.0], [3.0, 4.0, 5.0]]),
        }
    }

    fn temp(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("dt-previews-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    fn id(ids: u32) -> PreviewId {
        PreviewId {
            key: ResourceKey {
                stream: "gf2/zone".into(),
                type_id: doctor_toolkit::hash::sdbm(b"metamodel"),
                ids: [ids; 4],
            },
            version: None,
        }
    }

    #[test]
    fn the_disk_cache_hits_misses_and_follows_data_and_version() {
        let root = temp("cache");
        let cache = DiskCache::new(&root, RENDER_VERSION);
        let data = |bytes: &[u8]| {
            let mut h = DataHash::default();
            h.write(bytes);
            h.digest()
        };
        let key = cache_key(&id(1), Kind::Model, data(b"model data"), RENDER_VERSION);
        assert!(cache.get(key).is_none(), "a miss first");
        cache.put(key, &image(0)).unwrap();
        let hit = cache.get(key).expect("a hit");
        assert_eq!(hit, image(0), "pixels and bounds come back");
        // Other data, another resource, another way of drawing, another
        // version of the renderer: other keys.
        let others = [
            cache_key(&id(1), Kind::Model, data(b"model datA"), RENDER_VERSION),
            cache_key(&id(2), Kind::Model, data(b"model data"), RENDER_VERSION),
            cache_key(&id(1), Kind::Texture, data(b"model data"), RENDER_VERSION),
            cache_key(&id(1), Kind::Model, data(b"model data"), RENDER_VERSION + 1),
        ];
        for other in others {
            assert_ne!(other, key);
            assert!(cache.get(other).is_none());
        }
        // A new renderer version does not read the old images and removes
        // them when pruning.
        let newer = DiskCache::new(&root, RENDER_VERSION + 1);
        assert!(newer.get(key).is_none());
        let (removed, left) = newer.prune(DISK_BUDGET);
        assert_eq!((removed, left), (1, 0), "pixels and bounds are one entry");
        assert!(cache.get(key).is_none());
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn pruning_keeps_the_recently_used_images() {
        let root = temp("prune");
        let cache = DiskCache::new(&root, RENDER_VERSION);
        let old = std::time::SystemTime::now() - Duration::from_secs(3600);
        for k in 0..8u64 {
            let mut img = image(0);
            img.bounds = None;
            cache.put([k as u8; 32], &img).unwrap();
            let f = std::fs::File::options()
                .write(true)
                .open(cache.path([k as u8; 32]))
                .unwrap();
            f.set_modified(old + Duration::from_secs(k)).unwrap();
        }
        let size = std::fs::metadata(cache.path([0; 32])).unwrap().len();
        // A budget of four images: down to three, the newest.
        let (removed, left) = cache.prune(size * 4);
        assert_eq!(removed, 5);
        assert_eq!(left, size * 3);
        assert!(cache.get([7; 32]).is_some() && cache.get([5; 32]).is_some());
        assert!(cache.get([4; 32]).is_none() && cache.get([0; 32]).is_none());
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn data_hashes_differ_by_content_and_length() {
        let hash = |bytes: &[u8]| {
            let mut h = DataHash::default();
            h.write(bytes);
            h.finish()
        };
        assert_eq!(hash(b"abc"), hash(b"abc"));
        assert_ne!(hash(b"abc"), hash(b"abd"));
        assert_ne!(hash(b"abc"), hash(b"abc\0"));
        assert_ne!(hash(&[0; 16]), hash(&[0; 24]));
        let mut split = DataHash::default();
        split.write(b"01234567");
        split.write(b"89");
        assert_eq!(split.finish(), hash(b"0123456789"));
    }
}

#[cfg(test)]
mod cancellation_tests {
    use super::*;
    #[test]
    fn old_result_for_the_same_resource_cannot_complete_a_new_project_request() {
        let dir = tempfile::tempdir().unwrap();
        doctor_toolkit::testing::write_game(dir.path()).unwrap();
        let game = Arc::new(GameInstance::open(dir.path()).unwrap());
        let index = Arc::new(game.build_index(|_| {}).0);
        let mut service = Previews::new(&egui::Context::default());
        service.set_source(game.clone(), index.clone(), None);
        let (old, generation) = {
            let queue = lock(&service.shared.queue);
            (queue.source.clone().unwrap(), queue.generation)
        };
        let row = index.entries[0];
        let job = PreviewJob {
            id: PreviewId {
                key: ResourceKey::new("test", &row.header),
                version: None,
            },
            kind: Kind::Texture,
            at: None,
        };
        service.get(&job, false);
        service.files_changed();
        assert!(old.check().is_err());
        assert!(!service.busy());
        service.set_source(game, index, None);
        service.get(&job, false);
        lock(&service.shared.queue)
            .running
            .insert(job.id.clone(), Work::new());
        service
            .tx
            .send(Done {
                generation,
                id: job.id.clone(),
                result: Err("obsolete".into()),
                edits: 0,
                elapsed: Duration::ZERO,
            })
            .unwrap();
        service.end_frame();
        assert_eq!(service.stats.failed, 0);
        assert!(lock(&service.shared.queue).running.contains_key(&job.id));
        assert!(matches!(service.get(&job, false), Shown::Pending));
    }
}
