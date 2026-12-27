//! A universal mod is a checked data package with exactly one automatic
//! group. Older managers must refuse it rather than ask a player to guess.
//! Installation resolves it to an ordinary manifest for the local data.
//! There is no implicit remapping on installation of an old ZIP.

mod models;

use std::{
    collections::{BTreeMap, BTreeSet},
    path::Path,
};

use super::{ModArchive, ModManifest, ModResource, Pick, Variant, VariantGroup};
use crate::edition::{DataEdition, GameData};
use crate::game::{GameInstance, StreamFile};
use crate::resource::{
    delta::{
        self, Delta,
        lh2::{Op, StringsDelta, Text},
    },
    lh2::StringTable,
    simgroup::Hash32,
};
use crate::workspace::{Blob, ResourceKey};
use crate::{
    Error, Result, release,
    text::{TYPE_LH2, TYPE_LHR, parse_lhr},
};

/// First version with *automatic*, mutually exclusive data variants.
pub const FORMAT: u32 = 10;
/// Universal archives with player choices, Lua sources or executable modules.
pub const EXTENDED: u32 = 11;
/// Reserved for the manager's installation choice, never offered to players.
pub const GROUP: &str = "game-data";

fn bad(message: impl Into<String>) -> Error {
    Error::InvalidArgument(message.into())
}

impl ModManifest {
    pub fn is_universal(&self) -> bool {
        matches!(self.format_version, FORMAT | EXTENDED)
    }

    pub(super) fn validate_universal(&self) -> Result<()> {
        if self.format_version != EXTENDED
            && self
                .variants
                .iter()
                .flat_map(|g| &g.variants)
                .any(|v| !v.regional.is_empty())
        {
            return Err(bad("regional player choices need format 11"));
        }
        if !self.is_universal() {
            return Ok(());
        }
        let Some((group, manual)) = self.variants.split_first() else {
            return Err(bad("missing automatic game-data group"));
        };
        if self.format_version == FORMAT && (!manual.is_empty() || self.native.is_some()) {
            return Err(bad(
                "format 10 needs a single automatic game-data group and no native code",
            ));
        }
        if group.id != GROUP
            || group.pick != Pick::One
            || !group.default.is_empty()
            || !(2..=3).contains(&group.variants.len())
            || group
                .variants
                .iter()
                .any(|v| !DataEdition::ALL.iter().any(|e| e.id() == v.id))
        {
            return Err(bad(
                "invalid automatic game-data group (expected two or three of ntsc, pal, unified)",
            ));
        }
        // Selecting an edition must never hide a base edit or silently merge
        // repeated keys. The ordinary manifest is validated again on selection.
        let keys: BTreeSet<_> = self.resources.iter().map(|r| &r.key).collect();
        for v in &group.variants {
            if !v.regional.is_empty()
                || !v.streams.is_empty()
                || !v.files.is_empty()
                || !v.messages.is_empty()
                || v.resources.iter().any(|r| keys.contains(&r.key))
                || (self.resources.is_empty()
                    && v.resources.is_empty()
                    && self.files.is_empty()
                    && self.streams.is_empty()
                    && self.native.is_none()
                    && manual.is_empty())
            {
                return Err(bad(format!(
                    "invalid {} resources in game-data group",
                    v.id
                )));
            }
        }
        for v in manual
            .iter()
            .flat_map(|g| &g.variants)
            .filter(|v| !v.regional.is_empty())
        {
            let common: BTreeSet<_> = v.resources.iter().map(|r| &r.key).collect();
            if v.regional.len() != group.variants.len()
                || group
                    .variants
                    .iter()
                    .any(|e| !v.regional.contains_key(&e.id))
                || v.regional.values().flatten().any(|r| {
                    common.contains(&r.key)
                        || r.delta.is_none_or(|d| {
                            !matches!(d.kind, delta::Kind::Lh2 | delta::Kind::SimGroup)
                        })
                })
            {
                return Err(bad(format!(
                    "{}: invalid regional player choice (expected distinct deltas for every included edition)",
                    v.id
                )));
            }
        }
        Ok(())
    }

