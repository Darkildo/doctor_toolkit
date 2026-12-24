//! The text of a settings file a player edits (`doctor_render.cfg`,
//! `doctor_cheats.cfg`, the game's `settings.txt`): Notepad saves it in
//! UTF-8 with or without a mark, in UTF-16 or in the code page of the
//! system. The names and the values are ASCII, only comments are not, so any
//! of them is read.

const UTF8_MARK: &[u8] = &[0xEF, 0xBB, 0xBF];

/// The text of the file; letters of an unknown code page become `U+FFFD`.
pub fn text(bytes: &[u8]) -> String {
    let utf16 = |unit: fn([u8; 2]) -> u16| {
        let units: Vec<u16> = bytes[2..]
            .chunks_exact(2)
            .map(|c| unit([c[0], c[1]]))
            .collect();
        String::from_utf16_lossy(&units)
    };
    match bytes {
        [0xFF, 0xFE, ..] => utf16(u16::from_le_bytes),
        [0xFE, 0xFF, ..] => utf16(u16::from_be_bytes),
        _ => String::from_utf8_lossy(bytes.strip_prefix(UTF8_MARK).unwrap_or(bytes)).into_owned(),
    }
}

/// The bytes to write changed lines into: the file as it is, without the
/// mark, or its text in UTF-8 when it was UTF-16. Everything a line does not
/// change stays as the player saved it.
pub fn editable(bytes: &[u8]) -> Vec<u8> {
    match bytes {
        [0xFF, 0xFE, ..] | [0xFE, 0xFF, ..] => text(bytes).into_bytes(),
        _ => bytes.strip_prefix(UTF8_MARK).unwrap_or(bytes).to_vec(),
    }
}

/// The text of the file at `path`; empty when there is none, an error when
/// there is one that cannot be read.
pub fn read(path: &std::path::Path) -> std::io::Result<String> {
    match std::fs::read(path) {
        Ok(bytes) => Ok(text(&bytes)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(String::new()),
        Err(e) => Err(e),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_notepad_saves_is_read() {
        let want = "key = f8\r\n";
        assert_eq!(text(want.as_bytes()), want);
        assert_eq!(text(b"\xEF\xBB\xBFkey = f8\r\n"), want);
        let units = |f: fn(u16) -> [u8; 2]| want.encode_utf16().flat_map(f).collect::<Vec<u8>>();
        let le = [&[0xFF, 0xFE][..], &units(u16::to_le_bytes)].concat();
        let be = [&[0xFE, 0xFF][..], &units(u16::to_be_bytes)].concat();
        assert_eq!(text(&le), want);
        assert_eq!(text(&be), want);
        assert_eq!(editable(&le), want.as_bytes());
        // "# моё" in the Russian code page.
        let ansi = b"# \xEC\xEE\xB8\r\nkey = f8\r\n";
        assert!(text(ansi).ends_with(want));
        assert_eq!(editable(ansi), ansi);
        assert_eq!(text(&[0xFF, 0xFE]), "");
        assert_eq!(text(b""), "");
    }

    #[test]
    fn a_missing_file_is_empty_and_an_unreadable_one_an_error() {
        let dir = std::env::temp_dir();
        assert_eq!(read(&dir.join("doctor-no-such-file.cfg")).unwrap(), "");
        // A folder in place of the file (the temporary folder itself ends in
        // a separator on Windows, and that is "not found").
        let folder = dir.join(format!("doctor-folder-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let answer = read(&folder);
        std::fs::remove_dir(&folder).unwrap();
        assert!(answer.is_err());
    }
}
