//! Models, textures, materials, clothes, strings, voice lines, subtitles.

use std::collections::BTreeMap;
use std::path::PathBuf;

use doctor_toolkit::cutscene::ops::{self, SubtitleEdit};
use doctor_toolkit::game::GameAssets;
use doctor_toolkit::import::collision;
use doctor_toolkit::import::materials::MaterialChoice;
use doctor_toolkit::import::placement::Placement;
use doctor_toolkit::outfit::{self, AllowVariant, NewPart};
use doctor_toolkit::resource::partsdb::PartsDb;
use doctor_toolkit::resource::picture::Purpose;
use doctor_toolkit::scene::rigmap::BoneChoice;
use doctor_toolkit::sound_import::{SoundOptions, Source};
use doctor_toolkit::state_ops::{self, StateEdit};
use doctor_toolkit::text::{self, NewString};
use doctor_toolkit::voice::{self, NewVoiceLine};
use doctor_toolkit::workspace::{FileKey, ResourceKey};
use doctor_toolkit::zone_ops::{self, ImportModelParams};
use doctor_toolkit::{Result, retexture, sound};
use pyo3::prelude::*;
use serde_json::json;

use super::{Changes, Ctx, bad};
use crate::error::ResultExt;
use crate::params::{structure, structure_or_default};
use crate::util::to_python;
use crate::workspace::Workspace;

/// `<stream>#<index>` of a resource, as the operations of the core take it.
fn place(ctx: &Ctx, text: &str) -> Result<String> {
    let at = ctx.resource(text)?;
    let stream = ctx.game.streams()[at.stream].stream_name();
    Ok(format!("{stream}#{}", at.resource))
}

/// The number of a resource, or the resource itself, in Python.
#[derive(FromPyObject)]
enum Named {
    Number(usize),
    Name(String),
}

