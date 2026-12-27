//! New characters: a passer-by, a trader, an armed enemy or a made man of
//! the player's family, made after a character of the game.
//!
//! A character of the game is two objects of `gf2/globals_global`: a
//! `CommonNPC` template (name, look, health, weapon, family) and a `SimNpc`
//! that points at it. He stands in the world when a `SpecificNpcRequester`
//! asks for the `SimNpc` and a `SpawnPoint` gives the place; what he does
//! there is set by objects that listen to the message of the spawn point.
//! [`create`] makes copies and new objects of these classes from a
//! [`CharacterSpec`] as one undoable operation, [`check`] looks at the
//! result. What of it was seen in the game and what is only read from its
//! data: `docs/analysis/new-characters.md`.
//!
//! The conversation and the mission of a character are other work: the
//! messages and GUIDs they are tied to are in [`Created::anchors`].

pub(crate) mod check;
pub(crate) mod create;
pub mod families;
mod look;
mod portrait;
mod talk;
#[cfg(test)]
mod tests;

pub use check::{CheckItem, Checked, Status, check};
pub use create::{Anchors, Created, MadeObject, create};
pub use look::{Appearance, appearance, appearance_of};
#[cfg(feature = "walk")]
pub(crate) use talk::near_zones;
pub use talk::{Obstacle, obstacles};

use std::collections::BTreeMap;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::game::{GameInstance, ResourceIndex};
use crate::level::{Location, TYPE_SIMGROUP, edit};
use crate::resource::lh2::StringTable;
use crate::resource::simgroup::{Guid, Object, SimGroup, Value};
use crate::workspace::Workspace;
use crate::{Error, Result, text};

/// The stream that holds the templates; the game keeps it loaded.
pub const GLOBALS: &str = "gf2/globals_global";
/// GUID of the player's character in the game's data.
pub const PLAYER: &str = "04bdc758713a65b141545a3032373358";
/// `Item` "Health Pack" of the globals.
pub const HEALTH_PACK: &str = "d7aec75838d199bf41545a3032373358";
/// `Item` "Cash" of the globals, the pattern of a trader's bill.
pub(crate) const CASH: &str = "0a7bc858246aab3e41545a3032373358";
/// Longest id: messages and texts are made of it.
const MAX_ID: usize = 32;

/// A new character.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct CharacterSpec {
    /// Id of the character: small letters, digits and `_`, starting with a
    /// letter. Every message, text and name made for him starts with it.
    pub id: String,
    /// The character of the game he is made after: its designer name
    /// (`NPC_CRW_0006`) or the GUID of its template.
    pub base: String,
    /// Name shown in the game [default: that of the base].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<Text>,
    #[serde(default, skip_serializing_if = "Look::is_default")]
    pub look: Look,
    pub role: Role,
    /// Where he appears. Without it only the character is made, and nothing
    /// puts him into the world.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub place: Option<Place>,
    /// Health [default: that of the base].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub health: Option<f32>,
    /// The weapon he carries: a name (`weapon_pistol_level_01`) or the GUID
    /// of a `Gun` [default: that of the base].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub weapon: Option<String>,
    /// Stream of his conversation (`gf2/globalfolder/dlg/…`) [default: that
    /// of the base].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dialogue: Option<String>,
}

/// A text in the languages of the game.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct Text {
    /// Text for the languages without a translation.
    pub text: String,
    /// Language code → text (`{"ru": "…"}`).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub translations: BTreeMap<String, String>,
}

/// What of the look differs from the base.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields, default)]
pub struct Look {
    /// Another item of the appearance preset of the base (`miami`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub item: Option<String>,
    /// Slot → variant, clothes and heads of the parts database. The
    /// character gets a set of his own.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub parts: BTreeMap<String, String>,
    /// Material → material drawn instead: names or hashes of 8 hexadecimal
    /// digits.
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub materials: BTreeMap<String, String>,
    /// A new item mixed from two items of the preset.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mix: Option<Mix>,
}

impl Look {
    pub fn is_default(&self) -> bool {
        *self == Self::default()
    }
}

/// A new item of an appearance preset: the materials of `first`, every
/// second one taken from `second`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct Mix {
    /// Name of the new item.
    pub name: String,
    pub first: String,
    pub second: String,
}

