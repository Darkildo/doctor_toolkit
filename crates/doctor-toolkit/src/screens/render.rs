//! A picture of a frame of a movie, for looking at while it is edited.
//!
//! Scripts do not run: what they attach, hide or write is not there, and a
//! clip inside another one is shown at its first frame. Masks are left out,
//! what they cover is shown whole.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Arc;

use serde::Serialize;

use super::*;
use crate::resource::ffn::{Font, TYPE_FFN};
use crate::resource::flash::{Bounds, IDENTITY, Matrix, Mesh, Text, combine, place};

/// A picture as RGBA pixels.
#[derive(Debug, Clone)]
pub struct Image {
    pub width: usize,
    pub height: usize,
    pub rgba: Vec<u8>,
}

/// A font of the game with its letters.
pub struct Face {
    pub font: Font,
    atlas: Image,
}

/// Pixels of a font's atlas per unit of height of a text: measured on
/// pictures of the game.
fn em(font: &Font) -> f32 {
    match font.name.as_str() {
        "aachen_std_bold" => 42.3,
        "impact_lt_std" => 49.4,
        _ => (font.metrics[1] as f32).max(1.0),
    }
}

impl Face {
    /// The width of one line of `text` in letters of `height`.
    pub fn width(&self, text: &str, height: f32) -> f32 {
        let all: u32 = (text.chars())
            .filter_map(|c| self.glyph(c))
            .map(|g| u32::from(g.advance))
            .sum();
        all as f32 * height / em(&self.font)
    }

    fn glyph(&self, c: char) -> Option<&crate::resource::ffn::Glyph> {
        self.font
            .glyphs
            .iter()
            .find(|g| u32::from(g.code) == c as u32)
    }

    pub fn line_height(&self, height: f32) -> f32 {
        self.font.metrics[1] as f32 * height / em(&self.font)
    }

    /// `text` in the lines a field `width` wide shows.
    pub fn lines(&self, text: &str, height: f32, width: f32, wrap: bool) -> Vec<String> {
        let mut out = Vec::new();
        for paragraph in text.split('\n') {
            let mut line = String::new();
            for word in paragraph.split(' ') {
                let longer = match line.is_empty() {
                    true => word.to_owned(),
                    false => format!("{line} {word}"),
                };
                if wrap && !line.is_empty() && self.width(&longer, height) > width {
                    out.push(std::mem::replace(&mut line, word.to_owned()));
                } else {
                    line = longer;
                }
            }
            out.push(line);
        }
        out
    }
}

/// Movies, fonts and strings a picture needs besides its movie.
pub struct Library {
    pub movies: Vec<Movie>,
    /// The movies of [`Self::movies`]; `None` for one that cannot be read.
    opened: Vec<Option<Arc<Flash>>>,
    pub faces: HashMap<String, Face>,
    pub words: Words,
    textures: HashMap<(String, u32), Option<Arc<Image>>>,
    /// The exported names and the frame names of every movie.
    exports: HashSet<String>,
    labels: HashSet<String>,
}

/// The name of the font file of a font character: `Impact LT Std` is the
/// file `impact_lt_std`.
pub fn font_file(name: &str) -> String {
    name.trim().to_lowercase().replace([' ', '-'], "_")
}

