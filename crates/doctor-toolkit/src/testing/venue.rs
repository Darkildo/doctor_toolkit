//! A venue of the miniature game: a city with a world grid, two streams of
//! the venue's own (outside and interior), its shell in a shared zone, its
//! place in Don's View, its record, settings and host.

use std::fs;
use std::path::Path;

use super::*;
use crate::logic_graph::LogicSchema;
use crate::npc::class;
use crate::resource::bricknmortar::{TYPE_BRICKNMORTARRES, Venue, VenueTable};
use crate::resource::simgroup::{Guid, SimGroup, Value};
use crate::resource::trb::{TYPE_TRB, TrbTable};
use crate::resource::wgi::{self, NewCell, WorldGrid};

/// The city.
pub const VENUE_CITY: &str = "gf2/vegas";
/// Number of the venue, a racket of ring 4 as [`RACKET`].
pub const VENUE: i32 = 7;
/// Number of a venue of the same city whose host stands in the shared zone.
pub const MIXED_VENUE: i32 = 8;
/// The point in front of its door.
pub const VENUE_DOOR: [f32; 3] = [10.0, 0.0, 10.0];
/// Designer name of its host.
pub const VENUE_HOST: &str = "NPC_BOS_0007";
/// GUID of its record and of its place in Don's View.
pub const VENUE_GUID: &str = "11121314212223245645474153545354";
/// The streams of the city: outside, interior, shared zone, Don's View.
pub const VENUE_STREAMS: [&str; 4] = [
    "gf2/vegas/local/strip/high/venue_007",
    "gf2/vegas/local/strip/interior/venue_007",
    "gf2/vegas/local/strip/medium/zone1",
    "gf2/vegas/global/dons_view/map",
];

/// Reads a stream of the game, lets `edit` change or add resources, writes it.
fn rewrite(
    root: &Path,
    name: &str,
    edit: impl FnOnce(&mut Vec<(ResourceHeader, Vec<u8>)>) -> Result<()>,
) -> Result<()> {
    let path = root.join(format!("{name}.str"));
    let old = fs::read(&path).map_err(|e| Error::io(&path, e))?;
    let layout = StreamLayout::parse(&old)?;
    let mut all = Vec::new();
    for (i, r) in layout.resources.iter().enumerate() {
        all.push((r.header, layout.resource_data(&old, i)?));
    }
    edit(&mut all)?;
    write(root, name, &all)
}

fn write(root: &Path, name: &str, all: &[(ResourceHeader, Vec<u8>)]) -> Result<()> {
    let mut out = StreamWriter::new(&FileHeader::GF2_PC, Endian::Little);
    for (header, data) in all {
        out.push_resource(header, data, Storage::RefPack)?;
    }
    let path = root.join(format!("{name}.str"));
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|e| Error::io(parent, e))?;
    }
    fs::write(&path, out.finish()).map_err(|e| Error::io(&path, e))
}

/// An object of a class of the game at a place.
fn put(
    g: &mut SimGroup,
    name: &str,
    guid: &[u8; 16],
    at: Option<[f32; 3]>,
    attrs: Vec<(u32, u16, Value)>,
) -> Result<usize> {
    let class = sdbm(name.to_ascii_lowercase().as_bytes());
    let layout = LogicSchema::gf2()
        .layout(class)
        .ok_or_else(|| Error::InvalidArgument(format!("no layout of {name}")))?;
    let o = g.push_object(class, Guid(*guid), layout)?;
    if let Some(at) = at {
        let mut m = [[0.0f32; 4]; 4];
        for (k, row) in m.iter_mut().enumerate() {
            row[k] = 1.0;
        }
        m[3][..3].copy_from_slice(&at);
        g.set_transform(o, m)?;
    }
    for (packet, index, value) in attrs {
        g.set_class_attr(o, packet, index, Some(value))?;
    }
    Ok(o)
}

/// GUID of stream `k` of [`VENUE_STREAMS`], which folds to its hash in the
/// table of contents: `toc_bytes` numbers them, two streams come first.
fn stream_guid(k: u32) -> [u8; 16] {
    let mut guid = *b"VENUECELLTST\0\0\0\0";
    let last = (0x100 + 2 + k).wrapping_sub(crate::toc::guid_hash(&guid));
    guid[12..].copy_from_slice(&last.to_le_bytes());
    guid
}

