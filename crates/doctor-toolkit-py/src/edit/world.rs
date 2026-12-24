//! Game parameters, the venues of the cities and their economy.

use doctor_toolkit::level::economy::{self, VenueEconomy, VenueInfo};
use doctor_toolkit::level::venues::{self, NewVenue, VenueChange, family_hash};
use doctor_toolkit::resource::bricknmortar::Venue;
use doctor_toolkit::tunables::{self, SetTunable};
use pyo3::prelude::*;
use pyo3::types::PyDict;
use serde_json::{Value, json};

use super::bad;
use crate::params::structure_or_default;
use crate::util::to_python;
use crate::workspace::Workspace;

fn venue_row(v: &Venue) -> Value {
    json!({
        "id": v.id,
        "guid": v.guid,
        "owner": format!("{:08x}", v.owner),
        "city": format!("{:08x}", v.city),
        "kind": v.kind,
        "flags": v.flags,
        "position": v.position,
        "point_b": v.point_b,
        "point_c": v.point_c,
        "effects": v.effects,
    })
}

#[pymethods]
impl Workspace {
    /// The parameters of the game on the curated list (weapons, crew, money,
    /// police, …) with their current values: dicts `id`, `category`, `label`,
    /// `description`, `kind`, `min`, `max`, `values` (dicts `object`,
    /// `value`) and `error` when they cannot be read. `filter` keeps those
    /// whose id, label or category contains the text.
    #[pyo3(signature = (filter = None))]
    fn game_params<'py>(
        &self,
        py: Python<'py>,
        filter: Option<String>,
    ) -> PyResult<Bound<'py, PyAny>> {
        let filter = filter.unwrap_or_default().to_lowercase();
        let rows = self.view(py, |ctx, ws| {
            let list: Vec<_> = tunables::gf2()
                .iter()
                .filter(|t| {
                    [&t.id, &t.label, &t.category]
                        .iter()
                        .any(|s| s.to_lowercase().contains(&filter))
                })
                .collect();
            let readings = tunables::read_all(&ctx.game, Some(ws), &list);
            Ok(list
                .iter()
                .zip(readings)
                .map(|(t, reading)| {
                    let (values, error) = match reading {
                        Ok(r) => (r.objects, None),
                        Err(e) => (Vec::new(), Some(e.to_string())),
                    };
                    json!({
                        "id": t.id,
                        "category": t.category,
                        "label": t.label,
                        "description": t.description,
                        "kind": format!("{:?}", t.kind).to_lowercase(),
                        "min": t.min,
                        "max": t.max,
                        "values": values.iter()
                            .map(|v| json!({ "object": v.label, "value": v.value }))
                            .collect::<Vec<_>>(),
                        "error": error,
                    })
                })
                .collect::<Vec<_>>())
        })?;
        to_python(py, &rows)
    }

    /// Changes parameters of the game: `params` maps ids of `game_params` to
    /// new values; with `multiply` the values are factors instead. Values
    /// outside of the bounds are refused. One undoable operation. Returns
    /// what changed: dicts `id`, `label`, `object`, `old`, `new`.
    #[pyo3(signature = (params, multiply = false))]
    fn set_game_params<'py>(
        &mut self,
        py: Python<'py>,
        params: &Bound<'_, PyDict>,
        multiply: bool,
    ) -> PyResult<Bound<'py, PyAny>> {
        let sets = params
            .iter()
            .map(|(id, value)| {
                let value: f64 = value.extract()?;
                Ok(SetTunable {
                    id: id.extract()?,
                    value: (!multiply).then_some(value),
                    multiply: multiply.then_some(value),
                })
            })
            .collect::<PyResult<Vec<_>>>()?;
        let changed = self.run(py, "Change game parameters", |ctx, ws| {
            tunables::set(&ctx.game, ws, &sets).map(|(changed, _)| changed)
        })?;
        to_python(py, &changed)
    }

    /// The venues of a city, the stream `level` (`gf2/queens`): dicts `id`,
    /// `guid`, `owner` (hash of the family), `city`, `kind`, `flags`,
    /// `position`, `point_b`, `point_c`, `effects`.
    fn venues<'py>(&self, py: Python<'py>, level: &str) -> PyResult<Bound<'py, PyAny>> {
        let rows = self.view(py, |ctx, ws| {
            let city = venues::city_venues(&ctx.game, ws, level)?;
            Ok(city.table.venues.iter().map(venue_row).collect::<Vec<_>>())
        })?;
        to_python(py, &rows)
    }

    /// Adds venue number `id` to the city of `level`, a copy of its venue
    /// `like`: one undoable operation. `owner` is a family
    /// (`rosato_carmine`), its hash, or `none`; `position` that of the
    /// building. Returns the venue as `venues` lists it. The building itself
    /// is an object of the level (`copy_zone`).
    #[pyo3(signature = (level, id, like, *, owner = None, position = None, guid = None))]
    #[allow(clippy::too_many_arguments)]
    fn add_venue<'py>(
        &mut self,
        py: Python<'py>,
        level: &str,
        id: i32,
        like: i32,
        owner: Option<&str>,
        position: Option<[f32; 3]>,
        guid: Option<String>,
    ) -> PyResult<Bound<'py, PyAny>> {
        let new = NewVenue {
            id,
            like,
            owner: owner.map(family_hash),
            position,
            guid,
        };
        let venue = self.run(py, "Add a venue", |ctx, ws| {
            venues::add_venue(&ctx.game, ws, level, &new)
        })?;
        to_python(py, &venue_row(&venue))
    }

    /// Changes venue `id` of the city of `level`: one undoable operation.
    /// What is `None` stays. Returns the venue.
    #[pyo3(signature = (level, id, *, owner = None, kind = None, flags = None, position = None))]
    #[allow(clippy::too_many_arguments)]
    fn set_venue<'py>(
        &mut self,
        py: Python<'py>,
        level: &str,
        id: i32,
        owner: Option<&str>,
        kind: Option<i32>,
        flags: Option<u32>,
        position: Option<[f32; 3]>,
    ) -> PyResult<Bound<'py, PyAny>> {
        let change = VenueChange {
            owner: owner.map(family_hash),
            kind,
            flags,
            position,
        };
        let venue = self.run(py, "Change a venue", |ctx, ws| {
            if change == VenueChange::default() {
                return Err(bad(
                    "nothing to change: give owner, kind, flags or position",
                ));
            }
            venues::change_venue(&ctx.game, ws, level, id, &change)
        })?;
        to_python(py, &venue_row(&venue))
    }

    /// Removes venue `id` from the city of `level`: one undoable operation.
    /// A `Building` object that still has its number crashes the game;
    /// `validate` finds it.
    fn remove_venue(&mut self, py: Python<'_>, level: &str, id: i32) -> PyResult<()> {
        self.run(py, "Remove a venue", |ctx, ws| {
            venues::remove_venue(&ctx.game, ws, level, id).map(|_| ())
        })
    }

    /// The venues of the strategy game: dicts `id`, `name`, `income`, `ring`,
    /// `ring_name`, `owner`, `city`, `guards`, `max_guards`, `neighbours`.
    fn venue_economy<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyAny>> {
        let list = self.view(py, |ctx, ws| economy::venue_list(&ctx.game, Some(ws)))?;
        to_python(py, &list)
    }

    /// Changes the settings of venue `id` in the strategy game: `settings` is
    /// a dict `VenueEconomy`. A venue without settings takes those of the
    /// venue `like` first. One undoable operation; returns the settings as
    /// `venue_economy` lists them.
    #[pyo3(signature = (id, settings = None, *, like = None))]
    fn set_venue_economy<'py>(
        &mut self,
        py: Python<'py>,
        id: i32,
        settings: Option<&Bound<'_, PyAny>>,
        like: Option<i32>,
    ) -> PyResult<Bound<'py, PyAny>> {
        let settings: VenueEconomy = structure_or_default(settings, "settings")?;
        let row = self.run(py, "Change the economy of a venue", |ctx, ws| {
            economy::set_venue_economy(&ctx.game, ws, id, like, &settings)
        })?;
        to_python(py, &VenueInfo::of(&row))
    }

    /// Takes venue `id` out of the strategy game: one undoable operation.
    fn remove_venue_economy(&mut self, py: Python<'_>, id: i32) -> PyResult<()> {
        self.run(py, "Take a venue out of the strategy game", |ctx, ws| {
            economy::remove_venue_economy(&ctx.game, ws, id)
        })
    }
}
