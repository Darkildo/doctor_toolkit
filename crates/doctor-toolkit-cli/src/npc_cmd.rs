//! `npc`: new characters made after those of the game. What it does is in
//! [`doctor_toolkit::npc`].

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;

use anyhow::{Context, Result, bail};
use clap::{Args, Subcommand, ValueEnum};

use doctor_toolkit::game::GameInstance;
use doctor_toolkit::npc::{
    self, BaseKind, CharacterSpec, Crew, Goods, Look, Mix, Place, Portrait, Role, Status, Text,
};
use doctor_toolkit::resource::simgroup::Guid;
use doctor_toolkit::workspace::Workspace;

use crate::level_cmd;
use crate::workspace_cmd::{self, EditMode};

#[derive(Subcommand)]
pub enum NpcCommand {
    /// List the characters a new one can be made after
    List(NpcList),
    /// Show what a character wears and what he can wear: items of his
    /// preset, slots and their variants
    Look(NpcLook),
    /// Make a character: texts, look, template, place and role (recorded in
    /// the workspace as one operation)
    ///
    /// Describe him with the options, or with `--spec FILE` in JSON (the
    /// form `--print-spec` prints). The messages and GUIDs a conversation or
    /// a mission is tied to are printed at the end.
    Create(Box<NpcCreate>),
    /// Check a character: parts, animations, texts, the stream of his place,
    /// his conversation
    Check(NpcCheck),
}

#[derive(Args)]
pub struct NpcList {
    game_dir: PathBuf,
    /// Only those whose designer name or name on screen has this text
    filter: Option<String>,
    /// Only one kind: citizen, worker, merchant, soldier, made_man, recruit,
    /// police, other
    #[arg(long)]
    kind: Option<String>,
    /// Language of the names on screen
    #[arg(long, default_value = "en")]
    language: String,
    /// Print as JSON
    #[arg(long)]
    json: bool,
    /// Workspace directory [default: <GAME_DIR>/_doctor_toolkit/workspace]
    #[arg(long, value_name = "DIR")]
    workspace_dir: Option<PathBuf>,
}

#[derive(Args)]
pub struct NpcLook {
    game_dir: PathBuf,
    /// Designer name (`NPC_CRW_0006`) or GUID of the template
    character: String,
    /// List the variants he can wear in this slot
    #[arg(long)]
    slot: Option<String>,
    /// Workspace directory [default: <GAME_DIR>/_doctor_toolkit/workspace]
    #[arg(long, value_name = "DIR")]
    workspace_dir: Option<PathBuf>,
}

#[derive(Args)]
pub struct NpcCheck {
    game_dir: PathBuf,
    /// Designer name (`NPC_CRW_SAL`) or GUID of the template
    character: String,
    /// Look for his place in this stream too (repeatable); the SimGroups the
    /// workspace changes are always looked at
    #[arg(long, value_name = "STREAM")]
    stream: Vec<String>,
    /// Print as JSON
    #[arg(long)]
    json: bool,
    /// Workspace directory [default: <GAME_DIR>/_doctor_toolkit/workspace]
    #[arg(long, value_name = "DIR")]
    workspace_dir: Option<PathBuf>,
}

#[derive(Clone, Copy, ValueEnum)]
enum RoleName {
    /// Walks about as the characters of the kind of the base do
    Passerby,
    /// Stands where he appears
    Standing,
    /// Stands and sells
    Trader,
    /// Guards the place where he appears
    Enemy,
    /// A made man the player can hire
    Crew,
}

