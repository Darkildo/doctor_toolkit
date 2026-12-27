//! Making a character: the texts, the look, the template with its `SimNpc`
//! and the objects that put him into the world, as one undoable operation.

use serde::Serialize;

use super::{
    BaseKind, CASH, CharacterSpec, Crew, GLOBALS, PLAYER, POSES, Place, Role, Text, bad, class,
    find_character, find_item, global_groups, look, name_text, portrait, string, word,
};
use crate::Result;
use crate::game::{GameInstance, ResourceIndex};
use crate::hash::string_id;
use crate::level::edit::{self, GroupAt};
use crate::level::{Location, TYPE_SIMGROUP};
use crate::logic_graph::LogicSchema;
use crate::resource::simgroup::{CLASS_SYSTEM_COMMANDS, Guid, Hash32, SimGroup, Value};
use crate::resource::simgroup_edit::Transform;
use crate::text::{self, NewString};
use crate::workspace::Workspace;
use crate::workspace::key::normalize_stream;

/// An object made for a character.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct MadeObject {
    pub stream: String,
    /// Index of the object in its SimGroup.
    pub object: usize,
    pub class: &'static str,
    pub guid: Guid,
}

/// What a conversation, a mission or a script is tied to.
#[derive(Debug, Clone, PartialEq, Serialize, Default)]
pub struct Anchors {
    /// GUIDs of the template (`CommonNPC`) and of the `SimNpc`; objects of
    /// a mission name a character by the `SimNpc`.
    pub template: String,
    pub sim_npc: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub spawn_point: Option<String>,
    /// Message that makes him appear; none when he appears with his stream.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub appear: Option<String>,
    /// Sent when he has appeared, with him in the data.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub appeared: Option<String>,
    /// Set as the message of his death (`ChangeNPCSettings.15`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub died: Option<String>,
    /// Sent by the three outcomes of his conversation (its "variables" 0x23,
    /// 0x27 and 0x24): a trader sells the goods of that place.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub outcomes: Vec<String>,
    /// Message that makes him a member of the family at once.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub join: Option<String>,
}

/// What [`create`] made.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Created {
    pub id: String,
    /// `NPC.2` of the template: [`super::check`] finds him by it.
    pub designer_name: String,
    /// Set, preset and item of his look.
    pub set: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub preset: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub item: Option<String>,
    pub anchors: Anchors,
    /// Names of the added texts.
    pub texts: Vec<String>,
    pub objects: Vec<MadeObject>,
    /// What to know or to do next.
    pub notes: Vec<String>,
}

/// A SimGroup that gets new objects.
struct Target<'a> {
    at: GroupAt,
    stream: String,
    group: SimGroup,
    id: &'a str,
    taken: &'a dyn Fn(&Guid) -> bool,
}

impl Target<'_> {
    fn guid(&self, ws: &Workspace) -> Guid {
        let seed = format!(
            "{}/npc/{}/{}",
            self.stream,
            self.id,
            self.group.objects.len()
        );
        edit::new_guid(ws, &self.group, &seed, self.taken)
    }

    fn made(&self, object: usize) -> MadeObject {
        let o = &self.group.objects[object];
        MadeObject {
            stream: self.stream.clone(),
            object,
            class: o.class_name().unwrap_or("?"),
            guid: o.guid,
        }
    }

    /// A new object of `class` with the values `attrs`: `(packet class,
    /// attribute, value)`.
    fn add(
        &mut self,
        ws: &Workspace,
        class: u32,
        attrs: Vec<(u32, u16, Value)>,
    ) -> Result<MadeObject> {
        let layout = LogicSchema::gf2()
            .layout(class)
            .ok_or_else(|| bad(format!("the schema has no layout of class {class:08x}")))?;
        let guid = self.guid(ws);
        let object = self.group.push_object(class, guid, layout)?;
        self.set(object, attrs)?;
        Ok(self.made(object))
    }

    fn set(&mut self, object: usize, attrs: Vec<(u32, u16, Value)>) -> Result<()> {
        for (packet, index, value) in attrs {
            self.group
                .set_class_attr(object, packet, index, Some(value))?;
        }
        Ok(())
    }

    fn record(&self, game: &GameInstance, ws: &mut Workspace, id: &str) -> Result<()> {
        let label = format!("Objects of character {id} in {}", self.stream);
        edit::set_group(game, ws, &self.at, &self.group, &label)?;
        Ok(())
    }
}

