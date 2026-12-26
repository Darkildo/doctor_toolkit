//! Enumerate only files belonging to the preview cache. Never follow links
//! when reporting the size or removing old previews.
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

pub(super) fn plain(meta: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if meta.file_attributes() & 0x400 != 0 {
            return false;
        }
    }
    meta.is_dir() || meta.is_file()
}

fn hex(name: &str) -> bool {
    name.bytes().all(|b| b.is_ascii_hexdigit())
}

pub(super) fn inventory(root: &Path) -> io::Result<Vec<(SystemTime, u64, PathBuf)>> {
    scan(root, 0)
}

pub(super) fn bucket(root: &Path) -> io::Result<Vec<(SystemTime, u64, PathBuf)>> {
    scan(root, 2)
}

fn scan(root: &Path, level: u8) -> io::Result<Vec<(SystemTime, u64, PathBuf)>> {
    let mut list = Vec::new();
    let mut dirs = vec![(root.to_owned(), level)];
    while let Some((dir, depth)) = dirs.pop() {
        let meta = match fs::symlink_metadata(&dir) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
            result => result?,
        };
        if !plain(&meta) || !meta.is_dir() {
            continue;
        }
        for item in fs::read_dir(&dir)? {
            let item = item?;
            let path = item.path();
            let name = item.file_name();
            let Some(name) = name.to_str() else { continue };
            match depth {
                0 if name
                    .strip_prefix('v')
                    .is_some_and(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit())) =>
                {
                    dirs.push((path, 1))
                }
                1 if name.len() == 2 && hex(name) => dirs.push((path, 2)),
                2 => {
                    let Some((key, ext)) = name.rsplit_once('.') else {
                        continue;
                    };
                    if !matches!((key.len(), ext), (16, "png" | "box") | (64, "thumb"))
                        || !hex(key)
                        || !dir.ends_with(&key[..2])
                    {
                        continue;
                    }
                    let meta = match item.metadata() {
                        Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
                        result => result?,
                    };
                    if plain(&meta) && meta.is_file() {
                        list.push((meta.modified()?, meta.len(), path));
                    }
                }
                _ => (),
            }
        }
    }
    Ok(list)
}

#[test]
fn scan_only_owned_files_including_legacy_versions() {
    let dir = tempfile::tempdir().unwrap();
    let v = dir.path().join("v3/ab");
    fs::create_dir_all(&v).unwrap();
    fs::write(v.join("ab00000000000000.png"), b"png").unwrap();
    fs::write(v.join("personal.png"), b"ignored").unwrap();
    fs::write(v.join(format!("{}.thumb", "ab".repeat(32))), b"test").unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink(dir.path().join("v3"), dir.path().join("v2")).unwrap();
    let files = inventory(dir.path()).unwrap();
    assert_eq!(files.len(), 2);
    assert_eq!(files.iter().map(|(_, len, _)| len).sum::<u64>(), 7);
}