/// What the character does.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Role {
    /// Walks about as the characters of the base's kind do.
    Passerby {},
    /// Stands where he appears.
    Standing {
        /// Pose: a name of the `InterestingObject` poses ([`POSES`])
        /// [default: `ambient_smoke`].
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pose: Option<String>,
    },
    /// Stands and sells: each of the goods is one outcome of his
    /// conversation, which is made separately.
    Trader {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pose: Option<String>,
        /// One to three goods, in the order of the outcomes.
        goods: Vec<Goods>,
    },
    /// Guards the place where he appears.
    Enemy {
        /// Attacks the player as soon as he appears; otherwise he fights by
        /// the rules of his family.
        #[serde(default)]
        attack: bool,
    },
    /// A made man the player can hire.
    Crew(Crew),
}

impl Role {
    pub fn slug(&self) -> &'static str {
        match self {
            Self::Passerby {} => "passerby",
            Self::Standing { .. } => "standing",
            Self::Trader { .. } => "trader",
            Self::Enemy { .. } => "enemy",
            Self::Crew(_) => "crew",
        }
    }
}

/// Something a trader sells.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct Goods {
    /// A weapon name (`weapon_pistol_level_01`), `health_pack`, or the GUID
    /// of an `Item` or a `Gun`.
    pub item: String,
    /// Price in dollars. The game does not check that the player has them:
    /// it takes what there is.
    pub price: u32,
}

/// The part of a [`CharacterSpec`] only a made man has.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct Crew {
    /// Of `demolition`, `arsonist`, `safe_cracker`, `engineer`, `medic`,
    /// `bruiser`.
    pub specialties: Vec<String>,
    /// Rank he gets by the message `<id>_join`: 3 soldier, 4 capo, 5
    /// underboss.
    #[serde(default = "default_rank")]
    pub rank: i32,
    /// Weapon licence he comes with: 1 Basic, 2 Advanced, 3 Expert.
    #[serde(default = "default_licence")]
    pub licence: u8,
    /// Biography in the family menu.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub biography: Option<Text>,
    /// Picture of his own for the menus [default: the portrait of the base].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub portrait: Option<Portrait>,
    /// Seconds after the start of the game when `<id>_join` is sent by
    /// itself [default: nobody sends it].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub join_after: Option<f32>,
}

/// The picture of a crew member in the family tree and on the crew panel.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct Portrait {
    /// A picture file (an absolute path): PNG, DDS, TGA, WebP, BMP or JPEG.
    /// It is shown 256 by 332: a picture of other proportions is cut.
    pub image: PathBuf,
    /// Another one for the small square on the crew panel [default: the
    /// face cut from `image`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon: Option<PathBuf>,
}

fn default_rank() -> i32 {
    3
}

fn default_licence() -> u8 {
    1
}

/// Where and when a character appears.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct Place {
    /// The stream whose SimGroup gets the objects: he can appear while it is
    /// loaded (`gf2/queens` for all of New York, or the zone of the place).
    pub stream: String,
    /// Index of the SimGroup in the stream [default: the first one].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub group: Option<usize>,
    /// `[x, y, z]`, Y up: the point under his feet.
    pub position: [f32; 3],
    /// Turn about the vertical axis, degrees: 0 looks along +Z, 90 along +X.
    #[serde(default)]
    pub heading: f32,
    /// Seconds after the stream has loaded [default: at once].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub delay: Option<f32>,
    /// He appears by this message instead (of a mission, a trigger).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
}

/// Poses the game gives standing characters with an `InterestingObject`
/// switched on by the message of their spawn point.
pub const POSES: [&str; 8] = [
    "ambient_smoke",
    "ambient_guard",
    "ambient_talk",
    "ambient_idle_npc",
    "ambient_watch_nervous",
    "ambient_inspect_clipboard",
    "socialize_passive",
    "socialize_active",
];

/// Specialties of a made man and their bits in `NPCCrewComponent.0`, with
/// the message the game sends when he is hired.
pub const SPECIALTIES: [(&str, i32, &str); 6] = [
    ("demolition", 0x04, "iMsgRecruitedDemolitions"),
    ("arsonist", 0x08, "iMsgRecruitedArsonist"),
    ("safe_cracker", 0x10, "iMsgRecruitedSafecracker"),
    ("engineer", 0x20, "iMsgRecruitedEngineer"),
    ("medic", 0x40, "iMsgRecruitedMedic"),
    ("bruiser", 0x80, "iMsgRecruitedBruiser"),
];

