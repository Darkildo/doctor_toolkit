//! Render with the editor installed alongside the server. A private staging
//! directory keeps half-written files out of the result, including on cancel.
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use doctor_toolkit::cutscene::{Cutscene, Source, ops};
use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::json;
use tempfile::TempDir;

use super::Output;
use crate::state::{ToolError, ToolResult, Toolkit, fail};

#[derive(Debug, Default, Deserialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct RenderParams {
    /// start (default), status or cancel.
    pub action: Option<String>,
    /// Required for status and cancel. Poll status until the movie is published.
    pub job: Option<u64>,
    /// As in cutscenes. Required for start.
    pub stream: Option<String>,
    /// Optional shot index or name. Times below are relative to its start.
    pub shot: Option<String>,
    /// png (one frame, default), mp4 or vp6.
    pub format: Option<String>,
    /// Video file stem in --output-dir, without extension. Must be new.
    pub name: Option<String>,
    /// Seconds, starting at zero.
    pub from: Option<f32>,
    /// Exclusive end in seconds for a video (up to 120 seconds per job).
    pub to: Option<f32>,
    pub fps: Option<u32>,
    pub width: Option<u32>,
    pub height: Option<u32>,
    /// Include the surrounding zones (default true).
    pub world: Option<bool>,
    /// Include animated characters (default false).
    pub characters: Option<bool>,
    /// Include the game's sound for video (default true).
    pub sound: Option<bool>,
    /// Lighting hour from 0 to 24.
    pub hour: Option<f32>,
    pub original: Option<bool>,
}

fn editor(tmp: &Path) -> ToolResult<Command> {
    let path = std::env::current_exe()?.with_file_name(format!(
        "doctor-toolkit-gui{}",
        std::env::consts::EXE_SUFFIX
    ));
    if !path.is_file() {
        return fail(format!(
            "install the matching editor beside the server: {}",
            path.display()
        ));
    }
    let mut c = Command::new(path);
    for (name, _) in std::env::vars_os() {
        if name
            .to_string_lossy()
            .to_ascii_uppercase()
            .starts_with("DOCTOR_TOOLKIT_GUI_")
        {
            c.env_remove(name);
        }
    }
    c.env("DOCTOR_TOOLKIT_CONFIG_DIR", tmp)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(fs::File::create(tmp.join("errors.log"))?);
    Ok(c)
}

struct Render {
    child: Child,
    tmp: TempDir,
    start: Instant,
}
impl Drop for Render {
    fn drop(&mut self) {
        if !matches!(self.child.try_wait(), Ok(Some(_))) {
            let _ = self.child.kill();
            let _ = self.child.wait();
        }
    }
}
impl Render {
    fn spawn(mut command: Command, tmp: TempDir) -> ToolResult<Self> {
        doctor_toolkit::work::check()?;
        Ok(Self {
            child: command.spawn()?,
            tmp,
            start: Instant::now(),
        })
    }
    fn finished(&mut self) -> ToolResult<bool> {
        if self.start.elapsed() > Duration::from_secs(1800) {
            return fail("editor render timed out");
        }
        let Some(status) = self.child.try_wait()? else {
            return Ok(false);
        };
        if !status.success() {
            use std::io::Read;
            let mut buf = Vec::new();
            fs::File::open(self.tmp.path().join("errors.log"))?
                .take(2048)
                .read_to_end(&mut buf)?;
            return fail(format!(
                "renderer {status}: {}",
                String::from_utf8_lossy(&buf)
            ));
        }
        Ok(true)
    }
    fn image(mut self, name: &str) -> ToolResult<Output> {
        while !self.finished()? {
            doctor_toolkit::work::check()?;
            std::thread::sleep(Duration::from_millis(75));
        }
        let png = fs::read(self.tmp.path().join(name))?;
        let (width, height, _) = doctor_toolkit::resource::pixels::decode_png(&png)?;
        Ok(Output::Image {
            png,
            info: json!({"width":width,"height":height,"elapsed_ms":self.start.elapsed().as_millis()}),
        })
    }
}

pub fn render_level(kit: &Toolkit, level: &str, width: u32, height: u32) -> ToolResult<Output> {
    if !(400..=3840).contains(&width) || !(300..=2160).contains(&height) {
        return fail("use a window size from 400x300 to 3840x2160");
    }
    if level
        .split(';')
        .skip(1)
        .any(|s| s.trim().to_ascii_lowercase().starts_with("act"))
    {
        return fail("a level snapshot cannot edit the scene");
    }
    let tmp = tempfile::tempdir()?;
    fs::write(
        tmp.path().join("settings.toml"),
        format!("[window]\nwidth = {width}.0\nheight = {height}.0\nmaximized = false\n"),
    )?;
    let mut c = editor(tmp.path())?;
    c.arg(kit.game.root().canonicalize()?)
        .env("DOCTOR_TOOLKIT_GUI_WORKSPACE", &kit.workspace_dir)
        .env("DOCTOR_TOOLKIT_GUI_LEVEL", level)
        .env("DOCTOR_TOOLKIT_GUI_SHOT", tmp.path().join("view.png"));
    Render::spawn(c, tmp)?.image("view.png")
}