#[pymethods]
impl Workspace {
    /// Imports a model file (`.glb`, `.gltf`, `.fbx`, `.obj`, `.usd`, `.usda`,
    /// `.usdc` or `.usdz`) over the mesh or metamodel `key`, or with
    /// `new_name` as a new model set (clones under new ids), which goes into
    /// the stream `stream` (that of `key` when `None`, or a new one);
    /// `retarget` lists resources of the stream of `key` (numbers or keys; a
    /// SimGroup, a metamodel) to point at the new set. Records one undoable
    /// operation unless `dry_run`. Returns the summary: parts, records,
    /// skeleton and bones mapped, materials, added resources, warnings.
    ///
    /// `states` chooses the states of a metamodel that get the model:
    /// `"intact"` (the default when a model is replaced), `"all"` or state
    /// names separated by commas; the summary lists them (`states`).
    /// `objects` says what objects of the file are for (`"wreck=destroyed"`),
    /// `materials` which materials are made from scratch
    /// (`"Wood=gf_basic:cutout"`), `collision` is `"mesh"`, `"simple"`,
    /// `"parts"`, `"hull"` or `"box"`. `placement` is a dict `Placement`: the
    /// axis that is up, the turn, the scale and the origin of the model in
    /// the file; `scale` alone is a short form of it. `skeleton` is a dict
    /// `BoneChoice`: the bone map of a skeleton that is not the game's
    /// (Mixamo and Unreal Engine ones are recognised without it); the summary
    /// says which joint is which bone (`rig`), `save_bone_map` writes that
    /// to a file.
    /// `new_states` lets the
    /// import add the states and levels of detail the file has objects for
    /// (`pump@damaged`, `pump@lod2`) and the model lacks; `state_when` says
    /// when they are shown (`"damaged: health=1-50"`,
    /// `"lod2: distance=80-"`, `"State_open: bldgState=2, like=State"`). `make_lods` makes a far
    /// model of the near one with a percent of its triangles (`"lod1=25"`).
    #[pyo3(signature = (key, path, new_name = None, retarget = Vec::new(), dry_run = false, states = None, objects = Vec::new(), materials = Vec::new(), collision = None, scale = None, *, stream = None, placement = None, skeleton = None, new_states = false, state_when = Vec::new(), make_lods = Vec::new()))]
    #[allow(clippy::too_many_arguments)]
    fn import_model<'py>(
        &mut self,
        py: Python<'py>,
        key: &Bound<'_, PyAny>,
        path: PathBuf,
        new_name: Option<String>,
        retarget: Vec<Named>,
        dry_run: bool,
        states: Option<String>,
        objects: Vec<String>,
        materials: Vec<String>,
        collision: Option<String>,
        scale: Option<f32>,
        stream: Option<String>,
        placement: Option<&Bound<'_, PyAny>>,
        skeleton: Option<&Bound<'_, PyAny>>,
        new_states: bool,
        state_when: Vec<String>,
        make_lods: Vec<String>,
    ) -> PyResult<Bound<'py, PyAny>> {
        let key = crate::game::key_of(key)?.to_string();
        let skeleton: BoneChoice = structure_or_default(skeleton, "skeleton")?;
        let mut placement: Placement = structure_or_default(placement, "placement")?;
        if let Some(scale) = scale {
            placement.scale = scale;
        }
        let materials = materials
            .iter()
            .map(|m| MaterialChoice::parse(m))
            .collect::<Result<Vec<_>>>()
            .py()?;
        let plan = |ctx: &Ctx, ws: &Changes| {
            let source = ctx.resource(&key)?;
            let retarget = retarget
                .iter()
                .map(|r| match r {
                    Named::Number(n) => Ok(*n),
                    Named::Name(name) => match ctx.resource(name)? {
                        at if at.stream == source.stream => Ok(at.resource),
                        _ => Err(bad(format!(
                            "`retarget`: `{name}` is not in the stream of {key}"
                        ))),
                    },
                })
                .collect::<Result<_>>()?;
            let params = ImportModelParams {
                file: path.clone(),
                template: place(ctx, &key)?,
                name: new_name.clone(),
                stream: stream.clone(),
                collision: collision.clone(),
                retarget,
                format: None,
                states: states.clone(),
                objects: objects.clone(),
                placement,
                materials: materials.clone(),
                skeleton: skeleton.clone(),
                new_states,
                state_when: state_when.clone(),
                make_lods: make_lods.clone(),
            };
            let scene = doctor_toolkit::scene::read_file(&path)?;
            let mut assets = GameAssets::new(ctx.game.clone(), &ctx.index);
            zone_ops::plan_model_import(&ctx.game, &ctx.index, ws, &mut assets, &scene, &params)
        };
        let summary = if dry_run {
            self.view(py, |ctx, ws| plan(ctx, ws).map(|p| p.summary))?
        } else {
            self.run(py, "Import a model", |ctx, ws| {
                let plan = plan(ctx, ws)?;
                plan.commit(ws, &ctx.game)?;
                Ok(plan.summary)
            })?
        };
        to_python(py, &summary)
    }

    /// The states of the metamodel `key` and changes of them, one undoable
    /// operation unless `dry_run`. `edits` is a list of dicts with one key
    /// each: `{"add": {"name": "S_hurt", "like": "State", "when":
    /// ["health=1-50"]}}`, `{"remove": {"state": ...}}`, `{"rename": {"state":
    /// ..., "to": ...}}`, `{"when": {"state": ..., "when": [...]}}`,
    /// `{"transition": {"name", "like", "from", "to"}}`. Returns a dict
    /// `states` (dicts `name`, `transition`, `when`, `parts`, `meshes`),
    /// `changed`, `notes`, `warnings`.
    #[pyo3(signature = (key, edits = None, dry_run = false))]
    fn edit_states<'py>(
        &mut self,
        py: Python<'py>,
        key: &str,
        edits: Option<&Bound<'_, PyAny>>,
        dry_run: bool,
    ) -> PyResult<Bound<'py, PyAny>> {
        let edits: Vec<StateEdit> = structure_or_default(edits, "edits")?;
        let dry_run = dry_run || edits.is_empty();
        let done = self.run(py, "Edit the states of a model", |ctx, ws| {
            let at = ctx.resource(key)?;
            let (game, index) = (&ctx.game, &ctx.index);
            state_ops::edit(game, ws, index, at.stream, at.resource, &edits, dry_run)
        })?;
        to_python(py, &done)
    }

    /// Builds the collision of a `metamodel` of the game from its own
    /// geometry as the workspace has it, or from the model file `path`.
    /// `kind`: `"mesh"`, `"simple"`, `"parts"`, `"hull"` or `"box"`. One
    /// undoable operation unless `dry_run`. Returns the report.
    #[pyo3(signature = (key, kind = "mesh", path = None, dry_run = false))]
    fn build_collision<'py>(
        &mut self,
        py: Python<'py>,
        key: &str,
        kind: &str,
        path: Option<PathBuf>,
        dry_run: bool,
    ) -> PyResult<Bound<'py, PyAny>> {
        let kind = zone_ops::parse_collision(Some(kind))
            .and_then(|k| k.ok_or_else(|| bad("no kind of collision")))
            .py()?;
        let plan = |ctx: &Ctx, ws: &Changes| {
            let at = ctx.resource(key)?;
            let (game, index) = (&ctx.game, &ctx.index);
            let mesh = match &path {
                Some(path) => collision::mesh_from_gltf(&doctor_toolkit::scene::read_file(path)?),
                None => collision::mesh_from_metamodel(game, ws, at.stream, at.resource)?,
            };
            if mesh.triangles.is_empty() {
                return Err(bad("the geometry has no triangles"));
            }
            collision::plan(game, ws, index, at.stream, at.resource, &mesh, kind)
        };
        let report = if dry_run {
            self.view(py, |ctx, ws| plan(ctx, ws).map(|p| p.report))?
        } else {
            self.run(py, "Build a collision", |ctx, ws| {
                let plan = plan(ctx, ws)?;
                plan.commit(ws, &ctx.game)?;
                Ok(plan.report)
            })?
        };
        to_python(py, &report)
    }

    /// Replaces a texture in every stream that has a copy of it: one
    /// undoable operation. `key` is a `tg4h` or `tg4d` of the game, `image`
    /// the bytes of a picture file, `purpose` as in `import_texture`. Returns
    /// a dict `name`, `hash`, `streams`, `before`, `after`.
    #[pyo3(signature = (key, image, purpose = None))]
    fn retexture<'py>(
        &mut self,
        py: Python<'py>,
        key: &str,
        image: Vec<u8>,
        purpose: Option<&str>,
    ) -> PyResult<Bound<'py, PyAny>> {
        let purpose = purpose.map(str::parse::<Purpose>).transpose().py()?;
        let done = self.run(py, "Replace a texture", |ctx, ws| {
            let at = ctx.resource(key)?;
            let file = ctx.game.open_stream(at.stream)?;
            let header = &file.layout().resources[at.resource].header;
            if !doctor_toolkit::resource::texture::pairs(file.layout())
                .iter()
                .any(|p| p.header == at.resource || p.data == at.resource)
            {
                return Err(bad(format!("{key} is not a texture (tg4h, tg4d)")));
            }
            let hash = header.ids[3];
            retexture::replace_all_copies(&ctx.game, ws, &ctx.index, hash, &image, purpose)
        })?;
        to_python(py, &done)
    }

    /// Sets parameters of a material (`{"g_TintColor0": [1, 0, 0, 1]}`), of
    /// the game or added by the workspace. The game uses the copy of a
    /// material it loads first, so every copy changes unless
    /// `this_stream_only`. One undoable operation. Returns a dict `changes`
    /// (dicts `param`, `before`, `after`), `copies`, `changed_copies`,
    /// `skipped`.
    #[pyo3(signature = (key, params, this_stream_only = false))]
    fn set_material<'py>(
        &mut self,
        py: Python<'py>,
        key: &str,
        params: BTreeMap<String, Vec<f32>>,
        this_stream_only: bool,
    ) -> PyResult<Bound<'py, PyAny>> {
        let done = self.run(py, "Edit a material", |ctx, ws| {
            let key: ResourceKey = match key.contains('#') {
                true => ctx.key(ctx.resource(key)?)?,
                false => key.trim().parse()?,
            };
            let all = !this_stream_only;
            retexture::set_material_params(&ctx.game, ws, &key, &params, all)
        })?;
        to_python(
            py,
            &json!({
                "changes": done.changes,
                "copies": done.copies,
                "changed_copies": done.changed_copies,
                "skipped": done.skipped,
            }),
        )
    }

    /// The parts database `key` (`partsdb`) as the workspace has it: a dict
    /// with its slots, sets, parts, variants and presets.
    fn parts_database<'py>(&self, py: Python<'py>, key: &str) -> PyResult<Bound<'py, PyAny>> {
        let db = self.view(py, |ctx, ws| {
            let at = ctx.resource(key)?;
            PartsDb::parse(&ws.current_data(&ctx.game, at.stream, at.resource)?)
        })?;
        to_python(py, &db)
    }

    /// Adds a part of clothes to the parts database `key`, with a variant the
    /// given sets may wear: `part` is a dict `NewPart`. One undoable
    /// operation; returns a dict of what was added.
    fn add_outfit_part<'py>(
        &mut self,
        py: Python<'py>,
        key: &str,
        part: &Bound<'_, PyAny>,
    ) -> PyResult<Bound<'py, PyAny>> {
        let part: NewPart = structure(part, "part")?;
        let done = self.run(py, "Add a part of clothes", |ctx, ws| {
            let at = ctx.resource(key)?;
            outfit::record_part(&ctx.game, ws, (at.stream, at.resource), &part)
        })?;
        to_python(py, &done)
    }

    /// Lets sets of the parts database `key` wear a variant it has: `allow`
    /// is a dict `AllowVariant`. One undoable operation; returns a dict.
    fn allow_outfit<'py>(
        &mut self,
        py: Python<'py>,
        key: &str,
        allow: &Bound<'_, PyAny>,
    ) -> PyResult<Bound<'py, PyAny>> {
        let allow: AllowVariant = structure(allow, "allow")?;
        let done = self.run(py, "Allow clothes", |ctx, ws| {
            let at = ctx.resource(key)?;
            outfit::record_allow(&ctx.game, ws, (at.stream, at.resource), &allow)
        })?;
        to_python(py, &done)
    }

    /// Adds a string to the language tables of the game (or to `tables`, keys
    /// of `lh2`): `name` is letters, digits and `_`, `text` the text of the
    /// languages without one in `translations` (`{"fr": "…"}`). One undoable
    /// operation. Returns a dict `name`, `hash` (what the data of the game
    /// refers to), `tables`, `warning` (characters the fonts lack).
    #[pyo3(signature = (name, text, translations = BTreeMap::new(), tables = Vec::new()))]
    fn add_string<'py>(
        &mut self,
        py: Python<'py>,
        name: &str,
        text: String,
        translations: BTreeMap<String, String>,
        tables: Vec<String>,
    ) -> PyResult<Bound<'py, PyAny>> {
        let new = NewString {
            name: name.trim().to_owned(),
            text,
            translations,
        };
        let added = self.run(py, "Add a string", |ctx, ws| {
            let known = match tables.is_empty() {
                true => text::language_tables(&ctx.game, &ctx.index)?,
                false => tables
                    .iter()
                    .map(|t| {
                        let at = ctx.resource(t)?;
                        text::all_tables(&ctx.index)
                            .into_iter()
                            .find(|r| (r.stream, r.resource) == (at.stream, at.resource))
                            .ok_or_else(|| bad(format!("{t} is not a table of strings (lh2)")))
                    })
                    .collect::<Result<_>>()?,
            };
            let plan = text::plan_add(&ctx.game, ws, &ctx.index, &known, &new)?;
            let warning = plan.font_warning(&ctx.game, ws, &ctx.index);
            plan.commit(ws, &ctx.game)?;
            Ok(json!({
                "name": plan.added.name,
                "hash": plan.added.hash,
                "tables": plan.added.tables,
                "warning": warning,
            }))
        })?;
        to_python(py, &added)
    }

    /// Adds a voice line from the audio file `path`: the sound, the entry of
    /// the speech bank, the line of the chatter set `speaker` (the key of a
    /// `chv`) for the speech event `event` (new or the game's). `subtitles`
    /// by language; `only` drops the other lines of the event; `category` is
    /// the mix category (that of the lines of the speaker by default);
    /// `all_copies` changes the copies of the set in other streams too. One
    /// undoable operation; returns the report.
    #[pyo3(signature = (path, speaker, event, name, *, subtitles = BTreeMap::new(), weight = 1.0, only = false, category = None, all_copies = false))]
    #[allow(clippy::too_many_arguments)]
    fn add_voice_line<'py>(
        &mut self,
        py: Python<'py>,
        path: PathBuf,
        speaker: &str,
        event: &str,
        name: &str,
        subtitles: BTreeMap<String, String>,
        weight: f32,
        only: bool,
        category: Option<String>,
        all_copies: bool,
    ) -> PyResult<Bound<'py, PyAny>> {
        let report = self.run(py, "New voice line", |ctx, ws| {
            let options = SoundOptions::default();
            let source = Source::read(&path, &options)?;
            let line = NewVoiceLine {
                chv: speaker.trim().parse()?,
                also: Vec::new(),
                event: event.trim().to_owned(),
                name: name.trim().to_owned(),
                subtitles: subtitles.into_iter().collect(),
                weight,
                only,
                category,
                every_copy: all_copies,
                sound: options,
            };
            let label = format!("New voice line {} ({})", line.name, line.event);
            voice::add_line(&ctx.game, ws, &source, &line, &label)
        })?;
        to_python(py, &report)
    }

    /// Sets the subtitle of the speech file `entry` of the archives by
    /// language (`{"en": "Hello"}`): one undoable operation.
    fn set_subtitles(
        &mut self,
        py: Python<'_>,
        entry: &str,
        texts: BTreeMap<String, String>,
    ) -> PyResult<()> {
        let texts: Vec<(String, String)> = texts.into_iter().collect();
        self.run(py, "Change a subtitle", |ctx, ws| {
            sound::set_subtitles(&ctx.game, ws, entry, &texts)
        })
    }

    /// Changes when line `line` of the subtitles of a cut-scene's sound
    /// `entry` starts and how long it stays, in milliseconds: one undoable
    /// operation; returns a dict with the times it has now.
    #[pyo3(signature = (entry, line, start_ms = None, duration_ms = None))]
    fn retime_subtitle<'py>(
        &mut self,
        py: Python<'py>,
        entry: &str,
        line: usize,
        start_ms: Option<u32>,
        duration_ms: Option<u32>,
    ) -> PyResult<Bound<'py, PyAny>> {
        let edit = SubtitleEdit {
            line,
            start_ms,
            duration_ms,
        };
        let done = self.run(py, "Retime a subtitle", |ctx, ws| {
            let key = FileKey::archive_entry(entry.trim());
            let what = key.name().rsplit('\\').next().unwrap_or("").to_owned();
            ops::retime(&ctx.game, ws, key.name(), &what, &edit)
        })?;
        to_python(py, &done)
    }
}
