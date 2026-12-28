//! Mods: packages of replaced resources, their installation into a game, and
//! the checks that keep the game intact.
//!
//! A mod is a ZIP file with a manifest, `mod.json`, and the new data of every
//! resource it replaces or adds. Resources are identified by their
//! [`ResourceKey`], as in the workspace; a mod is essentially an exported
//! workspace. The manifest also records the original data each replaced
//! resource had (its SHA-256), so a mod can tell whether the game it is
//! installed into has the resources it was made for.
//!
//! Format version 2 carries what the workspace can add: new resources
//! ([`ModResource::added`]: memory policy, alignment and place in the stream)
//! and new streams ([`ModManifest::streams`]: table-of-contents entries). A
//! mod without them is still written as version 1, which older programs read.
//!
//! Format version 3 adds relations between mods and the game: the mod
//! version is semantic ([`version`]), `game.editions` lists the editions of
//! the game the mod was tested on, `requires_manager` the versions of this
//! program it needs, `depends`, `recommends` and `incompatible` name other
//! mods with conditions on their versions, and `load_after`/`load_before`
//! are soft rules of the load order ([`order`]). A mod that depends on
//! another is checked against the game with that mod applied: a patch on
//! top of a mod.
//!
//! Format version 5 adds executable code ([`native`]): `.asi` modules for
//! the `scripts` folder of the game, which the mod manager installs only
//! after the player agreed to that very code, and only into the edition of
//! the game they are built for.
//!
//! Format version 6 lets a resource be a delta ([`ModResource::delta`]):
//! the operations that turn the data the author worked on into the author's
//! data, instead of the whole resource ([`crate::resource::delta`]). The mod
//! manager folds the deltas of the enabled mods onto what the game has
//! ([`fold`]), so two mods that add objects to one SimGroup both work, and
//! a mod made on top of another survives its update. Version 7 has them for
//! variable dictionaries too, version 8 for interface files, looks and sets of
//! a parts database, and tables of venues, speech and prices.
//!
//! Format version 9 has groups of variants ([`variants`]): parts of the mod
//! the player chooses from, such as the colour of a car.
//!
//! ```text
//! example.zip
//! ├── mod.json                 manifest: metadata and resources
//! ├── preview.png              optional picture
//! └── payloads/<sha256>        new data of the resources, one file per distinct content
//! ```
//!
//! Mod files come from strangers: [`package`] reads them with limits on every
//! size and count, never extracts by entry name, and checks every payload
//! against its hash. [`manager`] installs mods into a game and writes the
//! combined result with the same machinery as the workspace (backups, atomic
//! writes, table-of-contents sizes). [`vpat`] converts the patches of the old
//! closed toolkit; [`integrity`] tells which game files differ from their
//! originals and who changed them.
//!
//! # Mods and the workspace
//!
//! The mod manager and the editor's workspace never write into the game at
//! the same time: while one has its changes in the game files, the other
//! refuses to write and says how to proceed. An author tests a workspace
//! together with other mods by installing the workspace as a mod
//! ([`manager::ModManager::install_workspace`]).

pub mod collection;
pub mod compare;
pub mod fold;
pub mod info;
pub mod integrity;
pub mod lock;
pub mod manager;
pub use manager::layers;
pub mod native;
pub mod order;
pub mod package;
pub mod places;
pub mod reconcile;
pub mod universal;
pub mod update;
pub mod variants;
pub mod version;
pub mod vpat;

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::game::GameInstance;
use crate::game_types::MessageId;
use crate::resource::delta;
use crate::workspace::{
    Added, Blob, Deployment, FileKey, GameFingerprint, NewStream, ResourceKey, StorageChoice,
    Workspace,
};
use crate::{Error, Result};

pub use info::{FileInfo, FileKind, file_info};
pub use lock::RegistryLock;
pub use manager::{InstalledMod, ModManager};
pub use native::{ModNative, NativeModule};
pub use package::ModArchive;
pub use variants::{Choice, Pick, Variant, VariantGroup};

/// Value of the `format` field of `mod.json`.
pub const FORMAT: &str = "doctor-toolkit-mod";
/// Current version of the mod format: 2 added new resources and new
/// streams, 3 dependencies, editions and rules of the load order, 4 files of
/// the `.viv` archives (voice lines and other streamed sounds) and child
/// streams that load with their parent, 5 executable code (`native`), 6
/// resources stored as deltas, 7 deltas of variable dictionaries and removed
/// resources, 8 deltas of interface files and other resources many mods
/// change, 9 groups of variants and deltas of sound banks.
/// Format 10 selects a checked data variant before installation.
/// Format 11 also preserves player choices, Lua sources and native code.
pub const FORMAT_VERSION: u32 = universal::EXTENDED;
/// The first format version that can add resources and streams.
pub const ADDING_VERSION: u32 = 2;
/// The first format version with relations: dependencies, editions, load order.
pub const RELATIONS_VERSION: u32 = 3;
/// The first format version that carries files of the archives.
pub const FILES_VERSION: u32 = 4;
/// The first format version that carries executable code. The managers that
/// read versions 3 and 4 skip fields they do not know: a mod with code in
/// one of those versions would be installed by them without its code and
/// without a word, so the code needs a version they refuse.
pub const NATIVE_VERSION: u32 = 5;
/// The first format version in which a resource may be a delta
/// ([`ModResource::delta`]). It needs a version of its own for the reason
/// code did: the managers that read versions 3 to 5 skip the field they do
/// not know and would write the delta document into the game as if it were
/// the resource. A version they refuse makes them say "update" instead.
pub const DELTA_VERSION: u32 = 6;
/// The first format version with deltas of variable dictionaries. A manager that reads up to
/// version 6 refuses a kind it does not know, but without saying what to do;
/// the version makes it say "update".
pub const VARIABLES_VERSION: u32 = 7;
/// First format version that can remove a resource of the game
/// ([`ModResource::removed`]). It came with [`VARIABLES_VERSION`]; a program
/// of the versions before does not read such a resource at all.
pub const REMOVING_VERSION: u32 = 7;
/// The first format version with deltas of interface files, venues, the
/// strategy game, speech and prices, and with looks and sets in the delta of
/// a parts database (version 2 of that document). The managers of version 7
/// (doctor_toolkit 1.5.0) do not know them; the version makes them say
/// "update". See [`ModDelta::required_version`].
pub const SHARED_VERSION: u32 = 8;
/// The first format version with groups of variants
/// ([`ModManifest::variants`]) and with deltas of sound banks
/// ([`delta::sbk`]). The managers before it skip the field and
/// would install the mod without any of its variants, without a word.
pub const VARIANTS_VERSION: u32 = 9;
/// Name of the manifest inside a mod.
pub const MANIFEST_NAME: &str = "mod.json";
/// Directory of the payloads inside a mod.
pub const PAYLOAD_DIR: &str = "payloads";
/// Directory of the mod manager, relative to the game directory.
pub const MODS_DIR: &str = "_doctor_toolkit/mods";

/// Largest `mod.json` accepted.
pub const MAX_MANIFEST_SIZE: u64 = 32 << 20;
/// Largest preview picture accepted.
pub const MAX_PREVIEW_SIZE: u64 = 8 << 20;
/// Largest single resource accepted. The largest resource of Godfather II is
/// about 26 MiB (a sound bank).
pub const MAX_PAYLOAD_SIZE: u64 = 512 << 20;
/// Largest sum of all payload sizes of one mod.
pub const MAX_TOTAL_SIZE: u64 = 8 << 30;
/// Most resources one mod may replace (the whole game has about 212 000).
pub const MAX_RESOURCES: usize = 250_000;
/// Most entries a mod ZIP may contain.
pub const MAX_ENTRIES: usize = MAX_RESOURCES + 16;

const MAX_ID: usize = 64;
pub(crate) const MAX_NAME: usize = 200;
const MAX_VERSION: usize = 64;
const MAX_DESCRIPTION: usize = 20_000;
const MAX_URL: usize = 2_000;
const MAX_STREAM_NAME: usize = 260;
/// Most messages one mod may add.
pub const MAX_MESSAGES: usize = 10_000;
/// Most new streams one mod may create.
pub const MAX_NEW_STREAMS: usize = 10_000;
/// Most tables of contents one new stream may be listed in (the game has 25).
const MAX_STREAM_TOCS: usize = 64;
/// Largest alignment of an added resource (the game uses up to 0x1000).
const MAX_ALIGNMENT: u32 = 0x1_0000;
/// Most mods one list of relations (`depends`, `load_after`…) may name.
const MAX_RELATIONS: usize = 256;
/// Most editions one mod may list.
const MAX_EDITIONS: usize = 32;
const MAX_EDITION: usize = 64;
const MAX_REASON: usize = 1_000;

/// `mod.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModManifest {
    /// Always [`FORMAT`].
    pub format: String,
    /// Version of the format; a newer version than [`FORMAT_VERSION`] is refused.
    pub format_version: u32,
    /// Identifier: lower-case letters, digits, `-` and `_`. Installing a mod
    /// with the id of an installed one replaces it (an update).
    pub id: String,
    /// Name shown to players.
    pub name: String,
    /// Version of the mod: free text such as `1.2` up to format version 2,
    /// a semantic version from version 3 ([`version::parse_version`]).
    pub version: String,
    #[serde(default)]
    pub author: String,
    #[serde(default)]
    pub description: String,
    /// What is new in this version, in the author's words: shown before an
    /// update ([`update`]). Older managers skip the field, and
    /// [`Self::saves`]; any format version may carry them.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub changes: String,
    /// What the player should know about saves, e.g. that the mod needs a
    /// new game or must not be removed in the middle of one.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub saves: String,
    /// Home page of the mod, `http://` or `https://`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    /// Name of the preview picture in the package, e.g. `preview.png`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preview: Option<String>,
    /// The game the mod was made for.
    pub game: ModGame,
    /// Replaced and added resources, sorted by key.
    pub resources: Vec<ModResource>,
    /// Streams the mod creates (format version 2), sorted by name.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub streams: Vec<NewStream>,
    /// Where the mod came from when it was not built as a mod, e.g. `vpat`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub converted_from: Option<String>,
    /// Versions of the mod manager the mod needs, e.g. `>=0.0.5` (format version 3).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub requires_manager: Option<String>,
    /// Mods that must be installed, enabled and loaded before this one: id →
    /// condition on the version (format version 3).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub depends: BTreeMap<String, String>,
    /// Mods that go well with this one: id → condition. Only a hint.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub recommends: BTreeMap<String, String>,
    /// Mods that must not be enabled together with this one.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub incompatible: BTreeMap<String, Incompatible>,
    /// Mods this one is loaded after when they are installed (a soft rule).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub load_after: Vec<String>,
    /// Mods this one is loaded before when they are installed (a soft rule).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub load_before: Vec<String>,
    /// Messages the mod adds to the game: names its SimGroups send or hear
    /// that the game does not have, sorted. On the bus a message is
    /// `sdbm(lower(name))`, so a name here must not be a game message and
    /// must not share its hash with one ([`MessageId::custom`]). Older
    /// managers ignore the field; any format version may carry it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub messages: Vec<String>,
    /// Entries of the `.viv` archives the mod replaces or adds (format
    /// version 4), sorted by key.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub files: Vec<ModFile>,
    /// Executable code of the mod (format version 5): modules for the
    /// `scripts` folder of the game.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub native: Option<ModNative>,
    /// Lua texts of the mod's scripts, for those who want to read them: the
    /// author asked for it ([`ModInfo::script_texts`]). They do nothing in
    /// the game, so any format version may carry them; older managers skip
    /// the field and the files.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub script_texts: Vec<ModText>,
    /// Groups of variants the player chooses from (format version 9). Every
    /// other field is what the mod is without them; [`Self::chosen`] gives
    /// the mod with a choice.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub variants: Vec<VariantGroup>,
}

