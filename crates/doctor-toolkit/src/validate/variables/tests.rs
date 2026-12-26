use super::*;
use crate::mods::fold::tests::{edit_group, guid, workspace};
use crate::resource::simgroup::Hash32;
use crate::testing::{self, VARIABLE, YARD, YARD_SIMGROUP};
use crate::validate::{Params, validate};
use crate::workspace::tests::{edit, stream};

#[test]
fn a_variable_of_no_dictionary_is_told_where_it_is_named() {
    let dir = tempfile::tempdir().unwrap();
    testing::write_game(dir.path()).unwrap();
    testing::write_town(dir.path()).unwrap();
    testing::write_variables(dir.path()).unwrap();
    let game = GameInstance::open(dir.path()).unwrap();
    let (index, _) = game.build_index(|_| {});
    let temp = tempfile::tempdir().unwrap();
    let names = |place: &str, variable: u32| {
        workspace(
            &game,
            &temp.path().join(place),
            YARD,
            YARD_SIMGROUP,
            |data| {
                edit_group(data, |g| {
                    let at = g.push_object(USERS[0].0, guid(50), &[(USERS[0].0, 8)]);
                    let value = Some(Value::Hash(Hash32(variable)));
                    g.set_class_attr(at.unwrap(), USERS[0].0, 1, value).unwrap();
                })
            },
        )
    };
    let mut ws = names("unknown", 0x1234_5678);
    let told = of_last_edit(&game, &ws).unwrap();
    assert_eq!(told.len(), 1);
    assert!(
        told[0].contains("VariableSwitch (attribute 1) names the variable 12345678")
            && told[0].contains("switches the object off"),
        "{told:?}"
    );
    let report = validate(&game, &index, &ws, &Params::default()).unwrap();
    assert!(!report.ok);
    let ours: Vec<_> = (report.errors.iter())
        .filter(|f| f.check == Check::Variables)
        .collect();
    assert_eq!(ours.len(), 1, "{:?}", report.errors);
    assert_eq!(ours[0].what, told[0]);
    let other = Params {
        filter: Some("gf2/globals".into()),
        ..Params::default()
    };
    assert!(
        validate(&game, &index, &ws, &other)
            .unwrap()
            .errors
            .is_empty()
    );

    // The next edit of the SimGroup does not say it again.
    let at = stream(&game, YARD);
    let data = ws.current_data(&game, at, YARD_SIMGROUP).unwrap();
    let data = edit_group(&data, |g| g.set_position(0, [2.0; 3]).map(|_| ()).unwrap());
    ws.set_resources(&game, "move", at, &[edit(YARD_SIMGROUP, data)])
        .unwrap();
    assert!(of_last_edit(&game, &ws).unwrap().is_empty());

    // A variable of the game, declared in a stream that is not loaded with
    // the yard of the miniature game: a warning at most.
    let ws = names("known", VARIABLE.1);
    let report = validate(&game, &index, &ws, &Params::default()).unwrap();
    assert!(report.errors.iter().all(|f| f.check != Check::Variables));
    // An edit that names no variable says nothing.
    let ws = workspace(
        &game,
        &temp.path().join("none"),
        YARD,
        YARD_SIMGROUP,
        |data| edit_group(data, |g| g.set_position(0, [1.0; 3]).map(|_| ()).unwrap()),
    );
    assert!(of_last_edit(&game, &ws).unwrap().is_empty());
}
