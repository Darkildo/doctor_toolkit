//! Groups of variants inside a mod (format version 9): parts of it the
//! player chooses from — the colour of a car, how strong a change of the
//! balance is — when the mod is installed and at any time after.
//!
//! ```text
//! "resources": [ … ],                      what the mod is without variants
//! "variants": [
//!   { "id": "colour", "name": "Colour", "pick": "one", "default": ["red"],
//!     "variants": [
//!       { "id": "red",  "name": "Red",  "resources": [ … ] },
//!       { "id": "blue", "name": "Blue", "resources": [ … ] } ] } ]
//! ```
//!
//! A variant lies on the rest of the mod as a small mod would: a resource it
//! gives whole takes the place of the one of the mod, a delta is applied to
//! it. So two variants chosen together merge where two mods would, and the
//! later group wins where they do not. A variant may be empty: "as in the
//! game" is one to choose from.
//!
//! The mod manager keeps the whole package and the choice
//! ([`super::InstalledMod::choice`], in the registry), and works with the
//! mod the choice gives ([`ModManifest::chosen`]): to the plan, the checks
//! and the conflicts it is a mod without variants.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use super::{
    MAX_DESCRIPTION, MAX_NAME, ModFile, ModManifest, ModResource, VARIANTS_VERSION, check_text,
    validate_files, validate_id_form,
};
use crate::game_types::MessageId;
use crate::workspace::NewStream;
use crate::{Error, Result};

/// Most groups one mod may have.
pub const MAX_GROUPS: usize = 32;
/// Most variants one group may have.
pub const MAX_VARIANTS: usize = 64;

/// The chosen variants: the id of a group → the ids of its variants. Of a
/// group that takes one there is one; of a group that takes any, none to all.
pub type Choice = BTreeMap<String, Vec<String>>;

/// How many variants of a group may be chosen.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Pick {
    /// Exactly one.
    #[default]
    One,
    /// Any number, none too.
    Any,
}

impl Pick {
    pub fn name(self) -> &'static str {
        match self {
            Self::One => "one",
            Self::Any => "any",
        }
    }
}

/// A group of variants.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct VariantGroup {
    /// Letters `a-z`, digits, `-` and `_`. It keeps the choice through an
    /// update of the mod, so it should not change.
    pub id: String,
    /// Shown to players.
    pub name: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub description: String,
    #[serde(default)]
    pub pick: Pick,
    /// The variants chosen when the player says nothing: one of a group
    /// that takes one (its first when the list is empty).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub default: Vec<String>,
    pub variants: Vec<Variant>,
}

/// One variant of a group.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Variant {
    pub id: String,
    pub name: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub description: String,
    /// What it changes besides the mod itself, as in
    /// [`ModManifest::resources`]. `original` is the data the mod without
    /// variants gives the resource.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub resources: Vec<ModResource>,
    /// Additional resources by installation, resolved before player choice
    /// (format 11 only). Contains every edition of the automatic group.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub regional: BTreeMap<String, Vec<ModResource>>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub streams: Vec<NewStream>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub files: Vec<ModFile>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub messages: Vec<String>,
}

impl Variant {
    /// Whether it leaves the mod as it is.
    pub fn is_empty(&self) -> bool {
        self.resources.is_empty()
            && self.regional.values().all(Vec::is_empty)
            && self.streams.is_empty()
            && self.files.is_empty()
    }
}

/// A group of variants of a mod being built: each variant is a mod file with
/// what it changes on top of the mod.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct GroupSource {
    pub id: String,
    pub name: String,
    pub description: String,
    pub pick: Pick,
    pub default: Vec<String>,
    pub variants: Vec<VariantSource>,
}

/// One variant of a [`GroupSource`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct VariantSource {
    pub id: String,
    pub name: String,
    pub description: String,
    /// The mod file; `None` for a variant that changes nothing.
    pub file: Option<PathBuf>,
}