/// The Lua text of one script of a mod.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModText {
    /// The script.
    pub key: ResourceKey,
    /// The file in the package: `scripts/<stream>/<name>_<id>.lua`.
    pub file: String,
    pub text: Blob,
}

/// A mod another one does not work with: the versions concerned and why.
/// Written as `"id": {"versions": ">=2", "reason": "…"}` or, without a
/// reason, as `"id": ">=2"`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(from = "IncompatibleForm", into = "IncompatibleForm")]
pub struct Incompatible {
    /// Condition on the version of the other mod; `*` for every version.
    pub versions: String,
    pub reason: String,
}

impl Default for Incompatible {
    fn default() -> Self {
        Self {
            versions: "*".into(),
            reason: String::new(),
        }
    }
}

#[derive(Serialize, Deserialize)]
#[serde(untagged)]
enum IncompatibleForm {
    Short(String),
    Full {
        #[serde(default = "any_version")]
        versions: String,
        #[serde(default, skip_serializing_if = "String::is_empty")]
        reason: String,
    },
}

fn any_version() -> String {
    "*".into()
}

impl From<IncompatibleForm> for Incompatible {
    fn from(form: IncompatibleForm) -> Self {
        match form {
            IncompatibleForm::Short(versions) => Self {
                versions,
                reason: String::new(),
            },
            IncompatibleForm::Full { versions, reason } => Self { versions, reason },
        }
    }
}

impl From<Incompatible> for IncompatibleForm {
    fn from(i: Incompatible) -> Self {
        if i.reason.is_empty() {
            Self::Short(i.versions)
        } else {
            Self::Full {
                versions: i.versions,
                reason: i.reason,
            }
        }
    }
}

/// The game a mod was made for.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModGame {
    /// Profile name, e.g. `The Godfather II (PC)`. A mod for another profile is refused.
    pub profile: String,
    /// The executable of the game the mod was made on; a difference is only reported.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub executable_size: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub executable_sha256: Option<String>,
    /// Editions the mod was tested on, as [`crate::edition`] names them
    /// (`1.0.789.0`); empty: any edition (format version 3).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub editions: Vec<String>,
}

impl ModGame {
    pub fn from_fingerprint(fingerprint: &GameFingerprint) -> Self {
        let known = !fingerprint.executable_sha256.is_empty();
        Self {
            profile: fingerprint.profile.clone(),
            executable_size: known.then_some(fingerprint.executable_size),
            executable_sha256: known.then(|| fingerprint.executable_sha256.clone()),
            editions: Vec::new(),
        }
    }

    /// The edition the mod was made on, when it is a known one (`1.0.789.0`).
    pub fn made_on_edition(&self) -> Option<&'static str> {
        let known = crate::edition::known_edition(
            self.executable_size?,
            self.executable_sha256.as_deref()?,
        )?;
        Some(known.version())
    }

    /// Whether the game of `edition` (as [`crate::edition::game_edition`]
    /// gives it) is one the mod was tested on; always when the mod lists none.
    pub fn fits_edition(&self, edition: Option<&str>) -> bool {
        self.editions.is_empty()
            || edition.is_some_and(|e| self.editions.iter().any(|x| edition_matches(x, e)))
    }

    /// Whether the executable of `game` is the one the mod was made on;
    /// `None` when the mod does not say.
    pub fn same_executable(&self, game: &GameFingerprint) -> Option<bool> {
        let sha = self.executable_sha256.as_ref()?;
        Some(*sha == game.executable_sha256 && self.executable_size == Some(game.executable_size))
    }
}

/// A file of the `.viv` archives a mod replaces or adds (format version 4):
/// a streamed sound, such as a voice line. The mod manager puts it into its
/// overlay archive, as the workspace does.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModFile {
    /// `viv:audiostreams\…`; loose files are not carried by mods.
    pub key: FileKey,
    /// The new data: `payloads/<sha256>` in the package.
    pub payload: Blob,
    /// What the change is, e.g. the label of the workspace operation.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub label: String,
}

/// One resource a mod replaces, adds or changes by a delta.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "ResourceForm", into = "ResourceForm")]
pub struct ModResource {
    pub key: ResourceKey,
    /// The new data: `payloads/<sha256>` in the package. Of a delta
    /// ([`Self::delta`]), the delta document.
    pub payload: Blob,
    /// The data of the resource in the game the mod was made for; empty data
    /// for an added resource. Of a delta, the data the delta was made on,
    /// which nothing is checked against: empty data when the mod does not
    /// say (`original` is then left out of `mod.json`).
    pub original: Blob,
    pub storage: StorageChoice,
    /// What the change is, e.g. the label of the workspace operation.
    pub label: String,
    /// Set when the mod adds the resource (format version 2): its memory
    /// policy, alignment and place in the stream, as in the workspace.
    pub added: Option<Added>,
    /// Set when the payload is a delta (format version 6): the mod manager
    /// applies it to the data the resource has below this mod.
    pub delta: Option<ModDelta>,
    /// The mod takes the resource out of the game (format version 7). There
    /// is no payload then: [`Self::payload`] is empty data and is neither in
    /// `mod.json` nor in the package. [`Self::original`] is the data the mod
    /// removes, which the mod manager checks as that of a replaced resource.
    pub removed: bool,
}

impl ModResource {
    pub fn is_added(&self) -> bool {
        self.added.is_some()
    }

    /// Whether the payload is a delta and not the resource.
    pub fn is_delta(&self) -> bool {
        self.delta.is_some()
    }
}

/// What kind of delta the payload of a resource is (format version 6).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ModDelta {
    /// The kind of the delta, which is the kind of the resource.
    pub kind: delta::Kind,
    /// Version of the delta document ([`delta::FORMAT`]).
    pub format: u32,
}

impl ModDelta {
    /// The first format version of a mod that can hold this delta: the
    /// managers of the versions before do not know its kind or its document.
    pub fn required_version(&self) -> u32 {
        use delta::Kind;
        match self.kind {
            Kind::SimGroup | Kind::Lh2 | Kind::PartsDb | Kind::Wgi | Kind::Variables
                if self.format > delta::FORMAT_1 =>
            {
                SHARED_VERSION
            }
            Kind::SimGroup | Kind::Lh2 | Kind::PartsDb | Kind::Wgi => DELTA_VERSION,
            Kind::Variables => VARIABLES_VERSION,
            Kind::Apx
            | Kind::Venues
            | Kind::Strategy
            | Kind::SpeechEvents
            | Kind::Chatter
            | Kind::SpeechBank
            | Kind::Score => SHARED_VERSION,
            Kind::SoundBank => VARIANTS_VERSION,
        }
    }
}

/// [`ModResource`] as `mod.json` has it: `original` may be absent, but only
/// of a delta, and `payload` is absent of a removed resource and only there.
#[derive(Serialize, Deserialize)]
struct ResourceForm {
    key: ResourceKey,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    payload: Option<Blob>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    original: Option<Blob>,
    #[serde(default, skip_serializing_if = "StorageChoice::is_keep")]
    storage: StorageChoice,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    added: Option<Added>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    delta: Option<ModDelta>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    removed: bool,
}

impl TryFrom<ResourceForm> for ModResource {
    type Error = String;

    fn try_from(form: ResourceForm) -> std::result::Result<Self, String> {
        let original = match (form.original, &form.delta) {
            (Some(original), _) => original,
            (None, Some(_)) => Blob::of(&[]),
            (None, None) => return Err("missing field `original`".into()),
        };
        let payload = match (form.payload, form.removed) {
            (Some(payload), false) => payload,
            (None, true) => Blob::of(&[]),
            (None, false) => return Err("missing field `payload`".into()),
            (Some(_), true) => return Err("a removed resource has no `payload`".into()),
        };
        Ok(Self {
            key: form.key,
            payload,
            original,
            storage: form.storage,
            label: form.label,
            added: form.added,
            delta: form.delta,
            removed: form.removed,
        })
    }
}

impl From<ModResource> for ResourceForm {
    fn from(resource: ModResource) -> Self {
        // A delta that does not say what it was made on has no `original`.
        let unsaid = resource.delta.is_some() && resource.original == Blob::of(&[]);
        Self {
            key: resource.key,
            payload: (!resource.removed).then_some(resource.payload),
            original: (!unsaid).then_some(resource.original),
            storage: resource.storage,
            label: resource.label,
            added: resource.added,
            delta: resource.delta,
            removed: resource.removed,
        }
    }
}

/// Metadata of a mod being built.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ModInfo {
    pub id: String,
    pub name: String,
    pub version: String,
    pub author: String,
    pub description: String,
    pub url: Option<String>,
    /// Dependencies, editions and the load order (format version 3).
    pub relations: Relations,
    /// Keeps every resource whole: no deltas (format version 6), so that
    /// the mod managers before that version can install the mod. Such a
    /// mod replaces what other mods do to the same resources.
    pub whole_resources: bool,
    /// Puts the Lua texts the workspace keeps into the mod.
    pub script_texts: bool,
    /// Groups of variants (format version 9), each variant a mod file of
    /// its own ([`variants`]).
    pub variants: Vec<variants::GroupSource>,
    /// What is new in this version ([`ModManifest::changes`]).
    pub changes: String,
    /// What the player should know about saves ([`ModManifest::saves`]).
    pub saves: String,
}

/// What a mod being built says about other mods and the game (format
/// version 3). With every list empty and `requires_manager` set to
/// `Some("")`, the mod is written in an older format.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Relations {
    /// id → condition on its version.
    pub depends: BTreeMap<String, String>,
    pub recommends: BTreeMap<String, String>,
    pub incompatible: BTreeMap<String, Incompatible>,
    pub load_after: Vec<String>,
    pub load_before: Vec<String>,
    /// Editions the mod was tested on; empty: any edition (the resources
    /// are checked one by one). [`ModGame::made_on_edition`] gives the
    /// edition of the game the mod is made on, for "only this edition".
    pub editions: Vec<String>,
    /// Condition on the version of the mod manager; `None`: the first that
    /// reads the mod ([`default_requires_manager`]); `Some("")`: none.
    pub requires_manager: Option<String>,
    /// Replaced resources whose change was made on the data of a dependency
    /// rather than on the game's original: that data becomes the
    /// resource's `original` ([`add_suggested_dependencies`] fills it in).
    pub made_on: BTreeMap<ResourceKey, Blob>,
    /// The data of [`Self::made_on`], for the resources that have deltas:
    /// the build writes the difference to it. A resource of
    /// [`Self::made_on`] that has no data here stays whole.
    pub made_on_data: BTreeMap<ResourceKey, Vec<u8>>,
    /// Executable code to put into the mod (format version 5).
    pub native: Option<NativeBuild>,
}

/// The executable code of a mod being built ([`native`]).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct NativeBuild {
    /// File name in `scripts/` (`my_mod.asi`) and the DLL.
    pub modules: Vec<(String, Vec<u8>)>,
    /// The ABI of the platform module the modules were built with; `None`
    /// for plain ASI plug-ins.
    pub platform_abi: Option<u32>,
    /// The mod makes no sense without its code.
    pub required: bool,
}

impl NativeBuild {
    /// The data of the module with the hash of `blob`.
    fn payload(&self, blob: &Blob) -> Option<&[u8]> {
        self.modules
            .iter()
            .map(|(_, data)| data.as_slice())
            .find(|data| data.len() as u64 == blob.size && Blob::of(data) == *blob)
    }
}

