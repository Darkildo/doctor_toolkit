//! Local replay receipts carry no launch instructions. The latest profile
//! is always read from the user's saved list and verified independently.
use super::{Profiles, Review, invalid, read, sha256_hex};
use crate::{Error, Result, play::LaunchMethod};
use serde::{Deserialize, Serialize};
use std::fs;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Receipt {
    pub name: String,
    profile: String,
    installation: String,
    project: String,
    mods: String,
    method: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Changed {
    Profile,
    Installation,
    Project,
    Mods,
    Method,
}

fn digest(data: impl Serialize) -> Result<String> {
    serde_json::to_vec(&data)
        .map(|bytes| sha256_hex(&bytes))
        .map_err(|e| invalid(e.to_string()))
}

impl Receipt {
    pub fn from_review(
        review: &Review,
        method: &LaunchMethod,
        inventory: &impl Serialize,
    ) -> Result<Self> {
        Ok(Self {
            name: review.profile().name.clone(),
            profile: digest(review.profile())?,
            installation: digest((&review.installation, inventory))?,
            project: digest((
                env!("CARGO_PKG_VERSION"),
                &review.project,
                &review.config,
                &review.source,
                &review.state,
            ))?,
            mods: digest(&review.mods)?,
            method: digest(method)?,
        })
    }

    pub fn changes(&self, current: &Self) -> Vec<Changed> {
        [
            (Changed::Profile, self.profile != current.profile),
            (
                Changed::Installation,
                self.installation != current.installation,
            ),
            (Changed::Project, self.project != current.project),
            (Changed::Mods, self.mods != current.mods),
            (Changed::Method, self.method != current.method),
        ]
        .into_iter()
        .filter_map(|(kind, changed)| changed.then_some(kind))
        .collect()
    }
}

impl Profiles {
    pub fn last_launch(&self) -> Result<Option<Receipt>> {
        read(&self.path.with_extension("last.json"))?
            .map(|bytes| serde_json::from_slice(&bytes).map_err(|e| invalid(e.to_string())))
            .transpose()
    }

    /// Call only after the launcher accepted the request. Keeping this
    /// separate avoids rewriting the user's selection or list of profiles.
    pub fn record_launch(&self, receipt: &Receipt) -> Result<()> {
        let path = self.path.with_extension("last.json");
        let parent = self.path.parent().unwrap();
        fs::create_dir_all(parent).map_err(|e| Error::io(parent, e))?;
        crate::atomic::write(
            &path,
            &serde_json::to_vec(receipt).map_err(|e| invalid(e.to_string()))?,
        )
    }
}
