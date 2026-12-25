//! Executable code of mods (format version 5, stage 81): `.asi` modules the
//! ASI loader of the game loads from its `scripts` folder — native mods of
//! the platform `doctor_platform.asi` (`docs/analysis/asi-platform.md`) and
//! plain ASI plug-ins.
//!
//! ```json
//! "native": {
//!   "edition": "1.0.789.0",
//!   "platform_abi": 1,
//!   "required": true,
//!   "modules": [
//!     { "file": "doctor_example.asi",
//!       "payload": { "sha256": "…", "size": 123456 } }
//!   ]
//! }
//! ```
//!
//! Data of a mod cannot harm the player's computer; code can. So the rules
//! here are stricter than anywhere else in the mod manager:
//!
//! - **Nothing executable is written without the player's answer.** The
//!   answer ([`consent`], [`answer`]) is for the files the player was
//!   shown, by their hashes. A mod that comes with any other set of files —
//!   an update by the same author too — is asked about again, and until
//!   the answer its new code stays out of the game and the code before is
//!   taken away. The player may take the data of the mod without its code
//!   ([`Answer::Data`]) unless the mod says its code is `required`.
//! - **Only into the edition the code is built for** ([`EDITION`]): the
//!   executable of the game is checked as the platform module checks it.
//! - **Only plain `.asi` names in `scripts/`** ([`is_module_name`]), never
//!   the names of the toolkit's own modules, never over a file the mod
//!   manager did not write ([`NativeBlock::FileTaken`]).
//! - **Every module is checked against its hash** when the mod is installed
//!   and again before it is written, and must be a 32-bit Windows DLL
//!   ([`check_module`]).
//! - **A mod cannot ask for a newer platform than there is**
//!   ([`PLATFORM_ABI`]).
//!
//! What the mod manager wrote is recorded in `_doctor_toolkit/mods/native.json`
//! with the hash of each file. Switching a mod off, uninstalling it and
//! "Restore originals" take its modules away ([`prune`], [`remove_all`]),
//! and with the last of them the platform module and the loader — when the
//! mod manager put them there and nothing else needs them. A file changed
//! since, or one somebody else put into `scripts/`, is left alone.
//!
//! The platform module and the ASI loader are files of the toolkit
//! ([`NativeHost::detect`] finds them next to the program): the loader is
//! the toolkit's own `doctor_loader.dll` (crate `doctor-toolkit-loader`),
//! installed as `dinput8.dll` only when the game folder has no loader yet.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use super::manager::{InstalledMod, ModManager, author_words};
use super::{check_text, is_sha256};
use crate::game::write::Records;
use crate::game::{GameWrite, WriteDone};
use crate::live::SCRIPTS_DIR;
use crate::workspace::deploy::Companion;
use crate::workspace::{ApplyReport, Blob, GameLock, store::sha256_hex};
use crate::{Error, Result};

/// The edition of the game native code is installed into: the only one the
/// platform module works in.
pub const EDITION: &str = "1.0.789.0";
/// The newest ABI of the platform module this program can install.
pub const PLATFORM_ABI: u32 = doctor_toolkit_live::platform::ABI_VERSION;
/// File name of the platform module in `scripts/`.
pub const PLATFORM_FILE: &str = doctor_toolkit_live::platform::MODULE_FILE;
/// The name the toolkit's ASI loader is installed under, in the game folder.
pub const LOADER_FILE: &str = "dinput8.dll";
/// The loader as a file of the toolkit, next to the programs.
pub const LOADER_BINARY: &str = "doctor_loader.dll";
/// Most modules one mod may carry.
pub const MAX_MODULES: usize = 16;
/// Largest module accepted.
pub const MAX_MODULE_SIZE: u64 = 64 << 20;
/// Longest module file name, with `.asi`.
const MAX_MODULE_NAME: usize = 52;

/// Names in `scripts/` that belong to the toolkit: a mod cannot carry them.
pub const RESERVED: &[&str] = &[
    "doctor_live.asi",
    "doctor_render.asi",
    "doctor_crash.asi",
    "doctor_platform.asi",
    "doctor_loader.asi",
];

const RECORD_FILE: &str = "native.json";
const RECORD_FORMAT: &str = "doctor-toolkit-native";
const RECORD_VERSION: u32 = 1;
/// Owner of the platform module in [`written`].
pub const OWNER_PLATFORM: &str = "platform";
/// Owner of the toolkit's ASI loader in [`written`].
pub const OWNER_LOADER: &str = "loader";

/// `native` of `mod.json`: the executable code of a mod.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModNative {
    /// The edition of the game the code is built for: [`EDITION`].
    pub edition: String,
    /// The ABI of the platform module the modules need
    /// (`doctor_sdk::ABI_VERSION` they were built with); absent for plain
    /// ASI plug-ins, which do not use the platform.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub platform_abi: Option<u32>,
    /// The mod makes no sense without its code: it is not written into the
    /// game at all while the code cannot be installed.
    #[serde(default, skip_serializing_if = "is_false")]
    pub required: bool,
    /// The modules, sorted by file name.
    pub modules: Vec<NativeModule>,
}

#[allow(clippy::trivially_copy_pass_by_ref)]
fn is_false(value: &bool) -> bool {
    !*value
}

/// One module: a 32-bit Windows DLL for the `scripts` folder.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NativeModule {
    /// Plain file name in `scripts/`, e.g. `doctor_example.asi`.
    pub file: String,
    /// The DLL: `payloads/<sha256>` in the package.
    pub payload: Blob,
    /// What the module is, for the player.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub label: String,
}

impl NativeModule {
    /// Where the module goes, relative to the game folder.
    pub fn path(&self) -> String {
        format!("{SCRIPTS_DIR}/{}", self.file)
    }
}

/// Whether `name` may be the file of a module of a mod: lower-case letters,
/// digits, `_` and `-`, then `.asi`; no path, no name of a module of the
/// toolkit, no device name of Windows.
pub fn is_module_name(name: &str) -> bool {
    const DEVICES: [&str; 22] = [
        "con", "prn", "aux", "nul", "com1", "com2", "com3", "com4", "com5", "com6", "com7", "com8",
        "com9", "lpt1", "lpt2", "lpt3", "lpt4", "lpt5", "lpt6", "lpt7", "lpt8", "lpt9",
    ];
    let Some(stem) = name.strip_suffix(".asi") else {
        return false;
    };
    !stem.is_empty()
        && name.len() <= MAX_MODULE_NAME
        && stem.as_bytes()[0].is_ascii_alphanumeric()
        && stem
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_' || b == b'-')
        && !DEVICES.contains(&stem)
        && !RESERVED.contains(&name)
}

/// Checks that `data` is a 32-bit Windows DLL (the only thing the loader of
/// the game can load).
pub fn check_module(data: &[u8]) -> std::result::Result<(), String> {
    let u16_at = |at: usize| {
        data.get(at..at + 2)
            .map(|b| u16::from_le_bytes([b[0], b[1]]))
    };
    if data.get(..2) != Some(b"MZ") {
        return Err("not a Windows DLL (no MZ header)".into());
    }
    let pe = data
        .get(0x3C..0x40)
        .map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]) as usize)
        .filter(|&pe| pe < data.len());
    let Some(pe) = pe else {
        return Err("not a Windows DLL (no PE header)".into());
    };
    if data.get(pe..pe + 4) != Some(b"PE\0\0") {
        return Err("not a Windows DLL (no PE header)".into());
    }
    match (u16_at(pe + 4), u16_at(pe + 22)) {
        (Some(0x014C), Some(flags)) if flags & 0x2000 != 0 => Ok(()),
        (Some(0x014C), Some(_)) => Err("a program, not a DLL".into()),
        (Some(machine), _) => Err(format!(
            "built for another processor (machine {machine:#06x}); the game is 32-bit x86"
        )),
        _ => Err("not a Windows DLL (short PE header)".into()),
    }
}