/// A mod made of the changes of a workspace ([`mod_from_workspace`]): its
/// manifest, and the data the workspace does not have — the delta documents.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BuiltMod {
    pub manifest: ModManifest,
    /// The delta documents by their SHA-256.
    deltas: HashMap<String, Vec<u8>>,
    /// Resources of the kinds that have deltas which stay whole although
    /// deltas were asked for, each with the reason.
    pub kept_whole: Vec<(ResourceKey, KeptWhole)>,
    /// Replaced resources whose change was made on other data
    /// ([`Change::made_on`](crate::workspace::Change::made_on)) than the
    /// mod is built on — the data of its dependencies
    /// ([`Relations::made_on`]), else the game's original: the mods below
    /// were updated or are others since the edit, or the build was not
    /// told of them. The mod holds the difference to data its author did
    /// not see, so it takes back what changed there since — it removes
    /// what an update added and puts back what it removed. A rebase of the
    /// workspace makes the two the same ([`Workspace::rebase`], stage 111).
    pub stale: Vec<ResourceKey>,
    /// Scripts whose text was asked for and is not in the mod: the workspace
    /// keeps none of their bytecode.
    pub without_text: Vec<ResourceKey>,
    /// What the author should know about the variants of the mod: made on
    /// another state of it, hiding one another.
    pub variant_notes: Vec<String>,
}

/// Why a resource of a kind that has deltas is in a mod whole
/// ([`BuiltMod::kept_whole`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum KeptWhole {
    /// The change is more than the operations of a delta can say, or the
    /// operations do not give the author's bytes back ([`delta::exact`]).
    NotExact,
    /// The delta document does not take less room in the mod file than the
    /// resource: the sizes of both, deflated.
    NotSmaller { delta: u64, resource: u64 },
    /// The resource, or the data it was made on, does not read as a
    /// resource of its type.
    Unreadable(String),
    /// The change was made on the data of a dependency
    /// ([`Relations::made_on`]) that the build was not given.
    NoBase,
}

impl KeptWhole {
    pub fn describe(&self) -> String {
        match self {
            Self::NotExact => {
                "the change cannot be written as operations that give the same bytes back"
                    .to_owned()
            }
            Self::NotSmaller { delta, resource } => format!(
                "the operations take {delta} bytes in the mod file and the resource \
                 {resource}: the mod changes most of it"
            ),
            Self::Unreadable(why) => format!("the resource does not read: {why}"),
            Self::NoBase => "the data of the mod it was made on is not known".to_owned(),
        }
    }
}

impl BuiltMod {
    /// The data of the payload `blob` of the mod, built from `ws` with
    /// `info`: a delta document, a module of its code, or a payload of the
    /// workspace.
    pub fn payload(&self, ws: &Workspace, info: &ModInfo, blob: &Blob) -> Result<Vec<u8>> {
        if let Some(data) = self.deltas.get(&blob.sha256) {
            return Ok(data.clone());
        }
        match info.relations.native.as_ref().and_then(|n| n.payload(blob)) {
            Some(data) => Ok(data.to_vec()),
            None => ws.store().get(blob),
        }
    }

    /// Notes for the author on the resources that could not be deltas: the
    /// first few by name, the rest counted.
    pub fn delta_notes(&self) -> Vec<String> {
        const NAMED: usize = 8;
        let mut notes: Vec<String> = self
            .kept_whole
            .iter()
            .take(NAMED)
            .map(|(key, why)| {
                format!(
                    "{key} is in the mod whole and replaces what other mods do to it: {}",
                    why.describe()
                )
            })
            .collect();
        if self.kept_whole.len() > NAMED {
            notes.push(format!(
                "{} more resource(s) are in the mod whole for the same reasons",
                self.kept_whole.len() - NAMED
            ));
        }
        notes
    }

    /// The warning about [`Self::stale`] changes, for the author; `None`
    /// when every change was made on what the mod is built on.
    pub fn stale_note(&self) -> Option<String> {
        const NAMED: usize = 4;
        if self.stale.is_empty() {
            return None;
        }
        let mut names: Vec<String> = self
            .stale
            .iter()
            .take(NAMED)
            .map(ToString::to_string)
            .collect();
        if self.stale.len() > NAMED {
            names.push(format!("{} more", self.stale.len() - NAMED));
        }
        Some(format!(
            "{} change(s) were made on other data than the mod is built on ({}): the mods \
             below were updated or are others since the edits, and the mod takes back what \
             they changed since. Rebase the changes first (`doctor-toolkit project rebase`, \
             `workspace rebase`, Rebase in the Changes panel of the editor)",
            self.stale.len(),
            names.join(", ")
        ))
    }
}

impl Relations {
    /// No relations at all: the mod is written in format version 1 or 2.
    pub fn none() -> Self {
        Self {
            requires_manager: Some(String::new()),
            ..Self::default()
        }
    }
}

/// The condition on the mod manager a built mod gets by default: the first
/// published version that reads its format, so that players need not update
/// for nothing. A mod with executable code asks for the version of this
/// program: the code may rely on the modules that came with it.
pub fn default_requires_manager(format_version: u32, native: bool) -> String {
    match format_version {
        _ if native => format!(">={}", version::manager_version()),
        ..SHARED_VERSION => ">=1.5.0".to_owned(),
        SHARED_VERSION => ">=1.6.0".to_owned(),
        VARIANTS_VERSION => ">=1.9.0".to_owned(),
        universal::FORMAT..=universal::EXTENDED => ">=2.0.0".to_owned(),
        _ => format!(">={}", version::manager_version()),
    }
}

/// Whether the edition `entry` of a mod's list names the edition `game`
/// (`1.0.789.0`): the same version, or the full id of a known edition.
pub fn edition_matches(entry: &str, game: &str) -> bool {
    entry.eq_ignore_ascii_case(game)
        || crate::edition::KNOWN
            .iter()
            .any(|k| k.id.eq_ignore_ascii_case(entry) && k.version() == game)
}

impl ModManifest {
    /// A manifest with `info` and no resources, of format version 1. Set
    /// [`Self::format_version`] to [`Self::required_version`] after adding
    /// resources or streams.
    pub fn new(info: &ModInfo, game: ModGame) -> Self {
        Self {
            format: FORMAT.to_owned(),
            format_version: 1,
            id: info.id.clone(),
            name: info.name.clone(),
            version: info.version.clone(),
            author: info.author.clone(),
            description: info.description.clone(),
            changes: info.changes.clone(),
            saves: info.saves.clone(),
            url: info.url.clone().filter(|u| !u.is_empty()),
            preview: None,
            game,
            resources: Vec::new(),
            streams: Vec::new(),
            converted_from: None,
            requires_manager: None,
            depends: BTreeMap::new(),
            recommends: BTreeMap::new(),
            incompatible: BTreeMap::new(),
            load_after: Vec::new(),
            load_before: Vec::new(),
            messages: Vec::new(),
            files: Vec::new(),
            native: None,
            script_texts: Vec::new(),
            variants: Vec::new(),
        }
    }

    /// The lowest format version that can hold this manifest: 1 for a mod
    /// that only replaces resources, 2 when it adds resources or streams, 3
    /// when it has relations ([`Self::has_relations`]), 4 when it carries
    /// files of the archives or a child stream that loads with its parent
    /// (`auto_load`: a manager older than that field would install the
    /// stream disabled without a word), 5 when it has executable code (the
    /// managers of versions 3 and 4 would install it without the code), 6
    /// when a resource is a delta (the managers of versions 3 to 5 would
    /// write the delta document into the game as the resource), 7 when a
    /// delta is one of a variable dictionary or a resource is removed, 8
    /// when a delta is one of a later kind or document
    /// ([`ModDelta::required_version`]), 9 when there are variants to choose
    /// from.
    pub fn required_version(&self) -> u32 {
        if self.is_universal() && !self.variants.is_empty() {
            return self.format_version;
        }
        if !self.variants.is_empty() {
            return VARIANTS_VERSION;
        }
        let of_resource = |r: &ModResource| match (&r.delta, r.removed) {
            (Some(delta), _) => Some(delta.required_version()),
            (None, true) => Some(REMOVING_VERSION),
            (None, false) => None,
        };
        if let Some(version) = self.resources.iter().filter_map(of_resource).max() {
            version
        } else if self.native.is_some() {
            NATIVE_VERSION
        } else if !self.files.is_empty() || self.streams.iter().any(|s| s.auto_load) {
            FILES_VERSION
        } else if self.has_relations() {
            RELATIONS_VERSION
        } else if self.streams.is_empty() && !self.resources.iter().any(ModResource::is_added) {
            1
        } else {
            ADDING_VERSION
        }
    }

    /// Whether the manifest has a field of format version 3: editions, a
    /// condition on the mod manager, dependencies or rules of the load order.
    pub fn has_relations(&self) -> bool {
        !self.game.editions.is_empty()
            || self.requires_manager.is_some()
            || !self.depends.is_empty()
            || !self.recommends.is_empty()
            || !self.incompatible.is_empty()
            || !self.load_after.is_empty()
            || !self.load_before.is_empty()
    }

    /// The version of the mod as a semantic version, if it reads as one
    /// (always from format version 3).
    pub fn semver(&self) -> Option<semver::Version> {
        version::parse_version(&self.version).ok()
    }

    /// Sets the relations of `relations` (format version 3). No editions
    /// listed means any edition: a mod of data fits wherever its resources do.
    pub fn set_relations(&mut self, relations: &Relations) {
        self.depends = relations.depends.clone();
        self.recommends = relations.recommends.clone();
        self.incompatible = relations.incompatible.clone();
        self.load_after = relations.load_after.clone();
        self.load_before = relations.load_before.clone();
        self.game.editions = relations.editions.clone();
        self.requires_manager = match &relations.requires_manager {
            Some(text) if text.trim().is_empty() => None,
            Some(text) => Some(text.trim().to_owned()),
            // The least; `set_version` knows what the mod holds.
            None => Some(default_requires_manager(RELATIONS_VERSION, false)),
        };
    }

    /// Sets the format version by what the mod holds and, unless `relations`
    /// name one, the condition on the mod manager.
    pub(crate) fn set_version(&mut self, relations: &Relations) {
        self.format_version = self.required_version();
        if relations.requires_manager.is_none() {
            let native = self.native.is_some();
            self.requires_manager = Some(default_requires_manager(self.format_version, native));
        }
    }

    /// Remarks that do not stop the mod: editions this program does not know.
    pub fn warnings(&self) -> Vec<String> {
        let known = || {
            crate::edition::KNOWN
                .iter()
                .map(|k| k.version())
                .collect::<Vec<_>>()
                .join(", ")
        };
        self.game
            .editions
            .iter()
            .filter(|e| {
                !crate::edition::KNOWN
                    .iter()
                    .any(|k| k.version().eq_ignore_ascii_case(e) || k.id.eq_ignore_ascii_case(e))
            })
            .map(|e| {
                format!(
                    "mod.json: the edition `{}` is not known to this program (known: {})",
                    e.escape_debug(),
                    known()
                )
            })
            .collect()
    }

    /// Parses and validates `mod.json`.
    pub fn parse(json: &[u8]) -> Result<Self> {
        Self::parse_up_to(json, FORMAT_VERSION)
    }

    /// [`Self::parse`] by a program that reads format versions up to
    /// `newest`: what an older mod manager says about a newer mod.
    pub fn parse_up_to(json: &[u8], newest: u32) -> Result<Self> {
        if json.len() as u64 > MAX_MANIFEST_SIZE {
            return Err(Error::mod_error("mod.json is too large"));
        }
        // The format first, so that a newer format gets a clear message
        // instead of a complaint about a field.
        let head: serde_json::Value = serde_json::from_slice(json)
            .map_err(|e| Error::mod_error(format!("mod.json is not valid JSON: {e}")))?;
        if head.get("format").and_then(|f| f.as_str()) != Some(FORMAT) {
            return Err(Error::mod_error(
                "mod.json is not a doctor_toolkit mod manifest (wrong `format`)",
            ));
        }
        if let Some(version) = head.get("format_version").and_then(|v| v.as_u64())
            && version > u64::from(newest)
        {
            return Err(Error::mod_error(format!(
                "the mod uses format version {version}; this program reads up to \
                 {newest}. Update Open Mod Manager (doctor_toolkit) to install it"
            )));
        }
        let manifest: Self =
            serde_json::from_value(head).map_err(|e| Error::mod_error(format!("mod.json: {e}")))?;
        manifest.validate()?;
        Ok(manifest)
    }