    /// Resolve once before review, trial installation or registry changes.
    pub fn for_data(&self, root: &Path) -> Result<Self> {
        if !self.is_universal() {
            return Ok(self.clone());
        }
        let edition = GameData::identify(root).require()?;
        let selected = self.select_data(edition)?;
        // A complete set of filenames alone says nothing about damage,
        // swapped tables or a different loaded language map.
        let game = GameInstance::open(root)?;
        let local = tables(&game, edition)?;
        // Regional model bindings were inferred from these exact SimGroups.
        // Common deltas still use ordinary conflict and dependency checks.
        let regional = self.variants[1..]
            .iter()
            .flat_map(|g| &g.variants)
            .filter_map(|v| v.regional.get(edition.id()))
            .flatten();
        if let Some(variant) = self.variants[0].variant(edition.id()) {
            for r in variant.resources.iter().chain(regional) {
                if r.delta.is_some_and(|d| d.kind == delta::Kind::SimGroup) {
                    let stream = original(&game, &r.key.stream)?;
                    if Blob::of(&models::data(&stream, &r.key)?) != r.original {
                        return Err(bad(format!(
                            "{} data: {} has a different SimGroup. Rebuild the regional variant on this installation.",
                            edition.name(),
                            r.key
                        )));
                    }
                }
            }
        }
        let base_keys: BTreeSet<_> = selected.resources.iter().map(|r| &r.key).collect();
        let base = selected.resources.iter().map(|r| (r, false));
        let choices = selected
            .variants
            .iter()
            .flat_map(|g| &g.variants)
            .flat_map(|v| &v.resources)
            .map(|r| (r, base_keys.contains(&r.key)));
        for (r, after_base) in base.chain(choices) {
            // A choice modifying the same table as the base is a delta
            // against the base mod. Release checks apply both in sequence.
            if r.key.stream.starts_with("gf2/text/")
                && !local
                    .values()
                    .any(|t| t.key == r.key && (after_base || Blob::of(&t.base) == r.original))
            {
                return Err(bad(format!(
                    "{} data: {} has no matching original LH2 table. Check original game files and the ZIP edition.",
                    edition.name(),
                    r.key
                )));
            }
        }
        Ok(selected)
    }

    fn select_data(&self, edition: DataEdition) -> Result<Self> {
        self.validate_universal()?;
        let group = &self.variants[0];
        let variant = group.variant(edition.id()).ok_or_else(|| {
            let included = group.variants.iter().map(|v|v.id.as_str()).collect::<Vec<_>>().join(", ");
            bad(format!(
                "this ZIP has no {} data. Included: {included}. Choose a package built for this installation",
                edition.name()
            ))
        })?;
        let mut selected = self.clone();
        selected.variants.remove(0);
        for v in selected.variants.iter_mut().flat_map(|g| &mut g.variants) {
            if let Some(resources) = std::mem::take(&mut v.regional).remove(edition.id()) {
                v.resources.extend(resources);
                v.resources.sort_by(|a, b| a.key.cmp(&b.key));
            }
        }
        selected.format_version = super::VARIANTS_VERSION;
        selected.resources.extend(variant.resources.iter().cloned());
        selected.resources.sort_by(|a, b| a.key.cmp(&b.key));
        selected.format_version = selected.required_version();
        selected.validate()?;
        Ok(selected)
    }
}

/// New strings only. Lowercase language -> eight hex digits -> text.
/// Never translate existing dialogue or overwrite unrelated localizations.
pub type Translations = BTreeMap<String, BTreeMap<String, String>>;

