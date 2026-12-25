//! A table of cover points (`covernodetable`) as a document: where a
//! character stands behind something, which way it shoots from there and how
//! it leaves the cover to shoot.
//!
//! ```json
//! {
//!   "groups": [
//!     {
//!       "message": "#d7eccc34",
//!       "points": [
//!         { "kind": "over", "position": [1, 2, 3], "axes": [[1, 0, 0], [0, 1, 0], [0, 0, 1]],
//!           "view": [70, 40], "distance": [5, 40], "guid": "365cc40f..." }
//!       ]
//!     }
//!   ]
//! }
//! ```
//!
//! The layout and what the numbers mean come from the functions of the game
//! that load (`0x006E8420`) and choose (`0x006E7C30`) the points, see
//! `docs/formats/logic-types.md` §4. The two places of a point the game
//! casts its rays from are always made from the position, the axes and the
//! kind, so the document leaves them out.

use serde::{Deserialize, Serialize};

use super::tree::{Bits, Real};
use crate::io::{self, Endian};
use crate::resource::points::{Point, PointTable};
use crate::resource::simgroup::Guid;
use crate::{Error, Result};

const VERSION: u32 = 2;
/// Version, number of points, number of groups.
const HEADER_SIZE: usize = 12;
/// Two pointers of the running game, number of points, hash of a message,
/// three words the game fills in.
const GROUP_SIZE: usize = 28;
/// Links of the running game before each point.
const LINKS_SIZE: usize = 16;
const POINT_SIZE: usize = 0x7c;
/// Bits of a point the game starts with: it can be chosen (8), and 2.
const STATE: u16 = 10;
/// How far to the side and how high the eyes are.
const SIDE: f32 = 2.25;
const EYES_OVER: f32 = 1.3;
const EYES_SIDE: f32 = 1.8;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CoverDoc {
    pub groups: Vec<GroupDoc>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GroupDoc {
    /// The message the game tells the group about; none for the points that
    /// are always there.
    #[serde(default, skip_serializing_if = "Bits::is_zero")]
    pub message: Bits,
    pub points: Vec<PointDoc>,
}

/// How a character shoots from the point.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CoverKind {
    /// Over the top.
    Over,
    /// Around the right side.
    Right,
    /// Around the left side.
    Left,
    /// It steps out to the right side.
    StepOut,
}

impl CoverKind {
    pub const ALL: [Self; 4] = [Self::Over, Self::Right, Self::Left, Self::StepOut];

    fn bits(self) -> u8 {
        match self {
            Self::Over => 1,
            Self::Right => 2,
            Self::Left => 4,
            Self::StepOut => 8,
        }
    }

    pub fn of(bits: u16) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|k| u16::from(k.bits()) == bits & 0xff)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PointDoc {
    pub kind: CoverKind,
    pub position: [Real; 3],
    /// Rows: right, up and the way it shoots.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub axes: Option<[[Real; 3]; 3]>,
    /// The way it shoots in degrees around the vertical, 0 along +z and 90
    /// along +x: for a document that is written by hand, instead of `axes`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub heading: Option<Real>,
    /// Degrees the shots may go to the sides and up and down, from one end
    /// to the other.
    #[serde(default = "usual_view")]
    pub view: [f64; 2],
    /// The nearest and the farthest enemy it is taken for, in metres.
    #[serde(default = "usual_distance")]
    pub distance: [Real; 2],
    #[serde(default, skip_serializing_if = "is_zero")]
    flags: u8,
    #[serde(default = "usual_state", skip_serializing_if = "is_usual_state")]
    state: u16,
    /// What the places of the eyes differ by from the ones the game makes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    eyes_moved: Option<[f64; 3]>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    step_moved: Option<[f64; 3]>,
    /// A point without one, or with one another point has, gets a new one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub guid: Option<Guid>,
}

fn usual_view() -> [f64; 2] {
    [70.0, 40.0]
}

fn usual_distance() -> [Real; 2] {
    [Real(5.0), Real(40.0)]
}

fn usual_state() -> u16 {
    STATE
}

fn is_usual_state(state: &u16) -> bool {
    *state == STATE
}

fn is_zero(flags: &u8) -> bool {
    *flags == 0
}

fn wrong(text: impl Into<String>) -> Error {
    Error::InvalidArgument(text.into())
}

fn cos_of_half(degrees: f64) -> f32 {
    (degrees / 2.0).to_radians().cos() as f32
}

