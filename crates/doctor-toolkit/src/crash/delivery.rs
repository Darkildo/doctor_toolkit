//! Optional submission of diagnostic summaries. Installing doctor_crash.asi
//! grants no right to send anything. Network calls are confined to Queue::flush
//! which runs on a worker, never in the crashing process or in the panic hook.

mod game;
mod queue;
mod transport;

use std::io::Read;
use std::path::Path;

pub use doctor_crash_protocol::{CrashEvent, Frame, Receipt, VERSION};
use sha2::{Digest, Sha256};

use crate::{Error, Result};
pub use game::{LoadingEvidence, game_event, loading_evidence, loading_evidence_with_history};
pub use queue::{Flush, MAX_PENDING, Queue, Status};
pub use transport::endpoint;

fn invalid(reason: &str) -> Error {
    Error::InvalidArgument(reason.into())
}

/// A fresh random identifier per event, independent of the installation.
pub fn new_event_id() -> Result<String> {
    let mut bytes = [0; 16];
    getrandom::fill(&mut bytes).map_err(|_| invalid("could not create a crash report id"))?;
    Ok(format!("{:032x}", u128::from_be_bytes(bytes)))
}

fn read_local(path: &Path) -> Result<Vec<u8>> {
    const LIMIT: u64 = 2 * 1024 * 1024;
    if !path
        .symlink_metadata()
        .map_err(|e| Error::io(path, e))?
        .is_file()
    {
        return Err(invalid("expected a local crash report file"));
    }
    let file = std::fs::File::open(path).map_err(|e| Error::io(path, e))?;
    let mut bytes = Vec::new();
    file.take(LIMIT + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| Error::io(path, e))?;
    if bytes.len() as u64 > LIMIT {
        return Err(invalid("crash report too large"));
    }
    Ok(bytes)
}

/// Local only. A moved report retains its decision; two reports with equal
/// contents and different names (including within one second) remain distinct.
pub fn report_key(path: &Path) -> Result<String> {
    let mut hash = Sha256::new();
    hash.update(path.file_name().unwrap_or_default().as_encoded_bytes());
    hash.update([0]);
    hash.update(read_local(path)?);
    Ok(format!("{:x}", hash.finalize()))
}
