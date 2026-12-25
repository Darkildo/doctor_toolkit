//! Do people get to their places, and do the texts of a line fit its voice.

use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::{Value, json};

use doctor_toolkit::level::reach::check::{self, LevelPeople, level_of};
use doctor_toolkit::line_times::{self, Languages, Scale};
use doctor_toolkit::{dialogue, sound};

use super::assets::read_workspace;
use super::{Output, clamp};
use crate::state::{ToolResult, Toolkit, fail};

#[derive(Debug, Default, Deserialize, JsonSchema)]
pub struct CheckPeopleParams {
    /// A stream or a prefix of streams whose characters are looked at
    /// (`gf2/queens`, `gf2/miami/local/bonita`). With `from` and `to`: the
    /// level they are in.
    pub stream: String,
    /// Ask about one way instead: from this place `[x, y, z]`…
    #[serde(default)]
    pub from: Option<[f32; 3]>,
    /// … to this one.
    #[serde(default)]
    pub to: Option<[f32; 3]>,
    /// Look at the collision too: places in a wall, in the air, under the
    /// ground (default true; a whole city takes about ten seconds).
    #[serde(default)]
    pub standing: Option<bool>,
    /// At most this many places off the graphs (default 50, at most 1000).
    #[serde(default)]
    pub limit: Option<usize>,
}

pub fn check_people(kit: &Toolkit, p: CheckPeopleParams) -> ToolResult<Output> {
    let ws = read_workspace(kit, false)?;
    let staged = kit.with_new_streams(Some(&ws))?;
    let kit = staged.as_deref().unwrap_or(kit);
    if p.stream.trim().is_empty() {
        return fail("give a stream or a prefix of streams, e.g. gf2/queens");
    }
    match (p.from, p.to) {
        (Some(from), Some(to)) => {
            let level = level_of(&p.stream.trim().replace('\\', "/").to_ascii_lowercase());
            let people = LevelPeople::load(&kit.game, kit.resources(), Some(&ws), &level)?;
            let way = people.nets.way(from, to);
            let (graphs, nodes, parts) = people.nets.counts();
            return Ok(Output::Json(json!({
                "level": level,
                "ok": way.is_ok(),
                "text": way.text(),
                "way": way,
                "graphs": graphs,
                "nodes": nodes,
                "separate_parts": parts,
            })));
        }
        (None, None) => {}
        _ => return fail("give both `from` and `to`"),
    }
    let params = check::Params {
        streams: p.stream,
        stand: p.standing.unwrap_or(true),
    };
    let r = check::check(&kit.game, kit.resources(), &ws, &params)?;
    let limit = clamp(p.limit, 50, 1000);
    let findings: Vec<Value> = r
        .findings
        .iter()
        .map(|f| json!({ "text": f.text(), "finding": f }))
        .collect();
    let off: Vec<Value> = r
        .off_graph
        .iter()
        .take(limit)
        .map(|o| {
            json!({ "stream": o.stream, "object": o.object.to_string(), "at": o.at,
                    "why": o.reach.text() })
        })
        .collect();
    Ok(Output::Json(json!({
        "ok": r.findings.is_empty(),
        "graphs": r.graphs,
        "nodes": r.nodes,
        "spawn_points": r.spawns,
        "posts": r.posts,
        "sent_somewhere": r.sent,
        "standing_checked": r.stood,
        "findings": findings,
        "as_in_game": r.as_in_game.iter().map(|f| f.text()).collect::<Vec<_>>(),
        "off_graph_total": r.off_graph.len(),
        "off_graph": off,
        "note": "a character off the graphs stays where he appears: the game has guards on \
                 roofs like that, so it is no finding",
    })))
}

