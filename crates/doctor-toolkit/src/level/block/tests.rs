use super::*;
use crate::{
    level::new_district::walks,
    resource::{
        graph::road::{Road, RoadPlan},
        simgroup::Guid,
    },
};

#[test]
fn each_style_replays_and_keeps_doors_and_staircases_clear() {
    for style in [Style::Residential, Style::Commercial, Style::Industrial] {
        let mut spec = BlockSpec {
            style,
            ..Default::default()
        };
        let original = generate(&spec).unwrap();
        assert_eq!(original.lots.iter().filter(|l| l.business).count(), 2);
        let text = serde_json::to_string(&original).unwrap();
        let reread: BlockPlan = serde_json::from_str(&text).unwrap();
        reread.validate().unwrap();
        assert_eq!(original, reread);
        spec.seed += 1;
        assert_ne!(original.lots, generate(&spec).unwrap().lots);
        for size in [[64., 64.], [120., 160.], [300., 300.]] {
            spec.size = size;
            for seed in 0..10 {
                spec.seed = seed;
                let sparse = generate(&spec).unwrap();
                spec.density = 100;
                let dense = generate(&spec).unwrap();
                assert!(!dense.lots.is_empty());
                assert!(sparse.lots.iter().all(|l| dense.lots.contains(l)));
                assert!(dense.lots.len() <= MAX_LOTS);
                // Generated lots must be admissible together as manual edits.
                let pinned = BlockSpec {
                    pins: dense.lots.clone(),
                    ..spec.clone()
                };
                assert_eq!(generate(&pinned).unwrap().lots, dense.lots);
                spec.density = 50;
            }
        }
    }
}

#[test]
fn minimum_sidewalk_carries_both_paths_and_street() {
    let spec = BlockSpec {
        sidewalk: 2.,
        ..Default::default()
    };
    let plan = generate(&spec).unwrap();
    let district = plan.district().unwrap();
    let land = district.build_land().unwrap();
    let walks = walks::pavements(Guid([1; 16]), &land, &district.roads, &[])
        .unwrap()
        .unwrap();
    assert!(walks.problems().is_empty());
    let [x, z] = spec.min;
    let [width, depth] = spec.size;
    for target in [
        [x + 0.5, z + 0.5],
        [x + width - 0.5, z + depth - 0.5],
        [x + 11.5, z + 11.5],
        [x + width - 11.5, z + depth - 11.5],
    ] {
        assert!(
            walks
                .nodes
                .iter()
                .any(|n| (n.position[0] - target[0]).hypot(n.position[2] - target[1]) < 0.01),
            "{target:?}"
        );
    }
    for n in walks.nodes {
        let [x, _, z] = n.position;
        assert!(land.height(x, z).is_some());
        assert!(
            !plan
                .lots
                .iter()
                .any(|lot| inside([[x, z], [x, z]], lot.bounds()))
        );
    }
    let street = &district.roads[0];
    let mut road = Road::new(
        street
            .points
            .iter()
            .map(|&[x, z]| [x, land.height(x, z).unwrap(), z])
            .collect(),
    );
    road.closed = street.closed;
    let cars = RoadPlan::of(vec![road]).build(Guid([2; 16])).unwrap();
    assert!(!cars.nodes.is_empty());
    assert!(cars.problems().is_empty());
}

#[test]
fn pinned_manual_edits_survive_density_and_business_changes() {
    let mut spec = BlockSpec {
        seed: u64::MAX,
        min_storeys: 2,
        ..Default::default()
    };
    let mut pin = generate(&spec)
        .unwrap()
        .lots
        .into_iter()
        .find(|l| l.business)
        .unwrap();
    let [dx, dz] = pin.facing.direction();
    pin.position[0] -= dx;
    pin.position[2] -= dz;
    pin.building.door = 3.25;
    spec.pins.push(pin.clone());
    spec.min_storeys = 1;
    spec.max_storeys = 1;
    spec.businesses = 0;
    spec.density = 0;
    spec.seed = 1234;
    let spec: BlockSpec = serde_json::from_str(&serde_json::to_string(&spec).unwrap()).unwrap();
    let plan = generate(&spec).unwrap();
    assert_eq!(plan.lots, vec![pin]);
    assert_eq!(plan.warnings.len(), 3);
    let mut stale = plan.clone();
    stale.lots[0].position[0] += 0.5;
    assert!(stale.validate().is_err());
    stale.spec.version += 1;
    assert!(generate(&stale.spec).is_err());
}

