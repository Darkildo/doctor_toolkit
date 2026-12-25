//! Conversations of the miniature game: a dialogue with a line, a choice and
//! an answer, the character who has it, the chatter sets of both speakers and
//! string tables of two languages.

use std::fs;
use std::path::Path;

use super::*;
use crate::hash::string_id;
use crate::resource::chv::ChatterSet;
use crate::resource::dlg::{Animation, Dialogue, NONE, Node};
use crate::resource::get::{SpeechEvent, SpeechEventTable};
use crate::resource::simgroup::{Guid, SimGroup, Value};
use crate::resource::smb::{ENTRY_TAG, SpeechBank, SpeechBankEntry, VERSION, name_hash};

/// The dialogue of the miniature game.
pub const DIALOGUE: &str = "gf2/globalfolder/dlg/00c0ffee";
/// The stream with the string table of the second language (`ru`).
pub const TEXT_RU: &str = "gf2/text/ru00";
/// The chatter set of the character of [`DIALOGUE`].
pub const NPC_VOICE: u32 = 0x7100_0001;
/// The character (`CommonNPC`), object 0 of the last SimGroup of [`GLOBALS`].
pub const CHARACTER: Guid = Guid(*b"\x01\x02\x03\x04\x05\x06\x07\x08NPC10000");
/// The second character of [`write_shared_dialogue`]: his name for the
/// designers and his chatter set, which has no line yet.
pub const RECRUIT: &str = "Recruit_Rico";
pub const RECRUIT_VOICE: u32 = 0x7100_0002;
/// The event both chatter sets have a line for.
pub const EVENT: &str = "F2F_HELLO";
/// The strings of the two options.
pub const OPTIONS: [&str; 2] = ["hud_yes", "hud_no"];

/// The tree: opening, line of the NPC, choice (yes, no), answer of the
/// player, end.
pub fn sample_dialogue() -> Dialogue {
    let assign = |variable: u32, next: usize| Node {
        kind: crate::resource::dlg::KIND_ASSIGN,
        children: vec![Some(next)],
        payload: Some(vec![0, 0, variable, 1]),
    };
    let line = |speaker: u32, clips: u32, next: usize| Node {
        kind: crate::resource::dlg::KIND_LINE,
        children: vec![Some(next)],
        payload: Some(vec![
            speaker,
            0x14,
            8,
            8,
            1,
            0,
            0,
            0,
            string_id(EVENT),
            NONE,
            clips,
            NONE,
            1,
            0,
            0x1A94,
            1.0f32.to_bits(),
        ]),
    };
    let mut d = Dialogue {
        nodes: vec![
            assign(0x49, 1),
            assign(0x30, 2),
            line(2, 0, 3),
            Node {
                kind: crate::resource::dlg::KIND_CHOICE,
                children: vec![Some(4), Some(5), None, None, None],
                payload: Some(vec![
                    (-1.0f32).to_bits(),
                    0,
                    1,
                    0,
                    1,
                    0x40102,
                    0,
                    0,
                    0x1080,
                    8,
                    8,
                    0,
                    1,
                    NONE,
                    NONE,
                    NONE,
                ]),
            },
            line(1, 2, 5),
            Node {
                kind: crate::resource::dlg::KIND_END,
                children: vec![],
                payload: None,
            },
        ],
        groups: vec![vec![0], vec![1], vec![2]],
        animations: [
            ("f2f_npc_talk", 0x40044),
            ("f2f_player_listen_neutral_1", 0x40024),
            ("f2f_player_talk_neutral_1", 0x40082),
        ]
        .into_iter()
        .map(|(name, flags)| Animation {
            name: name.into(),
            flags,
        })
        .collect(),
        labels: vec![
            OPTIONS[0].into(),
            OPTIONS[1].into(),
            String::new(),
            String::new(),
            String::new(),
        ],
    };
    d.renumber();
    d
}

/// Adds [`DIALOGUE`] and what it uses to the game of [`write_game`]. The
/// globals and the string tables are written anew.
pub fn write_dialogues(root: &Path) -> Result<()> {
    write_with(root, false)
}

/// [`write_dialogues`] with a second character ([`RECRUIT`]) who has the same
/// dialogue and another voice.
pub fn write_shared_dialogue(root: &Path) -> Result<()> {
    write_with(root, true)
}