    /// The manifest as JSON.
    pub fn to_json(&self) -> Result<Vec<u8>> {
        let mut text = serde_json::to_vec_pretty(self)
            .map_err(|e| Error::mod_error(format!("mod.json: {e}")))?;
        text.push(b'\n');
        Ok(text)
    }

    /// SHA-256 of the manifest as this program writes it ([`Self::to_json`]):
    /// it names every payload by its hash, so two builds of a mod with the
    /// same version number but other data differ in it. A project records
    /// it for each mod of its base (`crate::project::base`).
    pub fn sha256(&self) -> String {
        crate::workspace::store::sha256_hex(&self.to_json().unwrap_or_default())
    }

    /// Checks every field against the format and the limits.
    pub fn validate(&self) -> Result<()> {
        let bad = |why: String| Err(Error::mod_error(format!("mod.json: {why}")));
        if self.format != FORMAT {
            return bad(format!("`format` must be `{FORMAT}`"));
        }
        if self.format_version == 0 || self.format_version > FORMAT_VERSION {
            return bad(format!(
                "unsupported format version {}",
                self.format_version
            ));
        }
        self.validate_universal()?;
        validate_id(&self.id)?;
        check_text("name", &self.name, MAX_NAME, false)?;
        check_text("version", &self.version, MAX_VERSION, false)?;
        check_text("author", &self.author, MAX_NAME, true)?;
        check_text("description", &self.description, MAX_DESCRIPTION, true)?;
        check_text("changes", &self.changes, MAX_DESCRIPTION, true)?;
        check_text("saves", &self.saves, MAX_DESCRIPTION, true)?;
        if let Some(url) = &self.url {
            check_text("url", url, MAX_URL, false)?;
            if !(url.starts_with("https://") || url.starts_with("http://")) {
                return bad("`url` must start with http:// or https://".into());
            }
        }
        if let Some(preview) = &self.preview
            && !is_preview_name(preview)
        {
            return bad(format!(
                "bad preview name `{}`: expected a plain file name ending in .png or .jpg",
                preview.escape_debug()
            ));
        }
        check_text("game.profile", &self.game.profile, MAX_NAME, false)?;
        if let Some(sha) = &self.game.executable_sha256
            && !is_sha256(sha)
        {
            return bad("`game.executable_sha256` is not a SHA-256".into());
        }
        if self.format_version < ADDING_VERSION
            && (!self.streams.is_empty() || self.resources.iter().any(ModResource::is_added))
        {
            return bad(format!(
                "format version {} cannot add resources or streams; version {ADDING_VERSION} \
                 is needed",
                self.format_version
            ));
        }
        if self.format_version < FILES_VERSION && !self.files.is_empty() {
            return bad(format!(
                "format version {} cannot carry files of the archives; version \
                 {FILES_VERSION} is needed",
                self.format_version
            ));
        }
        if self.format_version < FILES_VERSION && self.streams.iter().any(|s| s.auto_load) {
            return bad(format!(
                "format version {} cannot hold a child stream that loads with its parent; \
                 version {FILES_VERSION} is needed",
                self.format_version
            ));
        }
        if let Some(native) = &self.native {
            if self.format_version < NATIVE_VERSION {
                return bad(format!(
                    "format version {} cannot carry executable code (`native`); version \
                     {NATIVE_VERSION} is needed",
                    self.format_version
                ));
            }
            native.validate()?;
        }
        validate_files(&self.files)?;
        if self.format_version < RELATIONS_VERSION && self.has_relations() {
            return bad(format!(
                "format version {} cannot have editions, dependencies or rules of the load \
                 order; version {RELATIONS_VERSION} is needed",
                self.format_version
            ));
        }
        if self.format_version >= RELATIONS_VERSION {
            self.validate_relations()?;
        }
        // A mod of files alone is a mod too: a replaced sound, a retimed
        // subtitle of a cut-scene.
        if self.resources.is_empty()
            && self.streams.is_empty()
            && self.native.is_none()
            && self.files.is_empty()
            && self.variants.is_empty()
        {
            return bad("the mod replaces no resources".into());
        }
        if self.messages.len() > MAX_MESSAGES {
            return bad(format!(
                "{} messages; at most {MAX_MESSAGES} are allowed",
                self.messages.len()
            ));
        }
        let mut hashes: HashMap<u32, &str> = HashMap::new();
        for name in &self.messages {
            check_text("messages", name, MAX_NAME, false)?;
            // Not a message of the game, and not the hash of one: the game
            // could not tell the two apart.
            if let Err(e) = MessageId::custom(&self.id, name) {
                return bad(format!("`messages`: {e}"));
            }
            if let Some(other) = hashes.insert(crate::hash::string_id(name), name)
                && !other.eq_ignore_ascii_case(name)
            {
                return bad(format!(
                    "`messages`: `{name}` and `{other}` have one hash; the game cannot tell them apart"
                ));
            }
        }
        if self.streams.len() > MAX_NEW_STREAMS {
            return bad(format!(
                "{} new streams; at most {MAX_NEW_STREAMS} are allowed",
                self.streams.len()
            ));
        }
        let new_streams = Self::validate_streams(&self.streams)?;
        let mut total = self.validate_resources(&self.resources, &new_streams)?;
        for file in &self.files {
            total = total.saturating_add(file.payload.size);
        }
        for module in self.native.iter().flat_map(|n| &n.modules) {
            total = total.saturating_add(module.payload.size);
        }
        if self.script_texts.len() > self.resources.len() {
            return bad("more texts of scripts than resources".into());
        }
        let mut files = HashSet::new();
        for text in &self.script_texts {
            if !is_text_file(&text.file) || !files.insert(&text.file) {
                return bad(format!(
                    "bad name of the text of a script `{}`",
                    text.file.escape_debug()
                ));
            }
            if !is_sha256(&text.text.sha256)
                || text.text.size > crate::workspace::sources::MAX_SOURCE as u64
            {
                return bad(format!("{}: bad size or hash of the text", text.file));
            }
            total = total.saturating_add(text.text.size);
        }
        total = total.saturating_add(self.validate_variants(&new_streams)?);
        if total > MAX_TOTAL_SIZE {
            return bad(format!(
                "the payloads add up to {total} bytes; at most {MAX_TOTAL_SIZE} are allowed"
            ));
        }
        Ok(())
    }

    /// Checks the resources of the mod, or of one variant of it; returns the
    /// sum of the sizes of their payloads.
    fn validate_resources(
        &self,
        resources: &[ModResource],
        new_streams: &HashSet<&str>,
    ) -> Result<u64> {
        let bad = |why: String| Err(Error::mod_error(format!("mod.json: {why}")));
        if resources.len() > MAX_RESOURCES {
            return bad(format!(
                "{} resources; at most {MAX_RESOURCES} are allowed",
                resources.len()
            ));
        }
        let mut keys = HashSet::new();
        let mut guids: HashMap<[u32; 4], &ModResource> = HashMap::new();
        let mut total = 0u64;
        for resource in resources {
            let key = &resource.key;
            if !keys.insert(key) {
                return bad(format!("{key} is listed twice"));
            }
            if key.stream.len() > MAX_STREAM_NAME
                || key
                    .stream
                    .split('/')
                    .any(|part| part.is_empty() || part == "..")
                || !key.stream.bytes().all(|b| b.is_ascii_graphic())
            {
                return bad(format!(
                    "bad stream name in {}",
                    key.to_string().escape_debug()
                ));
            }
            for (what, blob) in [
                ("payload", &resource.payload),
                ("original", &resource.original),
            ] {
                if !is_sha256(&blob.sha256) {
                    return bad(format!("{key}: the {what} hash is not a SHA-256"));
                }
                if blob.size > MAX_PAYLOAD_SIZE {
                    return bad(format!(
                        "{key}: the {what} is {} bytes; at most {MAX_PAYLOAD_SIZE} are allowed",
                        blob.size
                    ));
                }
            }
            check_text("label", &resource.label, MAX_NAME, true)?;
            if resource.removed {
                if self.format_version < REMOVING_VERSION {
                    return bad(format!(
                        "{key}: format version {} cannot remove resources (`removed`); version \
                         {REMOVING_VERSION} is needed",
                        self.format_version
                    ));
                }
                if resource.is_added() || resource.is_delta() {
                    return bad(format!(
                        "{key}: a removed resource is neither added nor a delta"
                    ));
                }
            }
            if let Some(delta) = &resource.delta {
                self.validate_delta(resource, delta)?;
            }
            if let Some(added) = &resource.added {
                validate_added(resource, added, new_streams)?;
                if key.ids != [0; 4]
                    && let Some(other) = guids.insert(key.ids, resource)
                    && other.payload != resource.payload
                {
                    return bad(format!(
                        "{key} and {} add the same GUID with different data; the game \
                         would load only one of them",
                        other.key
                    ));
                }
            } else if new_streams.contains(key.stream.as_str()) {
                return bad(format!(
                    "{key} replaces a resource of the new stream {}; only added resources \
                     can be in it",
                    key.stream
                ));
            }
            total = total.saturating_add(resource.payload.size);
        }
        Ok(total)
    }

    /// Checks a resource that is a delta (format version 6).
    fn validate_delta(&self, resource: &ModResource, delta: &ModDelta) -> Result<()> {
        let key = &resource.key;
        let bad = |why: String| Err(Error::mod_error(format!("mod.json: {key}: {why}")));
        if self.format_version < DELTA_VERSION {
            return bad(format!(
                "format version {} cannot hold a resource as a delta (`delta`); version \
                 {DELTA_VERSION} is needed",
                self.format_version
            ));
        }
        if delta::kind_of(key.type_id) != Some(delta.kind) {
            return bad(format!(
                "a {} delta does not fit a resource of this type",
                delta.kind
            ));
        }
        if delta.format == 0 || delta.format > delta::FORMAT {
            return bad(format!(
                "the delta is of format {}; this program reads up to {}. Update Open Mod \
                 Manager (doctor_toolkit) to install the mod",
                delta.format,
                delta::FORMAT
            ));
        }
        let needed = delta.required_version();
        if self.format_version < needed {
            return bad(format!(
                "format version {} cannot hold a {} delta of format {}; version {needed} is needed",
                self.format_version, delta.kind, delta.format
            ));
        }
        if resource.added.is_some() {
            return bad(
                "an added resource cannot be a delta: there is nothing to apply it to".into(),
            );
        }
        Ok(())
    }