/// Whether the DLL names the entry of a native mod (`doctor_mod_init`): a
/// module that says it needs the platform but does not export it is most
/// likely built wrong. A search for the name, not a walk of the exports.
pub fn names_mod_entry(data: &[u8]) -> bool {
    let needle = doctor_toolkit_live::platform::MOD_ENTRY.as_bytes();
    data.windows(needle.len()).any(|w| w == needle)
}

impl ModNative {
    /// The code of a mod being built: `modules` are (file name, DLL).
    pub fn of_modules(
        modules: &[(String, Vec<u8>)],
        platform_abi: Option<u32>,
        required: bool,
    ) -> Result<Self> {
        let mut out = Self {
            edition: EDITION.to_owned(),
            platform_abi,
            required,
            modules: Vec::new(),
        };
        for (file, data) in modules {
            check_module(data)
                .map_err(|why| Error::mod_error(format!("native module `{file}`: {why}")))?;
            out.modules.push(NativeModule {
                file: file.clone(),
                payload: Blob::of(data),
                label: String::new(),
            });
        }
        out.modules.sort_by(|a, b| a.file.cmp(&b.file));
        out.validate()?;
        Ok(out)
    }

    /// The hashes of the modules: what a question to the player shows.
    pub fn hashes(&self) -> BTreeSet<String> {
        self.modules
            .iter()
            .map(|m| m.payload.sha256.clone())
            .collect()
    }

    /// Checks the section against the format and the limits.
    pub fn validate(&self) -> Result<()> {
        let bad = |why: String| Err(Error::mod_error(format!("mod.json: `native`: {why}")));
        if self.edition != EDITION {
            return bad(format!(
                "edition `{}`: executable code is installed only into the edition {EDITION} \
                 of the game",
                self.edition.escape_debug()
            ));
        }
        if let Some(abi) = self.platform_abi
            && abi == 0
        {
            return bad("`platform_abi` 0 is not a version".into());
        }
        if self.modules.is_empty() || self.modules.len() > MAX_MODULES {
            return bad(format!("1 to {MAX_MODULES} modules are expected"));
        }
        let mut names = BTreeSet::new();
        for module in &self.modules {
            if !is_module_name(&module.file) {
                return bad(format!(
                    "bad module name `{}`: a plain file name of lower-case letters, digits, \
                     `_` and `-` ending in `.asi`, not a module of the toolkit ({})",
                    module.file.escape_debug(),
                    RESERVED.join(", ")
                ));
            }
            if !names.insert(module.file.as_str()) {
                return bad(format!("the module {} is listed twice", module.file));
            }
            if !is_sha256(&module.payload.sha256) {
                return bad(format!("{}: the hash is not a SHA-256", module.file));
            }
            if module.payload.size == 0 || module.payload.size > MAX_MODULE_SIZE {
                return bad(format!(
                    "{}: {} bytes; a module has 1 to {MAX_MODULE_SIZE}",
                    module.file, module.payload.size
                ));
            }
            check_text("native.label", &module.label, 200, true)?;
        }
        Ok(())
    }
}

// ------------------------------------------------------------- the record

/// The player's answer about the code of a mod.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Answer {
    /// The code may be installed.
    Code,
    /// Only the data of the mod; its code stays out of the game.
    Data,
}

/// What the player said about the code of a mod as it is now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Consent {
    /// The player was not asked about this mod yet: nothing executable is
    /// installed.
    Unasked,
    /// The player agreed to the code of the mod (this and later versions).
    Code,
    /// The player wants the mod without its code.
    DataOnly,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Written {
    sha256: String,
    /// While the file is being replaced, the hash of the one before: should
    /// the replacement fail, the file is still known as the mod manager's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    replacing: Option<String>,
    /// The id of the mod, [`OWNER_PLATFORM`] or [`OWNER_LOADER`].
    owner: String,
}

/// `native.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Record {
    format: String,
    version: u32,
    /// Mod id → SHA-256 of a module → the answer.
    #[serde(default)]
    consent: BTreeMap<String, BTreeMap<String, Answer>>,
    /// Mod id → the author whose mod the answer was about. Missing for the
    /// answers of the versions up to 1.4.1 until the mod is replaced
    /// ([`keep_author`]).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    authors: BTreeMap<String, String>,
    /// Path relative to the game folder → what the mod manager wrote there.
    #[serde(default)]
    written: BTreeMap<String, Written>,
}

impl Default for Record {
    fn default() -> Self {
        Self {
            format: RECORD_FORMAT.to_owned(),
            version: RECORD_VERSION,
            consent: BTreeMap::new(),
            authors: BTreeMap::new(),
            written: BTreeMap::new(),
        }
    }
}

impl Record {
    fn path(manager: &ModManager) -> PathBuf {
        manager.dir().join(RECORD_FILE)
    }

    fn load(manager: &ModManager) -> Result<Self> {
        let path = Self::path(manager);
        let text = match fs::read(&path) {
            Ok(text) => text,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Self::default()),
            Err(e) => return Err(Error::io(&path, e)),
        };
        let mut record: Self = serde_json::from_slice(&text)
            .map_err(|e| Error::mod_error(format!("{}: {e}", path.display())))?;
        if record.format != RECORD_FORMAT || record.version > RECORD_VERSION {
            return Err(Error::mod_error(format!(
                "{} was written by a newer program or is not a record of native code",
                path.display()
            )));
        }
        record.adopt_earlier_builds(manager);
        Ok(record)
    }

    /// The versions up to 1.4.1 recorded the hash of a new build before they
    /// replaced the file; when that failed, they took the build before, one
    /// the player agreed to, for a file of somebody else.
    fn adopt_earlier_builds(&mut self, manager: &ModManager) {
        for (rel, w) in &mut self.written {
            let Some(answers) = self.consent.get(&w.owner).filter(|_| w.replacing.is_none()) else {
                continue;
            };
            let there = game_file(manager.game_root(), rel).and_then(|p| hash_of(&p));
            if let Some(there) = there
                && there != w.sha256
                && answers.contains_key(&there)
            {
                w.replacing = Some(there);
            }
        }
    }

    /// The contents of the file; an empty record has none.
    fn text(&self) -> Result<Option<Vec<u8>>> {
        if self.consent.is_empty() && self.written.is_empty() {
            return Ok(None);
        }
        let mut text = serde_json::to_vec_pretty(self)
            .map_err(|e| Error::mod_error(format!("{RECORD_FILE}: {e}")))?;
        text.push(b'\n');
        Ok(Some(text))
    }

    /// Writes the record; an empty one leaves no file.
    fn save(&self, manager: &ModManager) -> Result<()> {
        let path = Self::path(manager);
        let Some(text) = self.text()? else {
            return match fs::remove_file(&path) {
                Ok(()) => Ok(()),
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
                Err(e) => Err(Error::io(&path, e)),
            };
        };
        fs::create_dir_all(manager.dir()).map_err(|e| Error::io(manager.dir(), e))?;
        crate::atomic::write(&path, &text)
    }

    /// The author the answer about `id` was about, when it is not `author`.
    fn other_author(&self, id: &str, author: &str) -> Option<String> {
        let before = self.authors.get(id)?;
        (self.consent.contains_key(id) && before.trim() != author.trim()).then(|| before.clone())
    }

    fn consent(&self, m: &InstalledMod) -> Consent {
        match &m.manifest.native {
            None => Consent::Code,
            Some(_) => self.answer_for(&m.id, &m.manifest.author),
        }
    }

    /// The answer about the code of the mod `id` by `author`. It is for the
    /// mod, whatever build of its modules it carries now: an update is not
    /// asked about again (the owner's decision; the hashes in the record say
    /// what was shown). A mod by another author under the same id is another
    /// mod, and is asked about.
    fn answer_for(&self, id: &str, author: &str) -> Consent {
        if self.other_author(id, author).is_some() {
            return Consent::Unasked;
        }
        match self.consent.get(id) {
            Some(answers) if !answers.is_empty() => {
                if answers.values().all(|a| *a == Answer::Code) {
                    Consent::Code
                } else {
                    Consent::DataOnly
                }
            }
            _ => Consent::Unasked,
        }
    }
}

