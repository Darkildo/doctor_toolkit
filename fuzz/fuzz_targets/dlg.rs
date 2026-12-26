//! Dialogues (`dlg`): parsing, checks and writing.
#![no_main]

use doctor_toolkit::resource::dlg::Dialogue;
use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    let Ok(file) = Dialogue::parse(data) else {
        return;
    };
    let _ = (
        file.check(),
        file.missing_groups(),
        file.endless(),
        file.is_numbered(),
        file.events(),
    );
    if let Ok(bytes) = file.to_bytes() {
        let again = Dialogue::parse(&bytes).expect("a written dlg parses");
        assert_eq!(again.to_bytes().ok(), Some(bytes), "dlg round trip");
    }
});