#[derive(Args)]
pub struct NpcCreate {
    game_dir: PathBuf,
    /// The description as a JSON file instead of the options below
    #[arg(long, value_name = "FILE")]
    spec: Option<PathBuf>,
    /// Id: small letters, digits, `_`; messages and texts start with it
    #[arg(long, required_unless_present = "spec")]
    id: Option<String>,
    /// The character of the game he is made after (`npc list`)
    #[arg(long, required_unless_present = "spec")]
    base: Option<String>,
    #[arg(long, value_enum, required_unless_present = "spec")]
    role: Option<RoleName>,
    /// Name on screen [default: that of the base]
    #[arg(long)]
    name: Option<String>,
    /// Name in one language, `ru=…` (repeatable)
    #[arg(long, value_name = "CODE=TEXT", requires = "name")]
    name_lang: Vec<String>,
    /// Another item of the preset of the base (`npc look`)
    #[arg(long)]
    item: Option<String>,
    /// Clothes and head: a slot and its variant (repeatable)
    #[arg(long = "part", value_name = "SLOT=VARIANT")]
    parts: Vec<String>,
    /// Another material (repeatable): names or 8 hexadecimal digits
    #[arg(long = "material", value_name = "FROM=TO")]
    materials: Vec<String>,
    /// A new look mixed from two items of the preset
    #[arg(long, value_name = "NAME=ITEM+ITEM")]
    mix: Option<String>,
    /// Where he appears, `X,Y,Z` (Y is up)
    #[arg(long, value_name = "X,Y,Z", allow_hyphen_values = true)]
    place: Option<String>,
    /// The stream his place is in: a city (`gf2/queens`) or a zone
    #[arg(long, requires = "place")]
    stream: Option<String>,
    /// Index of the SimGroup in the stream [default: the first]
    #[arg(long, requires = "place")]
    group: Option<usize>,
    /// Turn about the vertical axis, degrees
    #[arg(
        long,
        requires = "place",
        default_value_t = 0.0,
        allow_hyphen_values = true
    )]
    heading: f32,
    /// He appears this many seconds after the stream has loaded
    #[arg(long, value_name = "SECONDS", requires = "place")]
    delay: Option<f32>,
    /// He appears by this message instead
    #[arg(long, requires = "place", conflicts_with = "delay")]
    message: Option<String>,
    /// Health [default: that of the base]
    #[arg(long)]
    health: Option<f32>,
    /// Weapon: a name (`weapon_pistol_level_01`) or a GUID
    #[arg(long)]
    weapon: Option<String>,
    /// Stream of his conversation
    #[arg(long, value_name = "STREAM")]
    dialogue: Option<String>,
    /// Pose of a standing character or a trader
    #[arg(long)]
    pose: Option<String>,
    /// What a trader sells (up to three): `weapon_pistol_level_01=300`
    #[arg(long, value_name = "ITEM=PRICE")]
    goods: Vec<String>,
    /// An enemy attacks the player at once
    #[arg(long)]
    attack: bool,
    /// Specialties of a crew member: demolition, arsonist, safe_cracker,
    /// engineer, medic, bruiser
    #[arg(long, value_delimiter = ',')]
    specialties: Vec<String>,
    /// Rank a crew member joins with: 3 soldier, 4 capo, 5 underboss
    #[arg(long, default_value_t = 3)]
    rank: i32,
    /// Weapon licence of a crew member: 1 Basic, 2 Advanced, 3 Expert
    #[arg(long, default_value_t = 1)]
    licence: u8,
    /// Biography of a crew member
    #[arg(long)]
    biography: Option<String>,
    /// Biography in one language (repeatable)
    #[arg(long, value_name = "CODE=TEXT", requires = "biography")]
    biography_lang: Vec<String>,
    /// Picture of a crew member for the menus (PNG, DDS, TGA, WebP, BMP or
    /// JPEG; shown 256 by 332) [default: the portrait of the base]
    #[arg(long, value_name = "FILE")]
    portrait: Option<PathBuf>,
    /// Another picture for the small square on the crew panel [default: the
    /// face cut from the portrait]
    #[arg(long, value_name = "FILE", requires = "portrait")]
    portrait_icon: Option<PathBuf>,
    /// A crew member joins by himself this many seconds after the start
    #[arg(long, value_name = "SECONDS")]
    join_after: Option<f32>,
    /// Print the description as JSON and make nothing
    #[arg(long)]
    print_spec: bool,
    /// Print what was made as JSON
    #[arg(long)]
    json: bool,
    #[command(flatten)]
    mode: EditMode,
}

pub fn npc(command: NpcCommand) -> Result<()> {
    match command {
        NpcCommand::List(args) => list(&args),
        NpcCommand::Look(args) => look(&args),
        NpcCommand::Create(args) => create(&args),
        NpcCommand::Check(args) => check(&args),
    }
}

fn pair(text: &str) -> Result<(String, String)> {
    let (key, value) = text
        .split_once('=')
        .with_context(|| format!("`{text}`: NAME=VALUE expected"))?;
    Ok((key.trim().to_owned(), value.trim().to_owned()))
}

