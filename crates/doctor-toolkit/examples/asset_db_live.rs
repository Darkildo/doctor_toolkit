//! Exercise Live's actual stream composer in isolation, including in an
//! i686 Windows process. Never writes to the database or game directory.
//! Usage: asset_db_live DATABASE [RELATIVE_STR PATCH.dtrp EXPECTED.str]
use std::error::Error;
use std::io;
use std::path::Path;
use std::time::Instant;

use doctor_toolkit::asset_db::Database;
use doctor_toolkit_live::resources::{Patch, compose_files};
use sha2::{Digest, Sha256};

fn main() -> Result<(), Box<dyn Error>> {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    if !matches!(args.len(), 1 | 4) {
        return Err("usage: asset_db_live DATABASE [RELATIVE_STR PATCH.dtrp EXPECTED.str]".into());
    }
    let started = Instant::now();
    let db = Database::open(Path::new(&args[0]))?;
    println!(
        "{}-bit process, opened index in {:?}",
        usize::BITS,
        started.elapsed()
    );
    let mut count = 0;
    let mut bytes = 0;
    let mut buf = vec![0; 65536];
    for entry in db.files() {
        let path = &entry.rel_path;
        if !path.to_ascii_lowercase().ends_with(".str")
            || (args.len() == 4 && args[1] != path.as_str())
        {
            continue;
        }
        let mut reader = db.virtual_stream(path)?;
        let patch = if args.len() == 4 {
            std::fs::read(&args[2])?
        } else {
            Patch::build(entry.len, None, &[]).ok_or("cannot build identity patch")?
        };
        let mut patch = patch.as_slice();
        let (_, _, stream) =
            compose_files(&mut reader, &mut patch).map_err(|e| format!("{path}: {e}"))?;
        let mut hash = Sha256::new();
        let mut at = 0;
        while at < stream.len {
            let n = stream.read(at, &mut buf, &mut reader, &mut patch)?;
            if n == 0 {
                return Err(format!("short read at {at} in {path}").into());
            }
            hash.update(&buf[..n]);
            at += n as u64;
        }
        let expected = if args.len() == 4 {
            let mut file = std::fs::File::open(&args[3])?;
            let mut hash = Sha256::new();
            io::copy(&mut file, &mut hash)?;
            hash.finalize().into()
        } else {
            entry.sha256
        };
        if hash.finalize()[..] != expected {
            return Err(format!("SHA-256 mismatch for {path}").into());
        }
        count += 1;
        bytes += at;
    }
    if count == 0 {
        return Err("no matching STR".into());
    }
    println!(
        "{count} streams, {bytes} bytes verified in {:?}",
        started.elapsed()
    );
    Ok(())
}