fn write_with(root: &Path, shared: bool) -> Result<()> {
    let write = |rel: &str, data: Vec<u8>| -> Result<()> {
        let path = root.join(format!("{rel}.str"));
        if let Some(dir) = path.parent() {
            fs::create_dir_all(dir).map_err(|e| Error::io(dir, e))?;
        }
        fs::write(&path, data).map_err(|e| Error::io(&path, e))
    };
    let stream = |resources: &[(&[u8], u32, Vec<u8>)]| -> Result<Vec<u8>> {
        let mut out = StreamWriter::new(&FileHeader::GF2_PC, Endian::Little);
        for (tag, id, data) in resources {
            out.push_resource(&header(tag, [*id; 4]), data, Storage::Raw)?;
        }
        Ok(out.finish())
    };
    let table = |words: [&str; 2]| StringTable {
        hashes: {
            let mut h = OPTIONS.map(string_id).to_vec();
            h.sort_unstable();
            h
        },
        strings: vec![{
            let mut list: Vec<(u32, String)> = OPTIONS
                .iter()
                .zip(words)
                .map(|(o, w)| (string_id(o), w.to_owned()))
                .collect();
            list.sort();
            list.into_iter().map(|(_, w)| w).collect()
        }],
        ..sample_table(["", ""])
    };
    let languages = format!(
        "2\r\nen\r\n{}\r\n0\r\nru\r\n{}\r\n0\r\n",
        TEXT.replace('/', "\\"),
        TEXT_RU.replace('/', "\\")
    );
    write(
        TEXT,
        stream(&[
            (b"lh2", 2, table(["Yes", "No"]).to_bytes()?),
            (b"lhr", 3, languages.into_bytes()),
        ])?,
    )?;
    write(
        TEXT_RU,
        stream(&[(b"lh2", 5, table(["Да", "Нет"]).to_bytes()?)])?,
    )?;

    let voice = |sound: u32| -> Result<Vec<u8>> {
        let mut set = ChatterSet {
            version: 3,
            events: Vec::new(),
        };
        set.add_line(EVENT, sound, string_id("one"), 1.0)?;
        set.to_bytes()
    };
    let entry = |sound: u32, file: &str| SpeechBankEntry {
        tag: ENTRY_TAG,
        flags: 0x49,
        id: [sound; 4],
        reserved: 0,
        settings: [2.0, 100.0, 0.0, 0.0, 0.0, -1.0],
        level: 90,
        category: string_id("DIALOG"),
        category2: 0,
        duck: 0,
        file: file.into(),
        extra: 0,
        name_hash: name_hash(file),
    };
    let bank = SpeechBank {
        version: VERSION,
        entries: vec![
            entry(0x0900_0001, "d_one.exa"),
            entry(0x0900_0002, "d_two.exa"),
        ],
    };
    let mut events = SpeechEventTable {
        version: 3,
        events: Vec::new(),
    };
    events.insert(SpeechEvent::new(EVENT));

    let schema = crate::logic_graph::LogicSchema::gf2();
    let mut group = SimGroup::empty();
    let class = string_id("CommonNPC");
    let layout = schema
        .layout(class)
        .ok_or_else(|| Error::InvalidArgument("no layout of CommonNPC".into()))?;
    let mut add = |guid: Guid, voice: u32, name: Option<&str>| -> Result<()> {
        let npc = group.push_object(class, guid, layout)?;
        let mut set = |class: &str, attr: u16, value: Value| {
            group.set_class_attr(npc, string_id(class), attr, Some(value))
        };
        if let Some(name) = name {
            // Of his looks first, as the game writes them, then his own.
            set("NPC", 0, Value::String("recruit_looks".into()))?;
            set("NPC", 2, Value::String(name.into()))?;
        }
        set("NPC", 5, Value::String(DIALOGUE.replace('/', "\\")))?;
        let mut voice_id = [0u8; 16];
        for word in voice_id.chunks_mut(4) {
            word.copy_from_slice(&voice.to_le_bytes());
        }
        set("ChatterComponent", 1, Value::Guid(Guid(voice_id)))?;
        Ok(())
    };
    add(CHARACTER, NPC_VOICE, None)?;
    if shared {
        add(
            Guid(*b"\x11\x12\x13\x14\x15\x16\x17\x18NPC10000"),
            RECRUIT_VOICE,
            Some(RECRUIT),
        )?;
    }
    let silent = ChatterSet {
        version: 3,
        events: Vec::new(),
    };
    let mut globals: Vec<(&[u8], u32, Vec<u8>)> = vec![
        (b"chv", crate::dialogue::PLAYER_VOICE, voice(0x0900_0001)?),
        (b"chv", NPC_VOICE, voice(0x0900_0002)?),
        (b"smb", 0x51, bank.to_bytes()?),
        (b"get", 0x52, events.to_bytes()?),
        (b"simgroup", 0, group.encode()),
    ];
    if shared {
        globals.insert(2, (b"chv", RECRUIT_VOICE, silent.to_bytes()?));
    }
    write(GLOBALS, stream(&globals)?)?;
    write(
        DIALOGUE,
        stream(&[
            (
                b"bnk",
                0x56,
                crate::resource::anim_graph::sample_bank().encode()?,
            ),
            (b"dlg", 0x57, sample_dialogue().to_bytes()?),
        ])?,
    )?;

    let spec = crate::resource::audio_encode::SampleSpec {
        channels: 1,
        sample_rate: 32_000,
        kind: 1,
        loop_start: None,
    };
    let speech = |text: &str| -> Result<Vec<u8>> {
        let sound = crate::resource::audio_encode::build_snu(&tone(0.2, 32_000), &spec, None)?;
        let table =
            crate::resource::speech::new_table("one", &[("en".to_owned(), text.to_owned())])?;
        crate::resource::speech::attach_subtitles(&sound, &table)
    };
    let archive = crate::container::big::build_archive(&[
        (
            crate::resource::smb::stream_path("d_one.exa", 0x49, None),
            speech("Hello, I am Dominic.")?,
        ),
        (
            crate::resource::smb::stream_path("d_two.exa", 0x49, None),
            speech("Hello, I am the clerk.")?,
        ),
    ])?;
    let path = root.join("GODFATH0.viv");
    fs::write(&path, archive).map_err(|e| Error::io(&path, e))?;

    let mut streams = Vec::new();
    for rel in [LEVEL, TEXT, TEXT_RU, NAV, GLOBALS, DIALOGUE] {
        if let Ok(data) = fs::read(root.join(format!("{rel}.str"))) {
            streams.push((rel, StreamLayout::parse(&data)?.total_data_size()));
        }
    }
    let table = Toc::parse(&toc_bytes(&streams))?;
    let path = root.join("gf2/level.toc");
    fs::write(&path, table.to_bytes()?).map_err(|e| Error::io(&path, e))
}