/// Encode the same three attributes for both a new and an existing recruit.
/// Unknown bits in the crew and SimNpc words belong to the game.
fn crew_values(word: u32, flags: u32, mask: u32, licence: u8) -> Result<(u32, &'static str, u32)> {
    if mask == 0 || mask & !0xFC != 0 {
        return Err(bad("a recruit needs at least one valid specialty"));
    }
    if !(1..=3).contains(&licence) {
        return Err(bad("weapon licence must be 1, 2 or 3"));
    }
    let hired = SPECIALTIES
        .iter()
        .find(|(_, bit, _)| *bit as u32 == mask)
        .map_or("", |(_, _, message)| *message);
    Ok((
        word & !0xFC | mask,
        hired,
        flags & !0x18 | (u32::from(licence) - 1) << 3,
    ))
}

fn bad(message: impl Into<String>) -> Error {
    Error::InvalidArgument(message.into())
}

impl CharacterSpec {
    /// What is wrong with the description by itself, without the game.
    pub fn validate(&self) -> Result<()> {
        if self.place.is_none() && !matches!(self.role, Role::Crew(_)) {
            return Err(bad(
                "say where he appears (`place`): only a crew member can do without, he joins by a message",
            ));
        }
        self.validate_parts()
    }

    /// [`Self::validate`] of a character something else puts into the world.
    fn validate_parts(&self) -> Result<()> {
        let id = &self.id;
        if !text::valid_name(id) || id.len() > MAX_ID || id.bytes().any(|c| c.is_ascii_uppercase())
        {
            return Err(bad(format!(
                "`{id}` is not an id: small letters, digits and _, starting with a letter, up to {MAX_ID}"
            )));
        }
        for (what, text) in [
            ("name", self.name.as_ref()),
            ("biography", self.crew().and_then(|c| c.biography.as_ref())),
        ] {
            if text.is_some_and(|t| t.text.trim().is_empty()) {
                return Err(bad(format!("the {what} is empty")));
            }
        }
        if self.health.is_some_and(|h| !h.is_finite() || h <= 0.0) {
            return Err(bad("health must be more than 0"));
        }
        if let Some(place) = &self.place {
            if place.position.iter().any(|c| !c.is_finite()) || !place.heading.is_finite() {
                return Err(bad("the place is not a finite point"));
            }
            if place.delay.is_some() && place.message.is_some() {
                return Err(bad("give a delay or a message, not both"));
            }
            if place.delay.is_some_and(|d| !d.is_finite() || d < 0.0) {
                return Err(bad("the delay must be 0 or more seconds"));
            }
            if place.message.as_ref().is_some_and(|m| m.trim().is_empty()) {
                return Err(bad("the message is empty"));
            }
        }
        match &self.role {
            Role::Trader { goods, .. } => {
                if goods.is_empty() || goods.len() > 3 {
                    return Err(bad(
                        "a trader has one to three goods: a conversation has three outcomes",
                    ));
                }
                if goods.iter().any(|g| i32::try_from(g.price).is_err()) {
                    return Err(bad("a price is too high"));
                }
            }
            Role::Crew(crew) => {
                crew.mask()?;
                if !(3..=5).contains(&crew.rank) {
                    return Err(bad("rank is 3 (soldier), 4 (capo) or 5 (underboss)"));
                }
                if !(1..=3).contains(&crew.licence) {
                    return Err(bad("licence is 1 (Basic), 2 (Advanced) or 3 (Expert)"));
                }
                if crew.join_after.is_some_and(|d| !d.is_finite() || d < 0.0) {
                    return Err(bad("`join_after` must be 0 or more seconds"));
                }
            }
            _ => {}
        }
        if self.look.mix.is_some()
            && (self.look.item.is_some()
                || !self.look.materials.is_empty()
                || !self.look.parts.is_empty())
        {
            return Err(bad(
                "a mixed look is a whole look: leave out the item, the parts and the materials",
            ));
        }
        Ok(())
    }

    /// Whether the player is meant to talk to him: he sells or has a
    /// conversation of his own.
    pub fn talks(&self) -> bool {
        matches!(self.role, Role::Trader { .. })
            || self.dialogue.as_ref().is_some_and(|d| !d.trim().is_empty())
    }

    pub fn crew(&self) -> Option<&Crew> {
        match &self.role {
            Role::Crew(crew) => Some(crew),
            _ => None,
        }
    }
}