/// The whole angle in degrees whose half has this cosine.
fn degrees(cos: f32) -> f64 {
    let exact = 2.0 * f64::from(cos).acos().to_degrees();
    let near = (exact * 100.0).round() / 100.0;
    if cos_of_half(near).to_bits() == cos.to_bits() {
        near
    } else {
        exact
    }
}

fn metres(squared: f32) -> Real {
    Real(squared.sqrt())
}

/// The place of the eyes and the one it steps out to, as the game's editor
/// made them (the same sums as `0x006E8760`).
fn places(kind: CoverKind, position: [f32; 3], right: [f32; 3]) -> [[f32; 3]; 2] {
    let side = |by: f32| [0, 1, 2].map(|i| position[i] + right[i] * by);
    let up = |mut p: [f32; 3], by: f32| {
        p[1] += by;
        p
    };
    match kind {
        CoverKind::Over => [up(position, EYES_OVER), position],
        CoverKind::Right => [up(side(SIDE), EYES_SIDE), [0.0, 0.1, 0.0]],
        CoverKind::Left => [up(side(-SIDE), EYES_SIDE), [0.0, 0.1, 0.0]],
        CoverKind::StepOut => [up(side(SIDE), EYES_SIDE), side(SIDE)],
    }
}

fn moved(stored: [f32; 3], made: [f32; 3]) -> Option<[f64; 3]> {
    (stored.map(f32::to_bits) != made.map(f32::to_bits))
        .then(|| [0, 1, 2].map(|i| f64::from(stored[i]) - f64::from(made[i])))
}

/// The document of a table. Words the game fills in while it runs are zero
/// in every table; one where they are not is an error.
pub fn read(data: &[u8]) -> Result<CoverDoc> {
    let word = |at| io::read_u32(data, at, Endian::Little);
    let bad = |at, why: &'static str| Error::malformed("cover table", at, why);
    if word(0)? != VERSION {
        return Err(Error::UnsupportedVersion {
            what: "cover table",
            version: word(0)?,
        });
    }
    let zero = |at: usize, size: usize| {
        if io::slice(data, at, size)?.iter().all(|b| *b == 0) {
            Ok(())
        } else {
            Err(bad(at, "a word that is zero in the game's tables is not"))
        }
    };
    let mut groups = Vec::new();
    let mut at = HEADER_SIZE;
    let mut points = PointTable::parse(data)?.points.into_iter();
    for _ in 0..word(8)? {
        zero(at, 8)?;
        zero(at + 16, 12)?;
        let (count, message) = (word(at + 8)?, Bits(word(at + 12)?));
        at += GROUP_SIZE;
        let mut group = Vec::new();
        for _ in 0..count {
            zero(at, LINKS_SIZE)?;
            let point = points
                .next()
                .filter(|p| p.offset == at + LINKS_SIZE)
                .ok_or_else(|| bad(at, "the groups do not cover the points"))?;
            group.push(read_point(data, &point)?);
            at += LINKS_SIZE + POINT_SIZE;
        }
        groups.push(GroupDoc {
            message,
            points: group,
        });
    }
    if at != data.len() {
        return Err(bad(at, "data after the last point"));
    }
    Ok(CoverDoc { groups })
}

fn read_point(data: &[u8], point: &Point) -> Result<PointDoc> {
    let at = point.offset;
    let real = |o: usize| io::read_u32(data, at + o, Endian::Little).map(f32::from_bits);
    let place = |o: usize| Ok::<_, Error>([real(o)?, real(o + 4)?, real(o + 8)?]);
    let kind = CoverKind::of(point.kind)
        .ok_or_else(|| Error::malformed("cover table", at + 0x78, "an unknown kind of point"))?;
    let [eyes, step] = places(kind, point.position, point.rotation[0]);
    if [real(0x50)?, real(0x54)?, real(0x70)?, real(0x74)?].map(f32::to_bits)
        != [0.0, 0.0, 0.0, -1.0f32].map(f32::to_bits)
    {
        return Err(Error::malformed(
            "cover table",
            at,
            "words the game fills in are set",
        ));
    }
    Ok(PointDoc {
        kind,
        position: point.position.map(Real),
        axes: Some(point.rotation.map(|row| row.map(Real))),
        heading: None,
        view: [degrees(real(0x40)?), degrees(real(0x44)?)],
        distance: [metres(real(0x48)?), metres(real(0x4c)?)],
        flags: (point.kind >> 8) as u8,
        state: io::read_u16(data, at + 0x7a, Endian::Little)?,
        eyes_moved: moved(place(0x58)?, eyes),
        step_moved: moved(place(0x64)?, step),
        guid: Some(point.guid),
    })
}