impl VariantGroup {
    pub fn variant(&self, id: &str) -> Option<&Variant> {
        self.variants.iter().find(|v| v.id == id)
    }

    /// The variants chosen when the player says nothing.
    pub fn default_choice(&self) -> Vec<String> {
        let mut chosen: Vec<String> = self
            .variants
            .iter()
            .filter(|v| self.default.contains(&v.id))
            .map(|v| v.id.clone())
            .collect();
        if self.pick == Pick::One && chosen.is_empty() {
            chosen.extend(self.variants.first().map(|v| v.id.clone()));
        }
        chosen
    }

    /// The names of the variants `chosen`, for people.
    pub fn names_of(&self, chosen: &[String]) -> Vec<&str> {
        self.variants
            .iter()
            .filter(|v| chosen.contains(&v.id))
            .map(|v| v.name.as_str())
            .collect()
    }
}

/// Reads choices written as `GROUP=VARIANT[,VARIANT…]` (`GROUP=` for none).
pub fn parse_choice<S: AsRef<str>>(texts: &[S]) -> Result<Choice> {
    let mut choice = Choice::new();
    for text in texts {
        let text = text.as_ref();
        let (group, variants) = text.split_once('=').ok_or_else(|| {
            Error::InvalidArgument(format!(
                "`{text}` is not a choice; write GROUP=VARIANT, or GROUP=A,B in a group that \
                 takes several (GROUP= for none)"
            ))
        })?;
        let variants = variants
            .split(',')
            .map(str::trim)
            .filter(|v| !v.is_empty())
            .map(str::to_owned);
        choice
            .entry(group.trim().to_owned())
            .or_default()
            .extend(variants);
    }
    Ok(choice)
}

impl ModManifest {
    /// The group of variants `id`.
    pub fn variant_group(&self, id: &str) -> Option<&VariantGroup> {
        self.variants.iter().find(|g| g.id == id)
    }

    /// What the mod is installed with when the player says nothing.
    pub fn default_choice(&self) -> Choice {
        self.variants
            .iter()
            .map(|g| (g.id.clone(), g.default_choice()))
            .collect()
    }

    /// `wanted` on top of `now`: the choice after a player's answer. A group
    /// `wanted` does not name stays as it is; a group or a variant the mod
    /// does not have, and more than one where one is taken, is an error that
    /// says what there is.
    pub fn choose(&self, now: &Choice, wanted: &Choice) -> Result<Choice> {
        let mut choice = self.settle_choice(now).0;
        for (id, variants) in wanted {
            let names = |ids: Vec<&str>| ids.join(", ");
            let group = self.variant_group(id).ok_or_else(|| {
                Error::mod_error(match self.variants.is_empty() {
                    true => format!("the mod `{}` has no variants to choose from", self.id),
                    false => format!(
                        "the mod `{}` has no group of variants `{id}`; it has {}",
                        self.id,
                        names(self.variants.iter().map(|g| g.id.as_str()).collect())
                    ),
                })
            })?;
            if let Some(unknown) = variants.iter().find(|v| group.variant(v).is_none()) {
                return Err(Error::mod_error(format!(
                    "the group `{id}` has no variant `{unknown}`; it has {}",
                    names(group.variants.iter().map(|v| v.id.as_str()).collect())
                )));
            }
            let picked: Vec<String> = group
                .variants
                .iter()
                .filter(|v| variants.contains(&v.id))
                .map(|v| v.id.clone())
                .collect();
            if group.pick == Pick::One && picked.len() != 1 {
                return Err(Error::mod_error(format!(
                    "the group `{id}` takes one variant, not {}; it has {}",
                    picked.len(),
                    names(group.variants.iter().map(|v| v.id.as_str()).collect())
                )));
            }
            choice.insert(id.clone(), picked);
        }
        Ok(choice)
    }