/// Before the mod `id` is replaced: an answer that does not say whose mod it
/// was about (of the versions up to 1.4.1) was about the one installed now.
pub(super) fn keep_author(manager: &ModManager, id: &str) -> Result<()> {
    let Some(m) = manager.get(id).filter(|m| m.problem.is_none()) else {
        return Ok(());
    };
    let mut record = Record::load(manager)?;
    if !record.consent.contains_key(id) || record.authors.contains_key(id) {
        return Ok(());
    }
    record
        .authors
        .insert(id.to_owned(), m.manifest.author.clone());
    record.save(manager)
}

/// What the player said about the code of the installed mod `id`
/// ([`Consent::Code`] for a mod without code).
pub fn consent(manager: &ModManager, id: &str) -> Result<Consent> {
    let record = Record::load(manager)?;
    Ok(manager
        .get(id)
        .map_or(Consent::Unasked, |m| record.consent(m)))
}

/// What is said about the `code` of a mod `id` being installed.
pub(super) fn install_note(
    manager: &ModManager,
    id: &str,
    author: &str,
    code: &ModNative,
) -> Result<String> {
    let record = Record::load(manager)?;
    let files = code
        .modules
        .iter()
        .map(|m| m.file.as_str())
        .collect::<Vec<_>>()
        .join(", ");
    let shown = |sha: &String| {
        let answers = record.consent.get(id);
        answers.is_some_and(|answers| answers.contains_key(sha))
    };
    let same = code.hashes().iter().all(shown);
    Ok(match record.answer_for(id, author) {
        Consent::Code if same => {
            format!("the mod contains executable code ({files}), the same you agreed to before")
        }
        Consent::Code => format!(
            "the mod contains executable code ({files}), other than you were shown: you agreed \
             to the code of this mod before, so it goes into the game with the next write. To \
             be asked again, forget the answer first"
        ),
        Consent::DataOnly => {
            format!("the mod contains executable code ({files}); you chose to go without it")
        }
        Consent::Unasked => format!(
            "the mod contains executable code ({files}): it is installed into the game only \
             after you agree to it"
        ),
    })
}

/// Whether installing a mod `id` with the modules `sha256` would put code
/// into the game that the player was never shown: the player agreed to the
/// code of the mod (the answer holds for its later versions), and one of
/// these modules is not among the files of that answer. A person updating
/// a mod knows what they install; a program acting for them (the MCP
/// server) must not change agreed code behind the answer.
pub fn replaces_agreed_code<'a>(
    manager: &ModManager,
    id: &str,
    sha256: impl IntoIterator<Item = &'a str>,
) -> Result<bool> {
    let record = Record::load(manager)?;
    let Some(answers) = record.consent.get(id) else {
        return Ok(false);
    };
    if answers.is_empty() || !answers.values().all(|a| *a == Answer::Code) {
        return Ok(false);
    }
    Ok(sha256.into_iter().any(|hash| !answers.contains_key(hash)))
}

/// A module of a mod being built as the surfaces take it: `FILE`, or
/// `NAME.asi=FILE` to name it in `scripts/`. Returns the file name in
/// `scripts/` and the path of the DLL.
pub fn module_spec(spec: &str) -> (String, PathBuf) {
    match spec.split_once('=') {
        Some((name, path)) => (name.trim().to_owned(), PathBuf::from(path.trim())),
        None => {
            let path = PathBuf::from(spec.trim());
            let stem = path
                .file_stem()
                .map(|s| s.to_string_lossy().to_ascii_lowercase())
                .unwrap_or_default();
            (format!("{stem}.asi"), path)
        }
    }
}

/// The executable code of a mod being built, read from the disk.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct NativeSpec {
    /// The modules ([`module_spec`]).
    #[serde(default)]
    pub modules: Vec<String>,
    /// The mod makes no sense without its code.
    #[serde(default)]
    pub required: bool,
    /// Plain ASI plug-ins that do not use the platform module.
    #[serde(default)]
    pub plain: bool,
    /// The ABI of the platform module the code was built with [default:
    /// [`PLATFORM_ABI`]].
    #[serde(default)]
    pub platform_abi: Option<u32>,
}

impl NativeSpec {
    /// Reads the modules: `None` when there are none, and what the author
    /// should hear about them (a module for the platform that does not name
    /// its entry).
    pub fn read(&self) -> Result<(Option<super::NativeBuild>, Vec<String>)> {
        if self.modules.is_empty() {
            return Ok((None, Vec::new()));
        }
        let mut modules = Vec::new();
        let mut warnings = Vec::new();
        for spec in &self.modules {
            let (name, path) = module_spec(spec);
            let data = fs::read(&path).map_err(|e| Error::io(&path, e))?;
            if !self.plain && !names_mod_entry(&data) {
                warnings.push(format!(
                    "{} does not export doctor_mod_init: the platform module will not start \
                     it (a plain ASI plug-in? then build it as plain)",
                    path.display()
                ));
            }
            modules.push((name, data));
        }
        let build = super::NativeBuild {
            modules,
            platform_abi: if self.plain {
                None
            } else {
                Some(self.platform_abi.unwrap_or(PLATFORM_ABI))
            },
            required: self.required,
        };
        Ok((Some(build), warnings))
    }
}

/// Records the player's answer for mod `id` (with the hashes of its modules
/// as they are now); `None` forgets the answer, so the question is asked again.
/// Nothing is written into the game: [`sync`] installs, [`prune`] removes.
/// Refused while another program changes the mods, as every change is. A
/// surface that showed the question uses [`answer`].
pub fn set_consent(manager: &ModManager, id: &str, answer: Option<Answer>) -> Result<()> {
    let _lock = manager.hold()?;
    let m = manager
        .get(id)
        .ok_or_else(|| Error::mod_error(format!("no mod `{id}` is installed")))?;
    let Some(native) = &m.manifest.native else {
        return Err(Error::mod_error(format!(
            "mod `{id}` has no executable code: there is nothing to agree to"
        )));
    };
    let mut record = Record::load(manager)?;
    match answer {
        Some(answer) => {
            // The hashes say which files the player was shown.
            record.consent.insert(
                id.to_owned(),
                native
                    .modules
                    .iter()
                    .map(|m| (m.payload.sha256.clone(), answer))
                    .collect(),
            );
            record
                .authors
                .insert(id.to_owned(), m.manifest.author.clone());
        }
        None => {
            record.consent.remove(id);
            record.authors.remove(id);
        }
    }
    record.save(manager)
}

/// The player's answer to `question` as one change of the mods: recorded
/// ([`set_consent`]), and the code it does not allow taken out of the game
/// ([`prune`]). Refused when the mod has other files now than the question
/// showed — another program replaced it meanwhile.
pub fn answer(
    manager: &mut ModManager,
    question: &Question,
    answer: Option<Answer>,
) -> Result<NativeReport> {
    let id = question.id.as_str();
    manager.changing(|manager| {
        let shown: BTreeSet<String> = question.modules.iter().map(|f| f.sha256.clone()).collect();
        let changed = manager.get(id).is_some_and(|m| {
            let code = m.manifest.native.as_ref();
            code.is_some_and(|code| code.hashes() != shown) || m.manifest.author != question.author
        });
        if changed {
            return Err(Error::mod_error(format!(
                "the executable code of mod `{id}` was changed by another program since you \
                 were asked; look at its files and answer again"
            )));
        }
        set_consent(manager, id, answer)?;
        prune(manager)
    })
}