fn pairs(list: &[String]) -> Result<BTreeMap<String, String>> {
    list.iter().map(|t| pair(t)).collect()
}

pub(crate) fn text(text: Option<&String>, languages: &[String]) -> Result<Option<Text>> {
    text.map(|t| {
        Ok(Text {
            text: t.clone(),
            translations: pairs(languages)?,
        })
    })
    .transpose()
}

impl NpcCreate {
    /// The description the options or the file give.
    fn description(&self) -> Result<CharacterSpec> {
        if let Some(path) = &self.spec {
            let json = std::fs::read_to_string(path)
                .with_context(|| format!("cannot read {}", path.display()))?;
            return serde_json::from_str(&json)
                .with_context(|| format!("{} is not a description", path.display()));
        }
        let (Some(id), Some(base), Some(role)) = (&self.id, &self.base, self.role) else {
            bail!("give --id, --base and --role, or --spec");
        };
        let role = match role {
            RoleName::Passerby => Role::Passerby {},
            RoleName::Standing => Role::Standing {
                pose: self.pose.clone(),
            },
            RoleName::Trader => Role::Trader {
                pose: self.pose.clone(),
                goods: self
                    .goods
                    .iter()
                    .map(|g| {
                        let (item, price) = pair(g)?;
                        let price = price
                            .parse()
                            .with_context(|| format!("`{price}` is not a price"))?;
                        Ok(Goods { item, price })
                    })
                    .collect::<Result<_>>()?,
            },
            RoleName::Enemy => Role::Enemy {
                attack: self.attack,
            },
            RoleName::Crew => Role::Crew(Crew {
                specialties: self.specialties.clone(),
                rank: self.rank,
                licence: self.licence,
                biography: text(self.biography.as_ref(), &self.biography_lang)?,
                portrait: self.portrait.clone().map(|image| Portrait {
                    image,
                    icon: self.portrait_icon.clone(),
                }),
                join_after: self.join_after,
            }),
        };
        let mix = self
            .mix
            .as_deref()
            .map(|m| {
                let (name, items) = pair(m)?;
                let (first, second) = items
                    .split_once('+')
                    .with_context(|| format!("`{m}`: NAME=ITEM+ITEM expected"))?;
                Ok::<_, anyhow::Error>(Mix {
                    name,
                    first: first.trim().to_owned(),
                    second: second.trim().to_owned(),
                })
            })
            .transpose()?;
        let place = self
            .place
            .as_deref()
            .map(|p| {
                Ok::<_, anyhow::Error>(Place {
                    stream: self
                        .stream
                        .clone()
                        .context("name the stream of the place: --stream gf2/queens")?,
                    group: self.group,
                    position: level_cmd::parse_floats(p)?,
                    heading: self.heading,
                    delay: self.delay,
                    message: self.message.clone(),
                })
            })
            .transpose()?;
        Ok(CharacterSpec {
            id: id.clone(),
            base: base.clone(),
            name: text(self.name.as_ref(), &self.name_lang)?,
            look: Look {
                item: self.item.clone(),
                parts: pairs(&self.parts)?,
                materials: pairs(&self.materials)?,
                mix,
            },
            role,
            place,
            health: self.health,
            weapon: self.weapon.clone(),
            dialogue: self.dialogue.clone(),
        })
    }
}

fn create(args: &NpcCreate) -> Result<()> {
    let spec = args.description()?;
    spec.validate()?;
    if args.print_spec {
        out!("{}", serde_json::to_string_pretty(&spec)?);
        return Ok(());
    }
    let game = GameInstance::open(&args.game_dir)?;
    let mut ws = workspace_cmd::open_for_edit(&game, &args.mode)?;
    let (index, _) = game.build_index(|_| {});
    let taken = level_cmd::all_guids(&game, &index);
    let made = npc::create(&game, &index, &mut ws, &spec, &|g: &Guid| taken.contains(g))?;
    if args.json {
        out!("{}", serde_json::to_string_pretty(&made)?);
    } else {
        out!(
            "made {} ({}): look {}{}",
            made.designer_name,
            spec.role.slug(),
            made.set,
            made.item
                .as_ref()
                .map_or_else(String::new, |i| format!("/{i}"))
        );
        for o in &made.objects {
            out!("  {} object {}: {} {}", o.stream, o.object, o.class, o.guid);
        }
        let a = &made.anchors;
        for (what, message) in [
            ("appears by", &a.appear),
            ("sent when he has appeared", &a.appeared),
            ("message of his death", &a.died),
            ("joins the family by", &a.join),
        ] {
            if let Some(message) = message {
                out!("  {what}: {message}");
            }
        }
        for message in &a.outcomes {
            out!("  sells by: {message}");
        }
        for note in &made.notes {
            out!("note: {note}");
        }
    }
    let mut streams: Vec<String> = ws.changes().map(|c| c.key.stream.clone()).collect();
    streams.sort_unstable();
    streams.dedup();
    if args.json && !args.mode.direct {
        return Ok(());
    }
    workspace_cmd::finish_edit(&game, &mut ws, &args.mode, streams)
}