#[test]
fn malformed_and_obstructing_pins_are_refused() {
    let pin = Lot {
        id: 1,
        position: [-460., 6.2, 140.],
        facing: Facing::North,
        building: Building::default(),
        business: false,
        usage: None,
    };
    assert_eq!(pin.entrance(), [-460., 6.2, 144.]);
    let blocked = |other: Lot| {
        let spec = BlockSpec {
            pins: vec![pin.clone(), other],
            ..Default::default()
        };
        assert!(generate(&spec).is_err());
    };
    // These shells are disjoint, but one blocks the other's approach.
    blocked(Lot {
        id: 2,
        position: [-460., 6.2, 180.],
        ..pin.clone()
    });
    // Rear stairs meet even though main floors have a 2 m gap.
    blocked(Lot {
        id: 2,
        facing: Facing::South,
        position: [-460., 6.2, 130.],
        ..pin.clone()
    });
    blocked(Lot {
        id: 2,
        position: [-500., 6.2, 180.],
        ..pin.clone()
    });
    blocked(Lot {
        id: 2,
        position: [f32::NAN, 6.2, 180.],
        ..pin.clone()
    });
    blocked(Lot {
        position: [-440., 6.2, 180.],
        ..pin.clone()
    });
    let too_many = BlockSpec {
        pins: vec![pin; MAX_LOTS + 1],
        ..Default::default()
    };
    assert!(generate(&too_many).is_err());
}

#[test]
fn invalid_limits_are_rejected_before_planning() {
    let base = BlockSpec::default();
    for spec in [
        BlockSpec {
            id: "../other".into(),
            ..base.clone()
        },
        BlockSpec {
            size: [64., f32::INFINITY],
            ..base.clone()
        },
        BlockSpec {
            size: [64., 64.],
            sidewalk: 8.,
            setback: 8.,
            ..base.clone()
        },
        BlockSpec {
            min_storeys: 4,
            max_storeys: 2,
            ..base.clone()
        },
        BlockSpec {
            density: 101,
            ..base.clone()
        },
        BlockSpec {
            sidewalk: 1.0,
            ..base.clone()
        },
        BlockSpec {
            height: f32::NAN,
            ..base.clone()
        },
        BlockSpec {
            businesses: 65,
            ..base.clone()
        },
    ] {
        assert!(spec.district().is_err());
        assert!(generate(&spec).is_err());
    }
    let mut value = serde_json::to_value(base).unwrap();
    value["bogus"] = true.into();
    assert!(serde_json::from_value::<BlockSpec>(value).is_err());
}

#[test]
fn the_approach_is_in_front_for_every_facing() {
    let full = generate(&BlockSpec {
        density: 100,
        ..Default::default()
    })
    .unwrap();
    for (facing, dx, dz) in [
        (Facing::North, 0.0f32, 1.0f32),
        (Facing::West, 1., 0.),
        (Facing::South, 0., -1.),
        (Facing::East, -1., 0.),
    ] {
        assert!(full.lots.iter().any(|l| l.facing == facing));
        let lot = Lot {
            id: 1,
            position: [0.; 3],
            facing,
            building: Building::default(),
            business: false,
            usage: None,
        };
        let corridor = approach(&lot);
        let point = |distance: f32| [[dx * distance, dz * distance]; 2];
        assert!(inside(point(25.), corridor));
        assert!(!inside(point(-25.), corridor));
        assert!(!inside(point(0.), corridor));
    }
}