// ----------------------------------------------------------------- the host

/// What installing code depends on besides the mods: the game and the files
/// of the toolkit.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NativeHost {
    /// Whether the executable of the game is the edition [`EDITION`] with
    /// the places the platform module patches untouched; else why not.
    pub edition: std::result::Result<(), String>,
    /// File name of the ASI loader in the game folder, when there is one.
    pub loader: Option<String>,
    /// The platform module of the toolkit ([`PLATFORM_FILE`]).
    pub platform_binary: Option<PathBuf>,
    /// The ASI loader of the toolkit ([`LOADER_BINARY`]).
    pub loader_binary: Option<PathBuf>,
}

/// A file of the toolkit: named by the environment variable `env`, next to
/// the running program, or in the build directory of this repository.
pub(crate) fn toolkit_file(env: &str, name: &str) -> Option<PathBuf> {
    if let Some(p) = std::env::var_os(env) {
        let p = PathBuf::from(p);
        return p.is_file().then_some(p);
    }
    let mut candidates = Vec::new();
    if let Ok(exe) = std::env::current_exe()
        && let Some(dir) = exe.parent()
    {
        candidates.push(dir.join(name));
        candidates.push(dir.join("../share/doctor_toolkit").join(name));
        candidates.push(dir.join("../live").join(name));
    }
    candidates.push(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../target/live")
            .join(name),
    );
    candidates.into_iter().find(|p| p.is_file())
}

impl NativeHost {
    /// Looks at the game in `root` and for the files of the toolkit: the
    /// platform module (`DOCTOR_PLATFORM_MODULE`, `doctor_platform.asi` next
    /// to the program, `tools/build-platform-module.sh`) and the loader
    /// (`DOCTOR_LOADER_MODULE`, `doctor_loader.dll`,
    /// `tools/build-loader.sh`).
    pub fn detect(root: &Path) -> Self {
        let edition = match crate::play::find_executable(root).map(fs::read) {
            Some(Ok(data)) => doctor_toolkit_live::edition::check_file_with(
                &data,
                doctor_toolkit_live::platform::CHECKS,
            )
            .map_err(|e| e.to_string()),
            Some(Err(e)) => Err(format!("the executable cannot be read: {e}")),
            None => Err("the executable of the game is not found".to_owned()),
        };
        Self {
            edition,
            loader: crate::live::loader::find(root)
                .and_then(|l| l.file.file_name().map(|n| n.to_string_lossy().into_owned())),
            platform_binary: toolkit_file("DOCTOR_PLATFORM_MODULE", PLATFORM_FILE),
            loader_binary: toolkit_file("DOCTOR_LOADER_MODULE", LOADER_BINARY),
        }
    }

    /// A host that stands in the way of nothing and has no files to give:
    /// for [`prune`], which only takes away.
    fn permissive() -> Self {
        Self {
            edition: Ok(()),
            loader: Some(String::new()),
            platform_binary: None,
            loader_binary: None,
        }
    }
}

// ------------------------------------------------------------------ states

/// Why the code of a mod is not installed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NativeBlock {
    /// The player has not answered yet.
    Unasked,
    /// The player wants the mod without its code.
    Refused,
    /// The game is not [`EDITION`]: what the check said.
    Edition(String),
    /// The game folder has no ASI loader and the toolkit has none to install.
    NoLoader,
    /// The mod needs the platform module and the toolkit has none to install.
    NoPlatform,
    /// The mod needs a newer platform than this program installs.
    Abi { required: u32 },
    /// `scripts/` has a file of this name the mod manager did not write, or
    /// an earlier mod carries another module of this name.
    FileTaken { file: String },
    /// A module of the installed mod is damaged: what is wrong.
    Damaged(String),
    /// The file cannot be written into the game folder: why.
    Unwritable { file: String, why: String },
}

impl NativeBlock {
    /// Whether the mod cannot be written at all with this, whatever it says
    /// about `required`.
    fn always_fatal(&self) -> bool {
        matches!(self, Self::Abi { .. } | Self::Damaged(_))
    }

    /// A sentence for the person.
    pub fn describe(&self) -> String {
        match self {
            Self::Unasked => "its executable code waits for your consent; nothing executable \
                              is installed before you answer"
                .to_owned(),
            Self::Refused => "you chose to install it without its executable code".to_owned(),
            Self::Edition(why) => {
                format!("its executable code is only for the edition {EDITION} of the game ({why})")
            }
            Self::NoLoader => format!(
                "the game folder has no ASI loader ({LOADER_FILE}) and the toolkit's \
                 {LOADER_BINARY} is not next to the program; put an ASI loader into the game \
                 folder"
            ),
            Self::NoPlatform => format!(
                "its code needs {PLATFORM_FILE}, which is not next to the program (a file of \
                 the release; from the sources: tools/build-platform-module.sh)"
            ),
            Self::Abi { required } => format!(
                "its code needs version {required} of the platform of native mods, this \
                 program installs version {PLATFORM_ABI}; update Open Mod Manager \
                 (doctor_toolkit)"
            ),
            Self::FileTaken { file } => format!(
                "{SCRIPTS_DIR}/{file} is already in the game and was not installed by the \
                 mod manager (or another enabled mod carries a different {file}); it is left \
                 alone"
            ),
            Self::Damaged(why) => format!("its executable code is damaged: {why}"),
            Self::Unwritable { file, why } => format!(
                "{file} cannot be written into the game folder ({why}); close the game, or \
                 allow writing there, and write the mods again"
            ),
        }
    }
}

/// The code of an enabled mod and the game.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NativeState {
    /// Every module is in `scripts/` as the mod has it.
    Installed,
    /// Agreed to and possible, not written yet: "Apply to game" installs it.
    NotWritten,
    /// Not installed, and it will not be until this changes.
    Blocked(NativeBlock),
}

/// Whether a mod with `block` cannot be written into the game at all:
/// its code is `required`, or the block is one that no choice of the player
/// lifts.
pub fn is_fatal(block: &NativeBlock, required: bool) -> bool {
    required || block.always_fatal()
}

/// Where a file to write comes from.
#[derive(Debug, Clone)]
enum Source {
    /// A payload of the installed mod at this index.
    Payload(usize, Blob),
    /// A file of the toolkit.
    File(PathBuf),
    /// Whatever is there stays.
    Keep,
}

#[derive(Debug, Clone)]
struct Desired {
    owner: String,
    source: Source,
}

#[derive(Debug, Default)]
struct Evaluation {
    /// Enabled mods with code: id → what stands in the way, if anything.
    mods: BTreeMap<String, Option<NativeBlock>>,
    /// Path relative to the game folder → what should be there.
    desired: BTreeMap<String, Desired>,
}

/// The file `name` of `dir` whatever the case of its letters (the game runs
/// on Windows, where `Foo.asi` and `foo.asi` are one file).
fn find_ci(dir: &Path, name: &str) -> Option<PathBuf> {
    fs::read_dir(dir)
        .ok()?
        .filter_map(|e| e.ok())
        .find(|e| e.file_name().to_string_lossy().eq_ignore_ascii_case(name))
        .map(|e| e.path())
}

/// The file at the relative path `rel` (`scripts/x.asi`, `dinput8.dll`) of
/// the game, whatever the case of its name.
fn game_file(root: &Path, rel: &str) -> Option<PathBuf> {
    match rel.rsplit_once('/') {
        Some((dir, name)) => find_ci(&root.join(dir), name),
        None => find_ci(root, rel),
    }
}

fn hash_of(path: &Path) -> Option<String> {
    fs::read(path).ok().map(|data| sha256_hex(&data))
}