fn list(args: &NpcList) -> Result<()> {
    let kind = args
        .kind
        .as_deref()
        .map(|k| {
            BaseKind::ALL
                .into_iter()
                .find(|b| b.slug() == k)
                .with_context(|| {
                    let all = BaseKind::ALL.map(BaseKind::slug).join(", ");
                    format!("unknown kind `{k}`: one of {all}")
                })
        })
        .transpose()?;
    let game = GameInstance::open(&args.game_dir)?;
    let ws = Workspace::for_game(&game, args.workspace_dir.as_deref())?;
    let (index, _) = game.build_index(|_| {});
    let mut bases = npc::bases(&game, &index, &ws, &args.language)?;
    let filter = args.filter.as_deref().unwrap_or("").to_lowercase();
    bases.retain(|b| {
        kind.is_none_or(|k| b.kind == k)
            && (b.designer_name.to_lowercase().contains(&filter)
                || b.name
                    .as_ref()
                    .is_some_and(|n| n.to_lowercase().contains(&filter)))
    });
    if args.json {
        out!("{}", serde_json::to_string_pretty(&bases)?);
        return Ok(());
    }
    for b in &bases {
        out!(
            "{:<16} {:<9} {:<28} health {:<6} look {}{}",
            b.designer_name,
            b.kind.slug(),
            b.name.as_deref().unwrap_or("-"),
            b.health,
            b.set,
            b.item
                .as_ref()
                .map_or_else(String::new, |i| format!("/{i}"))
        );
    }
    out!("{} character(s)", bases.len());
    Ok(())
}

fn look(args: &NpcLook) -> Result<()> {
    let game = GameInstance::open(&args.game_dir)?;
    let ws = Workspace::for_game(&game, args.workspace_dir.as_deref())?;
    let (index, _) = game.build_index(|_| {});
    let a = npc::appearance_of(&game, &index, &ws, &args.character)?;
    if let Some(name) = &args.slot {
        let slot = a.db.slot_index(name).with_context(|| {
            let slots = a.db.slots.join(", ");
            format!("no slot `{name}`: one of {slots}")
        })?;
        for variant in a.variants(slot) {
            out!("{variant}");
        }
        return Ok(());
    }
    out!(
        "set {} of the parts database {}",
        a.db.sets[a.set].name,
        a.db.name
    );
    if let Some(preset) = a.preset {
        out!(
            "preset {}, he wears {}: {}",
            a.db.presets[preset].name,
            a.item.as_deref().unwrap_or("the first"),
            a.items().join(", ")
        );
    }
    for (slot, worn) in a.worn() {
        out!(
            "slot {}: {} (of {}, --slot lists them)",
            a.db.slots[slot],
            worn.join(", "),
            a.variants(slot).len()
        );
    }
    Ok(())
}

fn check(args: &NpcCheck) -> Result<()> {
    let game = Arc::new(GameInstance::open(&args.game_dir)?);
    let ws = Workspace::for_game(&game, args.workspace_dir.as_deref())?;
    let (index, _) = game.build_index(|_| {});
    let checked = npc::check(&game, &index, &ws, &args.character, &args.stream)?;
    if args.json {
        out!("{}", serde_json::to_string_pretty(&checked)?);
    } else {
        out!("{} {{{}}}", checked.designer_name, checked.template);
        for item in &checked.items {
            let status = match item.status {
                Status::Ok => "ok",
                Status::Problem => "PROBLEM",
                Status::NotChecked => "not checked",
            };
            out!("  {:<12} {status}: {}", item.what, item.text);
        }
    }
    if !checked.ok {
        bail!("the character has problems");
    }
    Ok(())
}