impl CoverDoc {
    pub fn to_data(&self) -> Result<Vec<u8>> {
        let mut out = Vec::new();
        let count: usize = self.groups.iter().map(|g| g.points.len()).sum();
        for word in [VERSION, count as u32, self.groups.len() as u32] {
            out.extend(word.to_le_bytes());
        }
        let mut guids: std::collections::HashSet<[u8; 16]> = Default::default();
        // The game's tables have the groups in this order.
        let mut groups: Vec<_> = self.groups.iter().enumerate().collect();
        groups.sort_by_key(|(_, group)| std::cmp::Reverse(group.message.0));
        for (g, group) in groups {
            if group.points.is_empty() && self.groups.len() > 1 {
                return Err(wrong(format!("group {g} has no points: take it out")));
            }
            for word in [0, 0, group.points.len() as u32, group.message.0, 0, 0, 0] {
                out.extend(word.to_le_bytes());
            }
            for (i, point) in group.points.iter().enumerate() {
                out.extend([0; LINKS_SIZE]);
                point
                    .write(&mut guids, &mut out)
                    .map_err(|e| wrong(format!("group {g}, point {i}: {e}")))?;
            }
        }
        Ok(out)
    }
}

impl PointDoc {
    fn axes(&self) -> Result<[[f32; 3]; 3]> {
        match (&self.axes, &self.heading) {
            (Some(axes), None) => Ok(axes.map(|row| row.map(|v| v.0))),
            // An edit gives the heading to a point that has axes.
            (_, Some(heading)) => {
                let (sin, cos) = f64::from(heading.0).to_radians().sin_cos();
                // Zero rather than 6e-17 for a right angle.
                let real = |v: f64| if v.abs() < 1e-7 { 0.0 } else { v as f32 };
                let (sin, cos) = (real(sin), real(cos));
                Ok([[cos, 0.0, -sin], [0.0, 1.0, 0.0], [sin, 0.0, cos]])
            }
            (None, None) => Err(wrong("give `heading` (degrees) or `axes`")),
        }
    }

    fn write(
        &self,
        guids: &mut std::collections::HashSet<[u8; 16]>,
        out: &mut Vec<u8>,
    ) -> Result<()> {
        let axes = self.axes()?;
        let position = self.position.map(|v| v.0);
        for (i, a) in axes.iter().enumerate() {
            let length = a.iter().map(|v| v * v).sum::<f32>().sqrt();
            if !(0.5..2.0).contains(&length) {
                return Err(wrong(format!("row {i} of `axes` is not a direction")));
            }
        }
        for angle in self.view {
            if !(0.0..=360.0).contains(&angle) {
                return Err(wrong("`view` is two angles from 0 to 360 degrees"));
            }
        }
        let [near, far] = self.distance.map(|v| v.0);
        if !(near >= 0.0 && far > near) {
            return Err(wrong(
                "`distance` is the nearest and the farthest, in metres",
            ));
        }
        let own = self.guid.map(|g| g.0).filter(|g| !guids.contains(g));
        let guid = own.unwrap_or_else(|| self.new_guid(guids));
        guids.insert(guid);
        out.extend(guid);
        let mut real = |v: f32| out.extend(v.to_le_bytes());
        axes.into_iter().flatten().for_each(&mut real);
        position.into_iter().for_each(&mut real);
        self.view.into_iter().for_each(|a| real(cos_of_half(a)));
        [near * near, far * far, 0.0, 0.0]
            .into_iter()
            .for_each(&mut real);
        let places = places(self.kind, position, axes[0]);
        for (place, moved) in places.into_iter().zip([self.eyes_moved, self.step_moved]) {
            let moved = moved.unwrap_or_default();
            for i in 0..3 {
                real(if moved[i] == 0.0 {
                    place[i]
                } else {
                    (f64::from(place[i]) + moved[i]) as f32
                });
            }
        }
        [0.0, -1.0].into_iter().for_each(&mut real);
        out.extend([self.kind.bits(), self.flags]);
        out.extend(self.state.to_le_bytes());
        Ok(())
    }

    /// A GUID no point of the table has, the same one every time.
    fn new_guid(&self, guids: &std::collections::HashSet<[u8; 16]>) -> [u8; 16] {
        let place: Vec<String> = self.position.iter().map(|v| v.0.to_string()).collect();
        for n in 0.. {
            let mut guid = *b"\0\0\0\0\0\0\0\0TOOLKIT0";
            for (part, salt) in guid[..8].chunks_exact_mut(4).zip(["a", "b"]) {
                let text = format!("cover/{salt}/{n}/{:?}/{}", self.kind, place.join("/"));
                part.copy_from_slice(&crate::hash::fnv1a(text.as_bytes()).to_le_bytes());
            }
            if !guids.contains(&guid) {
                return guid;
            }
        }
        unreachable!("one of the numbers is free")
    }

