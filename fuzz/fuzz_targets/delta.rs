//! Delta documents: parse, write, parse again, and apply to a small
//! resource of the kind.
#![no_main]

use std::sync::OnceLock;

use doctor_toolkit::resource::apx::AptFile;
use doctor_toolkit::resource::bricknmortar::VenueTable;
use doctor_toolkit::resource::chv::ChatterSet;
use doctor_toolkit::resource::delta::{Delta, Kind, apx};
use doctor_toolkit::resource::flash::Flash;
use doctor_toolkit::resource::flash::ops::Edit;
use doctor_toolkit::resource::get::{SpeechEvent, SpeechEventTable};
use doctor_toolkit::resource::lh2::StringTable;
use doctor_toolkit::resource::partsdb::PartsDb;
use doctor_toolkit::resource::sbk::SoundBank;
use doctor_toolkit::resource::score::{self, ScoreDocument};
use doctor_toolkit::resource::simgroup::{
    CLASS_ENTITY, CLASS_SYSTEM_COMMANDS, Guid, Hash32, SimGroup, Value,
};
use doctor_toolkit::resource::smb::{self, SpeechBank};
use doctor_toolkit::resource::trb::{TrbTable, VenueRow};
use doctor_toolkit::resource::variabledictionary::{VERSION, Variable, VariableDictionary};
use doctor_toolkit::resource::wgi::{self, GridStream, NewCell, WorldGrid};
use doctor_toolkit::testing;
use doctor_toolkit::workspace::store::sha256_hex;
use libfuzzer_sys::fuzz_target;

fn guid(n: u8) -> [u8; 16] {
    let mut bytes = *b"\0\0\0X\0\0\0\0DOCTORTK";
    bytes[0] = n;
    bytes
}

/// Three placed objects, `guid(1)` to `guid(3)`, with a model and a name.
fn group() -> Vec<u8> {
    let mut group = SimGroup::empty();
    for n in 1..=3u8 {
        let object = group
            .push_object(
                CLASS_ENTITY,
                Guid(guid(n)),
                &[(CLASS_SYSTEM_COMMANDS, 4), (CLASS_ENTITY, 5)],
            )
            .expect("a new object");
        group
            .set_position(object, [f32::from(n), 0.0, 2.0])
            .expect("a transform");
        group.set_model(object, Some(0x7001_0001)).expect("a model");
        let name = Value::String(format!("crate_{n}"));
        group
            .set_class_attr(object, CLASS_ENTITY, 2, Some(name))
            .expect("a name");
    }
    group.encode()
}

fn table() -> Vec<u8> {
    StringTable {
        version: 1,
        flags: 0x4000,
        languages: vec!["en".into(), "cs".into()],
        hashes: vec![1, 2],
        strings: vec![
            vec!["One".into(), "Two".into()],
            vec!["Jedna".into(), "Dva".into()],
        ],
    }
    .to_bytes()
    .expect("a table")
}

fn parts() -> Vec<u8> {
    let db: PartsDb = serde_json::from_str(
        r#"{"name":"db","kind":2,"slots":["head","a_hat"],
        "parts":[{"name":"head","slot":0,"models":["00000001","00000002","00000000","00000000","00000000"]},
                 {"name":"hat","slot":1,"models":["00000003","00000000","00000000","00000000","00000000"],"tags":["hatCulled"]}],
        "variants":[{"name":"head","parts":[0]},{"name":"hat","parts":[1]}],
        "presets":[],"blenders":[],
        "sets":[{"name":"db","choices":[{"slot":0,"variants":[0]},{"slot":1,"variants":[1]}]}],
        "groups":[{"name":"_all","sets":[0]}]}"#,
    )
    .expect("a database");
    db.encode().expect("a database")
}

