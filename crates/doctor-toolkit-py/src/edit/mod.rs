//! The methods of [`Workspace`] by subject, over the operations the editor,
//! the command line and the MCP server use. Every file is a `#[pymethods]`
//! block of its own.
//!
//! [`Workspace::run`] records: it takes the lock, reads the game with the
//! new streams of the workspace as files ([`Ctx`]), releases the GIL and
//! joins what the task records into one undoable operation; an error leaves
//! the workspace as it was. [`Workspace::view`] only reads.

mod assets;
mod balance;
mod checks;
mod documents;
mod level;
mod logic;
mod story;
mod world;
mod zones;

pub use story::register;

use std::collections::HashSet;
use std::sync::{Arc, Mutex, OnceLock};

use doctor_toolkit::dialogue::Catalog;
use doctor_toolkit::game::{GameInstance, ResourceIndex};
use doctor_toolkit::level::Location;
use doctor_toolkit::level::edit::{self, GroupAt};
use doctor_toolkit::resource::simgroup::{Guid, SimGroup};
use doctor_toolkit::workspace::ResourceKey;
pub use doctor_toolkit::workspace::Workspace as Changes;
use doctor_toolkit::{Error, Result, zone_ops};
use pyo3::prelude::*;

use crate::error::ResultExt;
use crate::workspace::Workspace;

/// An argument the operation cannot honour.
pub fn bad(text: impl Into<String>) -> Error {
    Error::InvalidArgument(text.into())
}

/// What is read from the files of a game once and used by many operations:
/// the list of its resources, the GUIDs of its objects, its conversations. Read again when
/// the size or the time of a file changes (an apply, a mod).
#[derive(Default)]
pub struct Reads {
    last: Mutex<Option<(Stamp, Arc<Base>)>>,
}

type Stamp = Vec<Option<(u64, std::time::SystemTime)>>;

/// [`Reads`] for one state of the files.
pub struct Base {
    pub index: Arc<ResourceIndex>,
    guids: OnceLock<HashSet<Guid>>,
    dialogues: OnceLock<Arc<Catalog>>,
}

impl Reads {
    pub fn of(&self, game: &GameInstance) -> Arc<Base> {
        let stamp: Stamp = game
            .streams()
            .iter()
            .map(|s| {
                let meta = std::fs::metadata(&s.path).ok()?;
                Some((meta.len(), meta.modified().ok()?))
            })
            .collect();
        let mut last = self.last.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((known, base)) = &*last
            && *known == stamp
        {
            return base.clone();
        }
        let base = Arc::new(Base {
            index: Arc::new(game.build_index(|_| {}).0),
            guids: OnceLock::new(),
            dialogues: OnceLock::new(),
        });
        *last = Some((stamp, base.clone()));
        base
    }
}

/// The game an operation works on: its files and, as if they were files too,
/// the streams the workspace creates.
pub struct Ctx {
    pub game: Arc<GameInstance>,
    pub index: Arc<ResourceIndex>,
    disk: Arc<GameInstance>,
    base: Arc<Base>,
}

impl Ctx {
    /// The game as `ws` has it; the files alone without a workspace.
    pub fn read(disk: &Arc<GameInstance>, reads: &Reads, ws: Option<&Changes>) -> Result<Self> {
        let base = reads.of(disk);
        let mut ctx = Self {
            game: disk.clone(),
            index: base.index.clone(),
            disk: disk.clone(),
            base,
        };
        if let Some(ws) = ws {
            ctx.refresh(ws)?;
        }
        Ok(ctx)
    }

    /// Reads the new streams of the workspace again: after a task added
    /// resources its next step names.
    pub fn refresh(&mut self, ws: &Changes) -> Result<()> {
        if ws.new_streams().next().is_some() {
            let staged = ws.stage(&self.disk)?;
            self.index = Arc::new(staged.staged_index(&self.base.index));
            self.game = Arc::new(staged);
        }
        Ok(())
    }

