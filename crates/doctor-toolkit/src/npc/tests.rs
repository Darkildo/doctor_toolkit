use std::sync::Arc;

use super::*;
use crate::resource::partsdb::PartsDb;
use crate::testing;

struct Mini {
    _dir: tempfile::TempDir,
    game: Arc<GameInstance>,
    index: ResourceIndex,
    ws: Workspace,
}

fn mini() -> Mini {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    testing::write_game(root).unwrap();
    testing::write_languages(root).unwrap();
    testing::write_extra_streams(root).unwrap();
    testing::write_characters(root).unwrap();
    testing::write_town(root).unwrap();
    let game = Arc::new(GameInstance::open(root).unwrap());
    let (index, errors) = game.build_index(|_| {});
    assert!(errors.is_empty(), "{errors:?}");
    let ws = Workspace::for_game(&game, Some(&root.join("ws"))).unwrap();
    Mini {
        _dir: dir,
        game,
        index,
        ws,
    }
}

impl Mini {
    fn create(&mut self, spec: &CharacterSpec) -> Result<Created> {
        create(&self.game, &self.index, &mut self.ws, spec, &|_| false)
    }

    fn globals(&self) -> SimGroup {
        let groups = global_groups(&self.game, &self.ws).unwrap();
        groups.into_iter().last().unwrap().1
    }

    fn yard(&self) -> SimGroup {
        let stream = self.game.find_stream(testing::YARD).unwrap();
        let file = self.game.open_stream(stream).unwrap();
        let resource = file
            .layout()
            .resources
            .iter()
            .position(|e| e.header.type_id == TYPE_SIMGROUP)
            .unwrap();
        edit::current_group(&self.game, &self.ws, Location { stream, resource }).unwrap()
    }

    fn db(&self) -> PartsDb {
        let stream = self.game.find_stream(GLOBALS).unwrap();
        crate::outfit::find_db(&self.game, Some(&self.ws), stream, "player")
            .unwrap()
            .unwrap()
            .1
    }
}

fn spec(role: Role, base: usize) -> CharacterSpec {
    CharacterSpec {
        id: "sal".into(),
        base: testing::CHARACTERS[base].into(),
        name: Some(Text {
            text: "Sal".into(),
            translations: [("en".to_owned(), "Sal Dottore".to_owned())].into(),
        }),
        look: Look::default(),
        role,
        place: Some(Place {
            stream: testing::YARD.into(),
            group: None,
            position: [4.5, 1.0, 6.5],
            heading: 90.0,
            delay: None,
            message: None,
        }),
        health: Some(3500.0),
        weapon: None,
        dialogue: None,
    }
}

fn crew(specialties: &[&str]) -> Role {
    Role::Crew(Crew {
        specialties: specialties.iter().map(|s| (*s).to_owned()).collect(),
        rank: 4,
        licence: 2,
        biography: Some(Text {
            text: "A made man.".into(),
            translations: BTreeMap::new(),
        }),
        join_after: Some(2.0),
    })
}

fn object<'a>(g: &'a SimGroup, made: &Created, class: &str) -> &'a Object {
    let of_class: Vec<_> = made.objects.iter().filter(|o| o.class == class).collect();
    assert_eq!(of_class.len(), 1, "{class}: {:?}", made.objects);
    let o = &g.objects[of_class[0].object];
    assert_eq!(o.guid, of_class[0].guid);
    o
}