/// Both front ends read the same language → hash → text dictionary.
pub fn read_translations(path: &Path) -> Result<Translations> {
    let file = std::fs::File::open(path).map_err(|e| Error::io(path, e))?;
    serde_json::from_reader(std::io::BufReader::new(file))
        .map_err(|e| bad(format!("{}: {e}", path.display())))
}

#[derive(Debug)]
struct Table {
    key: ResourceKey,
    base: Vec<u8>,
}
type Tables = BTreeMap<String, Table>;

fn original(game: &GameInstance, name: &str) -> Result<StreamFile> {
    let i = game
        .find_stream(name)
        .ok_or_else(|| bad(format!("missing original stream {name}")))?;
    StreamFile::open(game.original_path(&game.streams()[i]))
}

fn only(stream: &StreamFile, type_id: u32) -> Result<(ResourceKey, Vec<u8>)> {
    let mut list = stream
        .layout()
        .resources
        .iter()
        .enumerate()
        .filter(|(_, r)| r.header.type_id == type_id);
    let Some((i, resource)) = list.next() else {
        return Err(bad(format!(
            "{}: resource {type_id:08x} is missing",
            stream.path().display()
        )));
    };
    if list.next().is_some() {
        return Err(bad(format!(
            "{}: ambiguous resource {type_id:08x}",
            stream.path().display()
        )));
    }
    Ok((
        ResourceKey::new("", &resource.header),
        stream.resource_data(i)?,
    ))
}

fn tables(game: &GameInstance, edition: DataEdition) -> Result<Tables> {
    let read = |name| -> Result<_> {
        let (_, data) = only(&original(game, name)?, TYPE_LHR)?;
        let text = std::str::from_utf8(&data).map_err(|_| bad(format!("invalid LHR in {name}")))?;
        let pairs = parse_lhr(text);
        let mut routes = BTreeMap::new();
        for (code, path) in pairs {
            // Unified spells the Czech language "cz", the PAL disc "cs".
            let code = if code == "cz" { "cs".to_string() } else { code };
            if routes.insert(code, path).is_some() {
                return Err(bad(format!("duplicate language in {name} LHR")));
            }
        }
        Ok(routes)
    };
    let routes = read("gf2/frontend")?;
    let expected: BTreeSet<_> = edition.streams().map(|s| format!("gf2/text/{s}")).collect();
    if routes.len() != expected.len()
        || !routes.contains_key("en")
        || routes.values().cloned().collect::<BTreeSet<_>>() != expected
        || routes != read("gf2/globals_global")?
    {
        return Err(bad(format!(
            "{}: frontend and globals_global LHR maps must agree with the installed text streams",
            edition.name()
        )));
    }
    let mut out = Tables::new();
    for (code, path) in routes {
        let (mut key, base) = only(&original(game, &path)?, TYPE_LH2)?;
        key.stream = path;
        let table = StringTable::parse(&base)?;
        if table.strings.len() != 1 || !table.languages.is_empty() {
            return Err(bad(format!("{key}: expected one unnamed language column")));
        }
        out.insert(code, Table { key, base });
    }
    Ok(out)
}

#[derive(Default)]
struct Edits {
    by_language: BTreeMap<String, (ModResource, StringsDelta)>,
    // The only names that can be translated with a separate dictionary.
    added: BTreeSet<u32>,
}