pub(crate) struct Movie {
    id: u64,
    task: Option<Render>,
    destination: PathBuf,
    result: Option<Result<u64, ToolError>>,
}

impl Movie {
    fn poll(&mut self, cancel: bool) -> ToolResult<Output> {
        if let Some(task) = self.task.as_mut() {
            if cancel {
                self.task.take();
                self.result = Some(Err(ToolError("cancelled".into())));
                return Ok(Output::Json(json!({"job":self.id,"state":"cancelled"})));
            }
            let state = task.finished();
            if matches!(state, Ok(false)) {
                return Ok(Output::Json(
                    json!({"job":self.id,"state":"running","seconds":task.start.elapsed().as_secs()}),
                ));
            }
            self.result = Some(state.and_then(|_| {
                let path = task
                    .tmp
                    .path()
                    .join("clip")
                    .with_extension(self.destination.extension().unwrap());
                let bytes = fs::metadata(&path)?.len();
                if bytes == 0 {
                    return fail("renderer produced an empty movie");
                }
                publish(&path, &self.destination)?;
                Ok(bytes)
            }));
            self.task.take();
        }
        let bytes = self.result.as_ref().unwrap().clone()?;
        Ok(Output::Json(
            json!({"job":self.id,"state":"complete","path":self.destination,"bytes":bytes}),
        ))
    }
}

/// Gives the finished file its name. A file another process created while
/// rendering is never replaced.
fn publish(from: &Path, to: &Path) -> std::io::Result<()> {
    match fs::hard_link(from, to) {
        Err(e) if e.kind() != std::io::ErrorKind::AlreadyExists => copy_new(from, to),
        done => done,
    }
}

/// For file systems without hard links, FAT32 and exFAT.
fn copy_new(from: &Path, to: &Path) -> std::io::Result<()> {
    let mut source = fs::File::open(from)?;
    let mut out = fs::File::create_new(to)?;
    let copied = std::io::copy(&mut source, &mut out).and_then(|_| out.sync_all());
    drop(out);
    if copied.is_err() {
        let _ = fs::remove_file(to);
    }
    copied
}

fn clip_range(p: &RenderParams, duration: f32, still: bool) -> ToolResult<(f32, f32, u32)> {
    let fps = p.fps.unwrap_or(30);
    let from = p.from.unwrap_or(0.);
    if !(1..=60).contains(&fps) || !duration.is_finite() || !(0.0..duration).contains(&from) {
        return fail("use fps 1..60 and a time inside the selected sequence");
    }
    if still && p.to.is_some() {
        return fail("a PNG uses from only");
    }
    let to = if still {
        (from + 1. / fps as f32).min(duration)
    } else {
        p.to.unwrap_or(duration)
    };
    if !to.is_finite() || to <= from || to > duration || to - from > 120. {
        return fail("select a nonempty interval inside the sequence, at most 120 seconds");
    }
    Ok((from, to, fps))
}

fn destination(kit: &Toolkit, name: &str, ext: &str) -> ToolResult<PathBuf> {
    if name.is_empty()
        || name.len() > 128
        || !name
            .chars()
            .all(|c| c.is_alphanumeric() || matches!(c, '-' | '_'))
    {
        return fail("use a movie name of 1..128 letters, digits, '-' or '_'");
    }
    let path = kit.output_path(&format!("{name}.{ext}"))?;
    if path.try_exists()? {
        return fail("that movie already exists, choose another name");
    }
    Ok(path)
}

