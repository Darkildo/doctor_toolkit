//! What a workspace holds at one moment, to compare with and to go back to:
//! a variant of a mod is recorded as what was changed since
//! ([`crate::project::variants`]).

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use super::{
    Change, Edit, FileChange, FileEdit, FileKey, NewStream, ResourceKey, SourceEdit, SourceText,
    StreamEdit, Workspace,
};
use crate::{Error, Result};

/// Every change, new stream, file and text of a workspace. The data is in
/// the payload store of that workspace.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkspaceState {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub resources: Vec<Change>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub streams: Vec<NewStream>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub files: Vec<FileChange>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sources: Vec<SourceText>,
}

impl WorkspaceState {
    pub fn change(&self, key: &ResourceKey) -> Option<&Change> {
        self.resources.iter().find(|c| c.key == *key)
    }
}

/// `(key, before, after)` of what differs between two states of a map.
fn differing<K: Ord + Clone, V: Clone + PartialEq>(
    now: &BTreeMap<K, V>,
    then: &BTreeMap<K, V>,
) -> Vec<(K, Option<V>, Option<V>)> {
    let gone = now.iter().filter(|(k, _)| !then.contains_key(*k));
    let gone = gone.map(|(k, v)| (k.clone(), Some(v.clone()), None));
    let other = then.iter().filter(|(k, v)| now.get(*k) != Some(*v));
    let other = other.map(|(k, v)| (k.clone(), now.get(k).cloned(), Some(v.clone())));
    gone.chain(other).collect()
}

impl Workspace {
    /// What the workspace holds now.
    pub fn state(&self) -> WorkspaceState {
        WorkspaceState {
            resources: self.state.values().cloned().collect(),
            streams: self.new_streams.values().cloned().collect(),
            files: self.files.values().cloned().collect(),
            sources: self.sources.values().cloned().collect(),
        }
    }

    /// Brings the workspace to `state`, taken from it earlier, as one
    /// undoable operation. Refused when data of that state is not in the
    /// workspace any more (its history was shortened since). Returns the
    /// sequence number of the operation, `None` when nothing differs.
    pub fn set_state(&mut self, state: &WorkspaceState, label: &str) -> Result<Option<u64>> {
        let resources: BTreeMap<ResourceKey, Change> = state
            .resources
            .iter()
            .map(|c| (c.key.clone(), c.clone()))
            .collect();
        let streams: BTreeMap<String, NewStream> = state
            .streams
            .iter()
            .map(|s| (s.name.clone(), s.clone()))
            .collect();
        let files: BTreeMap<FileKey, FileChange> = state
            .files
            .iter()
            .map(|c| (c.key.clone(), c.clone()))
            .collect();
        let sources: BTreeMap<ResourceKey, SourceText> = state
            .sources
            .iter()
            .map(|s| (s.key.clone(), s.clone()))
            .collect();
        let edits: Vec<Edit> = differing(&self.state, &resources)
            .into_iter()
            .map(|(key, before, after)| Edit { key, before, after })
            .collect();
        let stream_edits: Vec<StreamEdit> = differing(&self.new_streams, &streams)
            .into_iter()
            .map(|(name, before, after)| StreamEdit {
                name,
                before,
                after,
            })
            .collect();
        let file_edits: Vec<FileEdit> = differing(&self.files, &files)
            .into_iter()
            .map(|(key, before, after)| FileEdit { key, before, after })
            .collect();
        let source_edits: Vec<SourceEdit> = differing(&self.sources, &sources)
            .into_iter()
            .map(|(key, before, after)| SourceEdit { key, before, after })
            .collect();
        let needed = edits
            .iter()
            .filter_map(|e| e.after.as_ref())
            .flat_map(|c| [&c.payload, &c.original].into_iter().chain(&c.made_on))
            .chain(
                file_edits
                    .iter()
                    .filter_map(|e| e.after.as_ref().map(|c| &c.payload)),
            )
            .chain(
                source_edits
                    .iter()
                    .filter_map(|e| e.after.as_ref().map(|s| &s.text)),
            );
        for blob in needed {
            if !self.store.contains(blob) {
                return Err(Error::InvalidArgument(format!(
                    "the workspace cannot go back to an earlier state: data of it \
                     ({} bytes, {}) was deleted when the history was shortened",
                    blob.size, blob.sha256
                )));
            }
        }
        if edits.is_empty()
            && stream_edits.is_empty()
            && file_edits.is_empty()
            && source_edits.is_empty()
        {
            return Ok(None);
        }
        self.commit_all(label, edits, stream_edits, file_edits, source_edits)
            .map(Some)
    }
}
