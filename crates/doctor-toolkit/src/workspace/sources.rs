//! Source texts of resources that are compiled from text: the Lua a script
//! was written in, with its comments and names, next to the bytecode the
//! game reads.
//!
//! The text is not part of the change of the resource: it changes nothing
//! in the game, so it has its own list in the manifest and its own edits in
//! the operations ([`Operation::source_edits`]). An edit of a script records
//! both as one operation ([`Workspace::change_with_sources`]); an edit of
//! comments that gives the same bytecode records the text alone.
//!
//! Every text says which data it gave ([`SourceText::compiled`]). Data that
//! came from elsewhere — another program, a `.luac` file, a rebase — does
//! not match, and [`Workspace::source_for`] says so instead of giving the
//! text for the script it is not ([`Source::OfOther`]).
//!
//! A workspace with texts has version [`super::SOURCES_VERSION`]: a program
//! that does not know them would drop the texts at its first save.

use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};

use super::{AddedResourceEdit, Blob, NewResourceEdit, ResourceEdit, ResourceKey, Workspace};
use crate::game::GameInstance;
use crate::{Error, Result};

#[cfg(doc)]
use super::Operation;

/// Longest text of one resource.
pub const MAX_SOURCE: usize = 16 << 20;

/// The text a resource was compiled from.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SourceText {
    pub key: ResourceKey,
    /// The text, UTF-8, in the payload store.
    pub text: Blob,
    /// SHA-256 of the data the text gave.
    pub compiled: String,
}

/// The change of one source text made by an operation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SourceEdit {
    pub key: ResourceKey,
    pub before: Option<SourceText>,
    pub after: Option<SourceText>,
}

/// A text to record, for [`Workspace::change_with_sources`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewSource {
    pub key: ResourceKey,
    /// `None` forgets the text.
    pub text: Option<Vec<u8>>,
    /// SHA-256 of the data the text gave ([`Blob::of`]).
    pub compiled: String,
}

impl NewSource {
    /// `text`, which gave `data`.
    pub fn new(key: ResourceKey, text: &[u8], data: &[u8]) -> Self {
        Self {
            key,
            text: Some(text.to_vec()),
            compiled: Blob::of(data).sha256,
        }
    }

    pub fn forget(key: ResourceKey) -> Self {
        Self {
            key,
            text: None,
            compiled: String::new(),
        }
    }
}

/// What the workspace knows about the text of some data.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Source {
    /// No text is kept.
    None,
    /// The text the data was compiled from.
    Of(String),
    /// The text that is kept gave other data: the resource was changed
    /// elsewhere since.
    OfOther(String),
}

/// The changes of [`Workspace::change_with_sources`]: as in
/// [`Workspace::change_resources_and_added`], and the texts.
#[derive(Debug, Clone, Default)]
pub struct SourcedChange {
    pub edits: Vec<(usize, Vec<ResourceEdit>)>,
    pub additions: Vec<NewResourceEdit>,
    pub added: Vec<(ResourceKey, Option<Vec<u8>>)>,
    /// Resources of a project with the order it gives them
    /// ([`Workspace::put_added_resources`]).
    pub put: Vec<AddedResourceEdit>,
    pub sources: Vec<NewSource>,
}

impl Workspace {
    /// The texts kept, sorted by key.
    pub fn sources(&self) -> impl Iterator<Item = &SourceText> {
        self.sources.values()
    }

    pub fn source(&self, key: &ResourceKey) -> Option<&SourceText> {
        self.sources.get(key)
    }

    /// The text of the resource `key`, whose data now is `data`.
    pub fn source_for(&self, key: &ResourceKey, data: &[u8]) -> Result<Source> {
        let Some(source) = self.sources.get(key) else {
            return Ok(Source::None);
        };
        let text = String::from_utf8(self.store.get(&source.text)?)
            .map_err(|_| Error::InvalidArgument(format!("{key}: the text kept is not UTF-8")))?;
        Ok(match Blob::of(data).sha256 == source.compiled {
            true => Source::Of(text),
            false => Source::OfOther(text),
        })
    }

    /// Records changes of resources and the texts they were compiled from as
    /// one undoable operation. Returns its sequence number, or `None` when
    /// nothing changed.
    pub fn change_with_sources(
        &mut self,
        game: &GameInstance,
        label: &str,
        change: &SourcedChange,
    ) -> Result<Option<u64>> {
        let mut planned =
            self.plan_changes(game, label, &change.edits, &change.additions, &change.added)?;
        if !change.put.is_empty() {
            planned.extend(self.plan_put(game, label, &change.put)?);
        }
        let texts = self.plan_sources(&change.sources)?;
        if planned.is_empty() && texts.is_empty() {
            return Ok(None);
        }
        self.commit_all(label, planned, Vec::new(), Vec::new(), texts)
            .map(Some)
    }

    /// Forgets the texts of `keys` as one undoable operation; the resources
    /// stay as they are. Returns whether there was one.
    pub fn forget_sources(&mut self, keys: &[ResourceKey], label: &str) -> Result<bool> {
        let wanted: Vec<NewSource> = keys.iter().cloned().map(NewSource::forget).collect();
        let texts = self.plan_sources(&wanted)?;
        if texts.is_empty() {
            return Ok(false);
        }
        self.commit_all(label, Vec::new(), Vec::new(), Vec::new(), texts)?;
        Ok(true)
    }

    fn plan_sources(&mut self, sources: &[NewSource]) -> Result<Vec<SourceEdit>> {
        let mut out = Vec::new();
        let mut keys = BTreeSet::new();
        for new in sources {
            if !keys.insert(&new.key) {
                return Err(Error::InvalidArgument(format!(
                    "{} is given two texts",
                    new.key
                )));
            }
            let before = self.sources.get(&new.key).cloned();
            let after = match &new.text {
                None => None,
                Some(text) => {
                    if text.len() > MAX_SOURCE {
                        return Err(Error::InvalidArgument(format!(
                            "the text of {} is {} bytes; at most {MAX_SOURCE} are kept",
                            new.key,
                            text.len()
                        )));
                    }
                    if std::str::from_utf8(text).is_err() {
                        return Err(Error::InvalidArgument(format!(
                            "the text of {} is not UTF-8",
                            new.key
                        )));
                    }
                    Some(SourceText {
                        key: new.key.clone(),
                        text: self.store.put(text)?,
                        compiled: new.compiled.clone(),
                    })
                }
            };
            if before != after {
                out.push(SourceEdit {
                    key: new.key.clone(),
                    before,
                    after,
                });
            }
        }
        Ok(out)
    }
}