#[test]
fn loading_limits_file_size_and_rejects_duplicate_fields() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("block.json");
    let file = std::fs::File::create(&path).unwrap();
    file.set_len(4 * 1024 * 1024 + 1).unwrap();
    drop(file);
    assert!(load(&path).unwrap_err().to_string().contains("4 MiB"));
    let data = serde_json::to_string(&BlockSpec::default()).unwrap();
    let duplicate = data.replacen('{', r#"{"density":20,"#, 1);
    std::fs::write(&path, duplicate).unwrap();
    assert!(
        load(&path)
            .unwrap_err()
            .to_string()
            .contains("duplicate field")
    );
}

#[test]
fn the_bank_has_two_passable_entrances_a_vault_and_an_evacuation_route() {
    use crate::{level::building_access, resource::simgroup::Guid};
    let plan = load(
        &std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/blocks/bank.json"),
    )
    .unwrap();
    assert_eq!(plan.lots.len(), 1);
    let lot = &plan.lots[0];
    assert_eq!(lot.entrance(), [-460., 6.2, 79.]);
    assert_eq!(lot.exit(), Some([-451., 6.2, 86.]));
    let scene = lot.building.scene().unwrap();
    // Every solid in this one-storey recipe is an axis-aligned box.
    // Sweep a 1.4 × 2.2 m clearance through both entrances and the vault.
    for part in &scene.parts {
        for vertices in part.geometry.positions.chunks_exact(24) {
            let overlaps = |axis: usize, low: f32, high: f32| {
                vertices.iter().any(|v| v[axis] < high) && vertices.iter().any(|v| v[axis] > low)
            };
            if overlaps(1, 0.05, 2.25) {
                assert!(!(overlaps(0, -0.7, 0.7) && overlaps(2, -8., 0.7)));
                assert!(!(overlaps(0, -6.5, 10.) && overlaps(2, -0.7, 0.7)));
            }
        }
    }
    let g = building_access::route(&lot.building, lot.position, Guid([3; 16])).unwrap();
    assert!(g.problems().is_empty());
    for xz in [[-460., 78.], [-450., 86.], [-465.5, 86.]] {
        assert!(
            g.nodes
                .iter()
                .any(|node| [node.position[0], node.position[2]] == xz)
        );
    }
    let mut site = plan.spec;
    let u = site.pins[0].usage.as_mut().unwrap();
    u.opens = 22;
    u.closes = 5;
    assert!(u.active_at(22) && u.active_at(4) && !u.active_at(5));
    u.closes = 24;
    assert!(generate(&site).is_err());
    site.pins[0].usage = lot.usage;
    site.pins[0].business = false;
    assert!(generate(&site).is_err());
    let mut neighbour = lot.clone();
    neighbour.id = 2;
    neighbour.position[0] += 19.5;
    assert!(blocks_exit(lot, &neighbour));
    neighbour.position[0] += 1.;
    assert!(!blocks_exit(lot, &neighbour));
}

#[test]
fn district_kits_keep_frontages_clear_and_do_not_change_pinned_houses() {
    let old = BlockSpec::default();
    let json = serde_json::to_string(&generate(&old).unwrap()).unwrap();
    assert!(!json.contains("streetscape") && !json.contains("architecture"));
    for style in [Style::Industrial, Style::Commercial, Style::Residential] {
        let mut spec = BlockSpec {
            style,
            ..old.clone()
        };
        spec.pins.push(generate(&spec).unwrap().lots[0].clone());
        let original = generate(&spec).unwrap();
        for kit in Architecture::ALL {
            spec.streetscape = Some(kit);
            let plan = generate(&spec).unwrap();
            assert_eq!(plan.lots.len(), original.lots.len());
            assert_eq!(plan.lots[0], spec.pins[0]);
            for (lot, prev) in plan.lots.iter().zip(&original.lots).skip(1) {
                assert_eq!(lot.entrance(), prev.entrance());
                assert_eq!(lot.bounds(), prev.bounds());
                assert!(lot.building.architecture.is_some());
                assert!(!lot.building.furnishing.items.is_empty());
                assert!(lot.building.valid());
            }
            let copy: BlockPlan =
                serde_json::from_slice(&serde_json::to_vec(&plan).unwrap()).unwrap();
            copy.validate().unwrap();
            assert_eq!(copy, plan);
        }
    }
}
