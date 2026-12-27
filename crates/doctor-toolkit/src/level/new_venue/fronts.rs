//! Fronts in player-built shells. No copy of the original venue's mesh,
//! phone scripts, trigger graph, interior LOD or story messages.
pub(crate) mod notices;
use super::*;
use crate::{
    hash::string_id,
    level::{
        IDENTITY, RowMatrix,
        block::{Lot, Purpose},
        city::{
            Project,
            campaign::{Campaign, Site, point},
        },
    },
    logic_graph::LogicSchema,
    resource::{bricknmortar::Venue, simgroup::Hash32},
};
use Value::{Float as F, Guid as G, Hash as H, Int as I, String as S};

/// Locate the installed shell itself. The project might have changed after
/// the district was built, e.g. a pin now points to a different door.
fn shell(ws: &Workspace, stream: &str, lot: &Lot) -> Result<GroupAt> {
    let [dx, dz] = lot.facing.direction();
    for change in ws
        .new_stream_resources(stream)
        .into_iter()
        .filter(|c| !c.removed && c.key.type_id == TYPE_SIMGROUP)
    {
        let Some(bytes) = ws.data(&change.key)? else {
            continue;
        };
        let group = SimGroup::parse(&bytes)?;
        for o in &group.objects {
            let (Some(model), Some(m)) = (group.model(o), group.transform(o)) else {
                continue;
            };
            if m[3][..3] != lot.position || m[0] != [-dz, 0., dx, 0.] || m[2] != [-dx, 0., -dz, 0.]
            {
                continue;
            }
            if crate::level::block_apply::matches_floor(
                ws,
                stream,
                model,
                lot.building.width,
                lot.building.depth,
            )? {
                return Ok(GroupAt::Added(change.key.clone()));
            }
        }
    }
    Err(bad(format!(
        "missing or changed shell in {stream} at {:?}",
        lot.position
    )))
}