    /// A point as it is added by hand, shooting to `heading`.
    pub fn new(kind: CoverKind, position: [f32; 3], heading: f32) -> Self {
        Self {
            kind,
            position: position.map(Real),
            axes: None,
            heading: Some(Real(heading)),
            view: usual_view(),
            distance: usual_distance(),
            flags: 0,
            state: STATE,
            eyes_moved: None,
            step_moved: None,
            guid: None,
        }
    }
}

/// A change of the points of a table, named by their numbers in it (as
/// [`PointTable`] lists them).
#[derive(Debug, Clone, PartialEq)]
pub enum CoverEdit {
    /// Changes what is given: the place, the way it shoots (degrees), the
    /// kind.
    Set {
        point: usize,
        position: Option<[f32; 3]>,
        heading: Option<f32>,
        kind: Option<CoverKind>,
    },
    /// Adds a point to the points that are always there.
    Add {
        kind: CoverKind,
        position: [f32; 3],
        heading: f32,
    },
    /// Adds a copy of a point at another place, to the same group.
    Copy {
        point: usize,
        position: [f32; 3],
    },
    Remove {
        point: usize,
    },
}

/// The way a point shoots, in degrees around the vertical.
pub fn heading(point: &Point) -> f32 {
    let at = point.rotation[2];
    at[0].atan2(at[2]).to_degrees()
}

/// Makes the edits in the table `target` as one undoable operation; false
/// when nothing changes.
pub fn change(
    game: &crate::game::GameInstance,
    ws: &mut crate::workspace::Workspace,
    target: &crate::import::file::FileTarget,
    edits: &[CoverEdit],
    label: &str,
) -> Result<bool> {
    if target.key().type_id != crate::resource::points::TYPE_POINTS {
        return Err(wrong(format!(
            "{} is not a table of cover points",
            target.key()
        )));
    }
    let before = target.current(game, ws)?;
    let after = edit(&before, edits)?;
    if after == before {
        return Ok(false);
    }
    target.record(game, ws, after, label)?;
    Ok(true)
}

/// `data` with the edits made in order.
pub fn edit(data: &[u8], edits: &[CoverEdit]) -> Result<Vec<u8>> {
    let mut doc = read(data)?;
    for edit in edits {
        doc.apply(edit)?;
    }
    doc.to_data()
}

impl CoverDoc {
    fn find(&self, point: usize) -> Result<(usize, usize)> {
        let mut left = point;
        for (g, group) in self.groups.iter().enumerate() {
            if left < group.points.len() {
                return Ok((g, left));
            }
            left -= group.points.len();
        }
        Err(wrong(format!("the table has no point {point}")))
    }