/// Adds the city [`VENUE_CITY`] with venues [`VENUE`] and [`MIXED_VENUE`]
/// to the miniature game (after [`write_languages`], [`write_extra_streams`],
/// [`write_tunable_globals`] and [`write_characters`]).
pub fn write_venue(root: &Path) -> Result<()> {
    let text = |s: &str| Value::String(s.into());
    let of = |name: &str| sdbm(name.to_ascii_lowercase().as_bytes());
    let (building, lod) = (of("Building"), of("ZoneRenderLOD"));
    let host = |k: u8| (*b"\0HOSTTEMPLATEXYZ").map(|b| if b == 0 { k } else { b });
    let sim = |k: u8| (*b"\0HOSTSIMNPC0WXYZ").map(|b| if b == 0 { k } else { b });
    let requester = |g: &mut SimGroup, k: u8, id: i32| {
        let mut guid = *b"\0REQUESTERXYZTST";
        guid[0] = k;
        put(
            g,
            "SpecificNpcRequester",
            &guid,
            None,
            vec![
                (of("NPCRequester"), 0, Value::Int(id)),
                (class::REQUESTER, 1, Value::Guid(Guid(sim(id as u8)))),
            ],
        )
    };

    let mut outside = SimGroup::empty();
    let door = put(
        &mut outside,
        "Waypoint",
        b"WAYPOINTINFRONT1",
        Some(VENUE_DOOR),
        Vec::new(),
    )?;
    let door = outside.objects[door].guid;
    // its front door opens when the interior is loaded
    put(
        &mut outside,
        "Door",
        b"FRONTDOOROFVENUE",
        Some(VENUE_DOOR),
        vec![
            (of("Door"), 9, Value::Int(VENUE)),
            (of("Door"), 23, Value::Guid(Guid(stream_guid(1)))),
        ],
    )?;
    let mut interior = SimGroup::empty();
    let called = requester(&mut interior, 1, VENUE)?;
    let called = interior.objects[called].guid;
    put(
        &mut interior,
        "SpawnPoint",
        b"SPAWNPOINTOFHOST",
        Some([12.0, 0.0, 12.0]),
        vec![(class::SPAWN, 0, Value::Guid(called))],
    )?;
    let mut shared = SimGroup::empty();
    for (guid, id) in [
        (b"BUILDINGOFVENUE7", VENUE),
        (b"BUILDINGOFVENUE8", MIXED_VENUE),
    ] {
        put(
            &mut shared,
            "Building",
            guid,
            Some([10.0, 0.0, 15.0]),
            vec![
                (building, 0, Value::Int(id)),
                (building, 5, Value::Guid(VENUE_GUID.parse()?)),
                (building, 12, Value::Guid(door)),
                (building, 25, text(&format!("strat_{id:03}_player_owned"))),
            ],
        )?;
    }
    requester(&mut shared, 2, MIXED_VENUE)?;
    let mut view = SimGroup::empty();
    let marker = VENUE_GUID.parse::<Guid>()?;
    put(
        &mut view,
        "ZoneRenderLOD",
        &marker.0,
        Some([10.0, 5.0, 15.0]),
        vec![(lod, 1, Value::Int(VENUE))],
    )?;
    let groups = [outside, interior, shared, view];
    for (k, (name, g)) in VENUE_STREAMS.iter().zip(&groups).enumerate() {
        let id = [0x7300 + k as u32; 4];
        write(root, name, &[(header(b"simgroup", id), g.encode())])?;
    }
    write(
        root,
        &format!("{VENUE_CITY}/local"),
        &[(header(b"simgroup", [0x7310; 4]), SimGroup::empty().encode())],
    )?;

    // The strategy table and the hosts.
    rewrite(root, GLOBALS, |all| {
        for (h, data) in all.iter_mut() {
            if h.type_id == TYPE_TRB {
                let mut table = TrbTable::parse(data)?;
                let mut row = table
                    .venue(RACKET)
                    .ok_or_else(|| Error::InvalidArgument("no racket".into()))?;
                for id in [VENUE, MIXED_VENUE] {
                    row.id = id;
                    row.neighbours = [RACKET, FRONT, 0];
                    table.put_venue(&row);
                }
                let mut family = table.families[0].clone();
                family.set_word(0, sdbm(b"rosato_carmine"));
                table.families.push(family);
                table.recount_rings();
                *data = table.to_bytes()?;
            }
        }
        let mut g = SimGroup::empty();
        for id in [VENUE, MIXED_VENUE] {
            let k = id as u8;
            put(
                &mut g,
                "CommonNPC",
                &host(k),
                None,
                vec![
                    (class::NPC, 2, text(&format!("NPC_BOS_{id:04}"))),
                    (class::NPC, 17, Value::Int(id)),
                    (class::NPC, 18, Value::Hash(Hash32(1))),
                    (class::PARTED, 0, text("guy")),
                    (class::PARTED, 1, text("plain")),
                    (class::PARTED, 2, text("guy")),
                    (class::HEALTH, 0, Value::Float(4000.0)),
                ],
            )?;
            put(
                &mut g,
                "SimNpc",
                &sim(k),
                None,
                vec![(class::SIM_NPC, 1, Value::Guid(Guid(host(k))))],
            )?;
        }
        all.push((header(b"simgroup", [0x64; 4]), g.encode()));
        Ok(())
    })?;

    // The table of contents: every stream of the game, then the grid by it.
    let mut names = vec![VENUE_CITY.to_owned(), format!("{VENUE_CITY}/local")];
    names.extend(VENUE_STREAMS.map(str::to_owned));
    let old = [LEVEL, TEXT, NAV, GLOBALS, CUTSCENE, SOUND, CITY, TOWN, YARD];
    names.extend(
        old.iter()
            .filter(|n| root.join(format!("{n}.str")).is_file())
            .map(|n| (*n).to_owned()),
    );
    let mut grid = WorldGrid {
        streams: Vec::new(),
        cells: Vec::new(),
        pool: Vec::new(),
    };
    for (k, kind, lod_mask, name) in [
        (0, wgi::KIND_WORLD, wgi::lod::HIGH, None),
        (1, 5, wgi::lod::INTERIOR, Some("venue_007".to_owned())),
        (2, wgi::KIND_WORLD, wgi::lod::MEDIUM, None),
    ] {
        grid.add_cell(&NewCell {
            guid: stream_guid(k),
            box_min: [0.0, -1.0, 0.0],
            box_max: [20.0, 10.0, 20.0],
            kind,
            flags: 0,
            lod_mask,
            name,
            needs: None,
        })?;
    }
    let record = |id: i32, guid: String| Venue {
        guid,
        owner: sdbm(b"rosato_carmine"),
        id,
        city: sdbm(b"newyork"),
        flags: 0,
        kind: 1,
        unknown_24: 0,
        unknown_28: 20,
        position: [10.0, 0.0, 15.0],
        point_b: VENUE_DOOR,
        point_c: [10.0, 0.0, 5.0],
        values: [8.0, 22.0],
        effects: Default::default(),
    };
    let venues = VenueTable {
        venues: vec![
            record(VENUE, VENUE_GUID.into()),
            record(MIXED_VENUE, VENUE_GUID.replace("1112", "1122")),
        ],
    };
    let tag = |type_id, id| ResourceHeader {
        type_id,
        ..header(b"wgi", [id; 4])
    };
    write(
        root,
        VENUE_CITY,
        &[
            (tag(wgi::TYPE_WGI, 0x77), grid.to_bytes()?),
            (tag(TYPE_BRICKNMORTARRES, 0), venues.to_bytes()?),
        ],
    )?;
    let mut listed = Vec::new();
    for name in &names {
        let path = root.join(format!("{name}.str"));
        let data = fs::read(&path).map_err(|e| Error::io(&path, e))?;
        listed.push((name.as_str(), StreamLayout::parse(&data)?.total_data_size()));
    }
    let table = Toc::parse(&toc_bytes(&listed))?;
    let path = root.join("gf2/level.toc");
    fs::write(&path, table.to_bytes()?).map_err(|e| Error::io(&path, e))
}
