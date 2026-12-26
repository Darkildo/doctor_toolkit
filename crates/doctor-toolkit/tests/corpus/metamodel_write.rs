//! The metamodel writer and the changes of states over every metamodel.

use std::sync::atomic::{AtomicUsize, Ordering};

use doctor_toolkit::resource::metamodel::MetaModel;
use doctor_toolkit::resource::metamodel_states::{HEALTH, NewState, When};

use super::check_every;

#[test]
fn every_metamodel_reencodes_byte_for_byte() {
    let count = check_every("metamodel", |data| {
        let model = MetaModel::parse(data).map_err(|e| e.to_string())?;
        let out = model.encode().map_err(|e| e.to_string())?;
        if out != data {
            let at = out.iter().zip(data).position(|(a, b)| a != b);
            return Err(format!(
                "differs at {at:x?}: {} byte(s), {} in the game",
                out.len(),
                data.len()
            ));
        }
        // The game files hold nothing unused, and none of our warnings.
        let mut same = model.clone();
        same.compact();
        if same != model {
            return Err("compact changes it".into());
        }
        match model.state_problems() {
            p if p.is_empty() => Ok(()),
            p => Err(format!("{p:?}")),
        }
    });
    assert!(count == 0 || count == 12_315);
}

#[test]
fn a_state_goes_into_and_out_of_every_metamodel() {
    let added = AtomicUsize::new(0);
    let count = check_every("metamodel", |data| {
        let model = MetaModel::parse(data).map_err(|e| e.to_string())?;
        let Some(like) = (0..model.states.len()).find(|&s| !model.is_transition(s)) else {
            return Ok(());
        };
        let mut m = model.clone();
        let i = m
            .add_state(&NewState {
                name: "doctor_test".into(),
                like,
                when: vec![When::new(HEALTH, 20.0, 40.0)],
                seed: "corpus".into(),
            })
            .map_err(|e| e.to_string())?;
        let read = |m: &MetaModel| -> Result<(), String> {
            let bytes = m.encode().map_err(|e| e.to_string())?;
            let again = MetaModel::parse(&bytes).map_err(|e| e.to_string())?;
            (again == *m)
                .then_some(())
                .ok_or("reads back otherwise".into())
        };
        read(&m)?;
        let _ = m.make_room(
            i,
            &(0..model.states.len())
                .filter(|&s| !model.is_transition(s))
                .collect::<Vec<_>>(),
            HEALTH,
        );
        read(&m)?;
        m.remove_state(like).map_err(|e| e.to_string())?;
        read(&m)?;
        added.fetch_add(1, Ordering::Relaxed);
        Ok(())
    });
    assert!(count == 0 || added.into_inner() > 12_000);
}
