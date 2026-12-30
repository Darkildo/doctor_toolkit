//! Names the game knows by hash: the families of the strategy game, the guns
//! of the player, the recruits. No game here.

use crate::text::T;

/// `sdbm` of the lower-case name, the hash of the game's names and texts.
pub fn sdbm(name: &str) -> u32 {
    name.bytes().fold(0u32, |h, c| {
        u32::from(c.to_ascii_lowercase())
            .wrapping_add(h << 6)
            .wrapping_add(h << 16)
            .wrapping_sub(h)
    })
}

pub struct Family {
    /// Its name in the data.
    pub name: &'static str,
    pub hash: u32,
    /// The text with its title (attribute 3 of `Family`).
    pub title: u32,
    /// The first half of the GUID of the `GenomeFilter` that picks the men
    /// who come to help at its compound and at contract hits on it
    /// (`gf2/globals_global`); the player's family has none.
    pub filter: Option<[u32; 2]>,
}

/// The cities of the game: the name in its data, its hash, its title.
pub const CITIES: [(&str, u32, T); 3] = [
    ("newyork", 0x8DA8_826F, T::NewYork),
    ("florida", 0x0F72_A95D, T::Florida),
    ("cuba", 0x3821_E851, T::Cuba),
];

/// The second half of the GUIDs of those filters.
pub const FILTER_TAIL: [u32; 2] = [0x5252_4550, 0x3833_3659];

/// The families of the strategy game, the player's first (those of the block
/// `families` of a save, `docs/formats/save.md` §6).
pub const FAMILIES: [Family; 6] = [
    Family {
        name: "corleone",
        hash: 0x0637_B907,
        title: 0xF51A_B2C1,
        filter: None,
    },
    Family {
        name: "rosato_carmine",
        hash: 0x529E_27EE,
        title: 0x01A9_C27B,
        filter: Some([0x36C8_9B5F, 0x1E9F_F3C0]),
    },
    Family {
        name: "rosato_tony",
        hash: 0x5C85_59BF,
        title: 0x8B21_F572,
        filter: Some([0x36C8_9B5F, 0x50C0_0CFA]),
    },
    Family {
        name: "granados",
        hash: 0x6460_A71F,
        title: 0x68DB_252C,
        filter: Some([0x36C8_9B5F, 0x5918_597A]),
    },
    Family {
        name: "almeida",
        hash: 0xFBEA_A923,
        title: 0xF72E_D7D6,
        filter: Some([0x36C8_9B5F, 0x7629_A1A9]),
    },
    Family {
        name: "mangano",
        hash: 0xAF19_3075,
        title: 0xAA5D_5F28,
        filter: Some([0x36C8_9B5F, 0x62EB_BEFB]),
    },
];

/// Recruits of the game: `NPC_CRW_0001`…`NPC_CRW_0081`.
pub const NAMES: u32 = 81;

/// The guns of the player and his family, five kinds of four levels
/// (`data/gf2/balance.toml`, the group `player`): the GUID of the object in
/// `gf2/globals_global` and its name, whose hash is the text.
pub const GUNS: [([u8; 16], &str); 20] = [
    (
        guid("d320c8321f543bee535a414b414c3230"),
        "weapon_pistol_level_01",
    ),
    (
        guid("f81bc8322ed93150535a414b414c3230"),
        "weapon_pistol_level_02",
    ),
    (
        guid("4d0fc858576170eb41545a3032373358"),
        "weapon_pistol_level_03",
    ),
    (
        guid("34b4c75858e7753241545a3032373358"),
        "weapon_pistol_level_04",
    ),
    (
        guid("4db4c758011065b341545a3032373358"),
        "weapon_magnum_level_01",
    ),
    (
        guid("4db4c758cc8504b741545a3032373358"),
        "weapon_magnum_level_02",
    ),
    (
        guid("db20c83209b59d6d535a414b414c3230"),
        "weapon_magnum_level_03",
    ),
    (
        guid("f0e2c8585d71e14f4b41545a36373932"),
        "weapon_magnum_level_04",
    ),
    (
        guid("4db4c75875125aba41545a3032373358"),
        "weapon_automatic_level_01",
    ),
    (
        guid("f61bc8322c8207ab535a414b414c3230"),
        "weapon_automatic_level_02",
    ),
    (
        guid("500fc85828f2021741545a3032373358"),
        "weapon_automatic_level_03",
    ),
    (
        guid("4f0fc858aa69c1c441545a3032373358"),
        "weapon_automatic_level_04",
    ),
    (
        guid("4db4c758f598dcb841545a3032373358"),
        "weapon_shotgun_level_01",
    ),
    (
        guid("4e0fc85822454da141545a3032373358"),
        "weapon_shotgun_level_02",
    ),
    (
        guid("4d0fc858cf5f73ed41545a3032373358"),
        "weapon_shotgun_level_03",
    ),
    (
        guid("f0e2c85871c26bc04b41545a36373932"),
        "weapon_shotgun_level_04",
    ),
    (
        guid("4e0fc858fc83cfa241545a3032373358"),
        "weapon_rifle_level_01",
    ),
    (
        guid("500fc858f084f4b241545a3032373358"),
        "weapon_rifle_level_02",
    ),
    (
        guid("500fc858f33308b541545a3032373358"),
        "weapon_rifle_level_03",
    ),
    (
        guid("f0e2c858079c07904b41545a36373932"),
        "weapon_rifle_level_04",
    ),
];

/// A GUID from its 32 hex digits, bytes in the order of the files.
const fn guid(text: &str) -> [u8; 16] {
    let t = text.as_bytes();
    assert!(t.len() == 32);
    let mut out = [0; 16];
    let mut i = 0;
    while i < 16 {
        out[i] = digit(t[i * 2]) << 4 | digit(t[i * 2 + 1]);
        i += 1;
    }
    out
}

const fn digit(c: u8) -> u8 {
    match c {
        b'0'..=b'9' => c - b'0',
        b'a'..=b'f' => c - b'a' + 10,
        _ => panic!("not a hex digit"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_rival_has_a_compound_of_his_own() {
        assert!(FAMILIES[0].filter.is_none());
        let filters: Vec<_> = FAMILIES[1..].iter().map(|f| f.filter.unwrap()).collect();
        for (i, f) in filters.iter().enumerate() {
            assert!(!filters[..i].contains(f));
        }
    }

    #[test]
    fn hashes_are_those_of_the_game() {
        for f in &FAMILIES {
            assert_eq!(sdbm(f.name), f.hash, "{}", f.name);
        }
        for (name, hash, _) in CITIES {
            assert_eq!(sdbm(name), hash, "{name}");
        }
        assert_eq!(sdbm("building_name_115"), 0x5C52_970C);
        assert_eq!(sdbm("name_npc_crw_0006"), 0x6072_592F);
        assert_eq!(GUNS[0].0[..4], [0xD3, 0x20, 0xC8, 0x32]);
    }
}