    /// Whether an object of the game files has the GUID: new objects get
    /// others.
    pub fn taken(&self) -> impl Fn(&Guid) -> bool + '_ {
        let guids = self
            .base
            .guids
            .get_or_init(|| edit::game_guids(&self.disk, &self.base.index));
        |guid| guids.contains(guid)
    }

    /// The conversations of the game files.
    pub fn dialogues(&self) -> Result<Arc<Catalog>> {
        if let Some(known) = self.base.dialogues.get() {
            return Ok(known.clone());
        }
        let built = Arc::new(Catalog::build(&self.disk, &|_, _| {})?);
        Ok(self.base.dialogues.get_or_init(|| built).clone())
    }

    /// A resource as Python names it: its key, or `<stream>#<index>`.
    pub fn resource(&self, text: &str) -> Result<Location> {
        if text.contains('#') {
            let at = zone_ops::parse_location(&self.game, text)?;
            self.key(at)?;
            return Ok(at);
        }
        let key: ResourceKey = text.trim().parse()?;
        let stream = self
            .game
            .find_stream(&key.stream)
            .ok_or_else(|| bad(format!("stream `{}` not found", key.stream)))?;
        let resource = key
            .find_in(self.game.open_stream(stream)?.layout())
            .ok_or_else(|| bad(format!("resource {key} not found")))?;
        Ok(Location { stream, resource })
    }

    /// The key of a resource of the game or of a new stream.
    pub fn key(&self, at: Location) -> Result<ResourceKey> {
        let file = self.game.open_stream(at.stream)?;
        let name = self.game.streams()[at.stream].stream_name();
        let resource = file
            .layout()
            .resources
            .get(at.resource)
            .ok_or_else(|| bad(format!("{name} has no resource {}", at.resource)))?;
        Ok(ResourceKey::new(&name, &resource.header))
    }

    /// A SimGroup as Python names it, checked to be one: its key or
    /// `<stream>#<index>`, also of a SimGroup the workspace added.
    pub fn group(&self, ws: &Changes, text: &str) -> Result<Group> {
        let (key, file) = if text.contains('#') {
            let at = self.resource(text)?;
            (self.key(at)?, Some(at))
        } else {
            let key: ResourceKey = text.trim().parse()?;
            let file = self.game.find_stream(&key.stream).and_then(|stream| {
                let layout = self.game.open_stream(stream).ok()?;
                let resource = key.find_in(layout.layout())?;
                Some(Location { stream, resource })
            });
            (key, file)
        };
        let at = match file {
            _ if ws.change(&key).is_some_and(|c| c.is_added()) => GroupAt::Added(key.clone()),
            Some(at) => GroupAt::Game(at),
            None => return Err(bad(format!("SimGroup {key} not found"))),
        };
        edit::group_stream(&self.game, ws, &at)?;
        let data = edit::current_group_at(&self.game, ws, &at)?;
        Ok(Group {
            key,
            at,
            file,
            data,
        })
    }

    /// An object as Python names it: `<SimGroup>:<number>` or
    /// `<SimGroup>:<GUID>`.
    pub fn object(&self, ws: &Changes, text: &str) -> Result<ObjectRef> {
        let (group, object) = text.trim().rsplit_once(':').ok_or_else(|| {
            bad(format!(
                "`{text}`: an object is `<SimGroup key>:<number>` as `Workspace.objects` gives it"
            ))
        })?;
        let group = self.group(ws, group).map_err(|e| {
            bad(format!(
                "`{text}`: an object is `<SimGroup key>:<number>`: {e}"
            ))
        })?;
        let count = group.data.objects.len();
        let object = match object.parse::<usize>() {
            Ok(n) if n < count => n,
            Ok(n) => {
                return Err(bad(format!(
                    "{} has {count} object(s), no number {n}",
                    group.key
                )));
            }
            Err(_) => group
                .data
                .objects
                .iter()
                .position(|o| o.guid.to_string().eq_ignore_ascii_case(object))
                .ok_or_else(|| bad(format!("{} has no object {object}", group.key)))?,
        };
        Ok(ObjectRef { group, object })
    }

    pub fn objects(&self, ws: &Changes, texts: &[String]) -> Result<Vec<ObjectRef>> {
        if texts.is_empty() {
            return Err(bad("no objects given"));
        }
        texts.iter().map(|t| self.object(ws, t)).collect()
    }

    /// The key of a SimGroup.
    pub fn group_name(&self, at: &GroupAt) -> Result<String> {
        Ok(match at {
            GroupAt::Game(at) => self.key(*at)?.to_string(),
            GroupAt::Added(key) => key.to_string(),
        })
    }

    /// The name of an object as [`Self::object`] reads it.
    pub fn object_name(&self, at: &GroupAt, object: usize) -> Result<String> {
        Ok(format!("{}:{object}", self.group_name(at)?))
    }
}

/// A SimGroup an argument names.
pub struct Group {
    pub key: ResourceKey,
    /// What the edits of `level` take.
    pub at: GroupAt,
    /// Its place in the files, those of new streams included; `None` for a
    /// SimGroup added to a stream of the game and not applied yet.
    pub file: Option<Location>,
    pub data: SimGroup,
}

/// An object an argument names.
pub struct ObjectRef {
    pub group: Group,
    pub object: usize,
}

impl ObjectRef {
    pub fn at(&self) -> (GroupAt, usize) {
        (self.group.at.clone(), self.object)
    }

    pub fn name(&self) -> String {
        format!("{}:{}", self.group.key, self.object)
    }
}

impl Workspace {
    /// Records `task` as one undoable operation. A task that recorded
    /// several operations names them `label`; a single one keeps its own.
    pub fn run<T: Send>(
        &mut self,
        py: Python<'_>,
        label: &str,
        task: impl FnOnce(&mut Ctx, &mut Changes) -> Result<T> + Send,
    ) -> PyResult<T> {
        let _lock = self.lock()?;
        let (game, reads, ws) = self.parts();
        py.detach(|| {
            let mut ctx = Ctx::read(game, reads, Some(ws))?;
            edit::as_one(ws, |ws| task(&mut ctx, ws), |_| label.to_owned())
        })
        .py()
    }

    /// Reads with `task`; nothing is recorded.
    pub fn view<T: Send>(
        &self,
        py: Python<'_>,
        task: impl FnOnce(&Ctx, &Changes) -> Result<T> + Send,
    ) -> PyResult<T> {
        let (game, reads, ws) = self.shared();
        py.detach(|| task(&Ctx::read(game, reads, Some(ws))?, ws))
            .py()
    }
}