/// Whether the file at `rel` is the one the record says the mod manager
/// wrote: there, and unchanged — or still the one before, when replacing it
/// failed.
fn is_ours(root: &Path, record: &Record, rel: &str) -> bool {
    record.written.get(rel).is_some_and(|w| {
        game_file(root, rel)
            .and_then(|p| hash_of(&p))
            .is_some_and(|h| h == w.sha256 || Some(&h) == w.replacing.as_ref())
    })
}

fn evaluate(manager: &ModManager, host: &NativeHost, record: &Record) -> Evaluation {
    evaluate_without(manager, host, record, &BTreeMap::new())
}

/// [`evaluate`] with the mods in `unready` held back.
fn evaluate_without(
    manager: &ModManager,
    host: &NativeHost,
    record: &Record,
    unready: &BTreeMap<String, NativeBlock>,
) -> Evaluation {
    let root = manager.game_root();
    // The host may be older than the files of the toolkit it names.
    let there = |file: &Option<PathBuf>| file.clone().filter(|p| p.is_file());
    let platform_binary = there(&host.platform_binary);
    let loader_binary = there(&host.loader_binary);
    let mut eval = Evaluation::default();
    // File name → hash of the module an earlier mod puts there.
    let mut taken: BTreeMap<&str, &str> = BTreeMap::new();
    let mut going: Vec<usize> = Vec::new();
    for (index, m) in manager.mods().iter().enumerate() {
        let Some(native) = m.manifest.native.as_ref().filter(|_| m.enabled) else {
            continue;
        };
        if m.problem.is_some() {
            continue;
        }
        let block = (|| {
            if let Some(required) = native.platform_abi.filter(|&abi| abi > PLATFORM_ABI) {
                return Some(NativeBlock::Abi { required });
            }
            match record.consent(m) {
                Consent::Unasked => return Some(NativeBlock::Unasked),
                Consent::DataOnly => return Some(NativeBlock::Refused),
                Consent::Code => {}
            }
            if let Err(why) = &host.edition {
                return Some(NativeBlock::Edition(why.clone()));
            }
            for module in &native.modules {
                let rel = module.path();
                let other_mod = taken
                    .get(module.file.as_str())
                    .is_some_and(|sha| *sha != module.payload.sha256);
                let foreign = game_file(root, &rel).is_some_and(|path| {
                    !is_ours(root, record, &rel)
                        && hash_of(&path).as_deref() != Some(module.payload.sha256.as_str())
                });
                if other_mod || foreign {
                    return Some(NativeBlock::FileTaken {
                        file: module.file.clone(),
                    });
                }
            }
            unready.get(&m.id).cloned()
        })();
        if block.is_none() {
            for module in &native.modules {
                taken.insert(&module.file, &module.payload.sha256);
            }
            going.push(index);
        }
        eval.mods.insert(m.id.clone(), block);
    }

    // The platform module, for the mods that need it.
    let platform_rel = format!("{SCRIPTS_DIR}/{PLATFORM_FILE}");
    let needs_platform = |i: &usize| {
        manager.mods()[*i]
            .manifest
            .native
            .as_ref()
            .is_some_and(|n| n.platform_abi.is_some())
    };
    let mut platform = None;
    if going.iter().any(needs_platform) {
        let there = game_file(root, &platform_rel).is_some();
        let ours = is_ours(root, record, &platform_rel);
        platform = match (&platform_binary, there, ours) {
            // Ours, or none yet: the toolkit's file goes there.
            (Some(binary), _, true) | (Some(binary), false, _) => Some(Desired {
                owner: OWNER_PLATFORM.to_owned(),
                source: Source::File(binary.clone()),
            }),
            // Somebody's own platform module (an author's build): it is used
            // as it is and never recorded.
            (_, true, false) => None,
            (None, true, true) => Some(Desired {
                owner: OWNER_PLATFORM.to_owned(),
                source: Source::Keep,
            }),
            (None, false, _) => {
                going.retain(|i| {
                    let blocked = needs_platform(i);
                    if blocked {
                        eval.mods
                            .insert(manager.mods()[*i].id.clone(), Some(NativeBlock::NoPlatform));
                    }
                    !blocked
                });
                None
            }
        };
    }

    // The loader: the player's own when there is one, else the toolkit's.
    let mut loader = None;
    if !going.is_empty() {
        let there = game_file(root, LOADER_FILE).is_some();
        if is_ours(root, record, LOADER_FILE) {
            loader = Some(Desired {
                owner: OWNER_LOADER.to_owned(),
                source: loader_binary.map_or(Source::Keep, Source::File),
            });
        } else if !there
            // The host may be older than the last removal: a loader it
            // names counts only while it is there.
            && !host
                .loader
                .as_ref()
                .is_some_and(|name| name.is_empty() || game_file(root, name).is_some())
        {
            match loader_binary {
                Some(binary) => {
                    loader = Some(Desired {
                        owner: OWNER_LOADER.to_owned(),
                        source: Source::File(binary),
                    });
                }
                None => {
                    for i in going.drain(..) {
                        eval.mods
                            .insert(manager.mods()[i].id.clone(), Some(NativeBlock::NoLoader));
                    }
                    platform = None;
                }
            }
        }
    }

    for &i in &going {
        let m = &manager.mods()[i];
        for module in m.manifest.native.iter().flat_map(|n| &n.modules) {
            eval.desired.insert(
                module.path(),
                Desired {
                    owner: m.id.clone(),
                    source: Source::Payload(i, module.payload.clone()),
                },
            );
        }
    }
    if !going.is_empty() {
        if let Some(platform) = platform {
            eval.desired.insert(platform_rel, platform);
        }
        if let Some(loader) = loader {
            eval.desired.insert(LOADER_FILE.to_owned(), loader);
        }
    }
    eval
}

/// The state of the code of every enabled mod that has code, in load order.
pub fn states(manager: &ModManager, host: &NativeHost) -> Result<Vec<(String, NativeState)>> {
    let record = Record::load(manager)?;
    let eval = evaluate(manager, host, &record);
    let root = manager.game_root();
    let mut out = Vec::new();
    for m in manager.mods() {
        let Some(block) = eval.mods.get(&m.id) else {
            continue;
        };
        let state = match block {
            Some(block) => NativeState::Blocked(block.clone()),
            None => {
                let written = m
                    .manifest
                    .native
                    .iter()
                    .flat_map(|n| &n.modules)
                    .all(|module| {
                        game_file(root, &module.path())
                            .and_then(|p| hash_of(&p))
                            .is_some_and(|h| h == module.payload.sha256)
                    });
                // The platform and the loader count too: without them the
                // modules are files nobody loads.
                let rest = eval
                    .desired
                    .iter()
                    .filter(|(_, d)| d.owner == OWNER_PLATFORM || d.owner == OWNER_LOADER)
                    .all(|(rel, _)| game_file(root, rel).is_some());
                if written && rest {
                    NativeState::Installed
                } else {
                    NativeState::NotWritten
                }
            }
        };
        out.push((m.id.clone(), state));
    }
    Ok(out)
}

/// What stands in the way of the code of each enabled mod: for the checks
/// of the mod manager. A mod whose code is fine is not listed.
pub fn blocks(manager: &ModManager, host: &NativeHost) -> Result<BTreeMap<String, NativeBlock>> {
    let record = Record::load(manager)?;
    Ok(evaluate(manager, host, &record)
        .mods
        .into_iter()
        .filter_map(|(id, block)| Some((id, block?)))
        .collect())
}

/// The files the mod manager has in the game by its record, relative to the
/// game folder, with the id of the mod (or `platform`, `loader`).
pub fn written(manager: &ModManager) -> Result<Vec<(String, String)>> {
    Ok(Record::load(manager)?
        .written
        .into_iter()
        .map(|(rel, w)| (rel, w.owner))
        .collect())
}