    fn apply(&mut self, edit: &CoverEdit) -> Result<()> {
        match *edit {
            CoverEdit::Set {
                point,
                position,
                heading,
                kind,
            } => {
                let (g, i) = self.find(point)?;
                let point = &mut self.groups[g].points[i];
                if let Some(position) = position {
                    point.position = position.map(Real);
                }
                if heading.is_some() {
                    point.heading = heading.map(Real);
                }
                if let Some(kind) = kind.filter(|k| *k != point.kind) {
                    point.kind = kind;
                    (point.eyes_moved, point.step_moved) = (None, None);
                }
            }
            CoverEdit::Add {
                kind,
                position,
                heading,
            } => {
                let new = PointDoc::new(kind, position, heading);
                match self.groups.iter_mut().find(|g| g.message.is_zero()) {
                    Some(group) => group.points.push(new),
                    // The groups go from the greatest hash to the smallest.
                    None => self.groups.push(GroupDoc {
                        message: Bits(0),
                        points: vec![new],
                    }),
                }
            }
            CoverEdit::Copy { point, position } => {
                let (g, i) = self.find(point)?;
                let mut new = self.groups[g].points[i].clone();
                new.position = position.map(Real);
                new.guid = None;
                self.groups[g].points.push(new);
            }
            CoverEdit::Remove { point } => {
                let (g, i) = self.find(point)?;
                self.groups[g].points.remove(i);
                if self.groups[g].points.is_empty() && self.groups.len() > 1 {
                    self.groups.remove(g);
                }
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::super::{NoFiles, TreeEdit, from_text, to_text};
    use super::*;
    use crate::resource::points::TYPE_POINTS;

    fn sample() -> Vec<u8> {
        let text = r##"{ "groups": [
          { "message": "#d7eccc34", "points": [
            { "kind": "over", "position": [1, 2, 3], "heading": 90 },
            { "kind": "step_out", "position": [4, 2, 3], "heading": 0, "distance": [2, 60] } ] },
          { "points": [
            { "kind": "left", "position": [1.1, 2.2, 3.3], "heading": 30, "view": [80, 20] } ] }
        ] }"##;
        from_text(TYPE_POINTS, text.as_bytes(), None, &NoFiles).unwrap()
    }

    #[test]
    fn a_table_reads_back_with_the_places_of_the_eyes_made() {
        let data = sample();
        let table = PointTable::parse(&data).unwrap();
        assert_eq!(table.points.len(), 3);
        let doc = read(&data).unwrap();
        assert_eq!(doc.groups.len(), 2);
        let step = &doc.groups[0].points[1];
        assert_eq!(step.kind, CoverKind::StepOut);
        assert_eq!(step.distance, [Real(2.0), Real(60.0)]);
        assert!(step.eyes_moved.is_none() && step.step_moved.is_none());
        let at = table.points[1].offset + 0x58;
        let place: Vec<f32> = data[at..at + 24]
            .chunks_exact(4)
            .map(|b| f32::from_le_bytes(b.try_into().unwrap()))
            .collect();
        assert_eq!(place, [6.25, 3.8, 3.0, 6.25, 2.0, 3.0]);
        assert_eq!(doc.groups[1].points[0].view, [80.0, 20.0]);
        let text = to_text(TYPE_POINTS, &data).unwrap();
        assert_eq!(from_text(TYPE_POINTS, &text, None, &NoFiles).unwrap(), data);

        // A place moved by other sums is kept, and goes along with the point.
        let mut other = data.clone();
        let near = f32::from_bits(3.8f32.to_bits() + 1);
        other[at + 4..at + 8].copy_from_slice(&near.to_le_bytes());
        let text = to_text(TYPE_POINTS, &other).unwrap();
        assert!(String::from_utf8_lossy(&text).contains("eyes_moved"));
    }

    #[test]
    fn points_are_moved_added_copied_and_removed() {
        let data = sample();
        let new = edit(
            &data,
            &[
                CoverEdit::Set {
                    point: 0,
                    position: Some([7.0, 0.0, 7.0]),
                    heading: Some(180.0),
                    kind: Some(CoverKind::Left),
                },
                CoverEdit::Add {
                    kind: CoverKind::Right,
                    position: [0.0; 3],
                    heading: 0.0,
                },
                CoverEdit::Copy {
                    point: 1,
                    position: [9.0; 3],
                },
                CoverEdit::Remove { point: 1 },
            ],
        )
        .unwrap();
        let points = PointTable::parse(&new).unwrap().points;
        assert_eq!(points.len(), 4);
        assert_eq!((points[0].position, points[0].kind), ([7.0, 0.0, 7.0], 4));
        assert!((points[0].rotation[2][2] + 1.0).abs() < 1e-6);
        assert_eq!(points[1].position, [9.0; 3]);
        assert_eq!(points[1].kind, 8);
        assert_eq!(points[3].kind, 2);
        let mut guids: Vec<_> = points.iter().map(|p| p.guid.0).collect();
        guids.sort_unstable();
        guids.dedup();
        assert_eq!(guids.len(), 4);
        assert!(edit(&data, &[CoverEdit::Remove { point: 3 }]).is_err());
        // A point repeated in the text gets a GUID of its own.
        let add = r#"groups/1/points/-={"kind": "over", "position": [0, 0, 0], "heading": 5}"#;
        let add = TreeEdit::parse(add).unwrap();
        let more = super::super::edit(TYPE_POINTS, &data, &[add], &NoFiles).unwrap();
        assert_eq!(PointTable::parse(&more).unwrap().points.len(), 4);
        for wrong in [
            "groups/0/points/0/kind=box",
            "groups/0/points/0/distance=[5, 5]",
            "groups/0/points/0/view=[400, 1]",
            "groups/0/points/0/guid=12",
            r#"groups/-={"points": []}"#,
            "groups/0/points/0/axes=[[0, 0, 0], [0, 1, 0], [0, 0, 1]]",
        ] {
            let wrong = TreeEdit::parse(wrong).unwrap();
            assert!(super::super::edit(TYPE_POINTS, &data, &[wrong], &NoFiles).is_err());
        }
    }
}