/// Add strategic rows only to the 0 (front) section. Give each new front a
/// flat income, without changing any stock ring's completion or bonus.
pub(crate) fn install(
    game: &GameInstance,
    index: &ResourceIndex,
    ws: &mut Workspace,
    project: &Project,
    campaign: &Campaign,
    sites: &[Site],
    original: &HashSet<Guid>,
) -> Result<Vec<String>> {
    let mut city = city_venues(game, ws, &project.level)?;
    let mut strategy = economy::strategy_table(game, Some(ws))?;
    let owners = hosts(game, ws)?;
    let groups = city_groups(game, index, ws, &project.level)?;
    let table = city.table.clone();
    let pattern = table
        .find(15)
        .filter(|v| v.kind == 0)
        .ok_or_else(|| bad("missing Queens front 15"))?;
    let marker = table
        .find(7)
        .and_then(|v| marker_of(&groups, &v.guid))
        .ok_or_else(|| bad("missing Queens venue marker 7"))?;
    let at = &groups[marker.0].at;
    let mut markers = edit::current_group_at(game, ws, at)?;
    let languages = npc::languages(game, index)?;
    let tables = text::language_tables(game, index)?;
    let mut notes = Vec::new();
    let mut taken = original.clone();
    let mut fixed = Vec::new();
    if let Some(story) = &campaign.story {
        let stream = format!("{}/new/{}", project.level, story.residence.block);
        shell(
            ws,
            &stream,
            story.residence.resolve(project, Purpose::Story)?,
        )?;
    }
    let mut labels = Vec::new();
    for (b, site) in campaign.businesses.iter().zip(sites) {
        if owners.contains_key(&site.id) {
            return Err(bad(format!("venue {} has a host", site.id)));
        }
        let lot = b.at.resolve(project, Purpose::Business)?;
        fixed.push((lot, shell(ws, &site.stream, lot)?));
    }
    for ((b, site), (lot, group_at)) in campaign.businesses.iter().zip(sites).zip(fixed) {
        crate::work::check()?;
        let id = site.id;
        let old = owners
            .get(&b.like)
            .ok_or_else(|| bad(format!("no shopkeeper at {}", b.like)))?;
        let owner = family_hash(&site.owner);
        if !strategy.table.families.iter().any(|f| f.id() == owner) {
            return Err(bad("unknown owner"));
        }
        let spec = CharacterSpec {
            id: format!("host_{id:03}"),
            base: old.template.to_string(),
            name: None,
            look: Look::default(),
            role: Role::Passerby {},
            place: None,
            health: None,
            weapon: None,
            dialogue: None,
        };
        let host = create_unplaced(game, index, ws, &spec, &|g| taken.contains(g))?;
        let sim = host.anchors.sim_npc.parse()?;
        let template = host.anchors.template.parse()?;
        taken.extend([template, sim]);
        give_number(game, ws, &template, id, None)?;
        notes.extend(host.notes);
        let guid = edit::new_guid(ws, &markers, &format!("front/{id}/marker"), &|g| {
            taken.contains(g)
        });
        taken.insert(guid);
        let tag = markers.duplicate_object(marker.1, guid)?;
        // The map uses a scaled commercial silhouette. Translate its pivot
        // relative to the old roof and preserve the map model's material.
        let mut matrix = markers
            .transform(&markers.objects[tag])
            .ok_or_else(|| bad("missing map transform"))?;
        let roof = table.find(7).expect("marker record").position;
        for axis in 0..3 {
            for row in &mut matrix[..3] {
                row[axis] *= 0.45;
            }
            matrix[3][axis] = lot.position[axis]
                + if axis == 1 {
                    0.
                } else {
                    (matrix[3][axis] - roof[axis]) * 0.45
                };
        }
        markers.set_transform(tag, matrix)?;
        markers.set_class_attr(tag, RENDER_LOD, 1, Some(I(id)))?;
        let mut position = lot.position;
        position[1] += lot.building.height * f32::from(lot.building.storeys) + 0.4;
        let record = Venue {
            guid: guid.to_string(),
            id,
            owner,
            position,
            point_b: site.entrance,
            point_c: point(lot, 0., 5.),
            ..pattern.clone()
        };
        let mut row = strategy
            .table
            .venue(15)
            .filter(|row| row.ring.is_none())
            .ok_or_else(|| bad("front 15 has no business row"))?;
        row.id = id;
        row.guards = site.guards;
        row.placed_guards = site.guards;
        row.max_guards = 2;
        row.owner = owner;
        row.income = site.income;
        row.extra = 0;
        // The three closest fronts, including original businesses when
        // attaching a single shop. Never rewrite another venue's links.
        let mut nearby: Vec<(f32, i32)> = sites
            .iter()
            .map(|s| (s.id, s.entrance))
            .chain(
                table
                    .venues
                    .iter()
                    .filter(|v| matches!(v.kind, 0 | 1) && strategy.table.venue(v.id).is_some())
                    .map(|v| (v.id, v.point_b)),
            )
            .filter(|(other, _)| *other != id)
            .map(|(other, p)| {
                (
                    (p[0] - site.entrance[0]).hypot(p[2] - site.entrance[2]),
                    other,
                )
            })
            .collect();
        nearby.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
        if nearby.len() < 3 {
            return Err(bad("not enough nearby businesses"));
        }
        row.neighbours = std::array::from_fn(|i| nearby[i].1);
        strategy.table.put_venue(&row);
        let mut group = edit::current_group_at(game, ws, &group_at)?;
        entities(ws, &mut group, lot, &record, site, sim, &taken)?;
        set_group(game, ws, &group_at, &group, &format!("Staff venue {id}"))?;
        city.table.venues.push(record);
        labels.push(new_string(name_string(id), &b.name, &languages, &mut notes));
    }
    text::plan_add_all(game, ws, index, &tables, &labels)?.commit(ws, game)?;
    for pin in &campaign.shelters {
        let lot = pin.resolve(project, Purpose::Story)?;
        let at = shell(ws, &format!("{}/new/{}", project.level, pin.block), lot)?;
        let mut group = edit::current_group_at(game, ws, &at)?;
        shelter(ws, &mut group, lot, &taken)?;
        set_group(game, ws, &at, &group, "Equip a safe room")?;
    }
    if let Some(first) = city.table.validate().into_iter().next() {
        return Err(bad(first));
    }
    set_group(game, ws, at, &markers, "Fronts in Don's View")?;
    ws.set_resource(
        game,
        city.stream,
        city.resource,
        city.table.to_bytes()?,
        "Register storefronts",
    )?;
    ws.set_resource(
        game,
        strategy.stream,
        strategy.resource,
        strategy.table.to_bytes()?,
        "Set flat incomes",
    )?;
    Ok(notes)
}

fn matrix(p: [f32; 3], lot: &Lot) -> RowMatrix {
    let [x, z] = lot.facing.direction();
    let mut m = IDENTITY;
    m[0] = [-z, 0., x, 0.];
    m[2] = [-x, 0., -z, 0.];
    m[3][..3].copy_from_slice(&p);
    m
}