fn s(text: impl Into<String>) -> Value {
    Value::String(text.into())
}

/// `CSystemCommands` of a placed object: the matrix and the two flags every
/// placed object of the game has.
pub(crate) fn placed(position: [f32; 3], heading: f32) -> Vec<(u32, u16, Value)> {
    let matrix = Transform {
        position,
        rotation: [0.0, heading, 0.0],
        scale: [1.0; 3],
    }
    .to_matrix();
    vec![
        (CLASS_SYSTEM_COMMANDS, 1, Value::Matrix(matrix)),
        (CLASS_SYSTEM_COMMANDS, 2, Value::Int(1)),
        (CLASS_SYSTEM_COMMANDS, 3, Value::Int(1)),
    ]
}

/// The SimGroup `place` names: of the game, or one the workspace added.
pub(crate) fn group_at(game: &GameInstance, ws: &Workspace, place: &Place) -> Result<GroupAt> {
    let name = normalize_stream(&place.stream);
    if name == GLOBALS {
        return Err(bad(format!(
            "{GLOBALS} is not a place: name the city (gf2/queens) or a zone of it"
        )));
    }
    if let Some(stream) = game.find_stream(&name) {
        let file = game.open_stream(stream)?;
        let resources = &file.layout().resources;
        let is_group = |r: usize| {
            resources
                .get(r)
                .is_some_and(|e| e.header.type_id == TYPE_SIMGROUP)
        };
        let resource = match place.group {
            Some(r) if is_group(r) => Some(r),
            Some(r) => return Err(bad(format!("resource {r} of {name} is not a SimGroup"))),
            None => (0..resources.len()).find(|&r| is_group(r)),
        };
        if let Some(resource) = resource {
            return Ok(GroupAt::Game(Location { stream, resource }));
        }
    }
    ws.changes()
        .find(|c| c.is_added() && c.key.type_id == TYPE_SIMGROUP && c.key.stream == name)
        .map(|c| GroupAt::Added(c.key.clone()))
        .ok_or_else(|| {
            bad(format!(
                "no SimGroup in `{}`: name a stream of the game or a new zone with objects",
                place.stream
            ))
        })
}

/// Designer name of the new character: the code of his base (which says what
/// kind of character he is) and his id.
fn designer_name(base: &str, id: &str) -> String {
    let id = id.to_ascii_uppercase();
    match base.split('_').collect::<Vec<_>>()[..] {
        [npc, code, ..] if npc.eq_ignore_ascii_case("npc") && !code.is_empty() => {
            format!("NPC_{}_{id}", code.to_ascii_uppercase())
        }
        _ => format!("NPC_{id}"),
    }
}

/// The text `name` with the translations the game has a place for; `notes`
/// gets those it has none for (a game without that language).
pub(crate) fn new_string(
    name: String,
    text: &Text,
    languages: &[String],
    notes: &mut Vec<String>,
) -> NewString {
    let mut translations = std::collections::BTreeMap::new();
    for (code, t) in &text.translations {
        if let Some(known) = languages.iter().find(|l| l.eq_ignore_ascii_case(code)) {
            translations.insert(known.clone(), t.clone());
            continue;
        }
        let note = format!(
            "This game has no texts in `{code}`, only in {}: the translation is left out.",
            languages.join(", ")
        );
        if !notes.contains(&note) {
            notes.push(note);
        }
    }
    NewString {
        name,
        text: text.text.clone(),
        translations,
    }
}

/// The dialogue stream as the game's data writes it (`gf2\globalfolder\…`).
pub(crate) fn dialogue_path(game: &GameInstance, ws: &Workspace, text: &str) -> Result<String> {
    let name = normalize_stream(text);
    if game.find_stream(&name).is_none() && ws.new_stream(&name).is_none() {
        return Err(bad(format!(
            "no stream `{name}` for the conversation: make it first or leave it out"
        )));
    }
    Ok(name.replace('/', "\\"))
}

