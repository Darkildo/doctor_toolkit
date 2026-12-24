//! Cut-scene sequences (`trinity`): parsing and writing.
#![no_main]

use doctor_toolkit::resource::trinity::SeqMaster;
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    let Ok(file) = SeqMaster::parse(data) else {
        return;
    };
    if let Ok(bytes) = file.to_bytes() {
        let again = SeqMaster::parse(&bytes).expect("a written trinity parses");
        assert_eq!(again.to_bytes().ok(), Some(bytes), "trinity round trip");
    }
});