fn entities(
    ws: &Workspace,
    g: &mut SimGroup,
    lot: &Lot,
    v: &Venue,
    site: &Site,
    sim: Guid,
    taken: &HashSet<Guid>,
) -> Result<()> {
    let id = v.id;
    let mut add = |c: &str, at: Option<RowMatrix>, fields: &[(u16, Value)]| -> Result<Guid> {
        let n = place(ws, g, c, at, taken)?;
        if matches!(c, "SpecificNpcRequester" | "GangsterNpcRequester") {
            g.set_class_attr(n, NPC_REQUESTER, 0, Some(I(id)))?;
        }
        for (k, value) in fields {
            g.set_class_attr(n, string_id(c), *k, Some(value.clone()))?;
        }
        Ok(g.objects[n].guid)
    };
    let entrance = add("Waypoint", Some(matrix(v.point_b, lot)), &[])?;
    let road = add("Waypoint", Some(matrix(v.point_c, lot)), &[])?;
    let mut building = vec![
        (0, I(id)),
        (2, I(v.flags as i32)),
        (3, H(Hash32(v.city))),
        (4, H(Hash32(v.owner))),
        (5, G(v.guid.parse()?)),
        (12, G(entrance)),
        (13, G(road)),
        (14, F(-1.)),
        (15, F(4.)),
        (16, I(20)),
        (23, S(format!("strat_venue_{id:03}_takeover"))),
        (25, S(format!("front_{id}_owned"))),
        (27, S("building_on_fire".into())),
        (28, S("fire_stopped".into())),
        (35, H(Hash32(0x850d90a8))),
        (36, H(Hash32(0x6213b2d1))),
        (37, I(4)),
        (39, F(8.)),
        (40, F(22.)),
    ];
    for (i, e) in v.effects.iter().enumerate() {
        if let Some(e) = e {
            building.push((6 + i as u16, S(e.clone())));
        }
    }
    add("Building", Some(matrix(v.position, lot)), &building)?;
    add(
        "BuildingArea",
        Some(matrix(site.host, lot)),
        &[(0, I(id)), (1, F(9.))],
    )?;
    let mut volume = matrix(lot.position, lot);
    volume[3][1] += 1.4;
    for value in &mut volume[0][..3] {
        *value *= lot.building.width - 1.;
    }
    for value in &mut volume[2][..3] {
        *value *= lot.building.depth - 1.;
    }
    volume[1][1] = 2.8;
    add("BuildingAggroBox", Some(volume), &[(0, I(id))])?;
    let host = add("SpecificNpcRequester", None, &[(1, G(sim))])?;
    add(
        "SpawnPoint",
        Some(matrix(site.host, lot)),
        &[(0, G(host)), (6, S(format!("front_{id}_host")))],
    )?;
    // Field 0 enables ordinary guard shifts. The other two flags alone
    // only supply gangsters for attack events. Both points are permanent.
    let guards = add(
        "GangsterNpcRequester",
        None,
        &[(0, I(1)), (1, I(1)), (2, I(1)), (4, I(100))],
    )?;
    for side in [-2.5, 2.5] {
        add(
            "SpawnPoint",
            Some(matrix(point(lot, side, 1.5), lot)),
            &[(0, G(guards)), (6, S(format!("front_{id}_guard")))],
        )?;
    }
    Ok(())
}

fn place(
    ws: &Workspace,
    g: &mut SimGroup,
    class: &str,
    at: Option<RowMatrix>,
    taken: &HashSet<Guid>,
) -> Result<usize> {
    let guid = edit::new_guid(ws, g, &format!("front/{class}/{}", g.objects.len()), &|x| {
        taken.contains(x)
    });
    let class = string_id(class);
    let n = g.push_object(
        class,
        guid,
        LogicSchema::gf2()
            .layout(class)
            .ok_or_else(|| bad(format!("no {class} layout")))?,
    )?;
    if let Some(m) = at {
        g.set_transform(n, m)?;
        for k in [2, 3] {
            g.set_class_attr(n, string_id("CSystemCommands"), k, Some(I(1)))?;
        }
    }
    Ok(n)
}

/// Reproduce the two entry triggers of Queens venue 44. A room has no
/// Building or respawn slot and never activates the stock safehouse.
fn shelter(ws: &Workspace, g: &mut SimGroup, lot: &Lot, taken: &HashSet<Guid>) -> Result<()> {
    let mut volume = matrix(point(lot, 0., -3.), lot);
    volume[3][1] += 1.25;
    for value in &mut volume[0][..3] {
        *value *= lot.building.width - 1.;
    }
    for value in &mut volume[2][..3] {
        *value *= 5.;
    }
    volume[1][1] = 2.8;
    for event in ["imsgtransferstolenmoney", "iMsgPlayerHasEnteredSafehouse"] {
        let n = place(ws, g, "TriggerBox", Some(volume), taken)?;
        for (k, value) in [
            (4, S(event.to_owned())),
            (6, I(-1)),
            (8, I(1)),
            // The original 0.2 s poll retriggers chase audio while
            // standing inside. Preserve immediate entry and later visits.
            (10, F(5.0)),
        ] {
            g.set_class_attr(n, string_id("TriggerBase"), k, Some(value))?;
        }
        g.set_class_attr(n, string_id("TriggerFilter"), 0, Some(I(6)))?;
    }
    // Same health pack and native spawner as CP016, with private events.
    let item: Guid = "d7aec75838d199bf41545a3032373358".parse()?;
    if !taken.contains(&item) {
        return Err(bad("missing health pack template"));
    }
    let n = place(
        ws,
        g,
        "FuncSpawn",
        Some(matrix(point(lot, 0., -3.), lot)),
        taken,
    )?;
    let show = format!("aid_{}", g.objects[n].guid);
    for (k, value) in [(0, S(show.clone())), (2, G(item)), (4, I(2))] {
        g.set_class_attr(n, string_id("FuncSpawn"), k, Some(value))?;
    }
    let n = place(ws, g, "TriggerAuto", None, taken)?;
    g.set_class_attr(n, string_id("TriggerAuto"), 0, Some(S(show)))?;
    Ok(())
}