/// Standard crew advice can be localized separately from arbitrary warnings.
#[derive(Clone, Copy, Debug)]
pub enum CrewHint<'a> {
    MissingBiography,
    FreeSlot { message: &'a str },
    DefaultPortrait,
    SharedPortrait { base: &'a str },
}

impl CrewHint<'_> {
    pub(crate) fn english(self) -> String {
        match self {
            Self::MissingBiography => {
                "He has no biography: the family menu shows an empty one.".to_owned()
            }
            Self::FreeSlot { message } => format!(
                "The family takes him while one of its places of his rank is empty (four soldiers, two \
                 capos, one underboss); otherwise `{message}` does nothing."
            ),
            Self::DefaultPortrait => {
                "The game has no portrait of the base: the menus show the default head.".to_owned()
            }
            Self::SharedPortrait { base } => {
                format!("His portrait in the menus is that of {base}.")
            }
        }
    }
}

/// Makes the character `spec` describes in the workspace: one undoable
/// operation, and an error leaves the workspace as it was. `taken` tells the
/// GUIDs of the game's objects.
pub fn create(
    game: &GameInstance,
    index: &ResourceIndex,
    ws: &mut Workspace,
    spec: &CharacterSpec,
    taken: &dyn Fn(&Guid) -> bool,
) -> Result<Created> {
    create_with_hints(game, index, ws, spec, taken, &|hint| hint.english())
}

