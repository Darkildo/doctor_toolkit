"""Names of SimGroup links from the targets in the original PC files.

python3 research/field_labels.py SG_DUMP VFX_DUMP RESOURCE_KEYS [--write]

Use the SimGroups and key list of attr_types.py, plus doctor-toolkit dump
--type vfx. Check every occurrence, including repeated object GUIDs and
resource keys. The names describe the stock targets, not when the game uses
them. No name replaces one already known from another source.
"""
import argparse
from collections import Counter, defaultdict
from pathlib import Path
import re
import tomllib

from attr_types import load_corpus
from class_behavior import ATTR_LINE, DATA, FIELD, data_kinds, phash


# Packet, field -> descriptive name, number of references, exact VFX names.
VFX = {
    ("0d0f12e8", 21): ("sun_or_moon_effect", 204, "igc01_sun_dusk moon moon_rise moon_set sun_dawn sun_dusk sun_midday01 sun_sunset01"),
    ("CSACrewComponent", 9): ("crew_object_effect", 277, "csa_arsn_obj csa_bru_obj csa_demo_obj csa_eng_obj csa_safe_obj"),
    ("CSACrewComponent", 26): ("damage50_effect", 15, "damage50"),
    ("Gun", 111): ("muzzle_light_effect", 429, "mzl_light_infinite mzl_light_short"),
    ("NPC", 16): ("bloodpuddle_effect", 3432, "bloodpuddle"),
    ("CarAudio", 2): ("aud_auto_bump_curb_effect", 62, "aud_auto_bump_curb"),
    ("GlowBonus", 3): ("electric_effect", 28, "electro_burn_mp electro_fire_mp"),
    ("VehicleDamageComponent", 6): ("vehicle_scrape_effect", 62, "vehicle_scrape"),
    ("VehicleDamageComponent", 7): ("vehicle_window_shatter_effect", 62, "vehicle_window_shater"),
    ("Item", 20): ("fuse_or_molotov_hold_effect", 88, "fuse moltov_hold"),
    ("Item", 21): ("fuse_or_molotov_run_effect", 88, "fuse moltov_run"),
    ("Item", 23): ("melee_weapon_effect", 22, "melee_des_2x4 melee_des_bat melee_des_baton melee_des_crowbar melee_des_garrote melee_des_golfclub melee_des_poolque"),
    ("Item", 24): ("pickup_or_outline_effect", 784, "pickup_cash_small pickup_health wpn_outline wpn_outline_l2 wpn_outline_l3 wpn_outline_l4"),
    ("Sentient", 63): ("electro_burn_effect", 3433, "electro_burn"),
    ("Sentient", 72): ("player_name_effect", 1, "player_name"),
    ("CSAPhone", 15): ("phone_light_effect", 50, "phone_lght_in"),
    ("CSAPhone", 16): ("phone_flash_effect", 180, "phone_flash phone_flash_in"),
    ("WitnessComponent", 0): ("csa_witness_effect", 1360, "csa_witness"),
    ("WhiteboxCar", 37): ("smoke_light_effect", 62, "smoke_light"),
    ("WhiteboxCar", 38): ("smoke_dark_effect", 62, "smoke_dark"),
    ("WhiteboxCar", 39): ("oil_fire_effect", 62, "oil_fire"),
    ("WhiteboxCar", 40): ("vehicle_explosion_effect", 62, "car_explsn fuel_truck_explsn"),
    ("WhiteboxCar", 41): ("car_bomb_effect", 62, "car_bomb"),
    ("WhiteboxCar", 43): ("exhaust_effect", 62, "exhaust"),
    ("WhiteboxCar", 44): ("shell_impact_small_effect", 62, "shell_impact_small"),
    ("WhiteboxCar", 53): ("ped_car_impact_effect", 62, "ped_car_impact"),
    ("WhiteboxCar", 71): ("siren_effect", 24, "military_siren police_siren van_siren_lights"),
    ("DonControlGadget", 7): ("radial_effect", 54, "mp_radial_bulletproof mp_radial_expl mp_radial_heal"),
    ("ThrowableItem", 18): ("fuse_or_molotov_lit_effect", 88, "fuse moltov_lit"),
}
CAMERA = (
    "player_name_dc",
    "mp_dv_camopen",
    "mp_dv_camred",
    "mp_dv_camblue",
    "mp_waypnt_red",
    "mp_waypnt_arson",
    "mp_waypnt_bruiser",
    "mp_waypnt_demo",
    "mp_waypnt_eng",
    "mp_waypnt_med",
    "mp_waypnt_safe",
    "hud_wp_gen",
    "hud_wp_ars",
    "hud_wp_brs",
    "hud_wp_dmo",
    "hud_wp_eng",
    "hud_wp_med",
    "hud_wp_saf",
    "mp_dv_xb_x",
    "mp_dv_xb_b",
    "mp_dv_xb_y",
    "mp_dv_xb_a",
)
for index, resource in enumerate(CAMERA, 6):
    VFX["MultiplayerDonCameraInfo", index] = resource + "_effect", 7, resource