pub fn render(kit: &Toolkit, p: RenderParams) -> ToolResult<Output> {
    let action = p.action.as_deref().unwrap_or("start");
    let mut slot = kit.movie.lock().unwrap_or_else(|e| e.into_inner());
    if matches!(action, "status" | "cancel") {
        let Some(job) = slot.as_mut().filter(|j| Some(j.id) == p.job) else {
            return fail("unknown render job");
        };
        return job.poll(action == "cancel");
    }
    if action != "start" || p.job.is_some() {
        return fail("use start, or status/cancel with a job");
    }
    if slot.as_ref().is_some_and(|j| j.task.is_some()) {
        return fail("poll or cancel the current movie first");
    }
    let format = p.format.as_deref().unwrap_or("png");
    let still = match format {
        "png" => true,
        "vp6" | "mp4" => false,
        _ => return fail("format must be png, mp4 or vp6"),
    };
    let (width, height) = (p.width.unwrap_or(960), p.height.unwrap_or(540));
    if !(64..=1920).contains(&width)
        || !(64..=1080).contains(&height)
        || width % 2 != 0
        || height % 2 != 0
        || p.hour.is_some_and(|h| !(0.0..=24.).contains(&h))
    {
        return fail("use even dimensions from 64x64 to 1920x1080 and hour 0..24");
    }
    let stream = p
        .stream
        .as_deref()
        .ok_or_else(|| ToolError("missing stream".into()))?;
    let ws = kit.workspace_unless(p.original.unwrap_or(false))?;
    let staged = kit.with_new_streams(ws.as_ref())?;
    let game = &staged.as_deref().unwrap_or(kit).game;
    let (s, shot) = ops::locate(game, stream, p.shot.as_deref())?;
    let scene = Cutscene::load(&Source::new(game, ws.as_ref()), s, shot)?;
    let (start, end) = if let Some(index) = shot {
        let item = scene
            .shots
            .iter()
            .find(|x| x.resource == index)
            .ok_or_else(|| ToolError("shot is outside its sequence".into()))?;
        (item.start, item.end())
    } else {
        (0., scene.duration())
    };
    let (from, to, fps) = clip_range(&p, end - start, still)?;
    let dest = if still {
        None
    } else {
        Some(destination(kit, p.name.as_deref().unwrap_or(""), format)?)
    };
    let tmp = if let Some(d) = &dest {
        tempfile::tempdir_in(d.parent().unwrap())?
    } else {
        tempfile::tempdir()?
    };
    let mut c = editor(tmp.path())?;
    c.arg("--render-cutscene")
        .arg(game.root().canonicalize()?)
        .arg(&scene.stream_name)
        .arg("--workspace-dir")
        .arg(if ws.is_some() {
            kit.workspace_dir.clone()
        } else {
            tmp.path().join("original")
        })
        .args([
            "--width",
            &width.to_string(),
            "--height",
            &height.to_string(),
            "--fps",
            &fps.to_string(),
            "--from",
            &(start + from).to_string(),
            "--to",
            &(start + to).min(end).to_string(),
        ]);
    if let Some(shot) = shot {
        c.arg("--shot").arg(shot.to_string());
    }
    if p.world == Some(false) {
        c.arg("--no-world");
    }
    if p.characters == Some(true) {
        c.arg("--characters");
    }
    if p.sound == Some(false) {
        c.arg("--no-sound");
    }
    if let Some(h) = p.hour {
        c.arg("--hour").arg(h.to_string());
    }
    if let Some(destination) = dest {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        let id = NEXT.fetch_add(1, Ordering::Relaxed);
        c.arg(if format == "mp4" { "--mp4" } else { "--vp6" })
            .arg(tmp.path().join(format!("clip.{format}")));
        *slot = Some(Movie {
            id,
            task: Some(Render::spawn(c, tmp)?),
            destination,
            result: None,
        });
        Ok(Output::Json(
            json!({"state":"running","job":id,"seconds":to-from}),
        ))
    } else {
        c.arg("--png-dir").arg(tmp.path());
        Render::spawn(c, tmp)?.image("frame_00000.png")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_finished_movie_never_replaces_a_file() {
        let dir = tempfile::tempdir().unwrap();
        let at = |name: &str| dir.path().join(name);
        fs::write(at("clip"), b"movie").unwrap();
        type Publish = fn(&Path, &Path) -> std::io::Result<()>;
        for (name, give) in [("link", publish as Publish), ("copy", copy_new)] {
            give(&at("clip"), &at(name)).unwrap();
            assert_eq!(fs::read(at(name)).unwrap(), b"movie");
            fs::write(at("clip"), b"other").unwrap();
            assert!(give(&at("clip"), &at(name)).is_err());
            fs::remove_file(at("clip")).unwrap();
            fs::write(at("clip"), b"movie").unwrap();
        }
        assert_eq!(fs::read(at("copy")).unwrap(), b"movie");
    }
    #[test]
    fn one_frame_and_bounded_video() {
        let mut p = RenderParams {
            from: Some(1.),
            fps: Some(25),
            ..Default::default()
        };
        assert_eq!(clip_range(&p, 2., true).unwrap(), (1., 1.04, 25));
        assert!(clip_range(&p, 1., true).is_err());
        assert!(clip_range(&p, 122., false).is_err());
        p.to = Some(1.75);
        assert!(clip_range(&p, 2., true).is_err());
        assert_eq!(clip_range(&p, 2., false).unwrap(), (1., 1.75, 25));
        p.to = Some(f32::NAN);
        assert!(clip_range(&p, 2., false).is_err());
    }
}
