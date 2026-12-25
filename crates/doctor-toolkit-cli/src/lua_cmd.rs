//! Lua scripts: decompile, compile, list, import into the workspace.

use std::fs;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use clap::Args;

use doctor_toolkit::game::GameInstance;
use doctor_toolkit::import::file::FileTarget;
use doctor_toolkit::resource::lua::{self, Chunk, Comparison, GAME_NUMBER_SIZE, TYPE_LUA, opcodes};
use doctor_toolkit::script::check::{self, Globals};
use doctor_toolkit::script::graph::StartSettings;
use doctor_toolkit::script::source;
use doctor_toolkit::workspace::Workspace;

use crate::workspace_cmd::{self, EditMode};

#[derive(Args)]
pub struct Decompile {
    /// A `.luac` file, or a game directory to decompile every script
    pub input: PathBuf,
    /// Output `.lua` file (for a file; default: stdout) or directory (for a game)
    #[arg(short, long)]
    pub output: Option<PathBuf>,
}

#[derive(Args)]
pub struct Compile {
    /// Lua 5.0 source file
    pub input: PathBuf,
    /// Output chunk [default: the input with the extension `.luac`]
    #[arg(short, long)]
    pub output: Option<PathBuf>,
    /// Source name stored in the chunk [default: the input file name]
    #[arg(long)]
    pub chunk_name: Option<String>,
    /// 8-byte double numbers (stock Lua) instead of the game's 4-byte floats
    #[arg(long)]
    pub double: bool,
}

#[derive(Args)]
pub struct Import {
    pub game_dir: PathBuf,
    /// Lua source files; each replaces the script with the same file name
    /// (`aud_utils.lua` replaces `x:\...\aud_utils.lua`)
    #[arg(required = true)]
    pub scripts: Vec<PathBuf>,
    /// Replace this script instead (file name of its source or resource id in hex);
    /// only with one input file
    #[arg(long)]
    pub resource: Option<String>,
    #[command(flatten)]
    pub mode: EditMode,
}

#[derive(Args)]
pub struct Script {
    pub game_dir: PathBuf,
    /// Level stream, e.g. `gf2/globals_global` (always loaded in the game) or
    /// a zone or mission stream
    pub stream: String,
    /// Name of the script: letters, digits and `_`
    pub name: String,
    /// Lua source [default for a new script: a template that starts and stops]
    pub text: Option<PathBuf>,
    /// Start when the level loads [default for a new script without --start-message]
    #[arg(long)]
    pub on_load: bool,
    /// Start when this message is sent
    #[arg(long)]
    pub start_message: Option<String>,
    /// Stop when this message is sent
    #[arg(long)]
    pub stop_message: Option<String>,
    #[command(flatten)]
    pub mode: EditMode,
}

#[derive(Args)]
pub struct Check {
    /// Lua 5.0 source files
    #[arg(required = true)]
    pub scripts: Vec<PathBuf>,
    /// The game: what its scripts and those of the workspace define is known too
    #[arg(long, value_name = "DIR")]
    pub game: Option<PathBuf>,
    /// The level stream the scripts are for
    #[arg(long, requires = "game")]
    pub stream: Option<String>,
    /// Workspace directory [default: <GAME>/_doctor_toolkit/workspace]
    #[arg(long, value_name = "DIR", requires = "game")]
    pub workspace_dir: Option<PathBuf>,
    /// Print what was found as JSON
    #[arg(long)]
    pub json: bool,
}

/// A `lua` resource of the game.
struct GameScript {
    stream: usize,
    stream_name: String,
    index: usize,
    id: u32,
    chunk: Chunk,
    data: Vec<u8>,
}

impl GameScript {
    fn file_name(&self) -> String {
        lua::file_name(&self.chunk.source()).to_owned()
    }
}

fn scripts(game: &GameInstance) -> Result<Vec<GameScript>> {
    let mut out = Vec::new();
    for (stream, file) in game.streams().iter().enumerate() {
        let opened = game.open_stream(stream)?;
        for (index, resource) in opened.layout().resources.iter().enumerate() {
            if resource.header.type_id != TYPE_LUA {
                continue;
            }
            let data = opened
                .resource_data(index)
                .with_context(|| format!("{} resource {index}", file.rel_path))?;
            let chunk = Chunk::parse(&data)
                .with_context(|| format!("{} resource {index}", file.rel_path))?;
            out.push(GameScript {
                stream,
                stream_name: file.rel_path.trim_end_matches(".str").to_owned(),
                index,
                id: resource.header.ids[3],
                chunk,
                data,
            });
        }
    }
    Ok(out)
}

fn read_chunk(path: &Path) -> Result<Chunk> {
    let data = fs::read(path).with_context(|| format!("cannot read {}", path.display()))?;
    Chunk::parse(&data).with_context(|| format!("{} is not a Lua 5.0 chunk", path.display()))
}