    /// Checks the fields of format version 3.
    fn validate_relations(&self) -> Result<()> {
        let bad = |why: String| Err(Error::mod_error(format!("mod.json: {why}")));
        version::parse_version(&self.version)
            .map_err(|e| Error::mod_error(format!("mod.json: `version`: {e}")))?;
        let condition = |field: &str, text: &str| {
            version::Condition::parse(text)
                .map(|_| ())
                .map_err(|e| Error::mod_error(format!("mod.json: `{field}`: {e}")))
        };
        if let Some(text) = &self.requires_manager {
            condition("requires_manager", text)?;
        }
        if self.game.editions.len() > MAX_EDITIONS {
            return bad(format!("more than {MAX_EDITIONS} editions"));
        }
        let mut editions = HashSet::new();
        for edition in &self.game.editions {
            if edition.is_empty()
                || edition.len() > MAX_EDITION
                || !edition.bytes().all(|b| b.is_ascii_graphic())
            {
                return bad(format!(
                    "bad edition `{}` in `game.editions`",
                    edition.escape_debug()
                ));
            }
            if !editions.insert(edition.to_ascii_lowercase()) {
                return bad(format!("the edition {edition} is listed twice"));
            }
        }
        let lists: [(&str, Vec<&String>); 5] = [
            ("depends", self.depends.keys().collect()),
            ("recommends", self.recommends.keys().collect()),
            ("incompatible", self.incompatible.keys().collect()),
            ("load_after", self.load_after.iter().collect()),
            ("load_before", self.load_before.iter().collect()),
        ];
        for (field, ids) in &lists {
            if ids.len() > MAX_RELATIONS {
                return bad(format!("`{field}` names more than {MAX_RELATIONS} mods"));
            }
            let mut seen = HashSet::new();
            for id in ids {
                validate_id(id)
                    .map_err(|e| Error::mod_error(format!("mod.json: `{field}`: {e}")))?;
                if **id == self.id {
                    return bad(format!("`{field}` names the mod itself"));
                }
                if !seen.insert(*id) {
                    return bad(format!("`{field}` lists `{id}` twice"));
                }
            }
        }
        for (id, text) in &self.depends {
            condition(&format!("depends.{id}"), text)?;
            if self.incompatible.contains_key(id) {
                return bad(format!("`{id}` is both a dependency and incompatible"));
            }
            if self.load_before.contains(id) {
                return bad(format!(
                    "`{id}` is a dependency, so it is loaded before this mod, not after it \
                     (`load_before`)"
                ));
            }
        }
        for (id, text) in &self.recommends {
            condition(&format!("recommends.{id}"), text)?;
        }
        for (id, incompatible) in &self.incompatible {
            condition(&format!("incompatible.{id}"), &incompatible.versions)?;
            if incompatible.reason.len() > MAX_REASON
                || incompatible
                    .reason
                    .chars()
                    .any(|c| c.is_control() && c != '\n')
            {
                return bad(format!(
                    "the reason of `incompatible.{id}` is longer than {MAX_REASON} bytes or \
                     contains control characters"
                ));
            }
        }
        if let Some(id) = self
            .load_after
            .iter()
            .find(|id| self.load_before.contains(id))
        {
            return bad(format!(
                "`{id}` is both in `load_after` and in `load_before`"
            ));
        }
        Ok(())
    }

    /// Checks new streams; returns their names.
    fn validate_streams(streams: &[NewStream]) -> Result<HashSet<&str>> {
        let bad = |why: String| Err(Error::mod_error(format!("mod.json: {why}")));
        let mut names = HashSet::new();
        let mut hashes = HashSet::new();
        for stream in streams {
            let name = &stream.name;
            if !is_new_stream_name(name) {
                return bad(format!(
                    "bad new stream name `{}`: use lower-case letters, digits, `_`, `-` and \
                     `.` in parts separated by `/`",
                    name.escape_debug()
                ));
            }
            if !names.insert(name.as_str()) {
                return bad(format!("the new stream {name} is listed twice"));
            }
            if stream.hash == 0 || !hashes.insert(stream.hash) {
                return bad(format!(
                    "the new stream {name} has a zero or repeated hash {:08x}",
                    stream.hash
                ));
            }
            if stream.guid.len() != 32 || !stream.guid.bytes().all(|b| b.is_ascii_hexdigit()) {
                return bad(format!(
                    "the GUID of the new stream {name} is not 32 hexadecimal digits"
                ));
            }
            if !is_stream_name(&stream.parent) || stream.parent == *name {
                return bad(format!("bad parent of the new stream {name}"));
            }
            if stream.tocs.is_empty() || stream.tocs.len() > MAX_STREAM_TOCS {
                return bad(format!(
                    "the new stream {name} must be listed in 1 to {MAX_STREAM_TOCS} tables of \
                     contents"
                ));
            }
            let mut tocs = HashSet::new();
            for toc in &stream.tocs {
                if !is_toc_path(toc) || !tocs.insert(toc.to_ascii_lowercase()) {
                    return bad(format!(
                        "bad or repeated table of contents `{}` of the new stream {name}",
                        toc.escape_debug()
                    ));
                }
            }
            for (toc, parent) in &stream.toc_parents {
                if !tocs.contains(&toc.to_ascii_lowercase())
                    || !is_stream_name(parent)
                    || parent == name
                {
                    return bad(format!(
                        "bad parent `{}` in `{}` of the new stream {name}",
                        parent.escape_debug(),
                        toc.escape_debug()
                    ));
                }
            }
            check_text("label", &stream.label, MAX_NAME, true)?;
        }
        // A parent must be a stream of the game: tables of contents receive
        // the entries of new streams in no particular order.
        for stream in streams {
            let parents = std::iter::once(&stream.parent).chain(stream.toc_parents.values());
            for parent in parents {
                if names.contains(parent.as_str()) {
                    return bad(format!(
                        "the parent of the new stream {} is another new stream ({parent})",
                        stream.name
                    ));
                }
            }
        }
        Ok(names)
    }

    /// The resources of the mod and those of its variants.
    pub fn all_resources(&self) -> impl Iterator<Item = &ModResource> {
        let variants = self.variants.iter().flat_map(|group| &group.variants);
        self.resources
            .iter()
            .chain(variants.flat_map(|v| v.resources.iter().chain(v.regional.values().flatten())))
    }

    /// Resources the mod adds.
    pub fn added(&self) -> impl Iterator<Item = &ModResource> {
        self.resources.iter().filter(|r| r.is_added())
    }

    /// Resources of the game the mod changes: replaced, changed by a delta,
    /// or removed.
    pub fn replaced(&self) -> impl Iterator<Item = &ModResource> {
        self.resources.iter().filter(|r| !r.is_added())
    }

    /// Resources of the game the mod removes (format version 7).
    pub fn removed(&self) -> impl Iterator<Item = &ModResource> {
        self.resources.iter().filter(|r| r.removed)
    }

    /// Resources the mod changes by a delta (format version 6).
    pub fn deltas(&self) -> impl Iterator<Item = &ModResource> {
        self.resources.iter().filter(|r| r.is_delta())
    }

    /// The new stream `name`, if the mod creates it.
    pub fn new_stream(&self, name: &str) -> Option<&NewStream> {
        self.streams.iter().find(|s| s.name == name)
    }

    /// Distinct payloads of resources, files and modules of code, each once;
    /// of every variant too.
    pub fn payloads(&self) -> Vec<&Blob> {
        let mut seen = HashSet::new();
        let variants = || self.variants.iter().flat_map(|group| &group.variants);
        self.all_resources()
            .filter(|r| !r.removed)
            .map(|r| &r.payload)
            .chain(self.files.iter().map(|f| &f.payload))
            .chain(variants().flat_map(|v| v.files.iter().map(|f| &f.payload)))
            .chain(
                self.native
                    .iter()
                    .flat_map(|n| n.modules.iter().map(|m| &m.payload)),
            )
            .filter(|b| seen.insert(&b.sha256))
            .collect()
    }

    /// Sum of the sizes of the distinct payloads.
    pub fn payload_bytes(&self) -> u64 {
        self.payloads().iter().map(|b| b.size).sum()
    }

    /// Streams the mod changes or creates, sorted.
    pub fn streams(&self) -> Vec<&str> {
        let mut streams: Vec<&str> = self
            .resources
            .iter()
            .map(|r| r.key.stream.as_str())
            .chain(self.streams.iter().map(|s| s.name.as_str()))
            .collect();
        streams.sort_unstable();
        streams.dedup();
        streams
    }
}

/// Checks the files of the archives of a mod, or of one variant of it.
fn validate_files(files: &[ModFile]) -> Result<()> {
    let bad = |why: String| Err(Error::mod_error(format!("mod.json: {why}")));
    if files.len() > MAX_RESOURCES {
        return bad(format!("more than {MAX_RESOURCES} files"));
    }
    let mut file_keys = HashSet::new();
    for file in files {
        let FileKey::Archive(name) = &file.key else {
            return bad(format!(
                "{}: only archive entries can be in a mod",
                file.key
            ));
        };
        let safe = !name.is_empty()
            && name.len() <= MAX_STREAM_NAME
            && name.bytes().all(|b| b.is_ascii_graphic())
            && *name == name.to_ascii_lowercase()
            && !name.contains('/')
            && !name.starts_with("_doctor_toolkit")
            && name
                .split('\\')
                .all(|part| !part.is_empty() && part != ".." && part != ".");
        if !safe {
            return bad(format!("bad archive entry name `{}`", name.escape_debug()));
        }
        if !file_keys.insert(&file.key) {
            return bad(format!("{} is listed twice", file.key));
        }
        if !is_sha256(&file.payload.sha256) {
            return bad(format!("{}: the payload hash is not a SHA-256", file.key));
        }
        if file.payload.size > MAX_PAYLOAD_SIZE {
            return bad(format!(
                "{}: the payload is {} bytes; at most {MAX_PAYLOAD_SIZE} are allowed",
                file.key, file.payload.size
            ));
        }
        check_text("label", &file.label, MAX_NAME, true)?;
    }
    Ok(())
}

/// The manifest of a mod made of the changes of a workspace: all of them, or
/// those in `keys` ([`mod_from_workspace`]).
pub fn manifest_from_workspace(
    ws: &Workspace,
    info: &ModInfo,
    keys: Option<&[ResourceKey]>,
) -> Result<ModManifest> {
    Ok(mod_from_workspace(ws, info, keys)?.manifest)
}

/// The room `data` takes in a mod file: the payloads of a mod are deflated
/// ([`package::write_package`]).
fn stored_size(data: &[u8]) -> u64 {
    use std::io::Write as _;
    let mut encoder =
        flate2::write::DeflateEncoder::new(Vec::new(), flate2::Compression::default());
    // Writing into a vector does not fail.
    let _ = encoder.write_all(data);
    encoder.finish().map_or(data.len(), |out| out.len()) as u64
}

/// The delta that goes into a mod instead of the resource `mine`, changed
/// from `base`: the document, or why the resource stays whole.
///
/// The rule of the build: a resource goes as a delta when
/// [`delta::exact`] gives one — applying it to `base` gives `mine` byte for
/// byte — **and** the document takes less room in the mod file than the
/// resource would (both deflated, as the payloads of a mod are). A document
/// that takes more says the mod rewrites most of the resource: little of
/// the base is left for another mod to merge with, and the mod file would
/// only grow. The sizes are compared as they are stored because a document
/// is text: written as operations, an object takes two to three times its
/// bytes in the group, and about as many once both are deflated.
///
/// The sizes are not compared for a variable dictionary. One of the game
/// holds four variables on average, so the document of one new variable is
/// as large as the resource, and a whole dictionary takes the variables of
/// every other mod out of the game, with the progress they keep in saves.
pub fn delta_for(
    type_id: u32,
    base: &[u8],
    mine: &[u8],
) -> std::result::Result<Vec<u8>, KeptWhole> {
    match delta::exact(type_id, base, mine) {
        Ok(Some(document)) => {
            let merged = delta::kind_of(type_id).is_some_and(delta::Kind::is_shared);
            let (delta, resource) = (stored_size(&document), stored_size(mine));
            match merged || delta < resource {
                true => Ok(document),
                false => Err(KeptWhole::NotSmaller { delta, resource }),
            }
        }
        Ok(None) => Err(KeptWhole::NotExact),
        Err(error) => Err(KeptWhole::Unreadable(error.to_string())),
    }
}