impl Edits {
    fn take(
        archive: &mut ModArchive,
        common: &mut Vec<ModResource>,
        tables: &Tables,
    ) -> Result<Self> {
        let mut edits = Self::default();
        for r in std::mem::take(common) {
            if !r.key.stream.starts_with("gf2/text/") {
                if r.key.type_id == TYPE_LHR {
                    return Err(bad(format!("{}: changes the language map itself", r.key)));
                }
                common.push(r);
                continue;
            }
            let (code, table) = tables
                .iter()
                .find(|(_, table)| table.key == r.key)
                .ok_or_else(|| {
                    bad(format!(
                        "{}: not an exact LHR key of the source edition",
                        r.key
                    ))
                })?;
            if !r.is_delta() || r.is_added() || r.removed {
                return Err(bad(format!(
                    "{}: rebuild with LH2 deltas before converting",
                    r.key
                )));
            }
            if r.original.size != 0 && r.original != Blob::of(&table.base) {
                return Err(bad(format!(
                    "{}: the source game differs from the original table",
                    r.key
                )));
            }
            let Delta::Lh2(doc) = super::read_delta(&r, &archive.read_payload(&r.payload)?)? else {
                return Err(bad(format!("{}: not a text delta", r.key)));
            };
            for op in &doc.ops {
                match op {
                    Op::Add { hash, texts } if texts.len() == 1 && texts[0].language == "0" => {
                        edits.added.insert(hash.0);
                    }
                    Op::Set {
                        language,
                        old: Some(_),
                        ..
                    } if language == "0" => {}
                    _ => return Err(bad(format!("{}: cannot safely map {}", r.key, op.target()))),
                }
            }
            edits.by_language.insert(code.clone(), (r, doc));
        }
        Ok(edits)
    }

    fn transfer(
        &self,
        tables: &Tables,
        translations: &Translations,
        payloads: &mut BTreeMap<String, Vec<u8>>,
    ) -> Result<Vec<ModResource>> {
        let mut out = Vec::new();
        for (source, (_, doc)) in &self.by_language {
            if !tables.contains_key(source) && doc.ops.iter().any(|o| matches!(o, Op::Set { .. })) {
                return Err(bad(format!(
                    "target has no {source} table for an existing string edit"
                )));
            }
        }
        for (code, table) in tables {
            let local = self.by_language.get(code);
            let Some((example, _)) = local
                .or_else(|| self.by_language.get("en"))
                .or_else(|| self.by_language.values().next())
            else {
                continue;
            };
            let mut doc = StringsDelta {
                format: 1,
                kind: delta::Kind::Lh2,
                ops: local.map(|(_, d)| d.ops.clone()).unwrap_or_default(),
            };
            let existing: BTreeSet<u32> = doc
                .ops
                .iter()
                .filter_map(|op| {
                    if let Op::Add { hash, .. } = op {
                        Some(hash.0)
                    } else {
                        None
                    }
                })
                .collect();
            // Fall back to the author's English only for new hashes. Keep
            // each source translation and each target table's original rows.
            if let Some((_, english)) = self.by_language.get("en") {
                for op in &english.ops {
                    if let Op::Add { hash, .. } = op
                        && !existing.contains(&hash.0)
                    {
                        doc.ops.push(op.clone())
                    }
                }
            }
            if let Some(dict) = translations.get(code) {
                for (id, text) in dict {
                    let h = parse_id(id)?;
                    if !self.added.contains(&h) {
                        continue;
                    }
                    if let Some(Op::Add { texts, .. }) = doc
                        .ops
                        .iter_mut()
                        .find(|op| matches!(op,Op::Add{hash,..} if hash.0==h))
                    {
                        texts[0].text.clone_from(text);
                    } else {
                        doc.ops.push(Op::Add {
                            hash: Hash32(h),
                            texts: vec![Text {
                                language: "0".into(),
                                text: text.clone(),
                            }],
                        });
                    }
                }
            }
            let mapped: BTreeSet<_> = doc
                .ops
                .iter()
                .filter_map(|op| match op {
                    Op::Add { hash, .. } => Some(hash.0),
                    _ => None,
                })
                .collect();
            if let Some(hash) = self.added.difference(&mapped).next() {
                return Err(bad(format!(
                    "missing {code} translation for added string {hash:08x}, no English fallback"
                )));
            }
            if doc.ops.is_empty() {
                continue;
            }
            let applied = delta::lh2::apply(&doc, &table.base)
                .map_err(|e| bad(format!("{} ({code}): {e}", table.key)))?;
            if !applied.skipped.is_empty() || !applied.conflicts.is_empty() {
                return Err(bad(format!(
                    "{} ({code}): target original text differs or a row is missing",
                    table.key
                )));
            }
            let bytes = Delta::Lh2(doc).to_bytes();
            let payload = Blob::of(&bytes);
            payloads.entry(payload.sha256.clone()).or_insert(bytes);
            out.push(ModResource {
                key: table.key.clone(),
                original: Blob::of(&table.base),
                payload,
                ..example.clone()
            });
        }
        out.sort_by(|a, b| a.key.cmp(&b.key));
        Ok(out)
    }
}