impl Library {
    /// `language` is that of the strings; the first one when `None`.
    pub fn new(
        game: &GameInstance,
        ws: &Workspace,
        index: &ResourceIndex,
        language: Option<&str>,
    ) -> Self {
        let mut faces = HashMap::new();
        for e in (index.entries.iter()).filter(|e| e.header.type_id == TYPE_FFN) {
            let (stream, resource) = (e.stream as usize, e.resource as usize);
            let face = || -> Option<Face> {
                let font = Font::parse(&ws.current_data(game, stream, resource).ok()?).ok()?;
                let file = game.open_stream(stream).ok()?;
                let atlas = font.find_atlas(file.data(), file.layout())?;
                let (width, height, rgba) = atlas.rgba(0).ok()?;
                let atlas = Image {
                    width,
                    height,
                    rgba,
                };
                Some(Face { font, atlas })
            };
            if let Some(face) = face() {
                faces.entry(face.font.name.clone()).or_insert(face);
            }
        }
        let movies = movies(game, ws, index);
        let opened: Vec<_> = (movies.iter())
            .map(|m| m.open(game, ws).ok().map(Arc::new))
            .collect();
        let (mut exports, mut labels) = (HashSet::new(), HashSet::new());
        for flash in opened.iter().flatten() {
            exports.extend(
                flash
                    .exports()
                    .unwrap_or_default()
                    .into_iter()
                    .map(|e| e.name),
            );
            for c in flash.characters().unwrap_or_default().iter().flatten() {
                let frames = c.frames().unwrap_or_default();
                labels.extend(frames.iter().filter_map(|f| f.label()).map(str::to_owned));
            }
        }
        Self {
            opened,
            exports,
            labels,
            movies,
            words: Words::read(game, ws, index, language),
            faces,
            textures: HashMap::new(),
        }
    }

    /// Whether any movie exports `name`.
    pub fn has_export(&self, name: &str) -> bool {
        self.exports.contains(name)
    }

    /// Whether any movie has a frame called `name`.
    pub fn has_label(&self, name: &str) -> bool {
        self.labels.contains(name)
    }

    /// The movie called `title`, of `stream` when it has it.
    pub fn movie(&self, stream: &str, title: &str) -> Option<Arc<Flash>> {
        let of = |same: bool| {
            (self.movies.iter()).position(|m| {
                m.title.eq_ignore_ascii_case(title) && (!same || m.key.stream == stream)
            })
        };
        self.opened[of(true).or_else(|| of(false))?].clone()
    }

    /// The name of the font of a text, through the movie it is imported from.
    pub fn font_name(&self, stream: &str, flash: &Flash, font: u32) -> Option<String> {
        let kind = |flash: &Flash, id: u32| {
            let all = flash.characters().ok()?;
            all.into_iter().nth(id as usize)?.map(|c| c.kind)
        };
        let mut found = kind(flash, font)?;
        for _ in 0..4 {
            match found {
                Kind::Font { name } => return Some(name),
                Kind::Imported { movie, name } => {
                    let from = self.movie(stream, &movie)?;
                    let export = from.exports().ok()?.into_iter().find(|e| e.name == name)?;
                    found = kind(&from, export.character)?;
                }
                _ => return None,
            }
        }
        None
    }

    fn texture(&mut self, stream: &str, flash: &Flash, number: u32) -> Option<Arc<Image>> {
        let key = (format!("{stream}/{}", flash.title()), number);
        if let Some(found) = self.textures.get(&key) {
            return found.clone();
        }
        let image = (flash.file.textures().ok())
            .and_then(|all| all.into_iter().nth(number.checked_sub(1)? as usize))
            .and_then(|t| t.rgba(0).ok())
            .map(|(width, height, rgba)| {
                Arc::new(Image {
                    width,
                    height,
                    rgba,
                })
            });
        self.textures.insert(key, image.clone());
        image
    }
}

/// An instance the shown frame has, and where it is on the picture.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Instance {
    /// Name scripts call it by; may be empty.
    pub name: String,
    pub depth: u32,
    pub character: u32,
    /// Its place in the clip.
    pub matrix: Matrix,
    /// What it covers, in the units of the clip; `None`: it shows nothing.
    pub bounds: Option<Bounds>,
}

/// A frame drawn.
pub struct Frame {
    pub image: Image,
    /// From the lowest to the highest.
    pub instances: Vec<Instance>,
    /// Characters of the texts no font draws.
    pub missing: Vec<char>,
}

/// What stands at a depth of a clip in one of its frames.
#[derive(Debug, Clone, PartialEq)]
pub struct Standing {
    pub character: u32,
    pub matrix: Matrix,
    pub tint: u32,
    pub name: String,
    pub mask: bool,
}