/// A mod made of the changes of a workspace: all of them, or those in
/// `keys`. A replaced resource of a kind that has deltas
/// ([`delta::kind_of`]) goes as a delta ([`delta_for`]) from the data its
/// change was made on — the data of a dependency
/// ([`Relations::made_on_data`]), else the game's original — unless
/// `info.whole_resources`; a mod without a delta is what it was before
/// deltas, byte for byte.
pub fn mod_from_workspace(
    ws: &Workspace,
    info: &ModInfo,
    keys: Option<&[ResourceKey]>,
) -> Result<BuiltMod> {
    let mut manifest = ModManifest::new(info, ModGame::from_fingerprint(&ws.manifest().game));
    manifest.set_relations(&info.relations);
    if let Some(keys) = keys {
        for key in keys {
            if ws.change(key).is_none() {
                return Err(Error::mod_error(format!(
                    "the workspace does not change {key}"
                )));
            }
        }
    }
    let selected = || {
        ws.changes()
            .filter(|c| keys.is_none_or(|keys| keys.contains(&c.key)))
    };
    let mut deltas = HashMap::new();
    let mut kept_whole = Vec::new();
    let mut stale = Vec::new();
    for c in selected() {
        let made_on = match &c.added {
            None => info.relations.made_on.get(&c.key),
            Some(_) => None,
        };
        // The edit was made on other data than the mod is built on.
        if c.added.is_none() && c.made_on() != made_on.unwrap_or(&c.original) {
            stale.push(c.key.clone());
        }
        let mut resource = ModResource {
            key: c.key.clone(),
            payload: match c.removed {
                true => Blob::of(&[]),
                false => c.payload.clone(),
            },
            original: made_on.unwrap_or(&c.original).clone(),
            storage: c.storage,
            label: c.label.chars().take(MAX_NAME).collect(),
            added: c.added.clone(),
            delta: None,
            removed: c.removed,
        };
        if let Some(kind) = delta::kind_of(c.key.type_id)
            && c.added.is_none()
            && !c.removed
            && !info.whole_resources
        {
            // What the change was made on: the data of a dependency, else
            // the game's own.
            let base = match (made_on, info.relations.made_on_data.get(&c.key)) {
                (Some(_), Some(data)) => Some(data.clone()),
                (Some(_), None) => None,
                (None, _) => Some(ws.store().get(&c.original)?),
            };
            let made = match &base {
                Some(base) => delta_for(c.key.type_id, base, &ws.store().get(&c.payload)?),
                None => Err(KeptWhole::NoBase),
            };
            match (made, base) {
                (Ok(document), Some(base)) => {
                    resource.payload = Blob::of(&document);
                    resource.original = Blob::of(&base);
                    resource.delta = Some(ModDelta {
                        kind,
                        format: delta::Delta::parse(&document)?.format(),
                    });
                    deltas.insert(resource.payload.sha256.clone(), document);
                }
                (Err(why), _) => kept_whole.push((c.key.clone(), why)),
                (Ok(_), None) => {}
            }
        }
        manifest.resources.push(resource);
    }
    // Every new stream of the workspace, or those the selected resources go into.
    manifest.streams = ws
        .new_streams()
        .filter(|s| keys.is_none() || manifest.resources.iter().any(|r| r.key.stream == s.name))
        .map(|s| NewStream {
            label: s.label.chars().take(MAX_NAME).collect(),
            ..s.clone()
        })
        .collect();
    manifest.streams.sort_by(|a, b| a.name.cmp(&b.name));
    // Changed and new entries of the archives (voice lines, replaced
    // sounds): all of them, or those recorded by the operations of the
    // selected resources. Loose files (movies) stay out of mods.
    let recorded_with = files_recorded_with(ws, &selected().collect::<Vec<_>>());
    manifest.files = ws
        .file_changes()
        .filter(|c| matches!(c.key, FileKey::Archive(_)))
        .filter(|c| keys.is_none() || recorded_with.contains(&c.key))
        .map(|c| ModFile {
            key: c.key.clone(),
            payload: c.payload.clone(),
            label: c.label.chars().take(MAX_NAME).collect(),
        })
        .collect();
    if let Some(code) = &info.relations.native {
        manifest.native = Some(ModNative::of_modules(
            &code.modules,
            code.platform_abi,
            code.required,
        )?);
    }
    if manifest.resources.is_empty()
        && manifest.streams.is_empty()
        && manifest.files.is_empty()
        && manifest.native.is_none()
        && info.variants.is_empty()
    {
        return Err(Error::mod_error(
            "the workspace has no changes to put into a mod",
        ));
    }
    // The messages the selected SimGroups add; `validate` refuses a name
    // with the hash of a game message.
    manifest.messages = crate::logic_graph::check::check_workspace_keys(ws, |key| {
        keys.is_none_or(|keys| keys.contains(key))
    })
    .custom;
    let mut without_text = Vec::new();
    if info.script_texts {
        let scripts =
            selected().filter(|c| c.key.type_id == crate::resource::lua::TYPE_LUA && !c.removed);
        for c in scripts {
            match ws.source(&c.key).filter(|s| s.compiled == c.payload.sha256) {
                Some(source) => manifest.script_texts.push(ModText {
                    key: c.key.clone(),
                    file: text_file(&c.key, &ws.store().get(&c.payload)?),
                    text: source.text.clone(),
                }),
                None => without_text.push(c.key.clone()),
            }
        }
    }
    let mut variant_notes = Vec::new();
    for group in &info.variants {
        manifest.variants.push(read_group(
            ws,
            info,
            group,
            &mut deltas,
            &mut variant_notes,
        )?);
    }
    variant_notes.extend(manifest.variants_that_hide_others());
    manifest.set_version(&info.relations);
    manifest.validate()?;
    Ok(BuiltMod {
        manifest,
        deltas,
        kept_whole,
        stale,
        without_text,
        variant_notes,
    })
}

/// A group of variants for the mod `info` of the workspace `ws`, read from
/// its files; their payloads go into `payloads`.
fn read_group(
    ws: &Workspace,
    info: &ModInfo,
    group: &variants::GroupSource,
    payloads: &mut HashMap<String, Vec<u8>>,
    notes: &mut Vec<String>,
) -> Result<VariantGroup> {
    let mut out = VariantGroup {
        id: group.id.clone(),
        name: group.name.clone(),
        description: group.description.clone(),
        pick: group.pick,
        default: group.default.clone(),
        variants: Vec::new(),
    };
    for source in &group.variants {
        let mut variant = Variant {
            id: source.id.clone(),
            name: source.name.clone(),
            description: source.description.clone(),
            ..Variant::default()
        };
        let Some(file) = &source.file else {
            out.variants.push(variant);
            continue;
        };
        let at = format!("the variant `{}` of `{}`", source.id, group.id);
        let mut archive = ModArchive::open(file)?;
        let of = archive.manifest().clone();
        if of.native.is_some() || !of.variants.is_empty() {
            return Err(Error::mod_error(format!(
                "{at}: {} carries executable code or variants of its own; a variant has \
                 resources, streams and files only",
                file.display()
            )));
        }
        for id in of.depends.keys() {
            if *id != info.id && !info.relations.depends.contains_key(id) {
                return Err(Error::mod_error(format!(
                    "{at}: {} needs the mod `{id}`; name it in the dependencies of the mod \
                     itself, a variant has none of its own",
                    file.display()
                )));
            }
        }
        for blob in of.payloads() {
            payloads.insert(blob.sha256.clone(), archive.read_payload(blob)?);
        }
        // A delta merges with what the mod does since; a whole resource takes
        // it back.
        let older: Vec<String> = of
            .replaced()
            .filter(|r| {
                !r.is_delta()
                    && ws
                        .change(&r.key)
                        .is_some_and(|c| !c.removed && c.payload != r.original)
            })
            .map(|r| r.key.to_string())
            .collect();
        if !older.is_empty() {
            notes.push(format!(
                "{at} was made on another state of the mod ({}): what the mod changed there \
                 since may be lost with this variant. Open the variant, look at it and save it \
                 again",
                list_some(&older)
            ));
        }
        variant.resources = of.resources;
        variant.streams = of.streams;
        variant.files = of.files;
        variant.messages = of.messages;
        if variant.resources.len() + variant.files.len() + variant.streams.len() == 0 {
            notes.push(format!("{at} changes nothing"));
        }
        out.variants.push(variant);
    }
    Ok(out)
}

/// Folder of the Lua texts in a package.
pub const TEXT_DIR: &str = "scripts";
/// Longest path of a text in a package.
const MAX_TEXT_FILE: usize = 256;

/// The file of the text of script `key` with the bytecode `data`.
pub(crate) fn text_file(key: &ResourceKey, data: &[u8]) -> String {
    use crate::resource::lua::{LuaChunk, file_name};
    let source = LuaChunk::parse(data).map(|c| c.source).unwrap_or_default();
    let name: String = file_name(&source)
        .trim_end_matches(".lua")
        .chars()
        .map(|c| match c.is_ascii_alphanumeric() {
            true => c,
            false => '_',
        })
        .take(64)
        .collect();
    let stream: String = key
        .stream
        .chars()
        .map(|c| match c.is_ascii_alphanumeric() || c == '/' {
            true => c,
            false => '_',
        })
        .take(120)
        .collect();
    format!(
        "{TEXT_DIR}/{}/{name}_{:08x}.lua",
        stream.trim_matches('/'),
        key.ids[3]
    )
}

/// Whether `file` is a plain path of a Lua text in a package.
fn is_text_file(file: &str) -> bool {
    file.len() <= MAX_TEXT_FILE
        && file.ends_with(".lua")
        && file.strip_prefix(TEXT_DIR).is_some_and(|rest| {
            rest.starts_with('/')
                && rest[1..].split('/').all(|part| {
                    !part.is_empty()
                        && !part.starts_with('.')
                        && part
                            .bytes()
                            .all(|c| c.is_ascii_alphanumeric() || c == b'_' || c == b'.')
                })
        })
}

/// What a mod built from a workspace needs of the mods the mod manager has
/// written into the game ([`suggested_dependencies`]).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Suggested {
    /// id → `>=its version` (`*` for a version that is no version number).
    pub depends: BTreeMap<String, String>,
    /// For each replaced resource such mods change: the data they give it,
    /// which the change was made on.
    pub made_on: BTreeMap<ResourceKey, MadeOn>,
}

/// The data other mods give a resource a workspace changes
/// ([`Suggested::made_on`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MadeOn {
    pub blob: Blob,
    /// The ids of the mods whose data it is, in load order: one mod that
    /// replaces the resource whole, or the mods whose deltas are folded
    /// into it.
    pub mods: Vec<String>,
    /// The data itself, of a resource of a kind that has deltas: the build
    /// writes the difference to it.
    pub data: Option<Vec<u8>>,
}

/// The dependencies of a mod built from the changes of `ws` (all, or those
/// in `keys`) on the mods the mod manager has written into the game: a mod
/// is one when a change replaces a resource it changes (the editor shows
/// the game with the mod, so the change is made on the mod's data) or goes
/// into a stream it creates. The mod `own_id` itself is left out: the
/// resources are taken as the other mods give them, without the state of
/// this mod that is installed.
pub fn suggested_dependencies(
    game: &GameInstance,
    ws: &Workspace,
    keys: Option<&[ResourceKey]>,
    own_id: &str,
) -> Result<Suggested> {
    suggested_with(&ModManager::open(game)?, game, ws, keys, own_id)
}

fn suggested_with(
    manager: &ModManager,
    game: &GameInstance,
    ws: &Workspace,
    keys: Option<&[ResourceKey]>,
    own_id: &str,
) -> Result<Suggested> {
    let written = manager.written_streams();
    let mut out = Suggested::default();
    if written.is_empty() {
        return Ok(out);
    }
    let plan = manager.folded_plan(game, fold::Want::Data, |m| {
        m.enabled && m.problem.is_none() && m.id != own_id
    })?;
    let streams = manager.plan_streams();
    let mut found: Vec<usize> = Vec::new();
    for change in ws
        .changes()
        .filter(|c| keys.is_none_or(|keys| keys.contains(&c.key)))
    {
        if !written.contains(change.key.stream.as_str()) {
            continue;
        }
        if let Some((_, index)) = streams.get(&change.key.stream)
            && manager.mods()[*index].id != own_id
        {
            found.push(*index);
        }
        // What another mod removes the change brings back: it needs nothing
        // of that mod.
        let planned = plan.changes.get(&change.key);
        if let Some((planned, index)) = planned.filter(|(c, _)| !c.removed) {
            // Every mod whose delta is in the data, or the one mod that
            // gives it whole.
            let mods = match plan.folded.get(&change.key) {
                Some(mods) => mods.clone(),
                None => vec![*index],
            };
            found.extend(&mods);
            if change.added.is_none() {
                let data = match delta::kind_of(change.key.type_id) {
                    Some(_) => Some(manager.planned_data(&plan, &change.key)?),
                    None => None,
                };
                let made_on = MadeOn {
                    blob: planned.payload.clone(),
                    mods: mods.iter().map(|i| manager.mods()[*i].id.clone()).collect(),
                    data,
                };
                out.made_on.insert(change.key.clone(), made_on);
            }
        }
    }
    for index in found {
        let m = &manager.mods()[index];
        let condition = m.manifest.semver().map_or_else(
            || "*".to_owned(),
            |v| version::Condition::at_least(&v).to_string(),
        );
        out.depends.insert(m.id.clone(), condition);
    }
    Ok(out)
}