/// `lua-decompile`
pub fn decompile(args: &Decompile) -> Result<()> {
    if args.input.is_file() {
        let chunk = read_chunk(&args.input)?;
        let rt = lua::round_trip(&chunk);
        match &args.output {
            Some(path) => {
                fs::write(path, rt.text())
                    .with_context(|| format!("cannot write {}", path.display()))?;
                out!("{}: {}", path.display(), rt.comparison);
            }
            None => {
                out_text!("{}", rt.text());
                eprintln!("round trip: {}", rt.comparison);
            }
        }
        if let Some(why) = rt.problem() {
            bail!("the script cannot be restored to source exactly: {why}");
        }
        return Ok(());
    }
    let output = args
        .output
        .as_ref()
        .context("give an output directory with -o for a game")?;
    let game = GameInstance::open(&args.input)?;
    let mut counts = [0usize; 3];
    for script in scripts(&game)? {
        let rt = lua::round_trip(&script.chunk);
        let dir = output.join(&script.stream_name);
        fs::create_dir_all(&dir)?;
        let name = match script.file_name().as_str() {
            "" => format!("{:05}_lua_{:08x}.lua", script.index, script.id),
            n => n.to_owned(),
        };
        let path = dir.join(&name);
        fs::write(&path, rt.text())?;
        counts[match rt.comparison {
            Comparison::Identical => 0,
            Comparison::SameCode => 1,
            Comparison::Different(_) => 2,
        }] += 1;
        out!("{}: {}", path.display(), rt.comparison);
    }
    out!(
        "{} script(s): {} byte-identical, {} same instructions, {} different",
        counts.iter().sum::<usize>(),
        counts[0],
        counts[1],
        counts[2]
    );
    if counts[2] > 0 {
        bail!(
            "{} script(s) cannot be restored to source exactly",
            counts[2]
        );
    }
    Ok(())
}

/// `lua-compile`
pub fn compile(args: &Compile) -> Result<()> {
    let source =
        fs::read(&args.input).with_context(|| format!("cannot read {}", args.input.display()))?;
    let name = args.chunk_name.clone().unwrap_or_else(|| {
        args.input
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default()
    });
    let number_size = if args.double { 8 } else { GAME_NUMBER_SIZE };
    let chunk = lua::compile(&source, name.as_bytes(), number_size)
        .map_err(|e| anyhow::anyhow!("{}:{}: {}", args.input.display(), e.line, e.message))?;
    let output = args
        .output
        .clone()
        .unwrap_or_else(|| args.input.with_extension("luac"));
    fs::write(&output, chunk.to_bytes())
        .with_context(|| format!("cannot write {}", output.display()))?;
    out!(
        "{}: {} function(s), {} instruction(s)",
        output.display(),
        chunk.main.function_count(),
        chunk.main.instruction_count()
    );
    Ok(())
}

/// `lua-list`
pub fn list(input: &Path) -> Result<()> {
    let chunk = read_chunk(input)?;
    out!(
        "source {:?}, {}-byte numbers",
        chunk.source(),
        chunk.number_size
    );
    out_text!("{}", opcodes::listing(&chunk.main));
    Ok(())
}

/// `lua-import`
pub fn import(args: &Import) -> Result<()> {
    if args.resource.is_some() && args.scripts.len() != 1 {
        bail!("--resource takes exactly one script");
    }
    let game = GameInstance::open(&args.game_dir)?;
    let all = scripts(&game)?;
    let mut ws = workspace_cmd::open_for_edit(&game, &args.mode)?;
    let mut touched = Vec::new();
    for path in &args.scripts {
        let wanted = match &args.resource {
            Some(r) => r.clone(),
            None => path
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_default(),
        };
        let script = all
            .iter()
            .find(|s| {
                s.file_name().eq_ignore_ascii_case(&wanted)
                    || format!("{:08x}", s.id).eq_ignore_ascii_case(wanted.trim_start_matches("0x"))
            })
            .with_context(|| format!("no script `{wanted}` in the game"))?;
        let text = fs::read(path).with_context(|| format!("cannot read {}", path.display()))?;
        let chunk_name = script.chunk.main.source.clone().unwrap_or_default();
        let compiled = lua::compile(&text, &chunk_name, script.chunk.number_size)
            .map_err(|e| anyhow::anyhow!("{}:{}: {}", path.display(), e.line, e.message))?;
        let note = if compiled.to_bytes() == script.data {
            "same as the original"
        } else {
            match lua::compare(&script.chunk, &compiled) {
                Comparison::SameCode => "same code as the original, other lines",
                _ => "changed",
            }
        };
        let label = format!("Import {} ({})", script.file_name(), script.stream_name);
        let target = FileTarget::game(&game, script.stream, script.index)?;
        let saved = source::save(&game, &mut ws, &target, &text, &label)?;
        let changed = saved.changed;
        for note in saved.notes().iter().skip(1) {
            eprintln!("{}: {note}", path.display());
        }
        let had = Some(&script.chunk);
        let stream = Some(script.stream);
        for name in source::unknown_names(&game, Some(&ws), stream, &compiled, had)? {
            eprintln!("{}: {name}", path.display());
        }
        out!(
            "{} -> {} resource {} ({}): {}{}",
            path.display(),
            script.stream_name,
            script.index,
            script.file_name(),
            note,
            if changed {
                ""
            } else {
                "; the workspace already has it"
            }
        );
        if changed && !touched.contains(&script.stream_name) {
            touched.push(script.stream_name.clone());
        }
    }
    if touched.is_empty() {
        return Ok(());
    }
    workspace_cmd::finish_edit(&game, &mut ws, &args.mode, touched)
}