/// The code of mods switched off, removed or not agreed to that is still
/// in the game, because it could not be taken away (the game holds its DLLs
/// while it runs): paths relative to the game folder. It is taken away with
/// the next change of the mods or before the next launch, and until then
/// the game would run it.
pub fn leftovers(manager: &ModManager) -> Result<Vec<String>> {
    let record = Record::load(manager)?;
    if record.written.is_empty() {
        return Ok(Vec::new());
    }
    let root = manager.game_root();
    let wanted = evaluate(manager, &NativeHost::permissive(), &record).desired;
    Ok(record
        .written
        .keys()
        .filter(|rel| !wanted.contains_key(*rel) && is_ours(root, &record, rel))
        // The loader stays on purpose while there is something to load.
        .filter(|rel| *rel != LOADER_FILE || !any_modules(root))
        .cloned()
        .collect())
}

/// The mods whose code is agreed to and would be installed, but for a part
/// of it that cannot be read or a place that cannot be written: looked at
/// before the first file of the game is changed.
pub(super) fn unready(
    manager: &ModManager,
    host: &NativeHost,
) -> Result<BTreeMap<String, NativeBlock>> {
    let record = Record::load(manager)?;
    let eval = evaluate(manager, host, &record);
    let root = manager.game_root();
    let going = |platform: bool| {
        manager.mods().iter().filter(move |m| {
            m.manifest
                .native
                .as_ref()
                .is_some_and(|n| !platform || n.platform_abi.is_some())
        })
    };
    let mut out = BTreeMap::new();
    for (rel, desired) in &eval.desired {
        let block = match read_source(manager, rel, &desired.source) {
            Ok(None) => continue,
            Ok(Some(data)) => match cannot_write(root, rel, &sha256_hex(&data)) {
                None => continue,
                Some(why) => NativeBlock::Unwritable {
                    file: rel.clone(),
                    why,
                },
            },
            Err(error) => NativeBlock::Damaged(error.to_string()),
        };
        match desired.owner.as_str() {
            owner @ (OWNER_PLATFORM | OWNER_LOADER) if rel_of_toolkit(rel) => {
                for m in going(owner == OWNER_PLATFORM) {
                    if eval.mods.get(&m.id) == Some(&None) {
                        out.entry(m.id.clone()).or_insert_with(|| block.clone());
                    }
                }
            }
            owner => {
                out.insert(owner.to_owned(), block);
            }
        }
    }
    Ok(out)
}

/// Whether the file at `rel` is one of the toolkit: a mod may be called
/// `platform` or `loader` too.
fn rel_of_toolkit(rel: &str) -> bool {
    rel == LOADER_FILE || rel.strip_prefix(SCRIPTS_DIR) == Some(&format!("/{PLATFORM_FILE}"))
}

/// What goes to `rel`, read and checked; `None`: whatever is there stays.
fn read_source(manager: &ModManager, rel: &str, source: &Source) -> Result<Option<Vec<u8>>> {
    match source {
        Source::Keep => Ok(None),
        Source::Payload(index, blob) => {
            // The store checks the hash; the DLL is checked again.
            let m = &manager.mods()[*index];
            let data = m.store().get(blob)?;
            check_module(&data)
                .map_err(|why| Error::mod_error(format!("mod `{}`: {rel}: {why}", m.id)))?;
            Ok(Some(data))
        }
        Source::File(path) => fs::read(path).map(Some).map_err(|e| Error::io(path, e)),
    }
}

/// Why a file with the hash `sha256` cannot be put at `rel`: a file is made
/// next to it and taken away again, and on Windows the one there is opened
/// for writing, which a running game does not allow. `None` when it can, or
/// is there already.
fn cannot_write(root: &Path, rel: &str, sha256: &str) -> Option<String> {
    let there = game_file(root, rel);
    if there.as_deref().and_then(hash_of).as_deref() == Some(sha256) {
        return None;
    }
    let target = there.clone().unwrap_or_else(|| root.join(rel));
    let folder = target.ancestors().skip(1).find(|dir| dir.is_dir())?;
    let probe = folder.join(format!(
        ".native-{}{}",
        std::process::id(),
        crate::atomic::TEMP_SUFFIX
    ));
    let made = fs::File::create(&probe).map(drop);
    let _ = fs::remove_file(&probe);
    if let Err(error) = made {
        return Some(error.to_string());
    }
    #[cfg(windows)]
    if let Some(file) = there
        && let Err(error) = fs::OpenOptions::new().write(true).open(file)
    {
        return Some(error.to_string());
    }
    None
}

// ------------------------------------------------------------ the question

/// One file of the question to the player.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QuestionFile {
    /// Where it goes, relative to the game folder.
    pub path: String,
    pub sha256: String,
    pub size: u64,
}

/// What the player is asked before the code of a mod is installed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Question {
    pub id: String,
    pub name: String,
    pub version: String,
    pub author: String,
    /// The author of the mod the player answered about before, when this one
    /// under the same id is by another: that answer does not hold for it.
    pub author_before: Option<String>,
    /// The mod is not installed at all without its code.
    pub required: bool,
    /// The modules of the mod: code of its author.
    pub modules: Vec<QuestionFile>,
    /// Files of the toolkit that come with them when they are not in the
    /// game yet: the platform module, the ASI loader.
    pub toolkit: Vec<QuestionFile>,
    /// What stands in the way besides the answer (another edition, no
    /// loader…): the code will not be installed even after a "yes".
    pub obstacle: Option<NativeBlock>,
}

impl Question {
    /// The question as lines of text, for the command line.
    pub fn lines(&self) -> Vec<String> {
        let mut out = vec![format!(
            "mod `{}` ({} {}{}) contains EXECUTABLE CODE, not only data: it runs inside the \
             game with your rights and can do anything a program can.",
            self.id,
            self.name,
            self.version,
            if self.author.is_empty() {
                String::new()
            } else {
                format!(", by {}", self.author)
            }
        )];
        if let Some(before) = &self.author_before {
            out.push(format!(
                "this is NOT the mod you answered about before: that one, with the same id, \
                 was by {}.",
                author_words(before)
            ));
        }
        out.push("files of the mod that would go into the game folder:".to_owned());
        for f in &self.modules {
            out.push(format!(
                "  {}  {} bytes  sha256 {}",
                f.path, f.size, f.sha256
            ));
        }
        if !self.toolkit.is_empty() {
            out.push("files of the toolkit that come with them:".to_owned());
            for f in &self.toolkit {
                out.push(format!(
                    "  {}  {} bytes  sha256 {}",
                    f.path, f.size, f.sha256
                ));
            }
        }
        if self.required {
            out.push("the mod does not work without its code: refuse and it is not installed into the game at all.".to_owned());
        }
        if let Some(obstacle) = &self.obstacle {
            out.push(format!("note: {}", obstacle.describe()));
        }
        out
    }
}

fn toolkit_file_entry(rel: String, binary: &Path) -> Option<QuestionFile> {
    let data = fs::read(binary).ok()?;
    Some(QuestionFile {
        path: rel,
        sha256: sha256_hex(&data),
        size: data.len() as u64,
    })
}