impl Crew {
    /// The bits of the specialties.
    pub fn mask(&self) -> Result<i32> {
        let mut mask = 0;
        for name in &self.specialties {
            let (_, bit, _) = SPECIALTIES
                .iter()
                .find(|(n, ..)| n == name)
                .ok_or_else(|| {
                    bad(format!(
                        "unknown specialty `{name}`: one of {}",
                        SPECIALTIES.map(|(n, ..)| n).join(", ")
                    ))
                })?;
            mask |= bit;
        }
        if mask == 0 {
            return Err(bad("a crew member has at least one specialty"));
        }
        Ok(mask)
    }
}

// ------------------------------------------------------------ the game's

/// Class hashes of the packets used here.
pub(crate) mod class {
    use crate::hash::sdbm;

    macro_rules! classes {
        ($($name:ident = $text:literal),* $(,)?) => {
            $(pub const $name: u32 = sdbm($text);)*
        };
    }

    classes! {
        COMMON_NPC = b"commonnpc",
        SIM_NPC = b"simnpc",
        NPC = b"npc",
        SENTIENT = b"sentient",
        PARTED = b"partedanimated",
        ANIMATED = b"animated",
        CREW = b"npccrewcomponent",
        HEALTH = b"standarddamagecomponent",
        ITEM = b"item",
        GUN = b"gun",
        MEMBER = b"addplayerfamilymember",
        REQUESTER = b"specificnpcrequester",
        SPAWN = b"spawnpoint",
        AUTO = b"triggerauto",
        SETTINGS = b"changenpcsettings",
        INTEREST = b"interestingobject",
        INTEREST_RELAY = b"interestingobjectrelay",
        GUARD = b"guardrelay",
        COMBAT = b"combatrelay",
        GIVE = b"giveitemrelay",
        RELAY = b"attributerelay",
        EVENT = b"eventadaptor",
        MONEY = b"moneyadaptor",
        FUNC_SPAWN = b"funcspawn",
        CAR = b"aicarbehavior",
        CAR_BODY = b"whiteboxcar",
        CAR_DAMAGE = b"vehicledamagecomponent",
    }
}

pub(crate) fn string<'a>(g: &'a SimGroup, o: &'a Object, c: u32, i: u16) -> Option<&'a str> {
    match g.attr(o, c, i) {
        Some(Value::String(s)) if !s.is_empty() => Some(s),
        _ => None,
    }
}

pub(crate) fn guid(g: &SimGroup, o: &Object, c: u32, i: u16) -> Option<Guid> {
    match g.attr(o, c, i) {
        Some(Value::Guid(v)) if !v.is_nil() => Some(*v),
        _ => None,
    }
}

/// The stored word of a scalar attribute, whatever kind it is read as.
pub(crate) fn word(g: &SimGroup, o: &Object, c: u32, i: u16) -> Option<u32> {
    match g.attr(o, c, i) {
        Some(Value::Int(v)) => Some(*v as u32),
        Some(Value::Hash(v)) => Some(v.0),
        Some(Value::Float(v)) => Some(v.to_bits()),
        _ => None,
    }
}

/// What the designers' name of a character says about him.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum BaseKind {
    /// `NPC_LWD_*`: people of the street.
    Citizen,
    /// `NPC_WRK_*`: workers of the venues.
    Worker,
    /// `NPC_MER_*`: merchants.
    Merchant,
    /// `NPC_C??_*`: soldiers of a family.
    Soldier,
    /// `NPC_R??_*`: made men of a family.
    MadeMan,
    /// `NPC_CRW_*`: recruits of the player's family.
    Recruit,
    /// `NPC_PO?_*`: the police.
    Police,
    Other,
}

impl BaseKind {
    pub const ALL: [Self; 8] = [
        Self::Citizen,
        Self::Worker,
        Self::Merchant,
        Self::Soldier,
        Self::MadeMan,
        Self::Recruit,
        Self::Police,
        Self::Other,
    ];

    pub fn of(name: &str) -> Self {
        let upper = name.to_ascii_uppercase();
        let mut parts = upper.split('_');
        match (parts.next(), parts.next()) {
            (Some("NPC"), Some(code)) => match code {
                "LWD" => Self::Citizen,
                "WRK" => Self::Worker,
                "MER" => Self::Merchant,
                "CRW" => Self::Recruit,
                "COM" => Self::Other,
                c if c.starts_with("PO") => Self::Police,
                c if c.starts_with('C') => Self::Soldier,
                c if c.starts_with('R') => Self::MadeMan,
                _ => Self::Other,
            },
            _ => Self::Other,
        }
    }