/// The folder of a workspace as the registry of the mod manager names it
/// ([`manager::InstalledMod::workspace`]).
pub(crate) fn workspace_folder(ws: &Workspace) -> PathBuf {
    let dir = ws.dir();
    std::fs::canonicalize(dir)
        .or_else(|_| std::path::absolute(dir))
        .unwrap_or_else(|_| dir.to_owned())
}

/// What the game gives the replaced resources of `ws` without the
/// workspace's own mods, where the files of the game hold such a mod. A mod
/// is the workspace's own when it was installed from this workspace
/// ([`manager::InstalledMod::workspace`]) or has one of the ids `own_ids`
/// (the id of the project the workspace belongs to): an author installs
/// the workspace as a mod and writes the mods to see it in the game, and
/// keeps editing. The file then holds the installed state of the
/// workspace's own change, which is not what the change stands on, so the
/// data is what the other enabled mods give the resource (their fold, as
/// [`suggested_dependencies`] takes it), else the game's original. Empty
/// when no such mod is enabled or nothing of it can be in the game.
///
/// For [`Workspace::stale_given`] and [`Workspace::rebase_given`].
pub fn game_without_mod(
    game: &GameInstance,
    ws: &Workspace,
    own_ids: &[&str],
) -> Result<crate::workspace::Given> {
    let mut out = crate::workspace::Given::new();
    if !mods_dir(game.root()).is_dir() {
        return Ok(out);
    }
    let manager = ModManager::open(game)?;
    let folder = workspace_folder(ws);
    let is_own = |m: &manager::InstalledMod| {
        own_ids.contains(&m.id.as_str()) || m.workspace.as_deref() == Some(folder.as_path())
    };
    let written = manager.written_streams();
    let keys: std::collections::BTreeSet<&ResourceKey> = manager
        .mods()
        .iter()
        .filter(|m| m.enabled && m.problem.is_none() && is_own(m))
        .flat_map(|m| m.manifest.replaced())
        .map(|r| &r.key)
        .filter(|key| written.contains(key.stream.as_str()))
        .filter(|key| ws.change(key).is_some_and(|c| c.added.is_none()))
        .collect();
    if keys.is_empty() {
        return Ok(out);
    }
    let plan = manager.folded_plan(game, fold::Want::Data, |m| {
        m.enabled && m.problem.is_none() && !is_own(m)
    })?;
    let mut originals = manager.originals(game);
    for key in keys {
        let data = match plan.changes.get(key) {
            Some((change, _)) if !change.removed => Some(manager.planned_data(&plan, key)?),
            _ => originals.data(key)?,
        };
        if let Some(data) = data {
            out.insert(key.clone(), data);
        }
    }
    Ok(out)
}

/// Adds [`suggested_dependencies`] to the dependencies of `info` that it
/// does not name yet (a mod it names as incompatible stays out), and
/// records the data of the dependencies the changes were made on, so that
/// the mod is checked against them ([`Relations::made_on`]). Returns the ids
/// added.
pub fn add_suggested_dependencies(
    info: &mut ModInfo,
    game: &GameInstance,
    ws: &Workspace,
    keys: Option<&[ResourceKey]>,
) -> Result<Vec<String>> {
    let suggested = suggested_dependencies(game, ws, keys, &info.id)?;
    Ok(add_suggested(info, suggested))
}

fn add_suggested(info: &mut ModInfo, suggested: Suggested) -> Vec<String> {
    let mut added = Vec::new();
    for (id, condition) in suggested.depends {
        if !info.relations.depends.contains_key(&id)
            && !info.relations.incompatible.contains_key(&id)
        {
            info.relations.depends.insert(id.clone(), condition);
            added.push(id);
        }
    }
    for (key, made_on) in suggested.made_on {
        let depends = &info.relations.depends;
        if made_on.mods.iter().all(|id| depends.contains_key(id)) {
            if let Some(data) = made_on.data {
                info.relations.made_on_data.insert(key.clone(), data);
            }
            info.relations.made_on.insert(key, made_on.blob);
        }
    }
    added
}

/// Records the data of the dependencies `info` names that the changes of
/// `ws` (all, or those in `keys`) replace ([`Relations::made_on`]), and adds
/// no dependency: for a mod whose dependencies are known — a project with a
/// base (`crate::project::base`). The data is what the mod manager checks a
/// patch on top of mods against (`ModManager::check_mods`): for each
/// replaced resource, what the enabled dependencies (also indirect ones)
/// give it — the payload of the last one that changes or adds it whole,
/// with the deltas of those above it folded in. Whether a dependency is
/// written into the game does not matter — the mod depends on it either
/// way, and is checked against it wherever it is installed. Returns how
/// many resources were made on a dependency.
pub fn add_made_on(
    info: &mut ModInfo,
    game: &GameInstance,
    manager: &ModManager,
    ws: &Workspace,
    keys: Option<&[ResourceKey]>,
) -> Result<usize> {
    let mut needed: HashSet<String> = HashSet::new();
    for id in info.relations.depends.keys() {
        needed.extend(manager.dependencies(id));
        needed.insert(id.clone());
    }
    needed.remove(&info.id);
    // As the manager gives the resources of those mods: a resource a
    // dependency changes by a delta is the fold of the deltas, not the
    // document of the last one (stage 110).
    let plan = manager.folded_plan(game, fold::Want::Data, |m| {
        m.enabled && m.problem.is_none() && needed.contains(&m.id)
    })?;
    let mut count = 0;
    for change in ws
        .changes()
        .filter(|c| c.added.is_none() && keys.is_none_or(|keys| keys.contains(&c.key)))
    {
        let planned = plan.changes.get(&change.key);
        let Some((planned, _)) = planned.filter(|(c, _)| !c.removed) else {
            continue;
        };
        // The data itself, for a resource whose change can be a delta: the
        // build writes the difference to it.
        if delta::kind_of(change.key.type_id).is_some() {
            let data = manager.planned_data(&plan, &change.key)?;
            info.relations.made_on_data.insert(change.key.clone(), data);
        }
        info.relations
            .made_on
            .insert(change.key.clone(), planned.payload.clone());
        count += 1;
    }
    Ok(count)
}

/// A preview picture for a mod being built.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Preview {
    /// `preview.png` or `preview.jpg`.
    pub name: String,
    pub data: Vec<u8>,
}

impl Preview {
    /// A PNG or JPEG picture; other formats are refused.
    pub fn from_image(data: Vec<u8>) -> Result<Self> {
        let name = if data.starts_with(b"\x89PNG\r\n\x1a\n") {
            "preview.png"
        } else if data.starts_with(&[0xff, 0xd8, 0xff]) {
            "preview.jpg"
        } else {
            return Err(Error::mod_error(
                "the preview picture must be a PNG or JPEG file",
            ));
        };
        if data.len() as u64 > MAX_PREVIEW_SIZE {
            return Err(Error::mod_error(format!(
                "the preview picture is larger than {} MiB",
                MAX_PREVIEW_SIZE >> 20
            )));
        }
        Ok(Self {
            name: name.to_owned(),
            data,
        })
    }
}

/// Result of [`build_from_workspace`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BuildReport {
    /// Version of the format the mod is written in.
    pub format_version: u32,
    /// Replaced and added resources.
    pub resources: usize,
    /// Added resources among them.
    pub added: usize,
    /// Resources of the game among them that the mod removes.
    pub removed: usize,
    /// New streams.
    pub new_streams: usize,
    /// Bytes of distinct payload data.
    pub payload_bytes: u64,
    /// Size of the written file.
    pub file_size: u64,
    /// Modules of executable code.
    pub native_modules: usize,
    /// Resources that went as deltas (format version 6): the operations
    /// instead of the resource, which merge with other mods.
    pub deltas: usize,
    /// Resources of the kinds that have deltas, the deltas among them and
    /// those that stay whole.
    pub delta_kinds: usize,
    /// What the author should know about the mod ([`BuiltMod::stale_note`]
    /// first, [`whole_sound_notes`], [`BuiltMod::delta_notes`]).
    pub notes: Vec<String>,
    /// Changes made on other data than the mod is built on
    /// ([`BuiltMod::stale`]): the mod takes back what the mods below
    /// changed since. Told in [`Self::notes`] as well.
    pub stale: Vec<ResourceKey>,
    /// Groups of variants, and the variants in them.
    pub variant_groups: usize,
    pub variants: usize,
}

/// Reads the payload `data` of the resource `resource` of a mod as the
/// delta its manifest says it is. A mod file comes from a stranger: a
/// payload that is no such document is refused when the mod is read, not
/// when it is written into the game.
pub(crate) fn read_delta(resource: &ModResource, data: &[u8]) -> Result<delta::Delta> {
    let key = &resource.key;
    let document = delta::Delta::parse(data)
        .map_err(|e| Error::mod_error(format!("{key}: the delta of the mod does not read: {e}")))?;
    match &resource.delta {
        // `mod.json` decides which managers take the mod: a document newer
        // than it says would reach one that cannot read it.
        Some(named) if named.kind == document.kind() && document.format() > named.format => {
            Err(Error::mod_error(format!(
                "{key}: the {} delta is of format {}, and mod.json says {}",
                named.kind,
                document.format(),
                named.format
            )))
        }
        Some(named) if named.kind == document.kind() => Ok(document),
        _ => Err(Error::mod_error(format!(
            "{key}: the payload is a {} delta, which is not what mod.json says",
            document.kind()
        ))),
    }
}

/// A sound of the archives from this size on is worth a note when a mod
/// carries it for its subtitles.
const BIG_SOUND: u64 = 1 << 20;

/// Notes on the streamed sounds a mod carries whole. The times of a
/// cut-scene's subtitles are in the header of its sound file, and a mod
/// replaces a file of the archives as one piece: a mod that only retimes a
/// subtitle still carries the whole sound (megabytes). The format has no
/// partial file; the note tells the author where the size comes from.
pub fn whole_sound_notes(ws: &Workspace, manifest: &ModManifest) -> Vec<String> {
    manifest
        .files
        .iter()
        .filter(|f| matches!(f.key, FileKey::Archive(_)) && f.payload.size >= BIG_SOUND)
        .filter(|f| {
            ws.store()
                .get(&f.payload)
                .is_ok_and(|data| crate::resource::tob::Tob::from_snu(&data).is_some())
        })
        .map(|f| {
            format!(
                "{} ({:.1} MB) is in the mod whole: its subtitle table is in the header of the \
                 sound file and a file of the archives is replaced as one piece, also when \
                 only the times of subtitles changed",
                f.key.name(),
                f.payload.size as f64 / 1e6
            )
        })
        .collect()
}

/// The files whose present contents an operation recorded that also changed
/// one of the `selected` resources: the sound of a cutscene goes with it, a
/// sound of another operation of the same name does not. A workspace that
/// does not have the operation any more is asked by the label.
fn files_recorded_with(ws: &Workspace, selected: &[&crate::workspace::Change]) -> HashSet<FileKey> {
    let done = &ws.operations()[..ws.head()];
    let keys: HashSet<&ResourceKey> = selected.iter().map(|c| &c.key).collect();
    let labels: HashSet<&str> = selected.iter().map(|c| c.label.as_str()).collect();
    ws.file_changes()
        .filter(|c| {
            let recorded = done.iter().rev().find(|op| {
                op.file_edits.iter().any(|e| {
                    e.key == c.key && e.after.as_ref().is_some_and(|a| a.payload == c.payload)
                })
            });
            match recorded {
                Some(op) => op.edits.iter().any(|e| keys.contains(&e.key)),
                None => labels.contains(c.label.as_str()),
            }
        })
        .map(|c| c.key.clone())
        .collect()
}