/// The question about the code of the installed mod `id`; `None` for a mod
/// without code.
pub fn question(manager: &ModManager, host: &NativeHost, id: &str) -> Result<Option<Question>> {
    let Some(m) = manager.get(id) else {
        return Err(Error::mod_error(format!("no mod `{id}` is installed")));
    };
    let Some(native) = &m.manifest.native else {
        return Ok(None);
    };
    let root = manager.game_root();
    let mut toolkit = Vec::new();
    let platform_rel = format!("{SCRIPTS_DIR}/{PLATFORM_FILE}");
    if native.platform_abi.is_some()
        && game_file(root, &platform_rel).is_none()
        && let Some(binary) = &host.platform_binary
    {
        toolkit.extend(toolkit_file_entry(platform_rel, binary));
    }
    if host.loader.is_none()
        && let Some(binary) = &host.loader_binary
    {
        toolkit.extend(toolkit_file_entry(LOADER_FILE.to_owned(), binary));
    }
    // What would stand in the way after a "yes": the same evaluation with
    // the answer given.
    let mut record = Record::load(manager)?;
    let author_before = record.other_author(id, &m.manifest.author);
    record
        .authors
        .insert(id.to_owned(), m.manifest.author.clone());
    record.consent.insert(
        id.to_owned(),
        native
            .hashes()
            .into_iter()
            .map(|sha| (sha, Answer::Code))
            .collect(),
    );
    let obstacle = if m.enabled {
        evaluate(manager, host, &record).mods.remove(id).flatten()
    } else if let Some(required) = native.platform_abi.filter(|&abi| abi > PLATFORM_ABI) {
        Some(NativeBlock::Abi { required })
    } else {
        host.edition.clone().err().map(NativeBlock::Edition)
    };
    Ok(Some(Question {
        id: m.id.clone(),
        name: m.manifest.name.clone(),
        version: m.manifest.version.clone(),
        author: m.manifest.author.clone(),
        author_before,
        required: native.required,
        modules: native
            .modules
            .iter()
            .map(|module| QuestionFile {
                path: module.path(),
                sha256: module.payload.sha256.clone(),
                size: module.payload.size,
            })
            .collect(),
        toolkit,
        obstacle,
    }))
}

// ------------------------------------------------------- writing, removing

/// What [`sync`], [`prune`] and [`remove_all`] did.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct NativeReport {
    /// Files written, relative to the game folder.
    pub written: Vec<String>,
    /// Files taken away.
    pub removed: Vec<String>,
    /// Enabled mods whose code was not installed, and why.
    pub blocked: Vec<(String, NativeBlock)>,
    /// What did not go as asked and did not stop the rest.
    pub warnings: Vec<String>,
}

impl NativeReport {
    pub fn is_empty(&self) -> bool {
        self.written.is_empty()
            && self.removed.is_empty()
            && self.blocked.is_empty()
            && self.warnings.is_empty()
    }

    /// Lines for the person.
    pub fn lines(&self) -> Vec<String> {
        let mut out = Vec::new();
        for rel in &self.written {
            out.push(format!("native code: installed {rel}"));
        }
        for rel in &self.removed {
            out.push(format!("native code: removed {rel}"));
        }
        for (id, block) in &self.blocked {
            out.push(format!(
                "native code of mod `{id}` is not installed: {}",
                block.describe()
            ));
        }
        out.extend(self.warnings.iter().cloned());
        out
    }
}

/// Whether a folder the loader reads has an `.asi` file: something a loader
/// is there for.
fn any_modules(root: &Path) -> bool {
    any_modules_but(root, &[])
}

/// [`any_modules`] once the files `going` (relative paths) are gone.
fn any_modules_but(root: &Path, going: &[&str]) -> bool {
    crate::live::loader::MODULE_DIRS.iter().any(|dir| {
        let list = fs::read_dir(root.join(dir)).into_iter().flatten();
        list.filter_map(|e| e.ok()).any(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            let rel = format!("{dir}/{name}");
            name.to_ascii_lowercase().ends_with(".asi")
                && !going.iter().any(|g| g.eq_ignore_ascii_case(&rel))
        })
    })
}

/// The code of the mods as a part of a write into the game: what is not
/// wanted any more goes, what is wanted comes, and the record of it changes
/// with the files.
///
/// A file that cannot be written or taken away (the game runs and holds its
/// DLLs) is told and tried again the next time, as long as the mod works
/// without its code. The code of a mod that needs it (`required`) comes with
/// the data or the whole write is undone.
pub(super) struct CodeWrite<'m> {
    manager: &'m ModManager,
    eval: Evaluation,
    record: Record,
    /// Whether files are installed, or only taken away.
    install: bool,
    /// The files of the operation, by their path in the game folder.
    planned: Vec<Planned>,
    report: NativeReport,
}

struct Planned {
    /// The path the record knows.
    rel: String,
    /// The path of the file in the game: the letters may have another case.
    file: String,
    /// What is recorded once the file is written; `None`: it is taken away.
    entry: Option<Written>,
}

impl<'m> CodeWrite<'m> {
    fn new(manager: &'m ModManager, eval: Evaluation, record: Record, install: bool) -> Self {
        let blocked = eval.mods.iter();
        let blocked = blocked.filter_map(|(id, block)| Some((id.clone(), block.clone()?)));
        Self {
            report: NativeReport {
                blocked: blocked.collect(),
                ..NativeReport::default()
            },
            manager,
            eval,
            record,
            install,
            planned: Vec::new(),
        }
    }

    /// What "Apply to game" does with the code: see [`sync`].
    pub(super) fn apply(manager: &'m ModManager, host: &NativeHost) -> Result<Self> {
        let unready = unready(manager, host)?;
        let record = Record::load(manager)?;
        let eval = evaluate_without(manager, host, &record, &unready);
        Ok(Self::new(manager, eval, record, true))
    }

    /// Takes everything away: see [`remove_all`].
    pub(super) fn remove(manager: &'m ModManager) -> Result<Self> {
        let record = Record::load(manager)?;
        Ok(Self::new(manager, Evaluation::default(), record, false))
    }

    /// Whether the mod manager wrote this into the game as part of a mod
    /// that cannot do without it.
    fn is_required(&self, owner: &str) -> bool {
        let needs = |m: &InstalledMod| {
            let code = m.manifest.native.as_ref();
            code.is_some_and(|n| {
                n.required && (owner != OWNER_PLATFORM || n.platform_abi.is_some())
            }) && self.eval.mods.get(&m.id) == Some(&None)
        };
        match owner {
            OWNER_PLATFORM | OWNER_LOADER => self.manager.mods().iter().any(needs),
            id => self.manager.get(id).is_some_and(needs),
        }
    }

    /// Relative path of the file at `path`.
    fn relative(&self, path: &Path) -> String {
        let rel = path.strip_prefix(self.manager.game_root()).unwrap_or(path);
        rel.to_string_lossy().replace('\\', "/")
    }

    fn stage_removals(&mut self, write: &mut GameWrite) -> Result<()> {
        let root = self.manager.game_root();
        // The loader last, and only when nothing is left for it to load.
        let mut unwanted: Vec<String> = self
            .record
            .written
            .keys()
            .filter(|rel| !self.eval.desired.contains_key(*rel))
            .cloned()
            .collect();
        unwanted.sort_by_key(|rel| rel == LOADER_FILE);
        for rel in unwanted {
            let Some(path) = game_file(root, &rel) else {
                self.record.written.remove(&rel);
                continue;
            };
            if !is_ours(root, &self.record, &rel) {
                // Changed since the mod manager wrote it: not ours any more.
                self.report.warnings.push(format!(
                    "native code: {rel} was changed by another program since the mod manager \
                     installed it; it is left in the game"
                ));
                self.record.written.remove(&rel);
                continue;
            }
            let going: Vec<&str> = self.planned.iter().map(|p| p.file.as_str()).collect();
            if rel == LOADER_FILE && any_modules_but(root, &going) {
                // Other modules (the crash reports, another mod) still need
                // a loader: it stays, and stays recorded.
                continue;
            }
            let file = self.relative(&path);
            write.delete(&file)?;
            write.optional(&file);
            self.planned.push(Planned {
                rel,
                file,
                entry: None,
            });
        }
        Ok(())
    }