    /// The choice `old`, made for another version of the mod, for this one:
    /// what is still there stays chosen, a new group has its default. The
    /// notes say what could not be kept.
    pub fn settle_choice(&self, old: &Choice) -> (Choice, Vec<String>) {
        let mut notes = Vec::new();
        let mut choice = Choice::new();
        for group in &self.variants {
            let Some(old) = old.get(&group.id) else {
                choice.insert(group.id.clone(), group.default_choice());
                continue;
            };
            let mut kept: Vec<String> = group
                .variants
                .iter()
                .filter(|v| old.contains(&v.id))
                .map(|v| v.id.clone())
                .collect();
            if group.pick == Pick::One {
                kept.truncate(1);
                if kept.is_empty() {
                    kept = group.default_choice();
                }
            }
            for gone in old.iter().filter(|v| group.variant(v).is_none()) {
                notes.push(format!(
                    "{}: the variant `{gone}` you chose is no longer in the mod; chosen now: {}",
                    group.name,
                    match group.names_of(&kept).join(", ") {
                        none if none.is_empty() => "none".to_owned(),
                        names => names,
                    }
                ));
            }
            choice.insert(group.id.clone(), kept);
        }
        for (id, _) in old
            .iter()
            .filter(|(id, v)| self.variant_group(id).is_none() && !v.is_empty())
        {
            notes.push(format!(
                "the group of variants `{id}` is no longer in the mod"
            ));
        }
        (choice, notes)
    }