/// The instances of clip `clip` in frame `frame` (from 0) by depth.
pub fn standing(flash: &Flash, clip: u32, frame: usize) -> Result<BTreeMap<u32, Standing>> {
    let characters = flash.characters()?;
    let Some(Some(Character {
        kind: Kind::Clip { frames } | Kind::Movie { frames },
        ..
    })) = characters.get(clip as usize)
    else {
        return Err(Error::InvalidArgument(format!(
            "character {clip} is not a clip"
        )));
    };
    let mut out: BTreeMap<u32, Standing> = BTreeMap::new();
    for item in frames.iter().take(frame + 1).flat_map(|f| &f.items) {
        match &item.kind {
            ItemKind::Remove { depth } => {
                out.remove(depth);
            }
            ItemKind::Place(p) => {
                let old = out.get(&p.depth).cloned();
                let moved = p.flags & place::MOVE != 0;
                let character = match (p.character, &old) {
                    (Some(c), _) => c,
                    (None, Some(old)) => old.character,
                    (None, None) => continue,
                };
                let old = old.filter(|_| moved);
                out.insert(
                    p.depth,
                    Standing {
                        character,
                        matrix: match p.flags & place::MATRIX != 0 {
                            true => p.matrix,
                            false => old.as_ref().map_or(IDENTITY, |o| o.matrix),
                        },
                        tint: match p.flags & place::COLOUR != 0 {
                            true => p.tint,
                            false => old.as_ref().map_or(u32::MAX, |o| o.tint),
                        },
                        name: match p.name.is_empty() {
                            true => old.as_ref().map_or_else(String::new, |o| o.name.clone()),
                            false => p.name.clone(),
                        },
                        mask: p.flags & place::CLIP_DEPTH != 0,
                    },
                );
            }
            _ => {}
        }
    }
    Ok(out)
}

struct Canvas {
    image: Image,
    /// Units of the clip to pixels.
    view: Matrix,
    /// What was drawn since it was last taken, in units of the clip.
    drawn: Option<Bounds>,
    missing: Vec<char>,
}

fn at(m: &Matrix, [x, y]: [f32; 2]) -> [f32; 2] {
    [m[0] * x + m[2] * y + m[4], m[1] * x + m[3] * y + m[5]]
}

fn inverse(m: &Matrix) -> Option<Matrix> {
    let d = m[0] * m[3] - m[1] * m[2];
    if d.abs() < 1e-9 || !d.is_finite() {
        return None;
    }
    let (a, b, c, e) = (m[3] / d, -m[1] / d, -m[2] / d, m[0] / d);
    Some([a, b, c, e, -(a * m[4] + c * m[5]), -(b * m[4] + e * m[5])])
}

fn union(a: Option<Bounds>, b: Bounds) -> Bounds {
    a.map_or(b, |a| {
        [
            a[0].min(b[0]),
            a[1].min(b[1]),
            a[2].max(b[2]),
            a[3].max(b[3]),
        ]
    })
}

fn times(a: u32, b: u32) -> u32 {
    let (a, b) = (a.to_be_bytes(), b.to_be_bytes());
    u32::from_be_bytes(std::array::from_fn(|k| {
        (u16::from(a[k]) * u16::from(b[k]) / 255) as u8
    }))
}

impl Canvas {
    /// Adds what a box covers to what was drawn.
    fn cover(&mut self, matrix: &Matrix, b: Bounds) {
        for corner in [[b[0], b[1]], [b[2], b[1]], [b[0], b[3]], [b[2], b[3]]] {
            let [x, y] = at(matrix, corner);
            self.drawn = Some(union(self.drawn, [x, y, x, y]));
        }
    }