    pub fn slug(self) -> &'static str {
        match self {
            Self::Citizen => "citizen",
            Self::Worker => "worker",
            Self::Merchant => "merchant",
            Self::Soldier => "soldier",
            Self::MadeMan => "made_man",
            Self::Recruit => "recruit",
            Self::Police => "police",
            Self::Other => "other",
        }
    }
}

/// A character a new one can be made after.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Base {
    /// Designer name (`NPC.2`).
    pub designer_name: String,
    pub guid: Guid,
    pub kind: BaseKind,
    /// Name on screen in the language asked for.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// Hash of the family (`Sentient.2`).
    pub family: u32,
    pub health: f32,
    /// GUID of the `Gun` he carries (`CommonNPC.1`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub weapon: Option<Guid>,
    /// Set of the parts database, preset and item of his look.
    pub set: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub preset: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub item: Option<String>,
}

/// The SimGroups of the globals as the workspace has them.
pub(crate) fn global_groups(
    game: &GameInstance,
    ws: &Workspace,
) -> Result<Vec<(Location, SimGroup)>> {
    let stream = game.find_stream(GLOBALS).ok_or_else(|| {
        bad(format!(
            "the game has no stream {GLOBALS}, where its characters are"
        ))
    })?;
    let file = game.open_stream(stream)?;
    let mut out = Vec::new();
    for (resource, entry) in file.layout().resources.iter().enumerate() {
        if entry.header.type_id == TYPE_SIMGROUP {
            let at = Location { stream, resource };
            out.push((at, edit::current_group(game, ws, at)?));
        }
    }
    Ok(out)
}

/// The characters a new one can be made after: the `CommonNPC` templates of
/// the globals with a `SimNpc`, by designer name; those the workspace made
/// are among them. Names are read in `language` (`en`).
pub fn bases(
    game: &GameInstance,
    index: &ResourceIndex,
    ws: &Workspace,
    language: &str,
) -> Result<Vec<Base>> {
    let names = names_in(game, index, ws, language);
    let mut out = Vec::new();
    for (_, g) in global_groups(game, ws)? {
        let with_sim: std::collections::HashSet<Guid> = g
            .objects
            .iter()
            .filter(|o| o.class == class::SIM_NPC)
            .filter_map(|o| guid(&g, o, class::SIM_NPC, 1))
            .collect();
        for o in &g.objects {
            if o.class != class::COMMON_NPC || !with_sim.contains(&o.guid) {
                continue;
            }
            let Some(designer_name) = string(&g, o, class::NPC, 2) else {
                continue;
            };
            out.push(Base {
                designer_name: designer_name.to_owned(),
                guid: o.guid,
                kind: BaseKind::of(designer_name),
                name: names.as_ref().and_then(|(table, column)| {
                    let k = table.find(word(&g, o, class::NPC, 18)?)?;
                    let name = table.strings.get(*column)?.get(k)?;
                    (!name.is_empty()).then(|| name.clone())
                }),
                family: word(&g, o, class::SENTIENT, 2).unwrap_or(0),
                health: f32::from_bits(word(&g, o, class::HEALTH, 0).unwrap_or(0)),
                weapon: guid(&g, o, class::COMMON_NPC, 1),
                set: string(&g, o, class::PARTED, 2).unwrap_or("").to_owned(),
                preset: string(&g, o, class::PARTED, 0).map(str::to_owned),
                item: string(&g, o, class::PARTED, 1).map(str::to_owned),
            });
        }
    }
    out.sort_by(|a, b| a.designer_name.cmp(&b.designer_name));
    Ok(out)
}

/// The string table that has `language`, and its column there.
fn names_in(
    game: &GameInstance,
    index: &ResourceIndex,
    ws: &Workspace,
    language: &str,
) -> Option<(StringTable, usize)> {
    let tables = text::language_tables(game, index).ok()?;
    let mut first = None;
    for t in &tables {
        let Some(table) = ws
            .current_data(game, t.stream, t.resource)
            .ok()
            .and_then(|d| StringTable::parse(&d).ok())
        else {
            continue;
        };
        let column = match &t.language {
            Some(code) if code.eq_ignore_ascii_case(language) => Some(0),
            _ => table
                .languages
                .iter()
                .position(|l| l.eq_ignore_ascii_case(language)),
        };
        if let Some(column) = column {
            return Some((table, column));
        }
        first.get_or_insert((table, 0));
    }
    first
}

