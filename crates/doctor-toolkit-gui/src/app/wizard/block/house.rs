//! Exchange a single pinned lot with the standalone building designer.
use super::{Lot, Ui, tr};
use crate::level_view::{load_house, save_house};
use doctor_toolkit::level::building::Building;

enum Part {
    All,
    Facade,
    Interior,
}

fn apply(lot: &mut Lot, source: Building, part: Part) -> Result<(), String> {
    match part {
        Part::All => {
            let [x, _, z] = lot.entrance();
            let [dx, dz] = lot.facing.direction();
            lot.position[0] = x - dx * source.depth * 0.5;
            lot.position[2] = z - dz * source.depth * 0.5;
            lot.building = source;
        }
        Part::Facade => {
            lot.building.wall_material = source.wall_material;
            lot.building.facade = source.facade;
            lot.building.architecture = source.architecture;
            lot.building.sign = source.sign;
            lot.building.windows = source.windows;
        }
        Part::Interior => {
            if !source.furnishing.fits(&lot.building) {
                return Err(tr("house.blocked").to_owned());
            }
            lot.building.furnishing = source.furnishing;
        }
    }
    Ok(())
}

pub(super) fn template(ui: &mut Ui, lot: &mut Lot) -> Result<(), String> {
    let picker = || rfd::FileDialog::new().add_filter("JSON", &["json"]);
    ui.horizontal_wrapped(|ui| {
        ui.menu_button(tr("wizard.block.house_file"), |ui| {
            ui.set_max_width(320.);
            ui.small(tr("wizard.block.house_hint"));
            for (key, part) in [
                ("house.whole", Part::All),
                ("house.facade", Part::Facade),
                ("house.interior_only", Part::Interior),
            ] {
                if ui.button(tr(key)).clicked() {
                    ui.close();
                    if let Some(path) = picker().pick_file() {
                        apply(lot, load_house(&path)?, part)?;
                    }
                }
            }
            Ok::<_, String>(())
        })
        .inner
        .transpose()?;
        if ui.button(tr("wizard.block.house_save")).clicked()
            && let Some(path) = picker()
                .set_file_name(format!("house-{}.json", lot.id))
                .save_file()
        {
            save_house(&path, &lot.building)?;
        }
        Ok(())
    })
    .inner
}

#[test]
fn single_house_roundtrip_keeps_street_alignment_and_refuses_bad_furniture() {
    use doctor_toolkit::level::{
        block::{BlockSpec, Facing, generate},
        building::Facade,
        building_library::Layout,
    };
    let mut lot = generate(&BlockSpec::default()).unwrap().lots.remove(0);
    let mut source = Building::warehouse();
    source.facade = Facade::Shopfront;
    source.furnishing = Layout::Office.fit(&source);
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("house.json");
    save_house(&file, &source).unwrap();
    lot.building = Building::default();
    let old = lot.clone();
    assert!(apply(&mut lot, load_house(&file).unwrap(), Part::Interior).is_err());
    assert_eq!(lot, old);
    apply(&mut lot, load_house(&file).unwrap(), Part::Facade).unwrap();
    assert_eq!(lot.building.facade, source.facade);
    assert_eq!(lot.building.width, old.building.width);
    for facing in [Facing::North, Facing::South, Facing::East, Facing::West] {
        let mut current = lot.clone();
        current.facing = facing;
        let door = current.entrance();
        apply(&mut current, load_house(&file).unwrap(), Part::All).unwrap();
        assert_eq!(current.entrance(), door);
        assert_eq!(current.building, source);
    }
}
