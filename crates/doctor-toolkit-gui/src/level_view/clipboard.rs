//! Ctrl+C and Ctrl+V of level objects: within a level, into the level of
//! another tab or of another window of the editor. The clipboard holds a
//! text with the SimGroup and the GUID of each object, so that an edit made
//! in between does not turn it into another object.

use doctor_toolkit::game::GameInstance;
use doctor_toolkit::level::edit::{self, GroupAt};
use doctor_toolkit::level::many::ObjectAt;
use doctor_toolkit::level::{Location, RowMatrix};
use doctor_toolkit::resource::simgroup::Guid;
use doctor_toolkit::workspace::Workspace;
use doctor_toolkit_mods::i18n::{tr, trn};
use egui::Pos2;

use super::{LevelAction, LevelView};
use crate::render::math::{self, Vec3};

/// The first line of the text in the clipboard.
const HEAD: &str = "doctor-toolkit level objects";
/// How far in front of the camera objects go when nothing is under the
/// pointer, metres.
const AHEAD: f32 = 15.0;

/// An object of the clipboard.
#[derive(Debug, Clone, PartialEq)]
pub struct Copied {
    /// Its SimGroup: the stream by name and the number there.
    pub stream: String,
    pub resource: usize,
    pub guid: Guid,
}

fn write(objects: &[Copied]) -> String {
    let lines = objects
        .iter()
        .map(|o| format!("{}#{} {}", o.stream, o.resource, o.guid));
    [HEAD.to_owned()]
        .into_iter()
        .chain(lines)
        .collect::<Vec<_>>()
        .join("\n")
}

/// The objects of a text [`write`] made; `None` for any other text.
fn read(text: &str) -> Option<Vec<Copied>> {
    let mut lines = text.lines();
    if lines.next()?.trim_end() != HEAD {
        return None;
    }
    let objects: Vec<Copied> = lines
        .filter(|l| !l.trim().is_empty())
        .map(|line| {
            let (place, guid) = line.trim().rsplit_once(' ')?;
            let (stream, resource) = place.rsplit_once('#')?;
            Some(Copied {
                stream: stream.to_owned(),
                resource: resource.parse().ok()?,
                guid: guid.parse().ok()?,
            })
        })
        .collect::<Option<_>>()?;
    (!objects.is_empty()).then_some(objects)
}

/// The copied objects as the workspace has them now, and the point they
/// stand on: the middle of them, at the height of the lowest.
pub fn find(
    game: &GameInstance,
    ws: &Workspace,
    objects: &[Copied],
) -> Result<(Vec<ObjectAt>, Option<Vec3>), String> {
    let mut found = Vec::new();
    let mut places: Vec<RowMatrix> = Vec::new();
    for o in objects {
        let gone = || tr("level.paste_gone").to_owned();
        let at = Location {
            stream: game.find_stream(&o.stream).ok_or_else(gone)?,
            resource: o.resource,
        };
        let group = edit::current_group(game, ws, at).map_err(|e| e.to_string())?;
        let index = group.objects.iter().position(|x| x.guid == o.guid);
        let index = index.ok_or_else(gone)?;
        places.extend(group.transform(&group.objects[index]));
        found.push((GroupAt::Game(at), index));
    }
    let middle = |k: usize| {
        let sum: f32 = places.iter().map(|m| m[3][k]).sum();
        sum / places.len() as f32
    };
    let lowest = places.iter().map(|m| m[3][1]).fold(f32::MAX, f32::min);
    let base = (!places.is_empty()).then(|| [middle(0), lowest, middle(2)]);
    Ok((found, base))
}

impl LevelView {
    /// Ctrl+C: the selected objects.
    pub fn copy_objects(&mut self, ctx: &egui::Context) {
        let Some((game, _)) = self.game() else { return };
        let game = game.clone();
        let objects: Vec<Copied> = self
            .selection()
            .into_iter()
            .filter_map(|r| {
                let (at, _) = self.location_of(r)?;
                Some(Copied {
                    stream: game.streams().get(at.stream)?.stream_name(),
                    resource: at.resource,
                    guid: self.object(r)?.guid,
                })
            })
            .collect();
        if objects.is_empty() {
            return;
        }
        ctx.copy_text(write(&objects));
        self.show_note(trn("level.objects_copied", objects.len() as u64, &[]));
    }

    /// Ctrl+V: copies of the objects in `text`, where the pointer is (or in
    /// front of the camera), in the SimGroup of the selected object, else in
    /// the one of the nearest object.
    pub fn paste_objects(&mut self, text: &str, pointer: Option<Pos2>) -> Option<LevelAction> {
        let objects = read(text)?;
        let rect = self.view_rect;
        let at = pointer
            .filter(|p| rect.contains(*p))
            .unwrap_or(rect.center());
        let uv = (at - rect.min) / rect.size().max(egui::Vec2::splat(1.0));
        let ray = self.camera.view(rect.aspect_ratio()).ray([uv.x, uv.y]);
        let ahead = math::add(ray.origin, math::scale(ray.dir, AHEAD));
        let at = match self.walk.world() {
            Some(world) => super::drop::ground_point(world, ray.origin, ray.dir).unwrap_or(ahead),
            None => ahead,
        };
        let selected = self.filter.selected.and_then(|r| self.location_of(r));
        let to = match selected {
            Some((group, _)) => group,
            None => self.nearest_group(at)?,
        };
        Some(LevelAction::Paste { objects, to, at })
    }

    /// The SimGroup of the object nearest to `at`.
    fn nearest_group(&self, at: Vec3) -> Option<Location> {
        let level = self.level.as_ref()?;
        let mut best: Option<(f32, Location)> = None;
        for group in &level.groups {
            for m in group.objects.iter().filter_map(|o| o.transform) {
                let away = math::sub([m[3][0], m[3][1], m[3][2]], at);
                let d = math::dot(away, away);
                if best.is_none_or(|(b, _)| d < b) {
                    best = Some((d, group.location));
                }
            }
        }
        best.map(|(_, group)| group)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn objects_go_through_the_clipboard() {
        let objects: Vec<Copied> = (0..2)
            .map(|i| Copied {
                stream: "gf2/town/yard".into(),
                resource: 3 + i,
                guid: Guid([i as u8; 16]),
            })
            .collect();
        assert_eq!(read(&write(&objects)), Some(objects.clone()));
        // As Windows programs pass text on.
        let text = write(&objects).replace('\n', "\r\n") + "\r\n";
        assert_eq!(read(&text), Some(objects));
        assert_eq!(read("some text"), None);
        assert_eq!(read(HEAD), None);
        assert_eq!(read(&format!("{HEAD}\nnot an object")), None);
    }
}