/// The template `name` (designer name or GUID) and its `SimNpc` among the
/// SimGroups of the globals: `(group, template, SimNpc)`.
pub(crate) fn find_character(
    groups: &[(Location, SimGroup)],
    name: &str,
) -> Result<(usize, usize, usize)> {
    let wanted = name.trim();
    let mut lonely = false;
    for (k, (_, g)) in groups.iter().enumerate() {
        for (i, o) in g.objects.iter().enumerate() {
            let is = o.class == class::COMMON_NPC
                && (string(g, o, class::NPC, 2).is_some_and(|n| n.eq_ignore_ascii_case(wanted))
                    || o.guid.to_string().eq_ignore_ascii_case(wanted));
            if !is {
                continue;
            }
            let sim = g.objects.iter().position(|s| {
                s.class == class::SIM_NPC && guid(g, s, class::SIM_NPC, 1) == Some(o.guid)
            });
            match sim {
                Some(sim) => return Ok((k, i, sim)),
                None => lonely = true,
            }
        }
    }
    Err(bad(if lonely {
        format!("the character `{wanted}` has no SimNpc in {GLOBALS}, so nothing can call him")
    } else {
        format!(
            "no character `{wanted}` in {GLOBALS}: give a designer name (NPC_CRW_0006) or the GUID of a template"
        )
    }))
}

/// Name of the text with a character's name: `name_` and the designer name.
pub(crate) fn name_text(designer_name: &str) -> String {
    format!("name_{}", designer_name.to_ascii_lowercase())
}

/// The object GUID of an item: a weapon name, `health_pack` or 32 digits.
pub(crate) fn find_item(
    groups: &[(Location, SimGroup)],
    text: &str,
    only_guns: bool,
) -> Result<Guid> {
    let wanted = text.trim();
    let (named, by_name) = if wanted.eq_ignore_ascii_case("health_pack") {
        (Some(HEALTH_PACK.parse::<Guid>()?), false)
    } else if wanted.len() == 32 && wanted.bytes().all(|c| c.is_ascii_hexdigit()) {
        (Some(wanted.parse::<Guid>()?), false)
    } else {
        // The game has several guns of one name; the parameters name those
        // the shops and the characters use.
        let known = crate::tunables::gf2()
            .iter()
            .find_map(|t| {
                let k = t
                    .object_names
                    .iter()
                    .position(|n| n.eq_ignore_ascii_case(wanted))?;
                t.objects.get(k)
            })
            .and_then(|g| g.parse::<Guid>().ok());
        (known, true)
    };
    for (_, g) in groups {
        for o in &g.objects {
            let is_gun = o.class == class::GUN;
            if !(is_gun || !only_guns && o.class == class::ITEM) {
                continue;
            }
            let found = match named {
                Some(id) => o.guid == id,
                None => {
                    by_name
                        && string(g, o, class::ITEM, 0)
                            .is_some_and(|n| n.eq_ignore_ascii_case(wanted))
                }
            };
            if found {
                return Ok(o.guid);
            }
        }
    }
    Err(bad(format!(
        "no {} `{wanted}` in {GLOBALS}",
        if only_guns { "gun" } else { "item" }
    )))
}

/// Names of the weapons a character can get: those the list of game
/// parameters names.
pub fn weapons() -> Vec<&'static str> {
    let mut out: Vec<&str> = crate::tunables::gf2()
        .iter()
        .filter(|t| t.class == class::GUN)
        .flat_map(|t| &t.object_names)
        .map(String::as_str)
        .collect();
    out.sort_unstable();
    out.dedup();
    out
}

/// Codes of the languages the texts of the game are in, as
/// [`Text::translations`] names them.
pub fn languages(game: &GameInstance, index: &ResourceIndex) -> Result<Vec<String>> {
    let mut out: Vec<String> = Vec::new();
    for t in text::language_tables(game, index)? {
        let codes = match t.language {
            Some(code) => vec![code],
            None => {
                let data = game.open_stream(t.stream)?.resource_data(t.resource)?;
                StringTable::parse(&data)?.languages
            }
        };
        for code in codes {
            if !out.iter().any(|c| c.eq_ignore_ascii_case(&code)) {
                out.push(code);
            }
        }
    }
    Ok(out)
}

/// Hash of a material given by name or as 8 hexadecimal digits.
pub(crate) fn material_hash(text: &str) -> u32 {
    let t = text.trim();
    match u32::from_str_radix(t, 16) {
        Ok(h) if t.len() == 8 => h,
        _ => crate::hash::crc32(t.to_ascii_lowercase().as_bytes()),
    }
}