fn parse_id(key: &str) -> Result<u32> {
    if key.len() == 8
        && key
            .bytes()
            .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase())
        && let Ok(v) = u32::from_str_radix(key, 16)
    {
        return Ok(v);
    }
    Err(bad(format!(
        "expected a lowercase eight-digit string hash, got {key:?}"
    )))
}

/// Checked summary for a single edition.
#[derive(Debug)]
pub struct Checked {
    pub edition: DataEdition,
    /// The reader has to support this exact format or a later one.
    pub format_version: u32,
    /// The default choice plus each extra trial reported by release-check.
    pub trials: usize,
    pub resources: usize,
    pub warnings: usize,
    pub issues: Vec<release::Issue>,
}

/// Convert a finished data mod. The first game must match the author's
/// source tables. Stage once, then try the very same archive on *each*
/// installation before atomically publishing it. No game files are written.
pub fn build(
    games: &[GameInstance],
    input: &Path,
    output: &Path,
    translations: &Translations,
) -> Result<Vec<Checked>> {
    if !(2..=3).contains(&games.len()) {
        return Err(bad("select two or three distinct data editions"));
    }
    if !output
        .extension()
        .is_some_and(|s| s.eq_ignore_ascii_case("zip"))
    {
        return Err(bad("the output file must have a .zip extension"));
    }
    if input == output
        || (output.exists() && input.canonicalize().ok() == output.canonicalize().ok())
    {
        return Err(bad("choose an output ZIP distinct from the source"));
    }
    let mut archive = ModArchive::open(input)?;
    archive.verify()?;
    let mut base = archive.manifest().clone();
    if base.is_universal() || base.variant_group(GROUP).is_some() {
        return Err(bad(
            "use the original mod ZIP without a reserved game-data group",
        ));
    }
    let mut routes = Vec::new();
    let mut editions = BTreeSet::new();
    for game in games {
        crate::work::check()?;
        let edition = GameData::identify(game.root()).require()?;
        if !editions.insert(edition) {
            return Err(bad(format!("duplicate {} data", edition.name())));
        }
        routes.push((edition, tables(game, edition)?));
    }
    let mut generated = BTreeMap::new();
    let texts: BTreeMap<_, _> = base
        .script_texts
        .iter()
        .map(|t| (t.text.sha256.clone(), t))
        .collect();
    for text in &base.script_texts {
        if archive.read_text(text)?.is_none() {
            return Err(bad(format!("missing Lua source {}", text.file)));
        }
    }
    let mut added = BTreeSet::new();
    let mut convert = |common: &mut Vec<ModResource>,
                       routes: &[(DataEdition, Tables)],
                       generated: &mut BTreeMap<String, Vec<u8>>|
     -> Result<VariantGroup> {
        crate::work::check()?;
        let edits = Edits::take(&mut archive, common, &routes[0].1)?;
        added.extend(edits.added.iter().copied());
        let mut group = VariantGroup {
            id: GROUP.into(),
            name: "Game data".into(),
            ..Default::default()
        };
        for (edition, tables) in routes {
            let resources = edits.transfer(tables, translations, generated)?;
            group.variants.push(Variant {
                id: edition.id().into(),
                name: edition.name().into(),
                resources,
                ..Default::default()
            });
        }
        models::variants(games, &mut archive, common, &mut group, generated)?;
        Ok(group)
    };
    let group = convert(&mut base.resources, &routes, &mut generated)?;
    if !base.variants.is_empty() {
        // A project variant is authored on top of the base. Reconstruct the
        // edited tables in memory before translating any of those variants.
        // Choices are independent: never feed one choice into the next.
        for ((_, tables), regional) in routes.iter_mut().zip(&group.variants) {
            for r in &regional.resources {
                if r.key.stream.starts_with("gf2/text/") {
                    let table = tables
                        .values_mut()
                        .find(|t| t.key == r.key)
                        .ok_or_else(|| bad(format!("missing table {}", r.key)))?;
                    let Delta::Lh2(doc) = super::read_delta(r, &generated[&r.payload.sha256])?
                    else {
                        return Err(bad(format!("{}: expected a text delta", r.key)));
                    };
                    table.base = delta::lh2::apply(&doc, &table.base)?.data;
                }
            }
        }
        for g in &mut base.variants {
            for v in &mut g.variants {
                let converted = convert(&mut v.resources, &routes, &mut generated)
                    .map_err(|e| bad(format!("{} / {}: {e}", g.id, v.id)))?;
                if converted.variants.iter().any(|r| !r.resources.is_empty()) {
                    v.regional = converted
                        .variants
                        .into_iter()
                        .map(|r| (r.id, r.resources))
                        .collect();
                }
            }
        }
    }
    for (code, strings) in translations {
        if !routes.iter().any(|(_, t)| t.contains_key(code)) {
            return Err(bad(format!(
                "none of the selected installations has language {code}"
            )));
        }
        for (hash, value) in strings {
            if !added.contains(&parse_id(hash)?) || value.contains('\0') {
                return Err(bad(format!(
                    "invalid translation or unknown added string {code}: {hash}"
                )));
            }
        }
    }
    base.format_version =
        if base.variants.is_empty() && base.native.is_none() && base.script_texts.is_empty() {
            FORMAT
        } else {
            EXTENDED
        };
    base.variants.insert(0, group);
    let temp = tempfile::tempdir().map_err(|e| Error::io(std::env::temp_dir(), e))?;
    let stage = temp.path().join("universal.zip");
    let picture = archive.read_preview()?;
    super::package::write_package(&stage, &base, picture.as_deref(), |blob| {
        if let Some(text) = texts.get(&blob.sha256) {
            return archive
                .read_text(text)?
                .ok_or_else(|| bad(format!("missing Lua source {}", text.file)));
        }
        match generated.get(&blob.sha256) {
            Some(data) => Ok(data.clone()),
            None => archive.read_payload(blob),
        }
    })?;
    let mut reports = Vec::new();
    for (game, (edition, _)) in games.iter().zip(routes) {
        crate::work::check()?;
        crate::work::item(edition.name());
        let report = release::check(
            game,
            release::Source::Package(&stage),
            &release::Params::default(),
            &mut |_| {},
        )?;
        let problems = report
            .issues
            .iter()
            .filter(|i| {
                i.level == release::Level::Error
                    || matches!(
                        i.code,
                        release::Code::FitNote
                            | release::Code::NotTried
                            | release::Code::DependencyNotHere
                    )
            })
            .take(8)
            .map(|i| format!("{}: {}", i.place, i.what))
            .collect::<Vec<_>>();
        let Some(trial) = report.trial.filter(|t| t.restored && problems.is_empty()) else {
            return Err(bad(format!(
                "{} preflight failed. Check source data, dependencies and the indicated resources. {}",
                edition.name(),
                problems.join("\n")
            )));
        };
        reports.push(Checked {
            edition,
            format_version: base.format_version,
            trials: 1 + trial.variants.len(),
            resources: trial.resources_read,
            warnings: report.warnings,
            issues: report.issues,
        });
    }
    crate::work::check()?;
    crate::atomic::copy(&stage, output)?;
    Ok(reports)
}

#[cfg(test)]
mod tests;
