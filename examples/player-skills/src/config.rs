//! The skills and the settings file `doctor_player_skills.ini`.

/// The specialties of the crew, by the bits the game gives them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Skill {
    Demolition,
    Arson,
    Safecracker,
    Engineer,
    Medic,
    Bruiser,
}

pub const SKILLS: [Skill; 6] = [
    Skill::Demolition,
    Skill::Arson,
    Skill::Safecracker,
    Skill::Engineer,
    Skill::Medic,
    Skill::Bruiser,
];

impl Skill {
    pub fn bit(self) -> u32 {
        match self {
            Skill::Demolition => 0x04,
            Skill::Arson => 0x08,
            Skill::Safecracker => 0x10,
            Skill::Engineer => 0x20,
            Skill::Medic => 0x40,
            Skill::Bruiser => 0x80,
        }
    }

    /// Its line in the settings file.
    pub fn key(self) -> &'static str {
        match self {
            Skill::Demolition => "demolition",
            Skill::Arson => "arson",
            Skill::Safecracker => "safecracker",
            Skill::Engineer => "engineer",
            Skill::Medic => "medic",
            Skill::Bruiser => "bruiser",
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Config {
    /// Bits of the skills that are on.
    pub skills: u32,
    /// One specialty at a time, as in the online game.
    pub one: bool,
    /// Scan code of the key that takes the next specialty.
    pub key: u8,
    /// The key of the work must be held to the end, as in the online game.
    pub hold: bool,
}

impl Default for Config {
    fn default() -> Self {
        Config {
            skills: SKILLS.iter().map(|s| s.bit()).sum(),
            one: false,
            key: 0x41,
            hold: true,
        }
    }
}

/// `DIK_*` of a function key; no other keys: the game uses them.
fn key(name: &str) -> Option<u8> {
    let n: u8 = name.to_ascii_lowercase().strip_prefix('f')?.parse().ok()?;
    match n {
        1..=10 => Some(0x3A + n),
        11 | 12 => Some(0x57 + n - 11),
        _ => None,
    }
}

/// Reads the file: `name = value`, whatever follows the value is a remark.
/// The second result names the lines it did not understand.
pub fn parse(text: &str) -> (Config, Vec<String>) {
    let mut c = Config::default();
    let mut bad = Vec::new();
    for line in text.trim_start_matches('\u{feff}').lines() {
        let line = line.split(['#', ';']).next().unwrap_or("").trim();
        if line.is_empty() || line.starts_with('[') {
            continue;
        }
        let known = line.split_once('=').is_some_and(|(k, v)| {
            let v = v.split_whitespace().next().unwrap_or("");
            set(&mut c, &k.trim().to_ascii_lowercase(), v)
        });
        if !known {
            bad.push(line.to_owned());
        }
    }
    (c, bad)
}

fn set(c: &mut Config, name: &str, value: &str) -> bool {
    let flag = match value.to_ascii_lowercase().as_str() {
        "1" | "on" | "yes" | "true" => Some(true),
        "0" | "off" | "no" | "false" => Some(false),
        _ => None,
    };
    if let Some(s) = SKILLS.iter().find(|s| s.key() == name) {
        let Some(on) = flag else { return false };
        c.skills = if on {
            c.skills | s.bit()
        } else {
            c.skills & !s.bit()
        };
        return true;
    }
    match (name, flag) {
        ("one_at_a_time", Some(on)) => c.one = on,
        ("hold", Some(on)) => c.hold = on,
        ("next_key", _) => match key(value) {
            Some(k) => c.key = k,
            None => return false,
        },
        _ => return false,
    }
    true
}

/// The skill after `now` among those that are on.
pub fn next(skills: u32, now: Skill) -> Skill {
    let at = SKILLS.iter().position(|&s| s == now).unwrap_or(0);
    (1..=SKILLS.len())
        .map(|i| SKILLS[(at + i) % SKILLS.len()])
        .find(|s| s.bit() & skills != 0)
        .unwrap_or(now)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn everything_is_on_without_a_file() {
        let (c, bad) = parse("");
        assert_eq!((c.skills, c.one, c.hold), (0xFC, false, true));
        assert!(bad.is_empty());
    }

    #[test]
    fn a_file_turns_skills_off() {
        let (c, bad) = parse(
            "\u{feff}[skills]\r\narson = 0 (no fires)\r\nBruiser=off\r\none_at_a_time=1\r\nnext_key = F11\r\nnonsense\r\nmedic=maybe\r\n",
        );
        assert_eq!(c.skills, 0x04 | 0x10 | 0x20 | 0x40);
        assert_eq!((c.one, c.key), (true, 0x57));
        assert_eq!(bad, ["nonsense", "medic=maybe"]);
    }

    #[test]
    fn the_next_skill_skips_what_is_off() {
        assert_eq!(next(0xFC, Skill::Bruiser), Skill::Demolition);
        assert_eq!(next(0x84, Skill::Demolition), Skill::Bruiser);
        assert_eq!(next(0, Skill::Medic), Skill::Medic);
    }
}