pub(crate) fn create_with_hints(
    game: &GameInstance,
    index: &ResourceIndex,
    ws: &mut Workspace,
    spec: &CharacterSpec,
    taken: &dyn Fn(&Guid) -> bool,
    render: &dyn Fn(CrewHint<'_>) -> String,
) -> Result<Created> {
    spec.validate()?;
    edit::as_one(
        ws,
        |ws| make(game, index, ws, spec, taken, render),
        |made| format!("Create character {} ({})", made.id, spec.role.slug()),
    )
}

/// [`create`] of a character without a place, which what calls him puts into
/// the world: the host of a venue ([`crate::level::new_venue`]).
pub(crate) fn create_unplaced(
    game: &GameInstance,
    index: &ResourceIndex,
    ws: &mut Workspace,
    spec: &CharacterSpec,
    taken: &dyn Fn(&Guid) -> bool,
) -> Result<Created> {
    spec.validate_parts()?;
    make(game, index, ws, spec, taken, &|hint| hint.english())
}

fn make(
    game: &GameInstance,
    index: &ResourceIndex,
    ws: &mut Workspace,
    spec: &CharacterSpec,
    taken: &dyn Fn(&Guid) -> bool,
    render: &dyn Fn(CrewHint<'_>) -> String,
) -> Result<Created> {
    let id = spec.id.as_str();
    let mut groups = global_groups(game, ws)?;
    let (k, base, base_sim) = find_character(&groups, &spec.base)?;
    let weapon = spec
        .weapon
        .as_deref()
        .map(|w| find_item(&groups, w, true))
        .transpose()?;
    let goods = match &spec.role {
        Role::Trader { goods, .. } => goods
            .iter()
            .map(|g| Ok((find_item(&groups, &g.item, false)?, g.price)))
            .collect::<Result<Vec<_>>>()?,
        _ => Vec::new(),
    };
    let bill = if goods.is_empty() {
        None
    } else {
        let cash: Guid = CASH.parse()?;
        let found = groups.iter().find_map(|(_, g)| {
            let o = g.objects.iter().position(|o| o.guid == cash)?;
            Some((g.clone(), o))
        });
        Some(found.ok_or_else(|| bad(format!("{GLOBALS} has no `Cash` item {CASH}")))?)
    };
    let (at, group) = groups.swap_remove(k);
    let (base_name, base_text, crew_word, sim_flags) = {
        let o = &group.objects[base];
        (
            string(&group, o, class::NPC, 2).unwrap_or("").to_owned(),
            word(&group, o, class::NPC, 18),
            word(&group, o, class::CREW, 0),
            word(&group, &group.objects[base_sim], class::SIM_NPC, 0).unwrap_or(0),
        )
    };
    let name = designer_name(&base_name, id);
    let used = |g: &SimGroup| {
        g.objects.iter().any(|o| {
            o.class == class::COMMON_NPC
                && string(g, o, class::NPC, 2).is_some_and(|n| n.eq_ignore_ascii_case(&name))
        })
    };
    if used(&group) || groups.iter().any(|(_, g)| used(g)) {
        return Err(bad(format!(
            "there is already a character {name}: choose another id"
        )));
    }
    let mut notes = Vec::new();
    if let Some(crew) = spec.crew() {
        crew_base(&base_name, crew_word)?;
        if crew.biography.is_none() {
            notes.push(render(CrewHint::MissingBiography));
        }
        if spec.name.is_none() && crew.portrait.is_some() {
            return Err(bad(
                "a portrait needs a name of his own: the game finds it by the text of the name",
            ));
        }
        if let Some(portrait) = &crew.portrait {
            portrait.check()?;
        }
        if spec.name.is_none() && crew.biography.is_some() {
            return Err(bad(
                "a biography needs a name of his own: the game finds it by the text of the name",
            ));
        }
    }

    // The texts.
    let mut texts = Vec::new();
    let text_name = name_text(&name);
    let mut wanted = Vec::new();
    let languages = if spec.name.is_some() {
        super::languages(game, index)?
    } else {
        Vec::new()
    };
    if let Some(text) = &spec.name {
        wanted.push(new_string(text_name.clone(), text, &languages, &mut notes));
    }
    if let Some(biography) = spec.crew().and_then(|c| c.biography.as_ref()) {
        // Found by the name of the name's text (0x009263B0).
        wanted.push(new_string(
            format!("{text_name}_background"),
            biography,
            &languages,
            &mut notes,
        ));
    }
    if !wanted.is_empty() {
        let tables = text::language_tables(game, index)?;
        for new in &wanted {
            let plan = text::plan_add(game, ws, index, &tables, new)?;
            if let Some(warning) = plan.font_warning(game, ws, index)
                && !notes.contains(&warning)
            {
                notes.push(warning);
            }
            plan.commit(ws, game)?;
            texts.push(new.name.clone());
        }
    }

    // The look.
    let unknown = look::unknown_materials(index, ws, &spec.look);
    if !unknown.is_empty() {
        return Err(bad(format!("no material {}", unknown.join(", "))));
    }
    let mut set = string(&group, &group.objects[base], class::PARTED, 2)
        .unwrap_or("")
        .to_owned();
    let mut dressed = None;
    if !spec.look.is_default() {
        let mut a = look::appearance(game, index, ws, &group, &group.objects[base])?;
        let made = look::change(&mut a, &spec.look, id, spec.crew().is_some())?;
        if made.changed {
            ws.set_resource(
                game,
                a.location.0,
                a.location.1,
                a.db.encode()?,
                &format!("Look of character {id}"),
            )?;
        }
        if let Some(own) = &made.set {
            set = own.clone();
        }
        dressed = Some(made);
    }

    // The template and the SimNpc.
    let mut globals = Target {
        at: GroupAt::Game(at),
        stream: GLOBALS.to_owned(),
        group,
        id,
        taken,
    };
    let mut objects = Vec::new();
    let guid = globals.guid(ws);
    let npc = globals.group.duplicate_object(base, guid)?;
    let mut attrs = vec![(class::NPC, 2, s(name.clone()))];
    if spec.name.is_some() {
        attrs.push((class::NPC, 18, Value::Hash(Hash32(string_id(&text_name)))));
    }
    if let Some(health) = spec.health {
        attrs.push((class::HEALTH, 0, Value::Float(health)));
    }
    if let Some(weapon) = weapon {
        attrs.push((class::COMMON_NPC, 1, Value::Guid(weapon)));
    }
    let (mut preset, mut item) = {
        let o = &globals.group.objects[npc];
        (
            string(&globals.group, o, class::PARTED, 0).map(str::to_owned),
            string(&globals.group, o, class::PARTED, 1).map(str::to_owned),
        )
    };
    if let Some(made) = dressed {
        if made.set.is_some() {
            attrs.push((class::PARTED, 2, s(set.clone())));
        }
        if made.preset != preset
            && let Some(p) = &made.preset
        {
            attrs.push((class::PARTED, 0, s(p.clone())));
        }
        if let Some(i) = &made.item {
            attrs.push((class::PARTED, 1, s(i.clone())));
        }
        (preset, item) = (made.preset, made.item);
    }
    // A character a requester names has the flags 1 and 2 in the game's
    // data, those the crowds pick from have not.
    let mut flags = sim_flags | 3;
    if let Some(crew) = spec.crew() {
        let (word, hired, start_flags) = super::crew_values(
            crew_word.unwrap_or(0x101),
            sim_flags,
            crew.mask()? as u32,
            crew.licence,
        )?;
        attrs.push((class::CREW, 0, Value::Int(word as i32)));
        attrs.push((class::NPC, 31, s(hired)));
        flags = start_flags;
    }
    globals.set(npc, attrs)?;
    objects.push(globals.made(npc));
    let sim_guid = globals.guid(ws);
    let sim = globals.group.duplicate_object(base_sim, sim_guid)?;
    globals.set(
        sim,
        vec![
            (class::SIM_NPC, 1, Value::Guid(guid)),
            (class::SIM_NPC, 0, Value::Int(flags as i32)),
        ],
    )?;
    objects.push(globals.made(sim));
    let mut anchors = Anchors {
        template: guid.to_string(),
        sim_npc: sim_guid.to_string(),
        ..Default::default()
    };
    if let Some(crew) = spec.crew() {
        let message = join(ws, &mut globals, &mut objects, crew, sim_guid)?;
        notes.push(render(CrewHint::FreeSlot { message: &message }));
        anchors.join = Some(message);
        if spec.name.is_some() {
            let hash = string_id(&text_name);
            let clips = match (base_text, &crew.portrait) {
                (Some(base), None) => portrait::share(game, index, ws, base, hash, id)?,
                (Some(base), Some(own)) => portrait::own(game, index, ws, (base, hash), own, id)?,
                (None, _) => 0,
            };
            notes.push(match (clips, &crew.portrait) {
                (0, _) => render(CrewHint::DefaultPortrait),
                (_, None) => render(CrewHint::SharedPortrait { base: &base_name }),
                (n, Some(_)) => format!("His own portrait is in {n} clip(s) of the interface."),
            });
        }
    }
    globals.record(game, ws, id)?;

    // The objects in the world.
    let dialogue = spec
        .dialogue
        .as_deref()
        .map(|d| dialogue_path(game, ws, d))
        .transpose()?;
    if let Some(place) = &spec.place {
        let at = group_at(game, ws, place)?;
        let mut world = Target {
            stream: edit::group_stream(game, ws, &at)?,
            group: edit::current_group_at(game, ws, &at)?,
            at,
            id,
            taken,
        };
        let mut w = World {
            ws,
            target: &mut world,
            objects: &mut objects,
            anchors: &mut anchors,
            place,
        };
        w.appear(id, sim_guid)?;
        w.behave(spec, weapon, dialogue)?;
        if let Some((from, cash)) = &bill {
            w.sell(id, &goods, from, *cash)?;
            notes.push(
                "He sells by the messages of the outcomes of his conversation; the conversation itself \
                 is made separately (`dialogue`). They are sent when it is over: let every purchase \
                 set its result, say a line and end, one purchase per conversation."
                    .to_owned(),
            );
        }
        if spec.talks() {
            let stream = world.stream.clone();
            notes.extend(
                super::obstacles(game, index, ws, &stream, place.position)?
                    .iter()
                    .map(super::Obstacle::text),
            );
        }
        world.record(game, ws, id)?;
    } else if dialogue.is_some() {
        return Err(bad(
            "a conversation is given to him where he appears: add a place",
        ));
    }
    if matches!(spec.role, Role::Enemy { .. }) && BaseKind::of(&base_name) == BaseKind::Citizen {
        notes.push(
            "The base is a citizen: whether such a character fights is not known; the game's guards are \
             soldiers of families."
                .to_owned(),
        );
    }
    Ok(Created {
        id: id.to_owned(),
        designer_name: name,
        set,
        preset,
        item,
        anchors,
        texts,
        objects,
        notes,
    })
}

/// A made man is made after a recruit of the player's family.
fn crew_base(name: &str, word: Option<u32>) -> Result<()> {
    if BaseKind::of(name) != BaseKind::Recruit || word.is_none() {
        return Err(bad(format!(
            "`{name}` is not a recruit: a crew member is made after a character NPC_CRW_*"
        )));
    }
    Ok(())
}

/// `<id>_join`: he is a member of the family at once.
fn join(
    ws: &Workspace,
    globals: &mut Target<'_>,
    objects: &mut Vec<MadeObject>,
    crew: &Crew,
    sim: Guid,
) -> Result<String> {
    let message = format!("{}_join", globals.id);
    objects.push(globals.add(
        ws,
        class::MEMBER,
        vec![
            (class::MEMBER, 0, s(message.clone())),
            (class::MEMBER, 1, Value::Guid(sim)),
            (class::MEMBER, 2, Value::Int(crew.rank)),
            (class::MEMBER, 3, Value::Int(crew.mask()?)),
        ],
    )?);
    if let Some(delay) = crew.join_after {
        objects.push(globals.add(
            ws,
            class::AUTO,
            vec![
                (class::AUTO, 0, s(message.clone())),
                (class::AUTO, 1, Value::Float(delay)),
            ],
        )?);
    }
    Ok(message)
}

/// The objects of one character in the SimGroup of his place.
struct World<'a, 'b> {
    ws: &'a Workspace,
    target: &'a mut Target<'b>,
    objects: &'a mut Vec<MadeObject>,
    anchors: &'a mut Anchors,
    place: &'a Place,
}

impl World<'_, '_> {
    fn add(&mut self, class: u32, attrs: Vec<(u32, u16, Value)>) -> Result<Guid> {
        let made = self.target.add(self.ws, class, attrs)?;
        let guid = made.guid;
        self.objects.push(made);
        Ok(guid)
    }

    /// The requester asks for the `SimNpc` when the stream loads or by a
    /// message; the spawn point says where and tells everybody.
    fn appear(&mut self, id: &str, sim: Guid) -> Result<()> {
        let message = match (&self.place.message, self.place.delay) {
            (Some(message), _) => Some(message.trim().to_owned()),
            (None, Some(_)) => Some(format!("{id}_spawn")),
            (None, None) => None,
        };
        let mut attrs = vec![(class::REQUESTER, 1, Value::Guid(sim))];
        if let Some(message) = &message {
            attrs.push((class::REQUESTER, 0, s(message.clone())));
        }
        let requester = self.add(class::REQUESTER, attrs)?;
        let appeared = format!("{id}_spawned");
        let mut attrs = placed(self.place.position, self.place.heading);
        attrs.push((class::SPAWN, 0, Value::Guid(requester)));
        attrs.push((class::SPAWN, 6, s(appeared.clone())));
        let point = self.add(class::SPAWN, attrs)?;
        if let (Some(delay), Some(message)) = (self.place.delay, &message) {
            self.add(
                class::AUTO,
                vec![
                    (class::AUTO, 0, s(message.clone())),
                    (class::AUTO, 1, Value::Float(delay)),
                ],
            )?;
        }
        self.anchors.appear = message;
        self.anchors.appeared = Some(appeared);
        self.anchors.spawn_point = Some(point.to_string());
        Ok(())
    }

    /// What he does once he is there.
    fn behave(
        &mut self,
        spec: &CharacterSpec,
        weapon: Option<Guid>,
        dialogue: Option<String>,
    ) -> Result<()> {
        let appeared = format!("{}_spawned", spec.id);
        // A made man keeps the settings of the recruits of the game: his
        // conversation is that of his base.
        if spec.crew().is_none() || dialogue.is_some() {
            let mut attrs = vec![
                (class::SETTINGS, 0, s(appeared.clone())),
                (class::SETTINGS, 28, Value::Int(3)),
            ];
            if spec.crew().is_none() {
                let died = format!("{}_died", spec.id);
                attrs.push((class::SETTINGS, 15, s(died.clone())));
                self.anchors.died = Some(died);
            }
            if let Role::Trader { goods, .. } = &spec.role {
                for (k, _) in goods.iter().enumerate() {
                    let message = outcome(&spec.id, k);
                    attrs.push((class::SETTINGS, 3 + k as u16, s(message.clone())));
                    self.anchors.outcomes.push(message);
                }
            }
            if let Some(path) = dialogue {
                attrs.push((class::SETTINGS, 27, s(path)));
                // "Talk"; a shop owner is there to be extorted without it.
                attrs.push((class::SETTINGS, 26, Value::Int(2)));
            }
            self.add(class::SETTINGS, attrs)?;
        }
        match &spec.role {
            Role::Standing { pose } | Role::Trader { pose, .. } => {
                let pose = pose.as_deref().map_or(POSES[0], str::trim);
                self.stand(&appeared, pose)?;
            }
            Role::Enemy { attack } => {
                let from_data = (class::RELAY, 0, Value::Int(8));
                if let Some(weapon) = weapon {
                    self.add(
                        class::GIVE,
                        vec![
                            from_data.clone(),
                            (class::GIVE, 0, s(appeared.clone())),
                            (class::GIVE, 1, Value::Guid(weapon)),
                            (class::GIVE, 2, Value::Int(1)),
                            (class::GIVE, 3, Value::Int(1)),
                        ],
                    )?;
                }
                let mut attrs = placed(self.place.position, self.place.heading);
                attrs.extend([
                    from_data.clone(),
                    (class::GUARD, 0, Value::Float(15.0)),
                    (class::GUARD, 1, Value::Float(-1.0)),
                    (class::GUARD, 2, s(appeared.clone())),
                    (class::GUARD, 3, Value::Int(0x10000)),
                ]);
                self.add(class::GUARD, attrs)?;
                if *attack {
                    self.add(
                        class::COMBAT,
                        vec![
                            from_data,
                            (class::COMBAT, 0, s(appeared)),
                            (class::COMBAT, 1, Value::Guid(PLAYER.parse()?)),
                        ],
                    )?;
                }
            }
            Role::Passerby {} | Role::Crew(_) => {}
        }
        Ok(())
    }

    /// A place of interest under his feet, switched on when he appears: the
    /// values are those of such objects of the game (`r17_geary_spawned`).
    fn stand(&mut self, appeared: &str, pose: &str) -> Result<()> {
        let c = class::INTEREST;
        let mut attrs = placed(self.place.position, self.place.heading);
        attrs.extend([
            (c, 2, s(appeared)),
            (c, 6, s(pose)),
            (c, 10, Value::Int(1)),
            // At once, put on the place, off until the message.
            (c, 11, Value::Int(0x16)),
            (c, 12, Value::Int(15)),
            (c, 13, Value::Float(3.0)),
            (c, 14, Value::Float(-1.0)),
            (c, 16, Value::Int(1)),
            (c, 17, Value::Float(1.0)),
            (c, 18, Value::Float(-1.0)),
            (c, 19, Value::Float(0.5)),
        ]);
        attrs.extend((21..=24).map(|i| (c, i, Value::Float(100.0))));
        self.add(c, attrs)?;
        Ok(())
    }

    /// The sale of each of the goods: the message of the outcome gives the
    /// player a "bill" (an `Item` worth nothing), its pickup sends
    /// `<id>_paid_*` with the player in the data, which takes the money and
    /// gives the goods (docs/analysis/handing-out.md).
    fn sell(
        &mut self,
        id: &str,
        goods: &[(Guid, u32)],
        from: &SimGroup,
        cash: usize,
    ) -> Result<()> {
        for (k, (item, price)) in goods.iter().enumerate() {
            let paid = format!("{id}_paid_{}", letter(k));
            let guid = self.target.guid(self.ws);
            let bill = self.target.group.copy_object_from(from, cash, guid)?;
            self.target.set(
                bill,
                vec![
                    (class::ITEM, 4, Value::Int(0)),
                    (class::ITEM, 14, s(paid.clone())),
                ],
            )?;
            self.objects.push(self.target.made(bill));
            self.add(
                class::GIVE,
                vec![
                    (class::RELAY, 2, Value::Guid(PLAYER.parse()?)),
                    (class::GIVE, 0, s(outcome(id, k))),
                    (class::GIVE, 1, Value::Guid(guid)),
                    (class::GIVE, 2, Value::Int(1)),
                    (class::GIVE, 3, Value::Int(4)),
                ],
            )?;
            let price = i32::try_from(*price).map_err(|_| bad("a price is too high"))?;
            self.add(
                class::MONEY,
                vec![
                    (class::EVENT, 0, s(paid.clone())),
                    (class::MONEY, 0, Value::Int(-price)),
                    (class::MONEY, 1, Value::Int(5)),
                ],
            )?;
            // A weapon is taken into the hand.
            let in_hand = from
                .objects
                .iter()
                .any(|o| o.guid == *item && o.class == class::GUN);
            self.add(
                class::GIVE,
                vec![
                    (class::RELAY, 0, Value::Int(8)),
                    (class::GIVE, 0, s(paid)),
                    (class::GIVE, 1, Value::Guid(*item)),
                    (class::GIVE, 2, Value::Int(1)),
                    (class::GIVE, 3, Value::Int(if in_hand { 5 } else { 4 })),
                ],
            )?;
        }
        Ok(())
    }
}

fn letter(k: usize) -> char {
    char::from(b'a' + k as u8)
}

/// The message of outcome `k` of a trader's conversation.
fn outcome(id: &str, k: usize) -> String {
    format!("{id}_buy_{}", letter(k))
}