#[test]
fn an_enemy_is_one_operation_and_undo_takes_it_back() {
    let mut m = mini();
    let before = (m.globals(), m.yard());
    let mut enemy = spec(Role::Enemy { attack: true }, 1);
    enemy.weapon = Some("weapon_pistol_level_01".into());
    let made = m.create(&enemy).unwrap();
    assert_eq!(m.ws.head(), 1);
    assert_eq!(made.designer_name, "NPC_CCR_SAL");
    assert_eq!(made.texts, ["name_npc_ccr_sal"]);
    let g = m.globals();
    let npc = object(&g, &made, "CommonNPC");
    assert_eq!(string(&g, npc, class::NPC, 2), Some("NPC_CCR_SAL"));
    assert_eq!(
        word(&g, npc, class::NPC, 18),
        Some(crate::hash::string_id("name_npc_ccr_sal"))
    );
    assert_eq!(word(&g, npc, class::HEALTH, 0), Some(3500f32.to_bits()));
    let gun = guid(&g, npc, class::COMMON_NPC, 1).unwrap();
    let sim = object(&g, &made, "SimNpc");
    assert_eq!(guid(&g, sim, class::SIM_NPC, 1), Some(npc.guid));
    assert_eq!(made.anchors.sim_npc, sim.guid.to_string());

    let y = m.yard();
    let ask = object(&y, &made, "SpecificNpcRequester");
    assert_eq!(guid(&y, ask, class::REQUESTER, 1), Some(sim.guid));
    assert_eq!(string(&y, ask, class::REQUESTER, 0), None);
    let point = object(&y, &made, "SpawnPoint");
    assert_eq!(guid(&y, point, class::SPAWN, 0), Some(ask.guid));
    assert_eq!(string(&y, point, class::SPAWN, 6), Some("sal_spawned"));
    let at = y.transform(point).unwrap();
    assert_eq!(at[3][..3], [4.5, 1.0, 6.5]);
    // Heading 90 looks along +X.
    assert!((at[2][0] - 1.0).abs() < 1e-6, "{at:?}");
    let give = object(&y, &made, "GiveItemRelay");
    assert_eq!(guid(&y, give, class::GIVE, 1), Some(gun));
    object(&y, &made, "GuardRelay");
    let fight = object(&y, &made, "CombatRelay");
    assert_eq!(
        guid(&y, fight, class::COMBAT, 1),
        Some(PLAYER.parse().unwrap())
    );
    let settings = object(&y, &made, "ChangeNPCSettings");
    assert_eq!(
        string(&y, settings, class::SETTINGS, 15),
        made.anchors.died.as_deref()
    );

    m.ws.undo().unwrap();
    assert_eq!((m.globals(), m.yard()), before);
    assert_eq!(m.ws.changes().count(), 0);
}

#[test]
fn a_crew_member_gets_the_mixed_look_in_every_set_of_the_preset() {
    let mut m = mini();
    let mut man = spec(crew(&["medic", "arsonist"]), 0);
    man.look.mix = Some(Mix {
        name: "doctor".into(),
        first: "plain".into(),
        second: "fancy".into(),
    });
    man.place.as_mut().unwrap().delay = Some(10.0);
    let made = m.create(&man).unwrap();
    assert_eq!(m.ws.head(), 1);
    assert_eq!(
        made.texts,
        ["name_npc_crw_sal", "name_npc_crw_sal_background"]
    );
    let db = m.db();
    let item = db.presets[0].items.last().unwrap();
    assert_eq!(item.name, "doctor");
    let to: Vec<u32> = item.swaps.iter().map(|s| s.to.0).collect();
    assert_eq!(to, [0x11, 0x22, 0x13, 0x24]);
    for set in &db.sets {
        assert_eq!(set.presets[0].items, [0, 1, 2], "{}", set.name);
    }
    let g = m.globals();
    let npc = object(&g, &made, "CommonNPC");
    assert_eq!(string(&g, npc, class::PARTED, 1), Some("doctor"));
    assert_eq!(string(&g, npc, class::PARTED, 2), Some("guy"));
    assert_eq!(word(&g, npc, class::CREW, 0), Some(0x101 | 0x48));
    // Two specialties: the game has no one message for them.
    assert_eq!(string(&g, npc, class::NPC, 31), None);
    let sim = object(&g, &made, "SimNpc");
    assert_eq!(word(&g, sim, class::SIM_NPC, 0), Some(3 | 0x08));
    let member = object(&g, &made, "AddPlayerFamilyMember");
    assert_eq!(string(&g, member, class::MEMBER, 0), Some("sal_join"));
    assert_eq!(guid(&g, member, class::MEMBER, 1), Some(sim.guid));
    assert_eq!(word(&g, member, class::MEMBER, 2), Some(4));
    assert_eq!(word(&g, member, class::MEMBER, 3), Some(0x48));
    assert_eq!(made.anchors.join.as_deref(), Some("sal_join"));
    assert_eq!(made.anchors.appear.as_deref(), Some("sal_spawn"));
    // One trigger for the message to join, one for the place.
    let triggers = made.objects.iter().filter(|o| o.class == "TriggerAuto");
    assert_eq!(triggers.count(), 2);

    // The same id again is refused and leaves nothing behind.
    let error = m.create(&man).unwrap_err().to_string();
    assert!(error.contains("NPC_CRW_SAL"), "{error}");
    assert_eq!(m.ws.head(), 1);
}