# Name, target packet, number of references, number of target GUIDs,
# complete set of values of Item.0 on those targets.
ITEMS = {
    ("NPC", 19): ("cash_item", "Item", 2082, 1, {"Cash"}),
    ("NPC", 23): ("health_pack_item", "Item", 2094, 1, {"Health Pack"}),
    ("CSADestructible", 2): ("cash_item", "Item", 57, 5, {"Cash"}),
    ("CommonNPC", 1): ("gun_item", "Gun", 1874, 17, {
        "weapon_automatic_level_01", "weapon_automatic_level_02",
        "weapon_magnum_level_01", "weapon_magnum_level_02",
        "weapon_pistol_level_01", "weapon_pistol_level_02", "weapon_pistol_level_03",
        "weapon_rifle_level_01", "weapon_rifle_level_02",
        "weapon_shotgun_level_01", "weapon_shotgun_level_02", "weapon_shotgun_level_03",
    }),
}
for level, first in enumerate((113, 131, 136, 141), 1):
    for index, weapon in enumerate(("rifle", "pistol", "magnum", "automatic", "shotgun"), first):
        item = f"weapon_{weapon}_level_{level:02d}"
        ITEMS["Player", index] = item, "Gun", 1, 1, {item}
for index, weapon in enumerate(("melee_bat", "explosive_molotov", "explosive_dynamite",
                                "explosive_bomb", "garrote"), 118):
    target = "ThrowableItem" if weapon.startswith("explosive_") else "Item"
    item = "weapon_" + weapon
    ITEMS["Player", index] = item, target, 1, 1, {item}


def proposals():
    fields = {}
    for (packet, index), (name, count, names) in VFX.items():
        targets = set(names.split())
        fields[phash(packet), index] = name, "res:vfx", count, len(targets), targets
    for (packet, index), (name, target, count, n, names) in ITEMS.items():
        fields[phash(packet), index] = name, "ref:" + target, count, n, names
    if len(fields) != len(VFX) + len(ITEMS):
        raise ValueError("duplicate packet and field")
    return fields


def apply_schema(text):
    """Add names only to existing asset and link pins. Match by hash."""
    todo = proposals()
    lines = text.splitlines(keepends=True)
    for pos, line in enumerate(lines):
        match = re.fullmatch(r'hash = "([0-9a-f]{8})"', line.strip())
        if match:
            packet = int(match[1], 16)
        match = ATTR_LINE.match(line)
        if not match:
            continue
        row = dict(FIELD.findall(match[1]))
        key = packet, int(row["i"])
        if key not in todo:
            continue
        name, typ, *_ = todo.pop(key)
        pin = '"asset"' if typ == "res:vfx" else '"link"'
        if row.get("pin") != pin or row.get("kind") != '"guid"':
            raise ValueError(f"{key}: expected {pin} with GUID")
        if "name" in row or "name_conf" in row:
            if row.get("name") != f'"{name}"' or row.get("name_conf") != '"data"':
                raise ValueError(f"{key}: review existing name for {name}")
            continue
        lines[pos] = line.replace('kind = "guid"', f'name = "{name}", name_conf = "data", kind = "guid"')
    if todo:
        raise ValueError(f"missing pins: {list(todo)}")
    return "".join(lines)


