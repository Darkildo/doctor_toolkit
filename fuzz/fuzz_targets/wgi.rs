//! World grids (`wgi`): parsing and writing.
#![no_main]

use doctor_toolkit::resource::wgi::WorldGrid;
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    let Ok(file) = WorldGrid::parse(data) else {
        return;
    };
    if let Ok(bytes) = file.to_bytes() {
        let again = WorldGrid::parse(&bytes).expect("a written wgi parses");
        assert_eq!(again.to_bytes().ok(), Some(bytes), "wgi round trip");
    }
});