#[test]
fn a_trader_sells_by_the_outcomes_of_his_conversation() {
    let mut m = mini();
    let goods = [("weapon_pistol_level_01", 300), ("health_pack", 200)];
    let trader = spec(
        Role::Trader {
            pose: None,
            goods: goods
                .map(|(item, price)| Goods {
                    item: item.into(),
                    price,
                })
                .to_vec(),
        },
        2,
    );
    let made = m.create(&trader).unwrap();
    assert_eq!(made.anchors.outcomes, ["sal_buy_a", "sal_buy_b"]);
    let y = m.yard();
    let settings = object(&y, &made, "ChangeNPCSettings");
    assert_eq!(string(&y, settings, class::SETTINGS, 3), Some("sal_buy_a"));
    assert_eq!(string(&y, settings, class::SETTINGS, 4), Some("sal_buy_b"));
    assert_eq!(string(&y, settings, class::SETTINGS, 5), None);
    // Each of the goods: outcome -> bill -> paid -> money and goods.
    let of = |class: &str| -> Vec<&Object> {
        made.objects
            .iter()
            .filter(|o| o.class == class)
            .map(|o| &y.objects[o.object])
            .collect()
    };
    let (bills, gives, money) = (of("Item"), of("GiveItemRelay"), of("MoneyAdaptor"));
    assert_eq!((bills.len(), gives.len(), money.len()), (2, 4, 2));
    for (k, (paid, price)) in [("sal_paid_a", -300), ("sal_paid_b", -200)]
        .iter()
        .enumerate()
    {
        assert_eq!(string(&y, bills[k], class::ITEM, 14), Some(*paid));
        assert_eq!(word(&y, bills[k], class::ITEM, 4), None);
        assert_eq!(guid(&y, gives[2 * k], class::GIVE, 1), Some(bills[k].guid));
        assert_eq!(string(&y, money[k], class::EVENT, 0), Some(*paid));
        assert_eq!(word(&y, money[k], class::MONEY, 0), Some(*price as u32));
        assert_eq!(string(&y, gives[2 * k + 1], class::GIVE, 0), Some(*paid));
    }
    assert_eq!(word(&y, gives[1], class::GIVE, 3), Some(5));
    assert_eq!(word(&y, gives[3], class::GIVE, 3), Some(4));
}

#[test]
fn clothes_and_materials_make_a_set_of_his_own() {
    let mut m = mini();
    let mut guy = spec(
        Role::Standing {
            pose: Some("ambient_guard".into()),
        },
        2,
    );
    guy.look.item = Some("fancy".into());
    guy.look.parts.insert("head".into(), "bald".into());
    guy.look
        .materials
        .insert("00000002".into(), testing::MATERIAL_NAME.into());
    let base = appearance(
        &m.game,
        &m.index,
        &m.ws,
        &m.globals(),
        &m.globals().objects[4],
    )
    .unwrap();
    assert!(base.variants(0).contains(&"bald"));
    let preview = base.with(&guy).unwrap();
    let made = m.create(&guy).unwrap();
    assert_eq!(made.set, "guy_sal");
    let db = m.db();
    // What the preview shows is what is made.
    assert_eq!(db, preview.db);
    let set = &db.sets[db.set_index("guy_sal").unwrap()];
    assert_eq!(set.choices[0].variants, [2]);
    let item = &db.presets[0].items[set.presets[0].items[0]];
    assert_eq!(item.name, "sal");
    let to: Vec<u32> = item.swaps.iter().map(|s| s.to.0).collect();
    let brick = crate::hash::crc32(testing::MATERIAL_NAME.as_bytes());
    assert_eq!(to, [0x21, brick, 0x23, 0x24]);
    // Nobody else changes.
    assert_eq!(db.sets[..2], base.db.sets[..2]);
    let y = m.yard();
    let place = object(&y, &made, "InterestingObject");
    assert_eq!(string(&y, place, class::INTEREST, 2), Some("sal_spawned"));
    assert_eq!(string(&y, place, class::INTEREST, 6), Some("ambient_guard"));

    let mut bad = guy.clone();
    bad.id = "other".into();
    bad.look
        .materials
        .insert("00000003".into(), "no_such".into());
    assert!(m.create(&bad).unwrap_err().to_string().contains("no_such"));
    bad.look.materials.clear();
    bad.look.item = Some("golden".into());
    let error = m.create(&bad).unwrap_err().to_string();
    assert!(error.contains("plain, fancy"), "{error}");
    assert_eq!(m.ws.head(), 1);
}