#[derive(Debug, Default, Deserialize, JsonSchema)]
pub struct LineTimesParams {
    /// A speech file: its entry in the archives, its name or a part of it
    /// (`d_mob3_xxx_0001806`).
    #[serde(default)]
    pub speech: Option<String>,
    /// Or the stream of a cut-scene (`cutscenes` lists them).
    #[serde(default)]
    pub scene: Option<String>,
    /// Or a movie (`fmv01`).
    #[serde(default)]
    pub movie: Option<String>,
    /// Or a dialogue: every line said and every choice, by node.
    #[serde(default)]
    pub dialogue: Option<String>,
    /// Only the lines with something that does not fit.
    #[serde(default)]
    pub problems_only: Option<bool>,
    /// With `speech`: the loudness of the voice in so many parts (at most
    /// 400), 0 to 1.
    #[serde(default)]
    pub wave: Option<usize>,
}

fn scale_json(s: &Scale, node: Option<usize>) -> Value {
    let mut v = serde_json::to_value(s).unwrap_or_default();
    v["length"] = json!(s.length());
    v["problem_texts"] = json!(s.problems.iter().map(|p| p.text()).collect::<Vec<_>>());
    if let Some(n) = node {
        v["node"] = json!(n);
    }
    v
}

pub fn line_times(kit: &Toolkit, p: LineTimesParams) -> ToolResult<Output> {
    let ws = read_workspace(kit, false)?;
    let asked = [&p.speech, &p.scene, &p.movie, &p.dialogue];
    if asked.iter().filter(|a| a.is_some()).count() != 1 {
        return fail("give one of `speech`, `scene`, `movie`, `dialogue`");
    }
    let mut wave = None;
    let mut scales: Vec<(Option<usize>, Scale)> = if let Some(name) = &p.speech {
        let entry = line_times::speech_entry(&kit.game, name)?;
        if let Some(points) = p.wave {
            let data = sound::archive_sound_data(&kit.game, Some(&ws), &entry)?;
            wave = Some(line_times::wave(&data, points.clamp(1, 400))?);
        }
        vec![(None, line_times::of_speech(&kit.game, &ws, &entry)?)]
    } else if let Some(stream) = &p.scene {
        line_times::of_scene(&kit.game, &ws, stream, None)?
            .into_iter()
            .map(|s| (None, s))
            .collect()
    } else if let Some(movie) = &p.movie {
        vec![(
            None,
            line_times::of_movie(&kit.game, &ws, kit.resources(), movie)?,
        )]
    } else {
        let name = p.dialogue.as_deref().unwrap_or_default();
        let catalog = kit.dialogues()?;
        let Some(d) = catalog.find(name) else {
            return fail(format!("no dialogue `{name}`: `dialogues` lists them"));
        };
        let tree = dialogue::load(&kit.game, Some(&ws), d)?;
        let languages = Languages::load(&kit.game, &ws, kit.resources())?;
        line_times::of_dialogue(catalog, &kit.game, &ws, &languages, d, &tree)
            .into_iter()
            .map(|(n, s)| (Some(n), s))
            .collect()
    };
    let total = scales.len();
    if p.problems_only.unwrap_or(false) {
        scales.retain(|(_, s)| !s.problems.is_empty());
    }
    let lines: Vec<Value> = scales.iter().map(|(n, s)| scale_json(s, *n)).collect();
    let mut out = json!({
        "total": total,
        "with_problems": scales.iter().filter(|(_, s)| !s.problems.is_empty()).count(),
        "lines": lines,
        "note": "`borders: true` — edit_subtitle with `line` moves the text (`entry` of a \
                 cut-scene's sound, or `movie`); the text of a speech file has no times: it is \
                 shown for as long as the recording plays",
    });
    if let Some(w) = wave {
        out["wave"] = json!(w);
    }
    Ok(Output::Json(out))
}

/// Retimes a subtitle of a movie: the part of `edit_subtitle` for `movie`.
pub fn retime_movie(
    kit: &Toolkit,
    movie: &str,
    edit: &doctor_toolkit::cutscene::ops::SubtitleEdit,
) -> ToolResult<Output> {
    let mut access = kit.write_workspace(&format!("edit_subtitle: {movie}"))?;
    let ws = &mut access.ws;
    let since = ws.head();
    let label = doctor_toolkit::movie_subtitles::retime(&kit.game, ws, movie, edit)?;
    let scale = line_times::of_movie(&kit.game, ws, kit.resources(), movie)?;
    super::edit::finish(ws, since, &label, scale_json(&scale, None))
}