    /// Fills a triangle; `colour` gives RGBA (0 to 1) of a point in the
    /// units the corners are in.
    fn triangle(
        &mut self,
        matrix: &Matrix,
        corners: [[f32; 2]; 3],
        colour: &dyn Fn([f32; 2]) -> [f32; 4],
    ) {
        let m = combine(&self.view, matrix);
        let Some(back) = inverse(&m) else { return };
        let [a, b, c] = corners.map(|p| at(&m, p));
        let area = (b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0]);
        if area.abs() < 1e-6 || !area.is_finite() {
            return;
        }
        let range = |k: usize, limit: usize| {
            let (lo, hi) = (a[k].min(b[k]).min(c[k]), a[k].max(b[k]).max(c[k]));
            let lo = lo.floor().clamp(0.0, limit as f32) as usize;
            (lo, hi.ceil().clamp(0.0, limit as f32) as usize)
        };
        let ((x0, x1), (y0, y1)) = (range(0, self.image.width), range(1, self.image.height));
        let side = |p: [f32; 2], q: [f32; 2], x: f32, y: f32| {
            ((q[0] - p[0]) * (y - p[1]) - (q[1] - p[1]) * (x - p[0])) * area.signum()
        };
        // The edge two triangles of a strip share belongs to one of them.
        let inside = |p: [f32; 2], q: [f32; 2], x: f32, y: f32| {
            let s = side(p, q, x, y);
            // Both triangles see the edge from their own side.
            let forward = ((p[1], p[0]) < (q[1], q[0])) == (area > 0.0);
            s > 0.0 || (s == 0.0 && forward)
        };
        for y in y0..y1 {
            for x in x0..x1 {
                let (px, py) = (x as f32 + 0.5, y as f32 + 0.5);
                if !(inside(a, b, px, py) && inside(b, c, px, py) && inside(c, a, px, py)) {
                    continue;
                }
                let [r, g, b, alpha] = colour(at(&back, [px, py]));
                let k = 4 * (y * self.image.width + x);
                let pixel = &mut self.image.rgba[k..k + 4];
                let alpha = alpha.clamp(0.0, 1.0);
                for (old, new) in pixel.iter_mut().zip([r, g, b]) {
                    *old = (f32::from(*old) * (1.0 - alpha) + new.clamp(0.0, 1.0) * 255.0 * alpha)
                        .round() as u8;
                }
                let below = f32::from(pixel[3]) / 255.0;
                pixel[3] = ((alpha + below * (1.0 - alpha)) * 255.0).round() as u8;
            }
        }
    }

    fn mesh(&mut self, matrix: &Matrix, mesh: &Mesh, picture: Option<&Image>, tint: u32) {
        let [ta, tr, tg, tb] = tint.to_be_bytes().map(|v| f32::from(v) / 255.0);
        let own = mesh.colour;
        let colour = |[x, y]: [f32; 2]| {
            let base = match picture {
                // Half is the colour that leaves a picture as it is.
                Some(image) => {
                    let row = |r: &[f32; 4]| r[0] * x + r[1] * y + r[2];
                    let t = sample(image, row(&mesh.uv[0]), row(&mesh.uv[1]));
                    [
                        t[0] * own[0] * 2.0,
                        t[1] * own[1] * 2.0,
                        t[2] * own[2] * 2.0,
                        t[3] * own[3],
                    ]
                }
                None => own,
            };
            [base[0] * tr, base[1] * tg, base[2] * tb, base[3] * ta]
        };
        for corners in mesh.corners.windows(3) {
            self.triangle(matrix, [corners[0], corners[1], corners[2]], &colour);
        }
    }

    /// Draws `shown` in the field; `low` puts it at the bottom.
    fn text(
        &mut self,
        matrix: &Matrix,
        face: &Face,
        text: &Text,
        shown: &str,
        tint: u32,
        low: bool,
    ) {
        let [a, r, g, b] = times(text.colour, tint)
            .to_be_bytes()
            .map(|v| f32::from(v) / 255.0);
        let scale = text.height / em(&face.font);
        let [left, mut top, right, bottom] = text.bounds;
        let lines = face.lines(shown, text.height, right - left, text.wrap);
        if low {
            top = bottom - lines.len() as f32 * face.line_height(text.height);
        }
        for (number, line) in lines.iter().enumerate() {
            let spare = right - left - face.width(line, text.height);
            let mut x = left
                + match Align::from_number(text.align) {
                    Align::Left => 0.0,
                    Align::Right => spare,
                    Align::Center => spare / 2.0,
                };
            let y = top + number as f32 * face.line_height(text.height);
            for c in line.chars() {
                let Some(glyph) = face.glyph(c) else {
                    if !c.is_whitespace() && !self.missing.contains(&c) {
                        self.missing.push(c);
                    }
                    continue;
                };
                let (x0, y0) = (
                    x + f32::from(glyph.x_offset) * scale,
                    y + f32::from(glyph.y_offset) * scale,
                );
                let (x1, y1) = (
                    x0 + f32::from(glyph.width) * scale,
                    y0 + f32::from(glyph.height) * scale,
                );
                x += f32::from(glyph.advance) * scale;
                let (w, h) = (face.atlas.width as f32, face.atlas.height as f32);
                let rect = glyph.rect;
                let colour = |[px, py]: [f32; 2]| {
                    let u = (rect[0] + (px - x0) / scale) / w;
                    let v = (rect[1] + (py - y0) / scale) / h;
                    [r, g, b, a * sample(&face.atlas, u, v)[3]]
                };
                let corners = [[x0, y0], [x1, y0], [x0, y1], [x1, y1]];
                self.triangle(matrix, [corners[0], corners[1], corners[2]], &colour);
                self.triangle(matrix, [corners[1], corners[2], corners[3]], &colour);
            }
        }
    }
}