#[test]
fn the_check_says_what_is_missing() {
    let mut m = mini();
    let mut walker = spec(Role::Passerby {}, 2);
    let name = walker.name.as_mut().unwrap();
    name.translations.insert("xx".into(), "Sal".into());
    let made = m.create(&walker).unwrap();
    assert!(made.notes.iter().any(|n| n.contains("no texts in `xx`")));
    let checked = check(&m.game, &m.index, &m.ws, &made.designer_name, &[]).unwrap();
    let of = |what: &str| checked.items.iter().find(|i| i.what == what).unwrap();
    assert_eq!(of("look").status, Status::Ok, "{checked:?}");
    assert_eq!(of("name").status, Status::Ok);
    assert!(of("name").text.contains("Sal Dottore"));
    assert_eq!(of("stream").status, Status::Ok);
    // The miniature game has no metamodel with a collision part.
    assert_eq!(of("ground").status, Status::NotChecked, "{checked:?}");
    assert!(checked.ok);

    // In clothes without a mesh.
    let mut bad = spec(Role::Passerby {}, 2);
    bad.id = "bare".into();
    bad.look.parts.insert("head".into(), "hat".into());
    m.create(&bad).unwrap();
    let checked = check(&m.game, &m.index, &m.ws, "NPC_LWD_BARE", &[]).unwrap();
    let of = |what: &str| checked.items.iter().find(|i| i.what == what).unwrap();
    assert_eq!(of("look").status, Status::Problem, "{checked:?}");
    assert!(!checked.ok);

    // A character of the game: nothing looked at places him.
    let checked = check(&m.game, &m.index, &m.ws, testing::CHARACTERS[0], &[]).unwrap();
    assert!(checked.ok);
    assert!(checked.items.iter().any(|i| i.status == Status::NotChecked));
}

#[test]
fn wrong_descriptions_are_refused_before_anything_is_recorded() {
    let mut m = mini();
    let good = spec(Role::Passerby {}, 2);
    let refuse = |m: &mut Mini, change: &dyn Fn(&mut CharacterSpec), says: &str| {
        let mut s = good.clone();
        change(&mut s);
        let error = m.create(&s).unwrap_err().to_string();
        assert!(error.contains(says), "{error}");
    };
    refuse(&mut m, &|s| s.id = "Big Sal".into(), "is not an id");
    refuse(
        &mut m,
        &|s| s.base = "NPC_XXX".into(),
        "no character `NPC_XXX`",
    );
    refuse(&mut m, &|s| s.place = None, "say where");
    refuse(&mut m, &|s| s.health = Some(0.0), "health");
    refuse(&mut m, &|s| s.weapon = Some("bazooka".into()), "bazooka");
    refuse(&mut m, &|s| s.role = crew(&["medic"]), "is not a recruit");
    refuse(&mut m, &|s| s.role = crew(&["cook"]), "unknown specialty");
    refuse(
        &mut m,
        &|s| s.dialogue = Some("gf2/none".into()),
        "gf2/none",
    );
    refuse(
        &mut m,
        &|s| s.place.as_mut().unwrap().stream = "gf2/none".into(),
        "no SimGroup",
    );
    refuse(
        &mut m,
        &|s| {
            s.role = Role::Trader {
                pose: None,
                goods: vec![],
            }
        },
        "one to three goods",
    );
    assert_eq!(m.ws.head(), 0);
    assert_eq!(m.ws.changes().count(), 0);
}

#[test]
fn the_description_reads_and_writes_as_json() {
    let text = r#"{"id": "sal", "base": "NPC_CRW_0006", "name": {"text": "Sal", "translations": {"ru": "Сэл"}},
        "role": {"kind": "crew", "specialties": ["medic"]}, "health": 3500}"#;
    let spec: CharacterSpec = serde_json::from_str(text).unwrap();
    spec.validate().unwrap();
    assert_eq!(spec.crew().unwrap().rank, 3);
    let again: CharacterSpec =
        serde_json::from_str(&serde_json::to_string(&spec).unwrap()).unwrap();
    assert_eq!(again, spec);
    assert!(
        serde_json::from_str::<CharacterSpec>(
            r#"{"id": "a", "base": "b", "role": {"kind": "passerby", "x": 1}}"#
        )
        .is_err()
    );
}

#[test]
fn bases_have_their_names_and_kinds() {
    let m = mini();
    let list = bases(&m.game, &m.index, &m.ws, "en").unwrap();
    let kinds: Vec<BaseKind> = list.iter().map(|b| b.kind).collect();
    assert_eq!(
        kinds,
        [BaseKind::Soldier, BaseKind::Recruit, BaseKind::Citizen]
    );
    assert_eq!(list[0].name.as_deref(), Some("Yes"));
    assert_eq!(list[0].set, "guy");
}
