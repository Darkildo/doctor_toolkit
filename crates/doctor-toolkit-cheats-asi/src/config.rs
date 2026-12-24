//! `scripts/doctor_cheats.cfg`, next to the module: the key of the menu,
//! the language, the gamepad. Lines `name = value`, `#` starts a comment;
//! an unknown line is left alone. Without the file — the defaults.

use std::io;
use std::path::Path;

use doctor_toolkit_live::settings_file;

use crate::text::Lang;

/// The file name, next to `doctor_cheats.asi`.
pub const FILE: &str = "doctor_cheats.cfg";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Config {
    /// DirectInput scan code of the key that opens the menu (`DIK_GRAVE`,
    /// `~`, the same key in any layout).
    pub key: u8,
    /// `None`: the language of the game.
    pub language: Option<Lang>,
    /// The gamepad opens the menu with Back + RB and drives it.
    pub pad: bool,
    /// The values of the menu are kept between starts of the game.
    pub remember: bool,
    /// The kept values: `name = on|off|number` (names of
    /// [`crate::menu::remembered`]).
    pub values: Vec<(String, String)>,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            key: doctor_sdk::abi::KEY_GRAVE,
            language: None,
            pad: true,
            remember: false,
            values: Vec::new(),
        }
    }
}

/// Names of keys a player may give instead of a scan code.
const KEYS: &[(&str, u8)] = &[
    ("grave", 0x29),
    ("tilde", 0x29),
    ("f1", 0x3B),
    ("f2", 0x3C),
    ("f3", 0x3D),
    ("f4", 0x3E),
    ("f5", 0x3F),
    ("f6", 0x40),
    ("f7", 0x41),
    ("f8", 0x42),
    ("f9", 0x43),
    ("f10", 0x44),
    ("f11", 0x57),
    ("f12", 0x58),
    ("insert", 0xD2),
    ("home", 0xC7),
    ("end", 0xCF),
    ("pageup", 0xC9),
    ("pagedown", 0xD1),
];

/// A value that is on or off; `None` for any other word.
pub fn flag(value: &str) -> Option<bool> {
    match value.trim().to_ascii_lowercase().as_str() {
        "on" | "yes" | "1" | "true" => Some(true),
        "off" | "no" | "0" | "false" => Some(false),
        _ => None,
    }
}

impl Config {
    pub fn parse(text: &str) -> Self {
        let mut c = Self::default();
        for line in text.lines() {
            let line = line.split('#').next().unwrap_or("").trim();
            let Some((name, value)) = line.split_once('=') else {
                continue;
            };
            let value = value.trim().to_ascii_lowercase();
            match name.trim().to_ascii_lowercase().as_str() {
                "key" => {
                    let code = KEYS
                        .iter()
                        .find(|(n, _)| *n == value)
                        .map(|(_, k)| *k)
                        .or_else(|| match value.strip_prefix("0x") {
                            Some(hex) => u8::from_str_radix(hex, 16).ok(),
                            None => value.parse().ok(),
                        });
                    if let Some(code) = code.filter(|&k| k != 0) {
                        c.key = code;
                    }
                }
                "language" => {
                    c.language = match value.as_str() {
                        "en" => Some(Lang::En),
                        "ru" => Some(Lang::Ru),
                        _ => None,
                    }
                }
                "pad" => c.pad = flag(&value).unwrap_or(c.pad),
                "remember" => c.remember = flag(&value).unwrap_or(c.remember),
                other => {
                    if crate::menu::remembered().iter().any(|(n, _)| *n == other) {
                        c.values.push((other.to_owned(), value));
                    }
                }
            }
        }
        c
    }
}

impl Config {
    /// The file with the settings and, when `remember` is on, the values;
    /// the lines of the player not about values are kept, byte for byte.
    pub fn write(&self, old: &[u8]) -> Vec<u8> {
        let names: Vec<&str> = crate::menu::remembered().iter().map(|(n, _)| *n).collect();
        let old = settings_file::editable(old);
        let end: &[u8] = if old.windows(2).any(|w| w == b"\r\n") {
            b"\r\n"
        } else {
            b"\n"
        };
        let mut out = Vec::new();
        for line in old.split_inclusive(|&b| b == b'\n') {
            let text = String::from_utf8_lossy(line);
            let name = text
                .split('#')
                .next()
                .and_then(|l| l.split_once('='))
                .map(|(n, _)| n.trim().to_ascii_lowercase());
            if let Some(name) = name
                && (name == "remember" || names.contains(&name.as_str()))
            {
                continue;
            }
            out.extend_from_slice(line);
        }
        if out.trim_ascii().is_empty() {
            out = b"# doctor_cheats: key = grave|f8|..., language = auto|en|ru, pad = on|off"
                .to_vec();
        }
        if !out.ends_with(b"\n") {
            out.extend_from_slice(end);
        }
        let mut line = |name: &str, value: &str| {
            out.extend_from_slice(format!("{name} = {value}").as_bytes());
            out.extend_from_slice(end);
        };
        line("remember", if self.remember { "on" } else { "off" });
        if self.remember {
            for (name, value) in &self.values {
                line(name, value);
            }
        }
        out
    }