/// The colour of a picture at `u`, `v`, between its pixels.
fn sample(image: &Image, u: f32, v: f32) -> [f32; 4] {
    let (w, h) = (image.width as i32, image.height as i32);
    let (x, y) = (u * w as f32 - 0.5, v * h as f32 - 0.5);
    let (x0, y0) = (x.floor(), y.floor());
    let (fx, fy) = (x - x0, y - y0);
    let pixel = |dx: i32, dy: i32| {
        let px = (x0 as i32).saturating_add(dx).clamp(0, w - 1);
        let py = (y0 as i32).saturating_add(dy).clamp(0, h - 1);
        let k = 4 * (py * w + px) as usize;
        <[u8; 4]>::try_from(&image.rgba[k..k + 4]).unwrap_or_default()
    };
    let (a, b, c, d) = (pixel(0, 0), pixel(1, 0), pixel(0, 1), pixel(1, 1));
    std::array::from_fn(|k| {
        let mix = |p: u8, q: u8, t: f32| f32::from(p) * (1.0 - t) + f32::from(q) * t;
        (mix(a[k], b[k], fx) * (1.0 - fy) + mix(c[k], d[k], fx) * fy) / 255.0
    })
}

/// Marks of the game inside a text that show keys, colours and numbers are
/// not letters: they are left out of the picture.
pub fn without_marks(text: &str) -> String {
    let mut out = String::new();
    let mut depth = 0;
    for c in text.chars() {
        match c {
            '[' => depth += 1,
            ']' if depth > 0 => depth -= 1,
            c if depth == 0 => out.push(c),
            _ => {}
        }
    }
    out
}

