//! Shared declaration of the only data accepted by the report receiver.
use serde::{Deserialize, Serialize};

pub const MAX_BYTES: usize = 128 * 1024;
pub const VERSION: u8 = 1;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(deny_unknown_fields)]
pub struct CrashEvent {
    pub schema: u8,
    pub event_id: String,
    pub timestamp: String,
    pub source: String,
    pub game_build: String,
    pub toolkit_version: String,
    pub os: String,
    pub code: String,
    pub module: String,
    pub offset: u64,
    pub frames: Vec<Frame>,
    pub messages: Vec<String>,
    pub mode: String,
    pub streams: Vec<String>,
    pub resource_id: Option<u32>,
    pub laa: Option<bool>,
    pub live: Option<bool>,
    pub mods: Vec<String>,
    pub plugins: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(deny_unknown_fields)]
pub struct Frame {
    pub module: String,
    pub offset: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Receipt {
    pub event_id: String,
    pub group_id: i64,
}

fn token(s: &str) -> bool {
    (1..=96).contains(&s.len())
        && !s.contains("..")
        && s != "."
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
}

fn utc(s: &str) -> bool {
    let b = s.as_bytes();
    if b.len() != 20
        || b[4] != b'-'
        || b[7] != b'-'
        || b[10] != b'T'
        || b[13] != b':'
        || b[16] != b':'
        || b[19] != b'Z'
    {
        return false;
    }
    let num = |range: std::ops::Range<usize>| {
        let v = &b[range];
        if v.iter().all(u8::is_ascii_digit) {
            v.iter().fold(0u32, |n, d| n * 10 + u32::from(*d - b'0'))
        } else {
            u32::MAX
        }
    };
    let year = num(0..4);
    let leap = year.is_multiple_of(4) && (!year.is_multiple_of(100) || year.is_multiple_of(400));
    let days = match num(5..7) {
        2 if leap => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        _ => return false,
    };
    (1970..=9999).contains(&year)
        && (1..=days).contains(&num(8..10))
        && num(11..13) < 24
        && num(14..16) < 60
        && num(17..19) < 60
}

impl CrashEvent {
    /// Validate on both ends. A report contains identifiers, never free-form log text.
    pub fn validate(&self) -> Result<(), &'static str> {
        if self.schema != VERSION {
            return Err("unsupported schema");
        }
        if self.event_id.len() != 32
            || !self
                .event_id
                .bytes()
                .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
        {
            return Err("invalid event id");
        }
        if !utc(&self.timestamp) {
            return Err("invalid timestamp");
        }
        if !matches!(self.source.as_str(), "game" | "editor" | "mods")
            || !matches!(self.os.as_str(), "windows" | "linux" | "macos" | "unknown")
            || !matches!(self.mode.as_str(), "unknown" | "menu" | "level" | "point")
        {
            return Err("invalid source or platform");
        }
        if !token(&self.module)
            || !token(&self.toolkit_version)
            || !token(&self.game_build)
            || !(self.code == "panic"
                || self
                    .code
                    .strip_prefix("0x")
                    .is_some_and(|s| s.len() == 8 && s.bytes().all(|c| c.is_ascii_hexdigit())))
        {
            return Err("invalid build or exception");
        }
        if [
            self.frames.len(),
            self.messages.len(),
            self.streams.len(),
            self.mods.len(),
            self.plugins.len(),
        ]
        .into_iter()
        .any(|n| n > 48)
            || self.frames.iter().any(|f| !token(&f.module))
            || self
                .mods
                .iter()
                .chain(&self.plugins)
                .chain(&self.messages)
                .any(|s| !token(s))
            || self.streams.iter().any(|s| {
                s.len() > 160
                    || !s.starts_with("gf2/") && !s.starts_with("mp_")
                    || !s.split('/').all(token)
            })
        {
            return Err("invalid diagnostic detail");
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn example() -> CrashEvent {
        CrashEvent {
            schema: VERSION,
            event_id: "1".repeat(32),
            timestamp: "2028-02-29T18:52:01Z".into(),
            source: "game".into(),
            os: "windows".into(),
            game_build: "1.0.789.0".into(),
            toolkit_version: "1.9.0".into(),
            module: "godfather2.exe".into(),
            mode: "level".into(),
            code: "0xc0000005".into(),
            offset: 0x2138b,
            streams: vec!["gf2/queens".into()],
            ..Default::default()
        }
    }

    #[test]
    fn only_a_bounded_summary_is_accepted() {
        let mut e = example();
        e.validate().unwrap();
        let mut json = serde_json::to_value(&e).unwrap();
        json["log"] = "private".into();
        assert!(serde_json::from_value::<CrashEvent>(json).is_err());
        for bad in ["gf2/../users", "gf2//one", "/home/user", "C:\\Games"] {
            e.streams[0] = bad.into();
            assert!(e.validate().is_err());
        }
        let mut e = example();
        e.frames = vec![
            Frame {
                module: "game.exe".into(),
                offset: 3
            };
            49
        ];
        assert!(e.validate().is_err());
        for t in [
            "2026-02-29T19:00:00Z",
            "2024-06-31T23:59:59Z",
            "2026-04-04T24:00:00Z",
            "2026-04-04T12:30:61Z",
            "🙂",
        ] {
            assert!(!utc(t));
        }
    }
}
