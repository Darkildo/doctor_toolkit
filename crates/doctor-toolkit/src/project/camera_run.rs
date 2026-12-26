//! A local camera pass. A cancelled or failed pass leaves no published
//! report. A completed directory is independent of later scene edits.
use super::paths::inside;
use crate::{
    Error, Result,
    resource::pixels::{decode_png, encode_png},
    workspace::store::sha256_hex,
};
use std::path::{Path, PathBuf};
use tempfile::TempDir;

const ROOT: &str = ".doctor/camera-routes";
pub const MAX_FRAMES: usize = 32;
pub const SIZES: [[u32; 2]; 3] = [[640, 360], [1280, 720], [1920, 1080]];

fn invalid() -> Error {
    Error::InvalidArgument("invalid camera run or frame".into())
}

pub struct Draft {
    dir: TempDir,
    size: [u32; 2],
    n: usize,
    expected: usize,
}

impl Draft {
    pub fn new(root: &Path, size: [u32; 2], expected: usize) -> Result<Self> {
        if !SIZES.contains(&size) || !(1..=MAX_FRAMES).contains(&expected) {
            return Err(invalid());
        }
        let folder = inside(root, ROOT)?;
        std::fs::create_dir_all(&folder).map_err(|e| Error::io(&folder, e))?;
        let dir = tempfile::Builder::new()
            .prefix("run-")
            .rand_bytes(16)
            .tempdir_in(&folder)
            .map_err(|e| Error::io(&folder, e))?;
        Ok(Self {
            dir,
            size,
            n: 0,
            expected,
        })
    }

    pub fn frame(&mut self, rgba: &[u8]) -> Result<String> {
        let [w, h] = self.size.map(|n| n as usize);
        if self.n >= self.expected || rgba.len() != w * h * 4 {
            return Err(invalid());
        }
        let png = encode_png(w, h, rgba)?;
        let file = self.dir.path().join(format!("{:02}.png", self.n + 1));
        std::fs::write(&file, &png).map_err(|e| Error::io(&file, e))?;
        self.n += 1;
        Ok(sha256_hex(&png))
    }

    pub fn finish(self, summary: &str, report: &impl serde::Serialize) -> Result<String> {
        if self.n != self.expected {
            return Err(invalid());
        }
        let dir = self.dir.path();
        let data =
            serde_json::to_vec_pretty(report).map_err(|e| Error::InvalidArgument(e.to_string()))?;
        crate::atomic::write(&dir.join("summary.txt"), summary.as_bytes())?;
        crate::atomic::write(&dir.join("report.json"), &data)?;
        let name = dir
            .file_name()
            .and_then(|n| n.to_str())
            .ok_or_else(invalid)?
            .to_string();
        let _ = self.dir.keep();
        Ok(name)
    }
}

/// Only a direct child created by this module can be opened from saved state.
pub fn folder(root: &Path, name: &str) -> Result<PathBuf> {
    if !name
        .strip_prefix("run-")
        .is_some_and(|id| id.len() == 16 && id.bytes().all(|n| n.is_ascii_alphanumeric()))
    {
        return Err(invalid());
    }
    inside(root, &format!("{ROOT}/{name}"))
}

pub fn load_frame(
    root: &Path,
    name: &str,
    index: usize,
    hash: &str,
) -> Result<(usize, usize, Vec<u8>)> {
    folder(root, name)?;
    if index >= MAX_FRAMES {
        return Err(invalid());
    }
    let file = inside(root, &format!("{ROOT}/{name}/{:02}.png", index + 1))?;
    let metadata = std::fs::symlink_metadata(&file).map_err(|e| Error::io(&file, e))?;
    if !metadata.is_file() || metadata.len() > 12 * 1024 * 1024 {
        return Err(invalid());
    }
    let bytes = std::fs::read(&file).map_err(|e| Error::io(&file, e))?;
    if sha256_hex(&bytes) != hash {
        return Err(invalid());
    }
    let (w, h, rgba) = decode_png(&bytes)?;
    if !SIZES.contains(&[w as u32, h as u32]) {
        return Err(invalid());
    }
    Ok((w, h, rgba))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn cancelled_runs_unpublish_and_saved_frames_are_verified() -> Result<()> {
        let d = tempfile::tempdir().unwrap();
        let root = d.path();
        let pixels = vec![192; 640 * 360 * 4];
        let mut partial = Draft::new(root, SIZES[0], 2)?;
        assert!(partial.frame(&[]).is_err());
        partial.frame(&pixels)?;
        assert!(partial.finish("incomplete", &()).is_err());
        assert_eq!(std::fs::read_dir(root.join(ROOT)).unwrap().count(), 0);
        let mut draft = Draft::new(root, SIZES[0], 1)?;
        let hash = draft.frame(&pixels)?;
        let name = draft.finish("ok", &[1])?;
        assert_eq!(load_frame(root, &name, 0, &hash)?.2, pixels);
        assert!(load_frame(root, &name, 0, "bad").is_err());
        assert!(folder(root, "run-../../outside").is_err());
        assert!(Draft::new(root, [8192, 8192], 1).is_err());
        Ok(())
    }
}