    fn stage_files(&mut self, write: &mut GameWrite) -> Result<()> {
        let root = self.manager.game_root();
        for (rel, desired) in &self.eval.desired {
            let Some(data) = read_source(self.manager, rel, &desired.source)? else {
                continue;
            };
            let sha256 = sha256_hex(&data);
            let existing = game_file(root, rel);
            let present = existing.as_deref().and_then(hash_of);
            if present.as_deref() == Some(sha256.as_str()) {
                // There already. A file the mod manager did not write stays
                // unrecorded: it is never removed either.
                continue;
            }
            if existing.is_some() && !is_ours(root, &self.record, rel) {
                self.report.warnings.push(format!(
                    "native code: {rel} is in the game and was not installed by the mod \
                     manager; it is left alone"
                ));
                continue;
            }
            let file = existing.map_or_else(|| rel.clone(), |path| self.relative(&path));
            let required = self.is_required(&desired.owner);
            match write.create(&file, &data) {
                Ok(()) => {}
                Err(error) if required => return Err(error),
                Err(error) => {
                    self.report
                        .warnings
                        .push(not_written(rel, &error.to_string()));
                    continue;
                }
            }
            if !required {
                write.optional(&file);
            }
            self.planned.push(Planned {
                rel: rel.clone(),
                file,
                entry: Some(Written {
                    sha256,
                    replacing: present,
                    owner: desired.owner.clone(),
                }),
            });
        }
        Ok(())
    }

    /// The write has happened: takes away what the files leave behind.
    pub(super) fn conclude(self) -> NativeReport {
        let root = self.manager.game_root();
        if self
            .report
            .removed
            .iter()
            .any(|r| r.ends_with(PLATFORM_FILE))
        {
            // The log of the platform module is the toolkit's too.
            let log = doctor_toolkit_live::platform::LOG_FILE;
            let _ = fs::remove_file(root.join(SCRIPTS_DIR).join(log));
        }
        // `scripts/` goes only when nothing else is in it.
        if !self.report.removed.is_empty() {
            let _ = fs::remove_dir(root.join(SCRIPTS_DIR));
        }
        self.report
    }
}

fn not_written(rel: &str, why: &str) -> String {
    format!(
        "native code: {rel} could not be written ({why}); is the game running? Close it and \
         write the mods again"
    )
}

impl Companion for CodeWrite<'_> {
    fn stage(&mut self, write: &mut GameWrite, _: &mut ApplyReport) -> Result<()> {
        self.stage_removals(write)?;
        if self.install {
            self.stage_files(write)?;
        }
        Ok(())
    }

    fn records(&self) -> Result<Vec<(PathBuf, Option<Vec<u8>>)>> {
        // A version that knows no journal sees both builds as ours.
        let mut record = self.record.clone();
        for p in &self.planned {
            if let Some(entry) = &p.entry {
                record.written.insert(p.rel.clone(), entry.clone());
            }
        }
        let path = Record::path(self.manager);
        let differs = Some(record.text()?) != fs::read(&path).ok().map(Some);
        let in_flight = record
            .text()?
            .filter(|_| differs && !self.planned.is_empty());
        Ok(vec![(path, in_flight)])
    }

    fn has(&self, rel_path: &str) -> bool {
        self.planned.iter().any(|p| p.file == rel_path)
    }

    fn finish(
        &mut self,
        done: &WriteDone,
        _: &mut ApplyReport,
    ) -> Result<Vec<(PathBuf, Option<Vec<u8>>)>> {
        for p in &self.planned {
            let skipped = done.skipped.iter().find(|(file, _)| *file == p.file);
            match (skipped, &p.entry) {
                (None, Some(entry)) => {
                    let entry = Written {
                        replacing: None,
                        ..entry.clone()
                    };
                    self.record.written.insert(p.rel.clone(), entry);
                    self.report.written.push(p.rel.clone());
                }
                (None, None) => {
                    self.record.written.remove(&p.rel);
                    self.report.removed.push(p.rel.clone());
                }
                // The file is as it was, and so is what is known of it.
                (Some((_, why)), Some(_)) => {
                    self.report.warnings.push(not_written(&p.rel, why));
                }
                (Some((_, why)), None) => self.report.warnings.push(format!(
                    "native code: {} could not be removed ({why}); is the game running? It is \
                     removed the next time",
                    p.rel
                )),
            }
        }
        // Answers about mods that are not installed any more are forgotten.
        let manager = self.manager;
        self.record
            .consent
            .retain(|id, _| manager.get(id).is_some());
        self.record
            .authors
            .retain(|id, _| manager.get(id).is_some());
        Ok(vec![(Record::path(manager), self.record.text()?)])
    }
}

/// Does `code` as a write of its own, without data.
fn run(mut code: CodeWrite<'_>) -> Result<NativeReport> {
    let mut write = GameWrite::at(code.manager.game_root())?;
    write.written_by("mods");
    let mut unused = ApplyReport::default();
    code.stage(&mut write, &mut unused)?;
    for (path, in_flight) in code.records()? {
        write.record(&path, in_flight);
    }
    write
        .commit_with(|done| {
            Ok(Records {
                files: code.finish(done, &mut unused)?,
                ..Records::default()
            })
        })
        .map_err(|failure| failure.error)?;
    Ok(code.conclude())
}

/// Brings the code in the game folder in line with the enabled mods and the
/// player's answers: installs the modules that were agreed to (with the
/// platform module and, when the game has no ASI loader, the toolkit's
/// one), takes away those of mods switched off, removed or refused.
/// "Apply to game" calls it after the data is written.
pub fn sync(manager: &ModManager, host: &NativeHost) -> Result<NativeReport> {
    if idle(manager) {
        return Ok(NativeReport::default());
    }
    let _lock = manager.hold_current()?;
    let _game = GameLock::acquire(manager.game_root())?;
    run(CodeWrite::apply(manager, host)?)
}

/// Whether there is no code to install or to take away.
pub(super) fn idle(manager: &ModManager) -> bool {
    !manager.mods().iter().any(|m| m.manifest.native.is_some())
        && Record::load(manager).is_ok_and(|record| record == Record::default())
}

/// Takes away the code that is not wanted any more — of mods switched off,
/// uninstalled or no longer agreed to — and installs nothing. Called
/// whenever the list of mods changes.
pub fn prune(manager: &ModManager) -> Result<NativeReport> {
    if Record::load(manager)? == Record::default() {
        return Ok(NativeReport::default());
    }
    let _lock = manager.hold_current()?;
    let _game = GameLock::acquire(manager.game_root())?;
    let record = Record::load(manager)?;
    let eval = evaluate(manager, &NativeHost::permissive(), &record);
    let mut report = run(CodeWrite::new(manager, eval, record, false))?;
    // What a mod waits for is said by the checks, not by a removal.
    report.blocked.clear();
    Ok(report)
}

/// Before the game is started with the mods of `game`: the code of the
/// enabled mods is brought in line with the player's answers, as "Apply to
/// game" does ([`sync`]) — a launch that stages the data of the mods outside
/// the game folder still needs their code inside it. Returns lines for the
/// person; never fails.
pub fn prepare(game: &crate::game::GameInstance) -> Vec<String> {
    match ModManager::open(game) {
        Ok(mut manager) => manager.sync_native().lines(),
        Err(e) => vec![format!("native code: {e}")],
    }
}

/// Takes away everything the mod manager installed: "Restore originals".
/// The answers of the player stay.
pub fn remove_all(manager: &ModManager) -> Result<NativeReport> {
    if Record::load(manager)?.written.is_empty() {
        return Ok(NativeReport::default());
    }
    let _lock = manager.hold_current()?;
    let _game = GameLock::acquire(manager.game_root())?;
    run(CodeWrite::remove(manager)?)
}

impl fmt::Display for NativeState {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Installed => write!(f, "installed"),
            Self::NotWritten => write!(f, "agreed to, not written into the game yet"),
            Self::Blocked(block) => write!(f, "not installed: {}", block.describe()),
        }
    }
}

#[cfg(test)]
pub(super) mod tests;
