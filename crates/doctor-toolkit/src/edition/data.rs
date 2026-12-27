//! The data edition is independent of the executable and enabled languages.
//! Unified keeps the NTSC locale tag, four NTSC streams and four PAL streams.
//! Match the complete known set, never just a tag or the number of files.

use std::{collections::BTreeSet, fs, path::Path};

use super::find_file;
use serde::{Deserialize, Serialize};

const NTSC: [&str; 4] = ["856c146c", "ad8bf024", "d70e6b6c", "dd7d7050"];
const PAL: [&str; 4] = ["82b34200", "aad31db8", "d4559900", "dac49de4"];
const SHARED: [&str; 4] = ["456ad2f0", "640f0a78", "c9775540", "d07a4e4c"];

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DataEdition {
    Ntsc,
    Pal,
    Unified,
}

impl DataEdition {
    pub const ALL: [Self; 3] = [Self::Ntsc, Self::Pal, Self::Unified];

    pub fn id(self) -> &'static str {
        match self {
            Self::Ntsc => "ntsc",
            Self::Pal => "pal",
            Self::Unified => "unified",
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Ntsc => "NTSC",
            Self::Pal => "PAL",
            Self::Unified => "Unified",
        }
    }

    pub fn streams(self) -> impl Iterator<Item = &'static str> {
        let first = if self == Self::Pal { PAL } else { NTSC };
        first
            .into_iter()
            .chain((self != Self::Ntsc).then_some(SHARED).into_iter().flatten())
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct GameData {
    pub locale_tag: Option<String>,
    /// None when the layout is ambiguous, incomplete, or disagrees with the tag.
    pub edition: Option<DataEdition>,
    pub text_streams: Vec<String>,
}

impl GameData {
    pub fn identify(root: &Path) -> Self {
        let locale_tag = find_file(root, "text")
            .and_then(|d| find_file(&d, "localetable.txt"))
            .and_then(|p| fs::read_to_string(p).ok())
            .and_then(|s| s.lines().nth(2).map(|s| s.trim().to_ascii_lowercase()))
            .filter(|s| {
                !s.is_empty()
                    && s.len() <= 32
                    && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
            });
        let mut files = BTreeSet::new();
        let mut invalid = false;
        if let Some(dir) = find_file(root, "gf2").and_then(|d| find_file(&d, "text"))
            && let Ok(entries) = fs::read_dir(dir)
        {
            for item in entries {
                let Ok(entry) = item else {
                    invalid = true;
                    continue;
                };
                let name = entry.file_name().to_string_lossy().to_ascii_lowercase();
                let Some(stem) = name.strip_suffix(".str") else {
                    continue;
                };
                if !NTSC.contains(&stem) && !PAL.contains(&stem) && !SHARED.contains(&stem) {
                    continue;
                }
                if !files.insert(stem.to_owned())
                    || !fs::metadata(entry.path()).is_ok_and(|m| m.is_file() && m.len() > 0)
                {
                    invalid = true;
                }
            }
        }
        let edition = DataEdition::ALL.into_iter().find(|&edition| {
            let tag = if edition == DataEdition::Pal {
                "pal_en"
            } else {
                "ntsc_en"
            };
            !invalid
                && locale_tag.as_deref() == Some(tag)
                && files.len() == edition.streams().count()
                && edition.streams().all(|s| files.contains(s))
        });
        Self {
            locale_tag,
            edition,
            text_streams: files.into_iter().collect(),
        }
    }

    pub fn label(&self) -> String {
        match self.edition {
            Some(data) => data.name().to_owned(),
            None => format!(
                "{} · {} STR · ?",
                self.locale_tag.as_deref().unwrap_or("?"),
                self.text_streams.len()
            ),
        }
    }

    pub fn require(&self) -> crate::Result<DataEdition> {
        self.edition.ok_or_else(|| crate::Error::InvalidArgument(format!(
            "ambiguous or incomplete game data ({}). Check text/localetable.txt and gf2/text. Recognized streams: {}",
            self.label(), self.text_streams.join(", ")
        )))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn exact_sets_and_locale_are_needed_even_for_the_same_executable() {
        for kind in DataEdition::ALL {
            let root = tempfile::tempdir().unwrap();
            let text = root.path().join("GF2/Text");
            fs::create_dir_all(&text).unwrap();
            fs::create_dir(root.path().join("Text")).unwrap();
            let table = root.path().join("Text/LocaleTable.TXT");
            let tag = if kind == DataEdition::Pal {
                "pal_en"
            } else {
                "ntsc_en"
            };
            fs::write(&table, format!("7\r\nID\r\n{tag}\r\n")).unwrap();
            for stream in kind.streams() {
                fs::write(text.join(format!("{stream}.STR")), b"file").unwrap();
            }
            fs::write(text.join("custom.str"), b"mod").unwrap();
            let read = || GameData::identify(root.path()).edition;
            assert_eq!(read(), Some(kind));
            let one = text.join(format!("{}.STR", kind.streams().next().unwrap()));
            fs::write(&one, b"").unwrap();
            assert_eq!(read(), None);
            fs::remove_file(&one).unwrap();
            assert_eq!(read(), None);
            fs::write(one, b"file").unwrap();
            fs::write(&table, "7\nID\nunknown_en").unwrap();
            assert_eq!(read(), None);
            fs::remove_file(table).unwrap();
            assert_eq!(read(), None);
        }
    }
}