def effect_name(raw):
    """Read the 16-byte name in docs/formats/vfx.md §3."""
    letters = "\0abcdefghijklmnopqrstuvwxyz0123456789 _."
    if len(raw) != 16:
        raise ValueError("short VFX header")
    pos = next((i for i, b in enumerate(raw) if b == 0 or b >= 128), 16)
    tail = raw[:pos].decode("ascii")
    if pos == 16 or not raw[pos]:
        return tail
    name = letters[raw[pos] - 128]
    for i in range(pos + 1, 15, 2):
        word = int.from_bytes(raw[i:i + 2], "little")
        name += letters[word % 40] + letters[(word // 40) % 40] + letters[word // 1600]
    return name + tail


def effects(root, keys):
    seen, index = Counter(), Counter()
    names = defaultdict(set)
    resources = defaultdict(set)
    for line in keys.read_text().splitlines():
        stream, tag, ids = line.rsplit(":", 2)
        key = int(ids.split(".")[-1], 16)
        resources[key].add(tag)
        if tag == "vfx":
            index[stream, key] += 1
    for path in root.rglob("*_vfx_*.bin"):
        key = int(path.stem.split("_")[-1], 16)
        seen[path.parent.relative_to(root).as_posix(), key] += 1
        with path.open("rb") as f:
            names[key].add(effect_name(f.read(16)))
    if seen != index:
        raise ValueError("VFX key multiplicities differ from resource list")
    if any(len(s) != 1 for s in names.values()):
        raise ValueError("more than one effect name per key")
    if len({next(iter(s)) for s in names.values()}) != len(names):
        raise ValueError("one effect name with multiple keys")
    print(f"{seen.total()} VFX resources, {len(names)} distinct keys")
    return {k: next(iter(s)) for k, s in names.items() if len(resources[k]) == 1}


def check_data(sg, vfx, keys):
    fields = proposals()
    effects_by_key = effects(vfx, keys)
    types = tomllib.loads((Path(DATA) / "attr_types.toml").read_text())["packet"]
    types = {(int(p["hash"], 16), a["i"]): a for p in types.values() for a in p["attrs"]}
    refs = defaultdict(Counter)
    objects = defaultdict(list)
    item = phash("Item")
    for guid, packets in load_corpus(sg, data_kinds()):
        targets = tuple(d.get(0) for h, d in packets if h == item)
        objects[guid].append((targets, {h for h, _ in packets}))
        for h, attrs in packets:
            for i, value in attrs.items():
                if (h, i) in fields:
                    refs[h, i][value] += 1

    players = set()
    for k, (name, typ, count, distinct, names) in fields.items():
        row = types[k]
        values = refs[k]
        if row["type"] != typ or row["seen"] != f"{count}/{count}":
            raise ValueError(f"{name}: type or coverage changed")
        if values.total() != count or len(values) != distinct:
            raise ValueError(f"{name}: counts changed")
        found = set()
        for guid in values:
            if typ == "res:vfx":
                if guid != guid[:4] * 4 or guid in objects:
                    raise ValueError(f"{name}: ambiguous resource reference")
                found.add(effects_by_key[int.from_bytes(guid[:4], "little")])
                continue
            if not objects.get(guid):
                raise ValueError(f"{name}: no target")
            matches = set()
            for items, packets in objects[guid]:
                if len(items) != 1 or phash(typ[4:]) not in packets:
                    raise ValueError(f"{name}: target lacks Item or expected packet")
                matches.add(items[0])
            if len(matches) != 1:
                raise ValueError(f"{name}: ambiguous target")
            if k[0] == phash("Player"):
                if len(objects[guid]) != 1 or guid in players:
                    raise ValueError(f"{name}: duplicate player weapon")
                players.add(guid)
            found.update(matches)
        if found != names:
            raise ValueError(f"{name}: targets differ {found ^ names}")
        print(f"{k[0]:08x}.{k[1]} {name} {typ} {count} refs {distinct} IDs: {', '.join(sorted(found))}")
    print(f"{len(fields)} labels, {sum(c.total() for c in refs.values())} references")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("sg", type=Path)
    parser.add_argument("vfx", type=Path)
    parser.add_argument("keys", type=Path)
    parser.add_argument("--write", action="store_true")
    args = parser.parse_args()
    check_data(args.sg, args.vfx, args.keys)
    path = Path(DATA) / "logic_schema.toml"
    before = path.read_text()
    after = apply_schema(before)
    if apply_schema(after) != after:
        raise ValueError("applying labels twice gives a different result")
    if before != after:
        if not args.write:
            raise SystemExit("missing labels: rerun with --write")
        path.write_text(after)


if __name__ == "__main__":
    main()
