//! Options about the skeleton of a file, the same for `model import` and
//! `anim import`.

use std::path::PathBuf;

use anyhow::{Result, bail};
use doctor_toolkit::scene::rigmap::{BoneChoice, Pose, RigReport};

#[derive(clap::Args, Debug)]
pub struct BoneArgs {
    /// The skeleton of the file: `auto` (Mixamo and Unreal Engine ones are
    /// recognised by their joint names), `none` (only joints named as the
    /// game's bones), `mixamo`, `ue4`, `ue5`, or a bone map file
    #[arg(long, value_name = "MAP", default_value = "auto")]
    bone_map: String,
    /// Give a joint of the file to a bone of the game, before the map:
    /// `LeftHand=l_wrist`; `Tail=` folds the joint into the one above it
    /// (repeatable)
    #[arg(long = "bone", value_name = "JOINT=BONE")]
    bones: Vec<String>,
    /// Write the bone map that was used to a file, to change it or to give it
    /// to other models and animations with --bone-map
    #[arg(long, value_name = "FILE")]
    save_bone_map: Option<PathBuf>,
}

impl BoneArgs {
    pub fn choice(&self, pose: Pose) -> Result<BoneChoice> {
        let mut choice = BoneChoice {
            map: self.bone_map.clone(),
            pose,
            ..Default::default()
        };
        for bone in &self.bones {
            choice.assign(bone)?;
        }
        Ok(choice)
    }

    /// Writes the map of `rig` where asked for.
    pub fn save(&self, rig: Option<&RigReport>) -> Result<()> {
        let Some(path) = &self.save_bone_map else {
            return Ok(());
        };
        let Some(rig) = rig else {
            bail!(
                "there is no bone map to save: the joints of the file are named as the bones of \
                 the game (or it has no skeleton)"
            );
        };
        rig.to_file().save(path)?;
        eprintln!("bone map written to {}", path.display());
        Ok(())
    }
}