fn grid() -> Vec<u8> {
    let mut grid = WorldGrid {
        streams: vec![
            GridStream {
                guid: Guid(guid(1)),
                needs: None,
            },
            GridStream {
                guid: Guid(guid(2)),
                needs: None,
            },
        ],
        cells: Vec::new(),
        pool: Vec::new(),
    };
    grid.streams[1].needs = grid.intern_list(&[0]);
    grid.add_cell(&NewCell {
        guid: guid(10),
        box_min: [0.0, -1.0, 0.0],
        box_max: [20.0, 10.0, 20.0],
        kind: wgi::KIND_WORLD,
        flags: 0,
        lod_mask: wgi::lod::HIGH,
        name: Some("Yard".into()),
        needs: Some(grid.streams[1].hash()),
    })
    .expect("a cell");
    grid.to_bytes().expect("a grid")
}

fn variables() -> Vec<u8> {
    let variable = |name: &str, hash, kind, value| Variable {
        name: name.into(),
        hash: Hash32(hash),
        kind,
        value,
        name_offset: 0,
    };
    VariableDictionary {
        version: VERSION,
        variables: vec![
            variable("timer", 0x10, 0, 0),
            variable("bridge", 0x20, 1, 1),
        ],
    }
    .encode()
}

/// An interface file with a clip of portraits: the frame `p1`; and with what
/// another mod did with its movie.
fn interface() -> Vec<u8> {
    let file = testing::portraits("hud", &[[0.0, 0.0, 40.0, 40.0]]).expect("an interface file");
    let mut flash = Flash::new(file).expect("a movie");
    let edits: Vec<Edit> = serde_json::from_str(
        r#"[{"op":"clip","export":"money","at":{"name":"money","x":30}},
        {"op":"text","at":{"clip":"money","name":"value"},"text":"$yes","size":[80,20]},
        {"op":"box","at":{"depth":9},"size":[4,4]},
        {"op":"frames","add":1},
        {"op":"label","frame":2,"name":"second"},
        {"op":"move","what":"money","x":5},
        {"op":"script","first":true,"code":"var kept = 1; function Show() { kept = kept + 1; }"},
        {"op":"script","code":"dm_items[dm_items.length] = { text: \"Shop\", run: function () { Show(); } };"},
        {"op":"replace_script","number":2,"code":"ready = 1;"}]"#,
    )
    .expect("edits");
    for edit in &edits {
        flash
            .apply(edit, &mut |_| unreachable!("no pictures"))
            .expect("an edit");
    }
    flash.to_bytes().expect("an interface file")
}

fn strategy() -> Vec<u8> {
    let mut table = TrbTable {
        version: 20,
        families: Vec::new(),
        rackets: Vec::new(),
        fronts: Vec::new(),
        rings: Vec::new(),
        globals: vec![40.0, 18.0],
    };
    for (id, ring) in [(1, Some(1)), (2, None)] {
        table.put_venue(&VenueRow {
            id,
            income: 550,
            ring,
            owner: 1,
            city: 2,
            guards: 3,
            max_guards: 9,
            placed_guards: 0,
            neighbours: [0; 3],
            extra: 0,
            weight: 0.3,
        });
    }
    table.to_bytes().expect("a strategy table")
}

fn events() -> Vec<u8> {
    let mut table = SpeechEventTable {
        version: 3,
        events: Vec::new(),
    };
    table.insert(SpeechEvent::new("GREET"));
    table.to_bytes().expect("a table of events")
}

fn chatter() -> Vec<u8> {
    let mut set = ChatterSet {
        version: 3,
        events: Vec::new(),
    };
    set.add_line("GREET", 5, 6, 1.0).expect("a line");
    set.to_bytes().expect("a set")
}

fn bank() -> Vec<u8> {
    SpeechBank {
        version: smb::VERSION,
        entries: Vec::new(),
    }
    .to_bytes()
    .expect("a bank")
}

fn venues() -> Vec<u8> {
    VenueTable { venues: Vec::new() }
        .to_bytes()
        .expect("a table of venues")
}