/// Builds a mod package from the changes of a workspace (all, or those in
/// `keys`) and writes it to `out`.
pub fn build_from_workspace(
    ws: &Workspace,
    info: &ModInfo,
    keys: Option<&[ResourceKey]>,
    preview: Option<&Preview>,
    out: &Path,
) -> Result<BuildReport> {
    let without_variants = crate::project::variants::note_for(ws, info)?;
    let mut built = mod_from_workspace(ws, info, keys)?;
    built.manifest.preview = preview.map(|p| p.name.clone());
    built.manifest.validate()?;
    let manifest = &built.manifest;
    let file_size =
        package::write_package(out, manifest, preview.map(|p| p.data.as_slice()), |blob| {
            built.payload(ws, info, blob)
        })?;
    let mut notes: Vec<String> = built.stale_note().into_iter().collect();
    notes.extend(without_variants);
    notes.extend(whole_sound_notes(ws, manifest));
    notes.extend(built.delta_notes());
    notes.extend(built.without_text.iter().map(|key| {
        format!(
            "{key}: the workspace keeps no text of this script as it is now; the mod has only \
             its bytecode"
        )
    }));
    notes.extend(built.variant_notes.iter().cloned());
    Ok(BuildReport {
        variant_groups: manifest.variants.len(),
        variants: manifest.variants.iter().map(|g| g.variants.len()).sum(),
        format_version: manifest.format_version,
        resources: manifest.resources.len(),
        added: manifest.added().count(),
        removed: manifest.removed().count(),
        new_streams: manifest.streams.len(),
        payload_bytes: manifest.payload_bytes(),
        file_size,
        native_modules: manifest.native.as_ref().map_or(0, |n| n.modules.len()),
        deltas: manifest.deltas().count(),
        delta_kinds: manifest
            .replaced()
            .filter(|r| !r.removed)
            .filter(|r| delta::kind_of(r.key.type_id).is_some())
            .count(),
        notes,
        stale: built.stale.clone(),
    })
}

/// Ids no mod can have: the folder of a mod is named by its id, and the mod
/// manager keeps files of its own under these names next to those folders.
/// (Its other files have a dot in their names, which no id has.)
pub const RESERVED_IDS: &[&str] = &[crate::workspace::lock::LOCK_FILE];

/// Checks a mod id: 1 to 64 characters of `a-z`, `0-9`, `-` and `_`,
/// starting with a letter or digit, and not one of [`RESERVED_IDS`]. Ids
/// name directories, so nothing else is allowed.
pub fn validate_id(id: &str) -> Result<()> {
    validate_id_form(id)?;
    if RESERVED_IDS.contains(&id) {
        return Err(Error::mod_error(format!(
            "a mod cannot have the id `{id}`: the mod manager keeps a file of its own under \
             that name; give the mod another id, e.g. `{id}-mod`"
        )));
    }
    Ok(())
}

/// The characters and the length of a mod id, without [`RESERVED_IDS`]: for
/// a project made before those were refused, which still has to open.
pub fn validate_id_form(id: &str) -> Result<()> {
    let ok = !id.is_empty()
        && id.len() <= MAX_ID
        && id
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'_')
        && id.as_bytes()[0].is_ascii_alphanumeric();
    if ok {
        Ok(())
    } else {
        Err(Error::mod_error(format!(
            "bad mod id `{}`: use 1 to {MAX_ID} lower-case letters, digits, `-` and `_`",
            id.escape_debug()
        )))
    }
}

/// An id made from a name: `Restored HQ Billboards` → `restored-hq-billboards`.
pub fn id_from_name(name: &str) -> String {
    let mut id = String::new();
    for c in name.chars() {
        if c.is_ascii_alphanumeric() {
            id.push(c.to_ascii_lowercase());
        } else if !id.is_empty() && !id.ends_with('-') {
            id.push('-');
        }
    }
    let mut id = id.trim_end_matches('-').to_owned();
    id.truncate(MAX_ID);
    let id = id.trim_end_matches('-').to_owned();
    if id.is_empty() {
        "mod".to_owned()
    } else if RESERVED_IDS.contains(&id.as_str()) {
        format!("{id}-mod")
    } else {
        id
    }
}

pub(crate) fn check_text(field: &str, value: &str, max: usize, may_be_empty: bool) -> Result<()> {
    if value.len() > max {
        return Err(Error::mod_error(format!(
            "mod.json: `{field}` is longer than {max} bytes"
        )));
    }
    if !may_be_empty && value.trim().is_empty() {
        return Err(Error::mod_error(format!("mod.json: `{field}` is empty")));
    }
    let allowed = |c: char| {
        !c.is_control()
            || (matches!(field, "description" | "changes" | "saves") && (c == '\n' || c == '\t'))
    };
    if !value.chars().all(allowed) {
        return Err(Error::mod_error(format!(
            "mod.json: `{field}` contains control characters"
        )));
    }
    Ok(())
}

/// Checks an added resource.
fn validate_added(
    resource: &ModResource,
    added: &Added,
    new_streams: &HashSet<&str>,
) -> Result<()> {
    let key = &resource.key;
    let bad = |why: String| Err(Error::mod_error(format!("mod.json: {key}: {why}")));
    if resource.original != Blob::of(&[]) {
        return bad("an added resource has no original; `original` must be empty data".into());
    }
    if !added.alignment.is_power_of_two() || added.alignment > MAX_ALIGNMENT {
        return bad(format!(
            "alignment {:#x} is not a power of two up to {MAX_ALIGNMENT:#x}",
            added.alignment
        ));
    }
    if let Some(before) = &added.before {
        if new_streams.contains(key.stream.as_str()) {
            return bad("a resource of a new stream cannot be placed before another".into());
        }
        if before.stream != key.stream || before == key {
            return bad(format!("bad place: before {before}"));
        }
    }
    Ok(())
}

/// A stream name as tables of contents use it: parts of lower-case letters,
/// digits, `_`, `-` and `.`, separated by `/`.
fn is_stream_name(name: &str) -> bool {
    name.len() <= MAX_STREAM_NAME
        && !name.is_empty()
        && name.split('/').all(|part| {
            !part.is_empty()
                && part != "."
                && part != ".."
                && part.bytes().all(|b| {
                    b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'_' | b'-' | b'.')
                })
        })
}

/// A name for a stream file the mod manager creates: a stream name outside
/// the tool directories and without device names of Windows.
fn is_new_stream_name(name: &str) -> bool {
    const DEVICES: [&str; 22] = [
        "con", "prn", "aux", "nul", "com1", "com2", "com3", "com4", "com5", "com6", "com7", "com8",
        "com9", "lpt1", "lpt2", "lpt3", "lpt4", "lpt5", "lpt6", "lpt7", "lpt8", "lpt9",
    ];
    is_stream_name(name)
        && !name.starts_with("_doctor_toolkit")
        && !name.starts_with("_toolkit")
        && name.split('/').all(|part| {
            let stem = part.split('.').next().unwrap_or(part);
            !DEVICES.contains(&stem) && !part.ends_with('.')
        })
}

/// A relative path of a table of contents, e.g. `gf2/frontend.toc`.
fn is_toc_path(path: &str) -> bool {
    path.strip_suffix(".toc")
        .is_some_and(|stem| is_stream_name(&stem.to_ascii_lowercase()))
}

pub(crate) fn is_sha256(text: &str) -> bool {
    text.len() == 64
        && text
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// A preview name: a plain file name of safe characters ending in `.png` or `.jpg`.
fn is_preview_name(name: &str) -> bool {
    let Some((stem, ext)) = name.rsplit_once('.') else {
        return false;
    };
    !stem.is_empty()
        && stem.len() <= 64
        && stem
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
        && matches!(ext, "png" | "jpg" | "jpeg")
}

/// The mod manager directory of a game.
pub fn mods_dir(game_root: &Path) -> PathBuf {
    game_root.join(MODS_DIR)
}

/// Refuses while the mod manager has changes in the game files. Called before
/// the workspace writes into the game.
pub fn ensure_mods_not_in_game(game: &GameInstance) -> Result<()> {
    let record = Deployment::load(&manager::applied_path(game.root()))?;
    let held = record.held_streams(game)?;
    if held.is_empty() {
        return Ok(());
    }
    Err(Error::mod_error(format!(
        "the mod manager has mods in {} stream(s) of the game ({}). The workspace and the \
         mod manager cannot both write into the game: restore the originals in the mod \
         manager first (`doctor-toolkit mods unapply`), or install the workspace as a mod \
         (`doctor-toolkit mods install-workspace`) and apply the mods",
        held.len(),
        list_some(&held)
    )))
}

/// Refuses while a workspace — the game's own, or one in any other folder
/// that wrote into this game — has changes in the game files. Called before
/// the mod manager writes into the game.
pub fn ensure_workspace_not_in_game(game: &GameInstance) -> Result<()> {
    let mine = manager::applied_path(game.root());
    let others = crate::workspace::ledger::others_holding(game, &mine)?;
    let Some((owner, held)) = others.first() else {
        return Ok(());
    };
    let own = owner.dir == Path::new(crate::workspace::DEFAULT_DIR);
    Err(Error::mod_error(format!(
        "{} has its changes in {} stream(s) of the game ({}). The workspace and the mod \
         manager cannot both write into the game: put the originals back first \
         (`doctor-toolkit workspace revert --game`{}, or {}), or install the workspace as a \
         mod",
        owner.describe(),
        held.len(),
        list_some(held),
        if own {
            ""
        } else {
            " with `--dir` of that workspace"
        },
        if own {
            "Revert game in the editor's Changes window"
        } else {
            "Restore originals, also when its folder is gone"
        },
    )))
}

/// Who wrote into the game.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WriteOwner {
    ModManager,
    /// A workspace: the game's own of the editor, or one in another folder.
    Workspace,
}

/// Writes into the game that did not finish (see
/// [`Deployment::interrupted`]), of the mod manager and of every workspace
/// that wrote into it: the owner and the streams. The next write undoes
/// them, and so does "Restore originals".
pub fn interrupted_writes(game: &GameInstance) -> Result<Vec<(WriteOwner, Vec<String>)>> {
    use crate::workspace::ledger::{WriterKind, owners};
    let mut out: Vec<(WriteOwner, Vec<String>)> = Vec::new();
    let mut problems = Vec::new();
    for owner in owners(game.root(), &mut problems) {
        let streams = owner.record.interrupted(game)?;
        if !streams.is_empty() {
            let kind = match owner.id.kind {
                WriterKind::Mods => WriteOwner::ModManager,
                WriterKind::Workspace => WriteOwner::Workspace,
            };
            out.push((kind, streams));
        }
    }
    if let Some(problem) = problems.into_iter().next() {
        return Err(Error::InvalidArgument(problem));
    }
    if out.is_empty()
        && let Some(paths) = crate::game::write::unfinished(game.root())
    {
        // By an owner that is not in the list yet, or a direct write.
        out.push((WriteOwner::Workspace, paths));
    }
    Ok(out)
}

/// Up to five items joined by commas, then a count of the rest.
pub(crate) fn list_some(items: &[String]) -> String {
    let mut text = items.iter().take(5).cloned().collect::<Vec<_>>().join(", ");
    if items.len() > 5 {
        text += &format!(" and {} more", items.len() - 5);
    }
    text
}

#[cfg(test)]
mod reconcile_tests;
#[cfg(test)]
mod removal_tests;
#[cfg(test)]
mod safety_tests;
#[cfg(test)]
mod tests;
