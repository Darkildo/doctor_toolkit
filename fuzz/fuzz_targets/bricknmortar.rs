//! Venue tables (`bricknmortar`): parsing, checks and writing.
#![no_main]

use doctor_toolkit::resource::bricknmortar::VenueTable;
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    let Ok(file) = VenueTable::parse(data) else {
        return;
    };
    let _ = file.validate();
    if let Ok(bytes) = file.to_bytes() {
        let again = VenueTable::parse(&bytes).expect("a written bricknmortar parses");
        assert_eq!(
            again.to_bytes().ok(),
            Some(bytes),
            "bricknmortar round trip"
        );
    }
});