fn stream_of(game: &GameInstance, name: &str) -> Result<usize> {
    let n = doctor_toolkit::workspace::key::normalize_stream(name);
    game.find_stream(&n)
        .with_context(|| format!("stream `{name}` not found in {}", game.root().display()))
}

/// `lua-script`
pub fn script(args: &Script) -> Result<()> {
    let game = GameInstance::open(&args.game_dir)?;
    let stream = stream_of(&game, &args.stream)?;
    let mut ws = workspace_cmd::open_for_edit(&game, &args.mode)?;
    let start =
        (args.on_load || args.start_message.is_some() || args.stop_message.is_some()).then(|| {
            StartSettings {
                on_load: args.on_load || args.start_message.is_none(),
                message: args.start_message.clone(),
                stop_message: args.stop_message.clone(),
            }
        });
    let text = match &args.text {
        Some(path) => fs::read(path).with_context(|| format!("cannot read {}", path.display()))?,
        None => {
            let file = format!("{}.lua", args.name);
            let files = doctor_toolkit::script::deploy::files(&game, &ws, stream)?;
            if files.iter().any(|(n, ..)| n.eq_ignore_ascii_case(&file)) {
                bail!(
                    "{} has a script {file} already: give the file with its text",
                    args.stream
                );
            }
            source::template(&args.name).into_bytes()
        }
    };
    let (index, _) = game.build_index(|_| {});
    let writing = source::Writing {
        stream,
        name: &args.name,
        start: start.as_ref(),
        text: &text,
    };
    let done = source::write(&game, &index, &mut ws, &writing)?;
    out!(
        "{} {} in {}: resource {}{}",
        if done.created { "made" } else { "edited" },
        done.file,
        args.stream,
        done.key,
        if done.changed { "" } else { " (no change)" }
    );
    for note in &done.notes {
        out!("{note}");
    }
    for name in &done.unknown {
        eprintln!("{}: {name}", done.file);
    }
    if !done.changed {
        return Ok(());
    }
    workspace_cmd::finish_edit(&game, &mut ws, &args.mode, vec![done.key.stream.clone()])
}

/// `lua-check`
pub fn check(args: &Check) -> Result<()> {
    let mut globals = Globals::default();
    if let Some(dir) = &args.game {
        let game = GameInstance::open(dir)?;
        let stream = args
            .stream
            .as_deref()
            .map(|s| stream_of(&game, s))
            .transpose()?;
        let stream = stream.map(|s| game.streams()[s].stream_name());
        let ws = Workspace::for_game(&game, args.workspace_dir.as_deref())?;
        globals = Globals::of_game(&game, Some(&ws), stream.as_deref())?;
    }
    let mut chunks = Vec::new();
    for path in &args.scripts {
        let text = fs::read(path).with_context(|| format!("cannot read {}", path.display()))?;
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        let chunk = lua::compile(&text, name.as_bytes(), GAME_NUMBER_SIZE)
            .map_err(|e| anyhow::anyhow!("{}:{}: {}", path.display(), e.line, e.message))?;
        // The files know one another.
        globals.add(&chunk);
        chunks.push((path, chunk));
    }
    let mut stops = 0;
    let mut found = Vec::new();
    for (path, chunk) in &chunks {
        for name in check::unknown(chunk, &globals) {
            stops += usize::from(name.stops());
            if !args.json {
                out!("{}: {name}", path.display());
            }
            found.push(serde_json::json!({ "file": path, "found": name }));
        }
    }
    if args.json {
        out!("{}", serde_json::to_string_pretty(&found)?);
    } else if found.is_empty() {
        out!("{} script(s): every name is known", chunks.len());
    }
    if stops > 0 {
        bail!(
            "{stops} place(s) call or index what the game does not have; a script that gets there stops"
        );
    }
    Ok(())
}