    /// Puts the settings into the file at `path`. A file that is there and
    /// cannot be read is not written over, and the old one stays until the
    /// new one is whole.
    pub fn save(&self, path: &Path) -> io::Result<()> {
        let old = match std::fs::read(path) {
            Ok(old) => old,
            Err(e) if e.kind() == io::ErrorKind::NotFound => Vec::new(),
            Err(e) => return Err(e),
        };
        let part = path.with_extension("cfg.tmp");
        std::fs::write(&part, self.write(&old))
            .and_then(|()| std::fs::rename(&part, path))
            .inspect_err(|_| {
                let _ = std::fs::remove_file(&part);
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_settings_are_read_and_the_rest_left_alone() {
        assert_eq!(Config::parse(""), Config::default());
        let c = Config::parse("# mine\nkey = F8\nlanguage = ru  # always\npad = off\nfoo = bar\n");
        assert_eq!(c.key, 0x42);
        assert_eq!(c.language, Some(Lang::Ru));
        assert!(!c.pad);
        assert_eq!(Config::parse("key = 0x3b").key, 0x3B);
        assert_eq!(Config::parse("key = 41").key, 41);
        assert_eq!(Config::parse("key = nonsense").key, 0x29);
        assert_eq!(Config::parse("language = auto").language, None);
    }

    #[test]
    fn the_values_are_kept_only_when_asked() {
        let c = Config::parse("key = f8\nremember = on\ngod = on\ndamage = 2.5\nhour = 3\n");
        assert!(c.remember);
        assert_eq!(
            c.values,
            vec![("god".into(), "on".into()), ("damage".into(), "2.5".into())]
        );
        let mut c2 = c.clone();
        c2.values = vec![("ammo".into(), "on".into())];
        let text = c2.write(b"# mine\nkey = f8\nremember = on\ngod = on\n");
        assert_eq!(text, b"# mine\nkey = f8\nremember = on\nammo = on\n");
        c2.remember = false;
        assert_eq!(c2.write(&text), b"# mine\nkey = f8\nremember = off\n");
        assert!(Config::default().write(b"").starts_with(b"# doctor_cheats"));
    }

    #[test]
    fn on_and_off_have_the_same_words_everywhere() {
        for on in ["on", "Yes", "1", "TRUE"] {
            let c = Config::parse(&format!("remember = {on}\npad = {on}\ngod = {on}\n"));
            assert!(c.remember && c.pad, "{on}");
            let mut menu = crate::menu::Menu::default();
            menu.restore(&c.values);
            assert!(menu.on(crate::menu::What::GodMode), "{on}");
        }
        for off in ["off", "NO", "0", "false"] {
            let c = Config::parse(&format!("remember = {off}\npad = {off}\nhud = {off}\n"));
            assert!(!c.remember && !c.pad, "{off}");
            let mut menu = crate::menu::Menu::default();
            menu.restore(&c.values);
            assert!(!menu.on(crate::menu::What::Hud), "{off}");
        }
        // A slip of the pen changes nothing: the HUD is not hidden.
        let c = Config::parse("remember = onn\npad = onn\nhud = onn\n");
        assert!(!c.remember && c.pad);
        let mut menu = crate::menu::Menu::default();
        menu.restore(&c.values);
        assert!(menu.on(crate::menu::What::Hud));
    }

    #[test]
    fn a_file_of_any_editor_keeps_the_lines_of_the_player() {
        let dir = std::env::temp_dir().join(format!("doctor-cheats-cfg-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join(FILE);
        let mut c = Config {
            remember: true,
            values: vec![("god".into(), "on".into())],
            ..Config::default()
        };
        // No file yet.
        c.save(&path).unwrap();
        assert!(Config::parse(&settings_file::read(&path).unwrap()).remember);
        // Notepad: a mark, or the Russian code page.
        std::fs::write(&path, b"\xEF\xBB\xBFkey = f8\r\ngod = off\r\n").unwrap();
        assert_eq!(
            Config::parse(&settings_file::read(&path).unwrap()).key,
            0x42
        );
        c.save(&path).unwrap();
        assert_eq!(
            std::fs::read(&path).unwrap(),
            b"key = f8\r\nremember = on\r\ngod = on\r\n"
        );
        std::fs::write(&path, b"# \xEC\xEE\xB8\nkey = f8 # \xE4\xE0").unwrap();
        assert_eq!(
            Config::parse(&settings_file::read(&path).unwrap()).key,
            0x42
        );
        c.remember = false;
        c.save(&path).unwrap();
        assert_eq!(
            std::fs::read(&path).unwrap(),
            b"# \xEC\xEE\xB8\nkey = f8 # \xE4\xE0\nremember = off\n"
        );
        // Something there that cannot be read is left as it is.
        std::fs::remove_file(&path).unwrap();
        std::fs::create_dir(&path).unwrap();
        assert!(c.save(&path).is_err());
        assert!(path.is_dir());
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1);
        std::fs::remove_dir_all(dir).unwrap();
    }
}