/// Draws an instance with everything in it.
fn draw(
    lib: &mut Library,
    canvas: &mut Canvas,
    stream: &str,
    flash: &Flash,
    one: &Standing,
    level: usize,
) -> Result<()> {
    if level > 16 {
        return Ok(());
    }
    let (matrix, tint) = (&one.matrix, one.tint);
    let Some(Some(found)) = (flash.characters()?.into_iter()).nth(one.character as usize) else {
        return Ok(());
    };
    match found.kind {
        Kind::Shape { bounds, geometry } => {
            canvas.cover(matrix, bounds);
            for mesh in flash.geometry(geometry)? {
                let picture = mesh.texture.and_then(|n| lib.texture(stream, flash, n));
                canvas.mesh(matrix, &mesh, picture.as_deref(), tint);
            }
        }
        Kind::Text(text) => {
            canvas.cover(matrix, text.bounds);
            let shown = without_marks(&lib.words.show(&text.text));
            let name = lib.font_name(stream, flash, text.font);
            if let Some(face) = name.and_then(|n| lib.faces.get(&font_file(&n))) {
                // Seen in the game: a field whose name starts so stands low.
                let low = one.name.starts_with('b');
                canvas.text(matrix, face, &text, &shown, tint, low);
            }
        }
        Kind::Clip { .. } | Kind::Movie { .. } => {
            for (_, s) in standing(flash, one.character, 0)? {
                if !s.mask {
                    let inner = Standing {
                        matrix: combine(matrix, &s.matrix),
                        tint: times(tint, s.tint),
                        ..s
                    };
                    draw(lib, canvas, stream, flash, &inner, level + 1)?;
                }
            }
        }
        Kind::Imported { movie, name } => {
            if let Some(from) = lib.movie(stream, &movie)
                && let Some(e) = from.exports()?.iter().find(|e| e.name == name)
            {
                let inner = Standing {
                    character: e.character,
                    ..one.clone()
                };
                draw(lib, canvas, stream, &from, &inner, level + 1)?;
            }
        }
        Kind::Font { .. } | Kind::Image { .. } => {}
    }
    Ok(())
}

/// Draws frame `frame` (from 0) of clip `clip`, `scale` pixels to a unit. The
/// movie itself is shown as the whole screen; another clip in the box of what
/// it has, whose corner is returned.
pub fn render(
    lib: &mut Library,
    stream: &str,
    flash: &Flash,
    clip: u32,
    frame: usize,
    scale: f32,
) -> Result<(Frame, [f32; 2])> {
    let standing = standing(flash, clip, frame)?;
    let scale = scale.clamp(0.1, 8.0);
    let view = |origin: [f32; 2]| {
        [
            scale,
            0.0,
            0.0,
            scale,
            -origin[0] * scale,
            -origin[1] * scale,
        ]
    };
    let canvas = |origin, width: usize, height: usize| Canvas {
        image: Image {
            width,
            height,
            rgba: vec![0; 4 * width * height],
        },
        view: view(origin),
        drawn: None,
        missing: Vec::new(),
    };
    let mut origin = [0.0, 0.0];
    let (mut width, mut height) = flash.size()?;
    if clip != 0 {
        // Once for the size, with no pixels to fill.
        let mut empty = canvas(origin, 0, 0);
        for s in standing.values().filter(|s| !s.mask) {
            draw(lib, &mut empty, stream, flash, s, 0)?;
        }
        let b = empty.drawn.unwrap_or([0.0, 0.0, 16.0, 16.0]);
        origin = [b[0].floor() - 4.0, b[1].floor() - 4.0];
        width = (b[2] - origin[0] + 4.0).clamp(1.0, 4096.0) as u32;
        height = (b[3] - origin[1] + 4.0).clamp(1.0, 4096.0) as u32;
    }
    let pixels = |v: u32| ((v as f32 * scale).ceil() as usize).clamp(1, 8192);
    let mut canvas = canvas(origin, pixels(width), pixels(height));
    let mut instances = Vec::new();
    for (depth, s) in standing {
        canvas.drawn = None;
        if !s.mask {
            draw(lib, &mut canvas, stream, flash, &s, 0)?;
        }
        instances.push(Instance {
            name: s.name,
            depth,
            character: s.character,
            matrix: s.matrix,
            bounds: canvas.drawn,
        });
    }
    Ok((
        Frame {
            image: canvas.image,
            instances,
            missing: canvas.missing,
        },
        origin,
    ))
}