/// A resource of each kind for the operations to find their targets in.
fn base(kind: Kind) -> &'static [u8] {
    static BASES: OnceLock<Vec<Vec<u8>>> = OnceLock::new();
    let bases = BASES.get_or_init(|| {
        vec![
            group(),
            table(),
            parts(),
            grid(),
            variables(),
            interface(),
            venues(),
            strategy(),
            events(),
            chatter(),
            bank(),
            score::sample(&[("a_price", 5.0), ("b_price", 6.5)]),
            include_bytes!("../seeds/sbk/two_emitters.sbk").to_vec(),
        ]
    });
    match kind {
        Kind::SimGroup => &bases[0],
        Kind::Lh2 => &bases[1],
        Kind::PartsDb => &bases[2],
        Kind::Wgi => &bases[3],
        Kind::Variables => &bases[4],
        Kind::Apx => &bases[5],
        Kind::Venues => &bases[6],
        Kind::Strategy => &bases[7],
        Kind::SpeechEvents => &bases[8],
        Kind::Chatter => &bases[9],
        Kind::SpeechBank => &bases[10],
        Kind::Score => &bases[11],
        Kind::SoundBank => &bases[12],
    }
}

fuzz_target!(|data: &[u8]| {
    let Ok(mut delta) = Delta::parse(data) else {
        return;
    };
    let bytes = delta.to_bytes();
    let again = Delta::parse(&bytes).expect("a written delta parses");
    assert_eq!(again.to_bytes(), bytes, "delta round trip");
    assert_eq!(again.kind(), delta.kind());
    assert_eq!(again.len(), delta.len());

    let base = base(delta.kind());
    // A layout is used on the base it names: name this one, so the fuzzer
    // reaches the code that moves the data.
    if let Delta::SimGroup(group) = &mut delta
        && let Some(layout) = &mut group.layout
    {
        layout.base = sha256_hex(base);
    }
    let Ok(applied) = delta.apply(base) else {
        return;
    };
    assert_eq!(applied.applied + applied.skipped.len(), delta.len());
    // Whatever applied, the result is a resource of its kind.
    match delta.kind() {
        Kind::SimGroup => {
            SimGroup::parse(&applied.data).expect("the group parses");
        }
        Kind::Lh2 => {
            StringTable::parse(&applied.data).expect("the table parses");
        }
        Kind::PartsDb => {
            PartsDb::parse(&applied.data).expect("the database parses");
        }
        Kind::Wgi => {
            WorldGrid::parse(&applied.data).expect("the grid parses");
        }
        Kind::Variables => {
            VariableDictionary::parse(&applied.data).expect("the dictionary parses");
        }
        Kind::Apx => {
            AptFile::parse(&applied.data).expect("the interface file parses");
            // Edits leave a movie the game loads; bytes put in place may not.
            if let Delta::Apx(delta) = &delta
                && (delta.ops.iter()).all(|op| matches!(op, apx::Op::Edits { .. }))
            {
                let flash = Flash::parse(&applied.data).expect("the movie parses");
                flash.verify().expect("the movie loads");
            }
        }
        Kind::Venues => {
            VenueTable::parse(&applied.data).expect("the venues parse");
        }
        Kind::Strategy => {
            TrbTable::parse(&applied.data).expect("the strategy table parses");
        }
        Kind::SpeechEvents => {
            SpeechEventTable::parse(&applied.data).expect("the events parse");
        }
        Kind::Chatter => {
            ChatterSet::parse(&applied.data).expect("the chatter set parses");
        }
        Kind::SpeechBank => {
            SpeechBank::parse(&applied.data).expect("the speech bank parses");
        }
        Kind::Score => {
            ScoreDocument::parse(&applied.data).expect("the score document parses");
        }
        Kind::SoundBank => {
            SoundBank::parse(&applied.data).expect("the sound bank parses");
        }
    }
});