    /// The chosen variants, in the order they lie on the mod.
    pub fn chosen_variants<'a>(
        &'a self,
        choice: &'a Choice,
    ) -> impl Iterator<Item = (&'a VariantGroup, &'a Variant)> {
        self.variants.iter().flat_map(move |group| {
            let chosen = choice.get(&group.id);
            group
                .variants
                .iter()
                .filter(move |v| chosen.is_some_and(|c| c.contains(&v.id)))
                .map(move |v| (group, v))
        })
    }

    /// The mod with the variants of `choice` and no others: what the mod
    /// manager works with. A resource a chosen variant gives whole takes the
    /// place of the one below; a delta follows it, so a key may be there
    /// more than once, in the order its entries are applied. The result is
    /// not a package: it is never written as one.
    pub fn chosen(&self, choice: &Choice) -> ModManifest {
        let mut out = ModManifest {
            variants: Vec::new(),
            ..self.clone()
        };
        if self.variants.is_empty() {
            return out;
        }
        for (_, variant) in self.chosen_variants(choice) {
            for resource in &variant.resources {
                if resource.is_delta() {
                    out.resources.push(resource.clone());
                    continue;
                }
                let mut resource = resource.clone();
                let mut first = None;
                out.resources.retain(|below| {
                    let same = below.key == resource.key;
                    if same && first.is_none() {
                        first = Some(below.clone());
                    }
                    !same
                });
                if let Some(below) = first {
                    // What the whole mod replaces is the game's, or adds.
                    resource.original = below.original;
                    if resource.added.is_none() {
                        resource.added = below.added;
                    }
                }
                // Taking out what the mod itself adds leaves nothing.
                if !(resource.removed && resource.is_added()) {
                    out.resources.push(resource);
                }
            }
            for file in &variant.files {
                out.files.retain(|below| below.key != file.key);
                out.files.push(file.clone());
            }
            for stream in &variant.streams {
                if out.new_stream(&stream.name).is_none() {
                    out.streams.push(stream.clone());
                }
            }
            for message in &variant.messages {
                if !out.messages.contains(message) {
                    out.messages.push(message.clone());
                }
            }
        }
        // Stable: the entries of one key stay in their order.
        out.resources.sort_by(|a, b| a.key.cmp(&b.key));
        out.files.sort_by(|a, b| a.key.cmp(&b.key));
        out.streams.sort_by(|a, b| a.name.cmp(&b.name));
        out.messages.sort();
        out
    }

    /// The choices that together show every variant at least once: the
    /// default one first, then one for each other variant (of a group that
    /// takes any: with it alone), then all variants of such groups at once.
    /// Each with the variants that make it differ from the default, as
    /// `Colour: Blue`.
    pub fn choices_to_try(&self) -> Vec<(Choice, String)> {
        let base = self.default_choice();
        let mut out = vec![(base.clone(), String::new())];
        let mut add = |choice: Choice, words: String| {
            if !out.iter().any(|(c, _)| *c == choice) {
                out.push((choice, words));
            }
        };
        for group in &self.variants {
            for variant in &group.variants {
                let mut choice = base.clone();
                choice.insert(group.id.clone(), vec![variant.id.clone()]);
                add(choice, format!("{}: {}", group.name, variant.name));
            }
        }
        let mut all = base;
        let mut words = Vec::new();
        for group in self.variants.iter().filter(|g| g.pick == Pick::Any) {
            let ids = group.variants.iter().map(|v| v.id.clone()).collect();
            all.insert(group.id.clone(), ids);
            words.push(format!("{}: all", group.name));
        }
        add(all, words.join(", "));
        out
    }

    /// Checks the groups of variants; returns the sum of the sizes of their
    /// payloads. `new_streams`: those the mod itself creates.
    pub(super) fn validate_variants(&self, new_streams: &HashSet<&str>) -> Result<u64> {
        if self.variants.is_empty() {
            return Ok(0);
        }
        let bad = |why: String| Err(Error::mod_error(format!("mod.json: `variants`: {why}")));
        if self.format_version < VARIANTS_VERSION {
            return bad(format!(
                "format version {} cannot hold variants; version {VARIANTS_VERSION} is needed",
                self.format_version
            ));
        }
        if self.variants.len() > MAX_GROUPS + usize::from(self.is_universal()) {
            return bad(format!("more than {MAX_GROUPS} groups"));
        }
        let mut total = 0u64;
        let mut groups = HashSet::new();
        for group in &self.variants {
            validate_id_form(&group.id)?;
            check_text("variants.name", &group.name, MAX_NAME, false)?;
            check_text(
                "variants.description",
                &group.description,
                MAX_DESCRIPTION,
                true,
            )?;
            if !groups.insert(group.id.as_str()) {
                return bad(format!("the group `{}` is listed twice", group.id));
            }
            if group.variants.is_empty() || group.variants.len() > MAX_VARIANTS {
                return bad(format!(
                    "the group `{}` has {} variants; 1 to {MAX_VARIANTS} are allowed",
                    group.id,
                    group.variants.len()
                ));
            }
            let mut ids = HashSet::new();
            for variant in &group.variants {
                validate_id_form(&variant.id)?;
                check_text("variants.name", &variant.name, MAX_NAME, false)?;
                check_text(
                    "variants.description",
                    &variant.description,
                    MAX_DESCRIPTION,
                    true,
                )?;
                if !ids.insert(variant.id.as_str()) {
                    return bad(format!(
                        "the variant `{}` of `{}` is listed twice",
                        variant.id, group.id
                    ));
                }
                let mut streams = Self::validate_streams(&variant.streams)?;
                streams.extend(new_streams);
                total = total
                    .saturating_add(self.validate_resources(&variant.resources, &streams)?)
                    .saturating_add(variant.files.iter().map(|f| f.payload.size).sum::<u64>());
                for resources in variant.regional.values() {
                    total = total.saturating_add(self.validate_resources(resources, &streams)?);
                }
                validate_files(&variant.files)?;
                if variant.messages.len() > super::MAX_MESSAGES {
                    return bad(format!("too many messages in `{}`", variant.id));
                }
                for name in &variant.messages {
                    check_text("messages", name, MAX_NAME, false)?;
                    if let Err(e) = MessageId::custom(&self.id, name) {
                        return bad(format!("`messages`: {e}"));
                    }
                }
            }
            let known: BTreeSet<&String> = group.default.iter().collect();
            if known.len() != group.default.len()
                || known.iter().any(|id| !ids.contains(id.as_str()))
                || (group.pick == Pick::One && known.len() > 1)
            {
                return bad(format!(
                    "the default of `{}` must name {} of its variants",
                    group.id,
                    match group.pick {
                        Pick::One => "one",
                        Pick::Any => "some",
                    }
                ));
            }
        }
        match self.check_together() {
            Ok(()) => Ok(total),
            Err(why) => bad(why),
        }
    }

    /// Refuses two parts the player can have at once that define one stream
    /// or one added resource differently: only one of them could be right.
    fn check_together(&self) -> std::result::Result<(), String> {
        /// Where a part is: its group (none: the mod itself) and variant.
        type At<'a> = Option<(&'a VariantGroup, &'a str)>;
        let apart = |a: At<'_>, b: At<'_>| match (a, b) {
            (Some((a, x)), Some((b, y))) => a.id == b.id && x != y && a.pick == Pick::One,
            _ => false,
        };
        let words = |at: At<'_>| match at {
            Some((group, variant)) => format!("the variant `{variant}` of `{}`", group.id),
            None => "the mod".to_owned(),
        };
        let mut parts: Vec<(At<'_>, &[NewStream], &[ModResource])> =
            vec![(None, &self.streams, &self.resources)];
        for group in &self.variants {
            for v in &group.variants {
                parts.push((Some((group, &v.id)), &v.streams, &v.resources));
            }
        }
        let mut streams: HashMap<&str, Vec<(At<'_>, &NewStream)>> = HashMap::new();
        let mut added: HashMap<_, Vec<(At<'_>, &ModResource)>> = HashMap::new();
        for (at, new, resources) in parts {
            for stream in new {
                let seen = streams.entry(&stream.name).or_default();
                let same = |other: &NewStream| {
                    NewStream {
                        label: String::new(),
                        ..other.clone()
                    } == NewStream {
                        label: String::new(),
                        ..stream.clone()
                    }
                };
                if let Some((other, _)) = seen.iter().find(|(o, s)| !apart(at, *o) && !same(s)) {
                    return Err(format!(
                        "{} and {} create the stream {} differently and can be chosen together",
                        words(*other),
                        words(at),
                        stream.name
                    ));
                }
                seen.push((at, stream));
            }
            // A variant may change what the mod itself adds.
            let own = |r: &ModResource| self.resources.iter().any(|o| o.key == r.key);
            for resource in resources.iter().filter(|r| r.is_added() && !own(r)) {
                let seen = added.entry(&resource.key).or_default();
                let clash = seen
                    .iter()
                    .find(|(o, r)| !apart(at, *o) && r.payload != resource.payload);
                if let Some((other, _)) = clash {
                    return Err(format!(
                        "{} and {} add {} with different data and can be chosen together",
                        words(*other),
                        words(at),
                        resource.key
                    ));
                }
                seen.push((at, resource));
            }
        }
        Ok(())
    }

    /// Resources two parts of the mod that can be chosen together give
    /// whole: the later one is in the game, the other is lost. For the
    /// author, as `resource: the variants`.
    pub fn variants_that_hide_others(&self) -> Vec<String> {
        let mut out = Vec::new();
        let mut seen: BTreeMap<_, Vec<(&VariantGroup, &Variant)>> = BTreeMap::new();
        for group in &self.variants {
            for variant in &group.variants {
                for r in variant.resources.iter().filter(|r| !r.is_delta()) {
                    seen.entry(&r.key).or_default().push((group, variant));
                }
            }
        }
        for (key, parts) in seen {
            for (i, (group, variant)) in parts.iter().enumerate() {
                let hidden = parts[..i]
                    .iter()
                    .find(|(g, _)| g.id != group.id || group.pick == Pick::Any);
                if let Some((g, v)) = hidden {
                    out.push(format!(
                        "{key}: \u{201c}{}: {}\u{201d} replaces what \u{201c}{}: {}\u{201d} does \
                         to it when both are chosen",
                        group.name, variant.name, g.name, v.name
                    ));
                }
            }
        }
        out
    }
}
