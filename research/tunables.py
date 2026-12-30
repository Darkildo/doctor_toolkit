#!/usr/bin/env python3
"""Builds and checks data/gf2/tunables.toml, the curated game parameters of the
"Change game parameters" wizard.

Usage:
    doctor-toolkit logic-export --type simgroup -o <export_dir> <game_dir>
    doctor-toolkit search --limit 0 --keys <game_dir> type:metamodel stream:vehicles > <vehicles.txt>
    doctor-toolkit dump --type trb -o <dump_dir> <game_dir>      # and --type score
    tunables.py build  <export_dir> <vehicles.txt> <dump_dir> > data/gf2/tunables.toml
    tunables.py check  <export_dir> data/gf2/tunables.toml [<dump_dir>]
    tunables.py survey <export_dir>

The input is the JSON that `logic-export` writes for every SimGroup: objects
with their class, GUID and attribute packets (class name, attribute index,
value type, value).

`build` resolves the curated list below against the game data and writes the
TOML. Objects are chosen by evidence that does not depend on the attribute
being described: the weapon set the `Player` object refers to (attributes
113-145 of the `Player` packet are GUIDs of `Gun`, `Item` and `ThrowableItem`
objects), the name an `Item` or `UpgradeData` object carries in its attribute
0, the name of a `Family` (attribute 1), the character model of a `CommonNPC`
(`PartedAnimated` attribute 2), the vehicle model of an `AICarBehavior`
(`Entity.CMD_SetModel`, the id of a metamodel in
`gf2/globalfolder/vehicles/assembly/vehicle_shared/<name>`), and the chase
configuration a law `Family` points to (`Family` 7 -> `ChaseConfigList` ->
four `ChaseConfig`).

Incomes, guards and crime rings are fields of the `trb` table, prices are
variables of the `score` document (docs/formats/trb.md, docs/formats/score.md);
both are read from the dumps in <dump_dir>.

`check` reads the TOML back and verifies that every entry resolves: the
resource exists, every object exists in it, has a packet of the class, and the
attribute holds a value of the entry's kind. It prints the current values and
whether the same object GUID also exists in other streams.

`survey` prints the evidence tables used in docs/analysis/tunables.md.
"""
import collections
import json
import os
import re
import struct
import sys

STREAM = "gf2/globals_global"
KEY = STREAM + ":simgroup:00000000"

# Player packet attributes holding the GUIDs of the player's weapons, levels 1-4.
PLAYER_GUNS = {
    "pistol": [114, 132, 137, 142],
    "magnum": [115, 133, 138, 143],
    "tommy_gun": [116, 134, 139, 144],
    "shotgun": [117, 135, 140, 145],
    "rifle": [113, 131, 136, 141],
}
GUN_LABEL = {"pistol": "Pistol", "magnum": "Magnum", "tommy_gun": "Tommy gun",
             "shotgun": "Shotgun", "rifle": "Rifle"}
GANGSTER = "74e3c730e45223164b4552534c414b45"  # NPCPersonality of 1593 people
FIGHTER = "00aec758205e9c4141545a3032373358"  # CombatBehavior of 1753 people: gangsters, guards, police
PLAYER_THROWABLES = {"molotov": 119, "dynamite": 120, "bomb": 121}


def load_groups(root):
    groups = {}
    for dp, _, fns in os.walk(root):
        for fn in fns:
            if fn.endswith(".json") and "_simgroup_" in fn:
                d = json.load(open(os.path.join(dp, fn)))
                groups[d["stream"] + ":simgroup:" + d["id"]] = d
    return groups


TRB_KEY = STREAM + ":trb:391d7b47"
SCORE_KEYS = [STREAM + ":score:84b33acd", "gf2/frontend:score:84b33acd"]
TRB_ROWS = {"family": 0x5C, "racket": 0x34, "front": 0x30, "ring": 0x54}


def sdbm(text):
    h = 0
    for c in text.lower().encode():
        h = (c + (h << 6) + (h << 16) - h) & 0xFFFFFFFF
    return h


class Tables:
    """The `trb` table and the `score` document from a dump directory."""

    def __init__(self, root):
        found = {}
        for dp, _, fns in os.walk(root):
            for fn in fns:
                if fn.endswith(".bin") and "globals_global" in dp:
                    found[fn.split("_")[1]] = open(os.path.join(dp, fn), "rb").read()
        self.trb, self.score = found["trb"], found["score"]

    def rows(self, section):
        """(id, offset of the row) of a section."""
        i = list(TRB_ROWS).index(section)
        n, at = (struct.unpack_from("<I", self.trb, base + 4 * i)[0] for base in (0x10, 0x20))
        size = TRB_ROWS[section]
        return [(struct.unpack_from("<I", self.trb, at + size * k)[0], at + size * k) for k in range(n)]

    def field(self, section, name, attr, kind):
        wanted = sdbm(name) if section == "family" else int(name)
        at = dict(self.rows(section))[wanted]
        return struct.unpack_from("<f" if kind == "float" else "<i", self.trb, at + attr)[0]

    def cash_reward(self, name):
        n = struct.unpack_from("<I", self.score, 0x0C)[0]
        at = struct.unpack_from("<I", self.score, 0x1C)[0]
        for i in range(n):
            h, pos = struct.unpack_from("<II", self.score, at + 8 * i)
            if h == sdbm(name) and pos:
                header, target, amount, end = struct.unpack_from("<IIfI", self.score, pos)
                if header == 0x0006000C and target == sdbm("money") and end == 0:
                    return amount
        return None

    def variable(self, name):
        n, at = struct.unpack_from("<I", self.score, 8)[0], struct.unpack_from("<I", self.score, 0x18)[0]
        for i in range(n):
            h, _, v = struct.unpack_from("<IIf", self.score, at + 20 * i)
            if h == sdbm(name):
                return v
        return None


def cname(x):
    return x.get("class_name") or x["class"]


def packet(o, cls):
    for p in o["packets"]:
        if cname(p) == cls:
            return {a["index"]: a for a in p["attrs"]}
    return None


def val(o, cls, idx):
    p = packet(o, cls) or {}
    a = p.get(idx)
    return a["value"] if a else None


class Group:
    def __init__(self, d):
        self.d = d
        self.objects = d["objects"]
        self.by_guid = {}
        for o in self.objects:
            self.by_guid.setdefault(o["guid"], []).append(o)

    def of_class(self, cls):
        return [o for o in self.objects if cname(o) == cls]

    def one(self, cls):
        objs = self.of_class(cls)
        assert len(objs) == 1, (cls, len(objs))
        return objs[0]

    def named(self, cls, pcls, idx, name):
        objs = [o for o in self.of_class(cls) if val(o, pcls, idx) == name]
        assert objs, (cls, name)
        return objs

    def player_ref(self, idx):
        g = val(self.one("Player"), "Player", idx)
        assert g in self.by_guid, (idx, g)
        return g

    def npc_model(self, pattern, hp=None):
        rx = re.compile(pattern)
        out = []
        for o in self.of_class("CommonNPC"):
            m = val(o, "PartedAnimated", 2) or ""
            if rx.match(m) and (hp is None or val(o, "StandardDamageComponent", 0) == hp):
                out.append(o)
        assert out, pattern
        return out

    def cars(self, models, model_names):
        out = []
        for o in self.of_class("AICarBehavior"):
            e = (packet(o, "Entity") or {}).get(1)
            if e and model_names.get(e.get("resource")) in models:
                out.append(o)
        assert out, models
        return out

    def chase_configs(self, level):
        """ChaseConfig of the given heat level (1-4) for the three law families."""
        out = []
        for law in ("miami_law", "queens_law", "cuban_law"):
            fam = self.named("Family", "Family", 1, law)[0]
            lst = self.by_guid[val(fam, "Family", 7)][0]
            assert cname(lst) == "ChaseConfigList"
            for i in range(4):
                cfg = self.by_guid[val(lst, "ChaseConfigList", i)][0]
                if val(cfg, "ChaseConfig", 16) == level:
                    out.append(cfg)
        assert len(out) == 3, level
        return out


def vehicle_models(path):
    """metamodel id -> model name from `search --keys type:metamodel stream:vehicles` output."""
    names = {}
    if path and os.path.exists(path):
        for line in open(path):
            parts = line.strip().split(":")
            if len(parts) == 3 and parts[1] == "metamodel":
                names[parts[2]] = parts[0].rsplit("/", 1)[1]
    return names


# Vehicle groups: (id part, label, models, description). Health is
# StandardDamageComponent attribute 0, named CMD_SetInitialHealth by the metamodels.
CAR_GROUPS = [
    ("sedans", "Sedans, taxi and wagon", ["sedan50_01", "sedan50_02", "sedan60_01", "sedan60_02", "sedan60_03", "taxi", "wagon60_01"]),
    ("sports_cars", "Sports cars", ["sportscar_01", "sportscar_02"]),
    ("muscle_cars", "Muscle cars", ["muscle60_01", "muscle60_02", "muscle60_03"]),
    ("vans", "Vans", ["van60_01", "van60_02"]),
    ("pickups", "Pickups and flatbed", ["truck_pickup", "truck_pickup_stepside", "truck_flatbed"]),
    ("heavy_trucks", "Heavy trucks", ["truck_heavy_racket", "truck_heavy_racket_queens", "truck_heavy_tow"]),
    ("family_cars", "Family (thug) cars", ["thug60"]),
    ("armored_family_cars", "Armored family cars", ["thug60_armored"]),
    ("police_cars", "Police cars and jeeps", ["police_miami", "police_queens", "jeep60_01"]),
    ("police_wagons", "Police wagons and army trucks", ["police_wagon", "truck_heavy_02_military"]),
]

# Physics of the vehicle templates: (id part, label, packet, attribute, min, max,
# description). The packets fill the Havok vehicle of the car (class_behavior.toml).
CAR_PHYSICS = [
    ("mass", "mass", "DefaultChassis", 0, 100.0, 50000.0,
     "Mass of the body in kg: 750 sports cars, 1500 sedans, muscle, family and police cars, 2500 vans and pickups, "
     "4500 heavy trucks. Measured in the game: twice the mass takes 1.9 times as long to 50 mph, the top speed stays."),
    ("engine_torque", "engine torque", "DefaultEngine", 4, 1.0, 10000.0,
     "Highest torque of the engine (maxTorque of the Havok engine): 175-200 sedans (300 sedan60_03), 250 sports cars, "
     "300 family and police cars, 400 muscle cars. Measured in the game: twice the torque reaches 50 mph in 4.6 s instead of 6.7, the top speed stays."),
    ("gearing", "main gear ratio", "DefaultTransmission", 3, 0.5, 50.0,
     "Ratio of the main gear (primaryTransmissionRatio of the Havok transmission): it sets the top speed, "
     "76 mph for 7 and 38 mph for 14 (measured in the game); 5.9 sports cars, 7 sedans, 10 heavy trucks."),
]


# Who carries cash: (id part, family of Sentient 2 or None, name, NPC 21, NPC 22, model pattern).
NPC_CASH = [
    ("carmine", "rosato_carmine", "Carmine Rosato's soldiers", 25, 85, None),
    ("tony", "rosato_tony", "Tony Rosato's soldiers", 25, 100, None),
    ("granados", "granados", "Granados soldiers", 25, 115, None),
    ("mangano", "mangano", "Mangano soldiers", 25, 125, None),
    ("almeida", "almeida", "Almeida soldiers", 40, 150, None),
    ("police", None, "police officers", 5, 10, r"(miami|nyc|cuban)_(police|seargent|swat)"),
]

# Names on screen (strings building_name_NNN) of the venues of the trb table.
VENUE_NAMES = {
    115: "Sweet Life Bakery", 114: "La Maison Rouge", 133: "Emilio's Packing Company", 135: "Lansky's Deli",
    134: "Bertolli Thrift Company", 112: "SaniCo Dump and Disposal", 111: "SaniCo Truck Depot",
    113: "SaniCo Hauling Depot", 110: "SaniCo Incineration", 106: "ABF Ltd. Construction Site",
    108: "Astoria Construction Site", 109: "S&L Construction Site", 118: "Corazon de Oro", 119: "The Aristocrat",
    116: "Luscious Entertainment", 117: "Foreplay Pictures", 104: "Basso Oil Fill & Go", 103: "Basso Oil Express",
    102: "Basso Oil Depot", 101: "Basso Oil Refinery", 125: "Global Storage", 126: "Global Towing",
    128: "Global Imports", 127: "Global Crushers", 141: "Battaglia Cement Depot", 142: "Battaglia Masonry",
    139: "Battaglia Cement Factory", 140: "Battaglia Quarry", 130: "Ausiello's Bar and Grill",
    129: "Jersey's Sports Bar", 131: "Casino Imperial", 132: "Casino Havana", 15: "Richie's Tavern",
    16: "The Empire Room", 1: "Berry's Pawnbrokers", 2: "Elite Diner", 3: "Active Electronics",
    7: "Appliance King", 4: "Las Palmas", 6: "Corman Drive-in Theater", 19: "Villa Costa Verde", 20: "Juan Sizzlio's",
}
# Crime rings: number, id part, name on screen (strings strat_monopoly_NN).
RINGS = [
    (1, "gun_running", "Gun Running"), (2, "construction", "Construction"), (3, "drugs", "Drugs"),
    (4, "prostitution", "Prostitution"), (10, "adult_entertainment", "Adult Entertainment"),
    (6, "chop_shops", "Chop Shops"), (7, "diamond_smuggling", "Diamond Smuggling"),
    (9, "arms_smuggling", "Arms Smuggling"), (5, "gambling", "Gambling"),
]
RIVALS = [("rosato_carmine", "Carmine Rosato"), ("rosato_tony", "Tony Rosato"), ("granados", "Granados"),
          ("mangano", "Mangano"), ("almeida", "Almeida")]
WEAPONS = ["PISTOL", "MAGNUM", "AUTOMATIC", "SHOTGUN", "RIFLE"]
WEAPON_NAMES = ["Pistol", "Magnum", "Tommy gun", "Shotgun", "Rifle"]


def economy_tables(g, tables, out):
    """Entries of the trb table and the score document."""
    def trb(id, label, description, section, attr, kind, objs, names, lo, hi, category="economy"):
        for o in objs:
            tables.field(section, o, attr, kind)
        out.append(dict(source="trb", id=id, category=category, label=label, description=description, section=section,
                        attr=attr, kind=kind, objs=[str(o) for o in objs], names=names, min=lo, max=hi))

    def score(id, label, description, variables, names, lo, hi, kind="int"):
        for v in variables:
            assert tables.variable(v) is not None, v
        out.append(dict(source="score", id=id, category="economy", label=label, description=description, kind=kind,
                        objs=variables, names=names, min=lo, max=hi))

    rackets = [i for i, _ in tables.rows("racket")]
    fronts = [i for i, _ in tables.rows("front")]
    assert set(rackets + fronts) == set(VENUE_NAMES)
    # Its type in bricknmortarres is 6: the game reads rows of types 0 and 1 only (0x006B6110).
    fronts.remove(19)
    names = lambda ids: ["%s (%d)" % (VENUE_NAMES[i], i) for i in ids]
    saves = "A save keeps the income of every venue, so the new number shows in a new game; in an old one it needs a " \
            "ChangePersistentBuildingSettings object with operation 4."
    trb("economy.rackets.income", "All rackets: income", "Money per day of each of the 32 rackets; multiply it to keep the "
        "differences. " + saves, "racket", 0x08, "int", rackets, names(rackets), 0, 1000000)
    trb("economy.fronts.income", "All businesses: income", "Money per day of each of the nine businesses that belong to no "
        "crime ring; multiply it to keep the differences. " + saves, "front", 0x04, "int", fronts, names(fronts), 0, 1000000)
    for i in rackets + fronts:
        section, attr = ("racket", 0x08) if i in rackets else ("front", 0x04)
        now = tables.field(section, i, attr, "int")
        trb("economy.venue_%03d.income" % i, "%s: income" % VENUE_NAMES[i],
            "Money per day of venue %d, %s (%d). %s" % (i, VENUE_NAMES[i], now, saves),
            section, attr, "int", [i], names([i]), 0, 1000000)
    trb("economy.fronts.racket_share", "Businesses: share of the racket income", "What a business adds to its own income: this "
        "part of the income of all rackets of its owner (0.05).", "front", 0x10, "float", fronts, names(fronts), 0.0, 10.0)
    trb("economy.rackets.max_guards", "All rackets: most guards", "Most guards a racket can have (10 to 30). Whether a "
        "building has posts for more than the game gives it is not known. New game only: a save keeps it.",
        "racket", 0x1C, "int", rackets, names(rackets), 0, 60)
    trb("economy.fronts.max_guards", "All businesses: most guards", "Most guards a business can have (6 to 12). Whether a "
        "building has posts for more than the game gives it is not known. New game only: a save keeps it.",
        "front", 0x18, "int", fronts, names(fronts), 0, 60)
    trb("economy.guards.hire_cost", "Your guards: price", "Price of hiring one guard for a venue of the player's family (100); "
        "the Cheaper Guards bonus multiplies it.", "family", 0x54, "float", ["corleone"], ["Corleone"], 0.0, 100000.0)
    trb("economy.guards.upkeep", "Your guards: upkeep", "Money a guard of the player's family costs per day (100); the Cheaper "
        "Guards bonus multiplies it.", "family", 0x58, "float", ["corleone"], ["Corleone"], 0.0, 100000.0)
    fams, labels = [f for f, _ in RIVALS], [l for _, l in RIVALS]
    trb("economy.rival_guards.hire_cost", "Rival guards: price", "What a rival family pays to hire a guard (65 to 100). Read "
        "from the code of the game (0x008C0B10), not tried in the game.", "family", 0x54, "float", fams, labels, 0.0, 100000.0)
    trb("economy.rival_guards.upkeep", "Rival guards: upkeep", "What a rival family pays per day for a guard (65 to 100). Read "
        "from the code of the game (0x008C2F80), not tried in the game.", "family", 0x58, "float", fams, labels, 0.0, 100000.0)
    for n, slug, name in RINGS:
        now = tables.field("ring", n, 0x24, "float")
        trb("economy.rings.%s.income_bonus" % slug, "%s ring: extra income" % name,
            "Extra income of the closed %s ring: this times the income of its rackets is added on top (%g; only the Drugs ring "
            "has one in the game, its Double Crime Ring Income bonus). Tried in the game with "
            "the Prostitution ring." % (name, now), "ring", 0x24, "float", [n], [name], 0.0, 100.0)
    trb("economy.rings.adult_entertainment.guard_cost", "Cheaper Guards: price of guards", "Multiplier of the price and the "
        "upkeep of guards given by the closed Adult Entertainment ring (0.65). Read from the code of the game (0x008C2F80), "
        "not tried in the game.", "ring", 0x34, "float", [10], ["Adult Entertainment"], 0.0, 10.0)

    upgrades = [(val(o, "UpgradeData", 0), val(o, "UpgradeData", 6)) for o in g.of_class("UpgradeData")]
    text = "A new price reaches old saves too: the toolkit makes the variable constant, and a save does not bring " \
           "back the value of a constant."
    known = {"%08x" % sdbm(v): v for v in UPGRADE_COSTS}
    for name, variable in upgrades:
        if not variable:
            continue
        var = known[variable]
        slug = re.sub(r"[^a-z0-9]+", "_", name.lower())
        slug = slug.replace("_level_", "_").replace("specialization", "spec")
        score("economy.price.%s" % slug, "%s: price" % name.replace("Level", "level"),
              "Price of the %s skill (%d). %s" % (name.replace("Level", "level"), tables.variable(var), text),
              [var], [name], 0, 1000000)
    for lvl in (1, 2, 3, 4):
        vs = ["WEAPON_%s_LEVEL_%02d_PRICE" % (w, lvl) for w in WEAPONS]
        score("economy.price.weapon_licence_%d" % lvl, "Weapon licence level %d: price" % lvl,
              "Price of the level %d licence of each kind of weapon (%d). Read from the code of the game (0x0092AFF0), not tried "
              "in the game. %s" % (lvl, tables.variable(vs[0]), text), vs, WEAPON_NAMES, 0, 1000000)
    score("economy.price.police_bribe", "Bribe to a policeman: price", "Price of a bribe (250). Read from the code of the game "
          "(0x0072F370), not tried in the game. " + text, ["POLICE_BRIBE_AMOUNT_COST"], ["Bribe"], 0, 1000000)
    vs = ["POI_%02d_PURCHASE_FAVOR_COST" % i for i in range(1, 13)]
    score("economy.price.favours", "Favours of the city's people: price", "Price variables of the twelve paid favours "
          "(POI_NN_PURCHASE_FAVOR_COST, 2000). Named by the game; where they are read was not checked. " + text,
          vs, ["Favour %d" % i for i in range(1, 13)], 0, 1000000)
    score("economy.loss.arrest", "Money lost on arrest", "Money the player loses when he is arrested (250), but not more than "
          "the share of his money given by \"Money lost: largest share\". Read from the code of the game (0x007E7780), not tried "
          "in the game.", ["PLAYER_ARRESTED_MONEY_LOSS"], ["Arrest"], 0, 1000000)
    score("economy.loss.death", "Money lost on death", "Money the player loses when he dies (500): by the hand of gangsters, of "
          "the law and otherwise. Read from the code of the game (0x007E7780), not tried in the game.",
          ["PLAYER_DEATH_GANGSTER_MONEY_LOSS", "PLAYER_DEATH_LAW_MONEY_LOSS", "PLAYER_DEATH_MONEY_LOSS"],
          ["Gangsters", "Law", "Other"], 0, 1000000)
    score("economy.loss.share", "Money lost: largest share", "The largest part of his money the player loses on arrest or death "
          "(0.5). Read from the code of the game (0x007E7780) and seen in it: 150 of 300 were left after an arrest.", ["PLAYER_MONEY_LOSS_FRACTION"],
          ["Share"], 0.0, 1.0, "float")


UPGRADE_COSTS = ["SCORE_UPGRADE_COST_" + v for v in (
    "HEALTH_REGEN_LEVEL_1", "HEALTH_REGEN_LEVEL_2", "QUICK_HEAL", "HEART_LEVEL_1", "HEART_LEVEL_2", "HEART_LEVEL_3",
    "HEAVY_HITTER_LEVEL_1", "HEAVY_HITTER_LEVEL_2", "VICE_GRIP", "NECK_SNAP", "COMBAT_REFLEXES_LEVEL_1",
    "COMBAT_REFLEXES_LEVEL_2", "JAIL_BREAK", "HANDGUN_SPEC_LEVEL_1", "HANDGUN_SPEC_LEVEL_2", "HANDGUN_SPEC_LEVEL_3",
    "HEAVY_SPEC_LEVEL_1", "HEAVY_SPEC_LEVEL_2", "HEAVY_SPEC_LEVEL_3", "MARKSMAN_LEVEL_1", "EXTORTION_LEVEL_1",
    "DANGEROUS_APPEARANCE_LEVEL_1", "SPECIALTY_FOCUS_LEVEL_1", "SPECIALTY_FOCUS_LEVEL_2", "READY_WEAPON_LEVEL_1",
    "RIFLE_SPEC_LEVEL_1", "RIFLE_SPEC_LEVEL_2", "RIFLE_SPEC_LEVEL_3", "HEART_LEVEL_4")]


def interactions(g, add):
    """Grabs, pressure on owners and executions (docs/analysis/interactions.md)."""
    sets = [o for o in g.of_class("F2FPressureSettings") if val(o, "F2FPressureSettings", 0)]
    for slug, attr, lab, desc, hi in [
        ("payout_top", 51, "payment at the top of the pressure bar",
         "How many incomes of the venue an owner pays when he gives in at the upper end of his pressure zone (1.6). Checked in "
         "the game together with the next one: with 16 and 12 a venue of 1000 paid 16000 instead of 1600.", 1000.0),
        ("payout_bottom", 52, "payment at the bottom of the pressure bar",
         "The same at the lower end of the zone (1.2); in between the game goes in a straight line. Read from the code of the "
         "game (0x007352B0).", 1000.0),
        ("hold_pressure", 6, "pressure of holding a man",
         "Pressure an owner gets while the player just holds him, times 30 a second (0.025; 0.1 for those whose weak spot is "
         "being grabbed). Checked in the game: 0.025 gave 0.75 a second, 0.1 gave 3.", 100.0),
        ("punch_pressure", 1, "pressure of a punch",
         "Pressure per unit of damage of a punch (0.015; 0.03 for those whose weak spot is punches). Checked in the game with "
         "the usual number: a punch of 250 gave 3.75.", 10.0),
    ]:
        add("world.interact.%s" % slug, "world", "Owners: %s" % lab, desc, "F2FPressureSettings", attr, "float", sets, 0.0, hi)
    armed = g.by_guid[FIGHTER][:1]
    for slug, attr, lab, v in [("hold_min", 20, "shortest", 9), ("hold_max", 21, "longest", 14)]:
        add("world.interact.%s" % slug, "world", "Grab: %s hold of an armed man" % lab,
            "Seconds a healthy gangster, guard or policeman stays in the hands of the player before he breaks free: random between "
            "the two numbers (%d here). Checked in the game: 13 to 14 s as it is, 25 s with 25 in both." % v,
            "CombatBehavior", attr, "float", armed, 0.1, 10000.0)
    add("world.interact.execute_health", "world", "Execution: health at which it is allowed",
        "Share of health at which a standing man can be executed (0.5); a kneeling one always can. Checked in the game: with 1 a "
        "gangster was executed at full health. Venue owners have no number and are never executed.", "CombatBehavior", 61, "float",
        [o for o in g.of_class("CombatBehavior") if val(o, "CombatBehavior", 61)], 0.0, 1.0)
    player = [g.one("Player")]
    add("world.interact.knees_hits", "world", "Grab: hits before a man can be put on his knees",
        "Hits in one grab after which a man with half of his health or less can be forced to his knees (4). Read from the code "
        "of the game (0x007B3F30), not tried in the game.", "Player", 24, "int", player, 0, 100)
    add("world.interact.choke_break", "world", "Grab: damage that stops choking",
        "Damage to the player within 2.5 s that makes him let go of the man he is choking (500). Read from the code of the game, "
        "not tried in the game.", "Player", 33, "float", player, 0.0, 1000000.0)


def spec(g, models, tables):
    """The curated list: dicts with the TOML fields and `objs` (list of objects)."""
    out = []

    def add(id, category, label, description, cls, attr, kind, objs, lo=None, hi=None):
        out.append(dict(id=id, category=category, label=label, description=description,
                        cls=cls, attr=attr, kind=kind, objs=objs, min=lo, max=hi))

    # --- weapons: the player's guns, all four upgrade levels per entry ---
    for w, refs in PLAYER_GUNS.items():
        objs = [g.by_guid[g.player_ref(i)][0] for i in refs]
        lab = GUN_LABEL[w]
        add("weapons.%s.damage" % w, "weapons", "%s: damage" % lab,
            "Damage of one %s (checked in the game: 20000 for the level-1 Tommy gun set a car on fire with the "
            "second round); the player has 4500 health. "
            "One value for all four upgrade levels; Gun 88, 92 and 96 repeat it, probably as unused copies "
            "(the multiplayer rifle was rebalanced in attribute 6 only)." % ("pellet" if w == "shotgun" else "bullet"),
            "Gun", 6, "float", objs, 1.0, 100000.0)
        add("weapons.%s.clip_size" % w, "weapons", "%s: clip size" % lab,
            "Rounds per magazine (checked in the game: the ammo counter shows it). One value for all four levels; "
            "Gun attributes 90, 94 and 98 repeat it.",
            "Gun", 7, "int", objs, 1, 999)
        add("weapons.%s.max_ammo" % w, "weapons", "%s: ammo carried" % lab,
            "Most ammunition the player can carry for this gun (checked in the game: a gun given with more ammunition "
            "is capped at it). "
            "One value for all four levels; Gun attributes 91, 95 and 99 hold a similar number.",
            "Gun", 8, "int", objs, 1, 9999)
        add("weapons.%s.fire_interval" % w, "weapons", "%s: time between shots" % lab,
            "Seconds between shots, probably: lower is faster (the Tommy gun goes from 0.09 at level 1 to 0.06 at level 4). "
            "One value for all four levels; Gun 89, 93 and 97 repeat it (with older values for the rifles).",
            "Gun", 15, "float", objs, 0.01, 10.0)
    add("weapons.shotgun.pellets", "weapons", "Shotgun: pellets per shot",
        "Pellets fired per shot, probably: 10 for every shotgun, 1 for every other gun.",
        "Gun", 25, "int", [g.by_guid[g.player_ref(i)][0] for i in PLAYER_GUNS["shotgun"]], 1, 50)
    for t, ref in PLAYER_THROWABLES.items():
        o = g.by_guid[g.player_ref(ref)][0]
        add("weapons.%s.damage" % t, "weapons", "%s: explosion damage" % t.capitalize(),
            "Damage of the explosion, probably (molotov 2500, dynamite 5000, bomb 7500).",
            "ThrowableItem", 7, "float", [o], 0.0, 100000.0)
        add("weapons.%s.radius" % t, "weapons", "%s: blast radius" % t.capitalize(),
            "Outer radius of the blast in metres, probably; ThrowableItem attribute 5 holds a smaller inner radius.",
            "ThrowableItem", 6, "float", [o], 0.5, 50.0)

    # --- health ---
    add("health.player.health", "health", "Player: health",
        "Initial health of the player (CMD_SetInitialHealth). Named by the metamodels; 4500 against 1800 for a civilian.",
        "StandardDamageComponent", 0, "float", [g.one("Player")], 1.0, 1000000.0)
    for fid, lab, pat, hp, fam in [
        ("carmine_soldiers", "Carmine Rosato's soldiers", r"crosato_\d+_", 1800.0, "Carmine Rosato"),
        ("tony_soldiers", "Tony Rosato's soldiers", r"trosato_\d+_", 2000.0, "Tony Rosato"),
        ("granados_soldiers", "Granados soldiers", r"granadosassoc_\d+", 2200.0, "Granados"),
    ]:
        add("health.%s.health" % fid, "health", "%s: health" % lab,
            "Initial health of the %s family's rank-and-file NPC templates (CMD_SetInitialHealth), selected by character model; "
            "named lieutenants have their own templates and keep their values." % fam,
            "StandardDamageComponent", 0, "float", g.npc_model(pat, hp), 1.0, 1000000.0)

    # --- crew ---
    add("crew.corleone_associates.health", "crew", "Corleone associates: health",
        "Initial health of the 200 Corleone associate NPC templates (model corleoneassociate_*), probably the family soldiers "
        "that guard the player's businesses; hired made men use other templates.",
        "StandardDamageComponent", 0, "float", g.npc_model(r"corleoneassociate_\d+_", 2600.0), 1.0, 1000000.0)
    for name, attr, desc in [
        ("Bullet Proof Vests", 14, "Damage taken multiplier given by the Bullet Proof Vests crime-ring bonus (0.8 = 20% less damage): every kind of damage but fists. Read from the code of the game (0x00800444), not measured in the game."),
        ("Armor Piercing Bullets", 16, "Bullet damage multiplier given by the Armor Piercing Bullets crime-ring bonus (1.25). Read from the code of the game (0x00701180), not measured in the game."),
        ("Ammo Holsters", 17, "Clip size multiplier given by the Ammo Holsters crime-ring bonus (1.5). Read from the code of the game (0x00701360), not measured in the game."),
        ("Brass Knuckles", 18, "Melee damage multiplier given by the Brass Knuckles crime-ring bonus (1.25). Read from the code of the game (0x00803B90), not measured in the game."),
    ]:
        slug = name.lower().replace(" ", "_")
        add("crew.%s.multiplier" % slug, "crew", "%s: bonus" % name, desc,
            "UpgradeData", attr, "float", g.named("UpgradeData", "UpgradeData", 0, name), 0.0, 10.0)
    add("crew.jail_break.multiplier", "crew", "Jail Break: time multiplier",
        "Multiplier of the time a made man spends in jail, given by the Jail Break skill (0.5). Read from the code of the game (0x009AA540), not measured in the game.",
        "UpgradeData", 13, "float", g.named("UpgradeData", "UpgradeData", 0, "Jail Break"), 0.0, 10.0)

    # --- player upgrades ---
    for i, (what, attr) in enumerate([("molotovs", 21), ("dynamite", 22), ("bombs", 23)]):
        add("player.carry_more_explosives.max_%s" % what, "player", "Carry More Explosives: %s" % what,
            "How many %s the player can carry with the Carry More Explosives bonus, probably; every other upgrade stores "
            "the base count (4 molotovs, 3 dynamite, 1 bomb)." % what,
            "UpgradeData", attr, "int", g.named("UpgradeData", "UpgradeData", 0, "Carry More Explosives"), 1, 99)
    for lvl in (1, 2):
        add("player.health_regen_%d.multiplier" % lvl, "player", "Health Regen level %d: rate" % lvl,
            "Health regeneration multiplier of the Health Regen skill (1.25 at level 1, 1.5 at level 2): "
            "the skill menu shows 1.25 as \"Recover health 25% faster\".",
            "UpgradeData", 31, "float", g.named("UpgradeData", "UpgradeData", 0, "Health Regen Level %d" % lvl), 0.0, 10.0)
    add("player.quick_heal.multiplier", "player", "Quick Heal: time multiplier",
        "Multiplier of the time a made man spends in hospital, given by the Quick Heal skill (0.5). Read from the code of the game (0x009AA540), not measured in the game.",
        "UpgradeData", 12, "float", g.named("UpgradeData", "UpgradeData", 0, "Quick Heal"), 0.0, 10.0)
    for lvl in (1, 2, 3):
        add("player.heart_%d.bonus" % lvl, "player", "Heart level %d: survival time" % lvl,
            "Seconds the player stays alive after being downed, for a medic to revive him (the Survival skill; "
            "10, 20, 30 at levels 1-3). Checked in the game: the skill menu shows 17 as \"Extend survival by 17 seconds\".",
            "UpgradeData", 35, "float", g.named("UpgradeData", "UpgradeData", 0, "Heart Level %d" % lvl), 0.0, 1000.0)
    for lvl in (1, 2):
        add("player.heavy_hitter_%d.multiplier" % lvl, "player", "Heavy Hitter level %d: damage" % lvl,
            "Melee damage multiplier of the Heavy Hitter skill (1.25 at level 1, 1.5 at level 2). Checked in the memory of the game: "
            "at 1.5 the three blows of the player are 375, 600 and 975 instead of 250, 400 and 650.",
            "UpgradeData", 32, "float", g.named("UpgradeData", "UpgradeData", 0, "Heavy Hitter Level %d" % lvl), 0.0, 10.0)

    for skill, slug, label, attr, guns in [
        ("Handgun Specialization", "handgun_accuracy", "Handgun Accuracy", 44, "pistol and magnum"),
        ("Heavy Weapons Specialization", "heavy_accuracy", "Heavy Weapon Accuracy", 51, "shotgun and automatic")]:
        for lvl in (1, 2, 3):
            add("player.%s_%d.recovery" % (slug, lvl), "player", "%s level %d: aim recovery" % (label, lvl),
                "How many times faster the aim settles after a shot with the %s (2, 3, 5 at levels 1-3): the skill "
                "%s. Read from the code of the game (0x00701850), not measured in the game." % (guns, label),
                "UpgradeData", attr, "float", g.named("UpgradeData", "UpgradeData", 0, "%s Level %d" % (skill, lvl)), 0.1, 100.0)
    for lvl in (1, 2):
        add("player.specialty_focus_%d.multiplier" % lvl, "player", "Specialty Focus level %d: time" % lvl,
            "Multiplier of the time the work of a specialty takes (0.75 and 0.5 at levels 1 and 2)."
                " Read from the code of the game (0x008DAB60), not measured in the game.",
            "UpgradeData", 24, "float", g.named("UpgradeData", "UpgradeData", 0, "Specialty Focus Level %d" % lvl), 0.01, 10.0)
    add("player.health_pack.amount", "player", "Health pack: health",
        "How much health a health pack gives (500; the player has 4500). Checked in the game: at 1200 the player got 1200.",
        "Item", 4, "int", g.named("Item", "Item", 0, "Health Pack"), 1, 1000000)

    # --- economy ---
    rlc = g.named("UpgradeData", "UpgradeData", 0, "Reduced Law Costs")
    add("economy.reduced_law_costs.multiplier_a", "economy", "Reduced Law Costs: price of bribes",
        "Multiplier of the price of a bribe given by the Reduced Law Costs upgrade (0.5). Read from the code of the "
        "game (0x009AD1A0 -> 0x0072F370), not tried in the game.",
        "UpgradeData", 19, "float", rlc, 0.0, 10.0)
    add("economy.reduced_law_costs.multiplier_b", "economy", "Reduced Law Costs: money lost on arrest and death",
        "Multiplier of the money the player loses when he is arrested or dies, given by the Reduced Law Costs upgrade "
        "bonus (0.5). Read from the code of the game (0x009AD1A0 -> 0x007E7780), not tried in the game.",
        "UpgradeData", 20, "float", rlc, 0.0, 10.0)
    banks = g.of_class("Bank")
    add("economy.banks.cash_a", "economy", "Banks: most cash in the vault",
        "Money in the vault of the four banks: what they start with and the most they refill to (10000). Read from the "
        "code of the game (0x006AC060, 0x006AC420), not tried in the game.",
        "Bank", 0, "int", banks, 0, 10000000)
    add("economy.banks.cash_b", "economy", "Banks: refill of the vault",
        "Money the vault of a bank gets back, times three on every refill, up to the most it holds (5000). Read from the "
        "code of the game (0x006AC420), not tried in the game.",
        "Bank", 1, "int", banks, 0, 10000000)
    for fid, fam, lab, lo, hi, pat in NPC_CASH:
        objs = [o for o in g.of_class("CommonNPC")
                if (val(o, "NPC", 21), val(o, "NPC", 22)) == (lo, hi) and val(o, "NPC", 19)
                and (val(o, "Sentient", 2) == "%08x" % sdbm(fam) if fam else
                     re.match(pat, val(o, "PartedAnimated", 2) or ""))]
        assert len(objs) >= 30, (fid, len(objs))
        chance = val(objs[0], "NPC", 20)
        where = ("Read from the code of the game (0x00735980, 0x0072CDA0): when the NPC dies it drops cash with the given "
                 "chance, a random amount between the two bounds; %d templates. Tried in the game on Carmine's men." % len(objs))
        add("economy.npc_cash.%s.min" % fid, "economy", "Cash on %s: least" % lab,
            "Smallest amount dropped by %s (%d). %s" % (lab, lo, where), "NPC", 21, "int", objs, 0, 1000000)
        add("economy.npc_cash.%s.max" % fid, "economy", "Cash on %s: most" % lab,
            "Largest amount dropped by %s (%d). %s" % (lab, hi, where), "NPC", 22, "int", objs, 0, 1000000)
        add("economy.npc_cash.%s.chance" % fid, "economy", "Cash on %s: chance" % lab,
            "Chance from 0 to 1 that %s drop cash (%g). %s" % (lab, round(chance, 2), where),
            "NPC", 20, "float", objs, 0.0, 1.0)
    economy_tables(g, tables, out)

    # --- police ---
    for lvl, v in ((2, 75.0), (3, 150.0), (4, 225.0)):
        add("police.wanted_%d.heat_threshold" % lvl, "police", "Wanted level %d: heat threshold" % lvl,
            "Heat at which the police chase escalates to level %d; the three cities' ChaseConfig objects all hold %g, "
            "and attribute 11 of the level below holds the same boundary. Read from the code of the game (0x008F78B0)." % (lvl, v),
            "ChaseConfig", 10, "float", g.chase_configs(lvl), 0.0, 100000.0)
    add("police.wanted_4.heat_max", "police", "Wanted level 4: heat cap",
        "Upper heat bound of the highest chase level (1000). Read from the code of the game (0x008F78B0).",
        "ChaseConfig", 11, "float", g.chase_configs(4), 0.0, 100000.0)
    for lvl, sec, cars in ((1, 20.0, 1), (2, 40.0, 2), (3, 60.0, 3), (4, 80.0, 3)):
        add("police.wanted_%d.chase_time" % lvl, "police", "Wanted level %d: length of the chase" % lvl,
            "Seconds a police chase lasts when it starts at level %d (%g); it runs four times slower while the player is in the "
            "zone of the crime. A chase that rises to this level gets no more time. Tried in the game on level 1: 60 "
            "instead of 20." % (lvl, sec),
            "ChaseConfig", 2, "float", g.chase_configs(lvl), 1.0, 3600.0)
        add("police.wanted_%d.cars" % lvl, "police", "Wanted level %d: police cars in the chase" % lvl,
            "Police cars that chase the player at once at level %d (%d). Tried in the game on level 1: 3 instead of 1; more "
            "than 3 was not tried." % (lvl, cars),
            "ChaseConfig", 3, "int", g.chase_configs(lvl), 0, 9)
    crimes = g.of_class("CrimeDefinitions")
    assert len(crimes) == 3
    for pid, lab, text, i, kind, lo, hi in (
        ("response_delay", "Police: time to arrive",
         "Seconds between the crime that calls the police and the police coming (20). Tried in the game: 5 instead of 20.",
         10, "float", 0.0, 600.0),
        ("called_cars", "Police: cars called to a crime",
         "Most police cars called to the place of a crime (3); the cars of a chase are counted apart. Tried in the game: "
         "1 instead of 3.", 8, "int", 0, 9),
        ("bribe_time", "Police: how long a bribe works",
         "Seconds after a bribe during which the crimes of the player's family are not counted (180). Tried in the game: "
         "30 instead of 180.", 11, "float", 0.0, 86400.0),
        ("robbery_memory", "Police: how long a robbery is remembered",
         "Seconds the police remember a safe robbery or an alarm (60); 0 turns this crime off. Tried in the game: 25 "
         "instead of 60.", 57, "float", 0.0, 3600.0)):
        add("police.%s" % pid, "police", lab, text, "CrimeDefinitions", i, kind, crimes, lo, hi)
    add("police.officers.health", "police", "Police officers: health",
        "Initial health of the Miami and New York police officer and Cuban police sergeant templates (2200, CMD_SetInitialHealth).",
        "StandardDamageComponent", 0, "float",
        g.npc_model(r"(miami_police|nyc_police|cuban_police_sergeant)_\d+", 2200.0), 1.0, 1000000.0)
    add("police.sergeants_swat.health", "police", "Police sergeants and SWAT: health",
        "Initial health of the Miami and New York police sergeant and SWAT templates (2750, CMD_SetInitialHealth).",
        "StandardDamageComponent", 0, "float",
        g.npc_model(r"(miami_seargent|nyc_seargent|miami_swat|nyc_swat)_\d+", 2750.0), 1.0, 1000000.0)

    # --- vehicles ---
    for vid, lab, ms in CAR_GROUPS:
        objs = g.cars(set(ms), models)
        add("vehicles.%s.health" % vid, "vehicles", "%s: health" % lab,
            "Initial health of the %s vehicle templates (CMD_SetInitialHealth on StandardDamageComponent); models %s."
            % (lab.lower(), ", ".join(ms)),
            "StandardDamageComponent", 0, "float", objs, 1.0, 10000000.0)
        for key, what, cls, attr, lo, hi, text in CAR_PHYSICS:
            add("vehicles.%s.%s" % (vid, key), "vehicles", "%s: %s" % (lab, what), text, cls, attr, "float", objs, lo, hi)
    for vid, lab, ms in [("family_cars", "Family (thug) cars", ["thug60"]),
                         ("armored_family_cars", "Armored family cars", ["thug60_armored"])]:
        add("vehicles.%s.damage_factor" % vid, "vehicles", "%s: damage factor" % lab,
            "VehicleDamageComponent attribute 14, probably how strongly the car takes damage: 0.6 sports cars, 0.55 sedans, "
            "0.4 family cars, 0.1 armored cars and heavy trucks.",
            "VehicleDamageComponent", 14, "float", g.cars(set(ms), models), 0.0, 10.0)

    # --- world: rival families ---
    for fam, lab in [("rosato_carmine", "Carmine Rosato"), ("rosato_tony", "Tony Rosato"), ("granados", "Granados"),
                     ("mangano", "Mangano"), ("almeida", "Almeida")]:
        add("world.%s.strength" % fam, "world", "%s family: gunfire damage to the player" % lab,
            "Multiplier of the damage bullets of this family do to the player and his men: 1.0 for most families, rising "
            "along the story (Carmine 1.0, Tony 1.05, Granados 1.1, Mangano 1.2, Almeida 1.4). Read from the code of the "
            "game (0x00800401), not measured in the game.",
            "Family", 8, "float", g.named("Family", "Family", 1, fam), 0.0, 10.0)
    zone_world = g.of_class("ZoneWorld")
    assert len(zone_world) == 1
    add("world.draw_distance", "world", "World: draw distance",
        "How far the world is drawn, m (1024): houses and land beyond it vanish. Tried in the game: at 150 the houses beyond "
        "150 m were gone. It does not change how far zones are loaded.",
        "ZoneWorld", 3, "float", zone_world, 50.0, 10000.0)
    add("world.follow_camera.fov", "world", "Follow camera: field of view",
        "Horizontal angle in degrees at 16:9 for the follow camera (67.5 in the game data). The graphics module "
        "can scale the angle again. Tested in Queens at 16:9 without the graphics module. Changing 67.5 to 85 "
        "increased vertical FOV while running from 41.2 to 54.5 degrees. At rest it stayed at 36 degrees.",
        "FollowCameraInfo", 0, "float", [g.one("FollowCameraInfo")], 45.0, 90.0)
    fams, labels = [f for f, _ in RIVALS], [l for _, l in RIVALS]
    saved = " A save keeps the numbers: for a new game."
    for slug, attr, lab, desc in [
        ("turn_max", 0x40, "longest wait between moves",
         "A rival family makes a move on the map by itself when this many seconds have passed since its last one (600 to "
         "1200). Tried in the game with the numbers of a save: with 60 the family moved after 60 seconds." + saved),
        ("turn_min", 0x44, "shortest wait between moves",
         "A rival family does not answer an attack sooner than this many seconds after its last move (45 to 150). Read "
         "from the code of the game (0x008C6800)." + saved),
        ("response", 0x48, "wait before striking back",
         "Seconds from the end of a battle for its venue, or from a bombing, to the answer of a rival family (600 to "
         "1200, as long as the longest wait). The answer is an ordinary move, not always against the attacker. Tried in "
         "the game with the numbers of a save: with 20 the family moved 20 seconds after a bombing." + saved),
        ("battle_strength", 0x4C, "strength in battles without the player",
         "Strength of the people of a rival family in battles the game works out by itself (0.85 for Carmine to 2.3 for "
         "Almeida); it also makes the family pick stronger targets. Read from the code of the game (0x008BE980, "
         "0x008C3730), not measured in the game. A save does not keep it."),
    ]:
        for f in fams:
            tables.field("family", f, attr, "float")
        low, high = (0.0, 100.0) if attr == 0x4C else (1.0, 100000.0)
        out.append(dict(source="trb", id="world.rivals.%s" % slug, category="world", label="Rival families: %s" % lab,
                        description=desc, section="family", attr=attr, kind="float", objs=fams, names=labels, min=low,
                        max=high))

    for slug, event, amount, label in [
        ("cash", "reward_cash_event", 1500, "Standard cash reward"),
        ("cash_3000", "reward_cash_event_3000", 3000, "Cash reward of 3,000"),
        ("cash_5000", "reward_cash_event_5000", 5000, "Cash reward of 5,000"),
        ("cash_10000", "reward_cash_event_10000", 10000, "Cash reward of 10,000"),
        ("intel_failed", "reward_intel_failed_event", 2000, "Cash on failed intel reward"),
        ("carmine", "reward_cash_carmines_compound", 10000, "Carmine's compound reward"),
        ("tony", "reward_cash_tonys_compound", 20000, "Tony's compound reward"),
        ("granados", "reward_cash_granados_compound", 30000, "Granados compound reward"),
        ("mangano", "reward_cash_mangano_compound", 40000, "Mangano compound reward"),
        ("almeida", "reward_cash_almeida_compound", 50000, "Almeida compound reward"),
    ]:
        assert tables.cash_reward(event) == amount, event
        evidence = ("Two payments of 17 added 34 in game (game-bench.md, section 109)."
                    if slug == "cash" else
                    "Read from the score action and code (0x00893E70), not tried in the game.")
        out.append(dict(source="score_reward", id="economy.reward." + slug, category="economy",
                        label=label, description=f"Money added by {event} ({amount}). Applies to future payouts. {evidence}",
                        kind="int", objs=[event], names=[event], min=0, max=1000000))
    combat(g, add)
    interactions(g, add)
    return out


def combat(g, add):
    """How people fight (docs/analysis/combat-ai.md)."""
    player = [g.one("Player")]
    for slug, attr, lab, desc in [
        ("player_bullets", 40, "damage of the player's bullets", "Multiplier of the damage of every bullet the player fires (1.0). Read from the code of the game (0x00702FC0), not tried in the game."),
        ("other_bullets", 41, "damage of everybody else's bullets", "Multiplier of the damage of every bullet the player did not fire: "
         "enemies, police, his own men (1.0). Checked in the game: with 2 a hit took 448 instead of 220-224."),
        ("offscreen_bullets", 42, "damage from shooters out of sight", "Multiplier of the damage to the player from a shooter who is not on "
         "the screen (0.7): 1 makes them as dangerous as the ones he sees. Checked in the game: with 0.1 a hit took 25-29 instead of 220."),
        ("in_car_bullets", 112, "bullet damage in a car", "Bullet damage multiplier for the player and crew in a car (0.8). With regeneration disabled and the offscreen multiplier set to 1, a 325-damage hit took 260 health at 0.8 and 32.5 at 0.1. Tested on the driver and a crew member riding with the player."),
    ]:
        add("world.combat.%s" % slug, "world", "Combat: %s" % lab, desc, "Player", attr, "float", player, 0.0, 100.0)
    hearing = [g.one("NPCCombatConstants")]
    for slug, attr, lab, desc in [
        ("gunshot_heard", 0, "how far a gunshot is heard", "Hearing range for a full-volume gunshot in metres (75). In game, a guard 30.6 m away heard the shot at the default setting. Reducing the range to 0.001 m removed the gunshot stimulus."),
        ("steps_heard", 10, "how far footsteps are heard", "How far people hear the loudest footsteps, metres (12). Read from the code of the game (0x00713200), not tried in the game."),
        ("reaction", 39, "reaction time", "A calm person takes notice of an enemy he sees after a random time of up to half of this "
         "number, seconds (1). Read from the code of the game (0x00713C10), not tried in the game."),
    ]:
        add("world.combat.%s" % slug, "world", "Combat: %s" % lab, desc, "NPCCombatConstants", attr, "float", hearing, 0.01, 1000.0)
    gangster = g.by_guid[GANGSTER][:1]
    add("world.combat.gangster_anger", "world", "Combat: alarm at which gangsters fight",
        "Alarm (0 to 100) above which a gangster fights (85). A shot heard adds 50 to a calm man; lower makes gangsters start "
        "sooner, but not below 50, the previous threshold. Checked in the game: with 20 a gangster who was staring at the "
        "player went for him at alarm 51; with 85 he did not in a minute.", "NPCPersonality", 3, "float", gangster, 0.0, 100.0)
    add("world.combat.gangster_calm", "world", "Combat: how fast gangsters calm down",
        "Alarm a gangster loses in a second (0.5; police 0.8). Read from the code of the game (0x0077E090), not tried in the game.", "NPCPersonality", 0, "float", gangster, 0.0, 100.0)
    fire = [o for o in g.of_class("NPCCombatInitializer")]
    for slug, attr, lab, what in [("pistol", 21, "pistol", 4), ("smg", 22, "Tommy gun", 20)]:
        add("world.combat.burst_%s" % slug, "world", "Combat: longest burst, %s" % lab,
            "Most shots a man in the open fires before he pauses (%d). Read from the code of the game (0x007161A0), not tried in the game." % what,
            "NPCCombatInitializer", attr, "int", fire, 1, 100)
    for slug, attr, lab in [("pistol", 17, "pistol"), ("smg", 18, "Tommy gun")]:
        add("world.combat.pause_%s" % slug, "world", "Combat: pause between bursts, %s" % lab,
            "Seconds between two bursts in the open (0.5). Read from the code of the game (0x00716490), not tried in the game.", "NPCCombatInitializer", attr, "float", fire, 0.0, 60.0)
    add("world.combat.take_cover", "world", "Combat: how much armed men want cover",
        "Weight of the two rules that send an armed man into cover (80; 56.3 at a guard post). 0 leaves only the weaker rules: they hide less and "
        "come closer. Checked in the game: with 0 a gangster took cover after 9.5 s instead of at once.", "NPCActionOption", 5, "float",
        g.named("NPCActionOption", "NPCActionOption", 0, "Action_EnterCover")
        + g.named("NPCActionOption", "NPCActionOption", 0, "Action_EnterCoverAmbush"), -100.0, 1000.0)


def fmt_value(v, kind):
    if kind == "float":
        return repr(float(v))
    return str(int(v))


def lighting(groups):
    """Five LightingTODMessage keys per city, in the order of the clock."""
    def time(o):
        return tuple(val(o, "TODMessage", i) or 0 for i in range(3))

    for city, name in [("cuba", "Havana"), ("miami", "Miami"), ("queens", "New York")]:
        key = f"gf2/{city}/local:simgroup:00000000"
        keys = sorted(Group(groups[key]).of_class("LightingTODMessage"), key=time)
        labels = ["%02d:%02d:%02d" % time(o) for o in keys]
        assert len(labels) == len(set(labels)) == 5, key
        for i, slug, label, meaning in [
            (0, "shadow_density", "sun shadow density",
             "How much the shadow cuts direct sunlight. Higher values darken the shadow."),
            (1, "diffuse_wrap", "diffuse light wrap",
             "Added to the normal-dot-light term before clamping. Higher values light more of the surface."),
        ]:
            yield dict(id=f"world.{city}.{slug}", category="world", label=f"{name}: {label}",
                       description=meaning + " One value per time of day. The game interpolates between keys, "
                       "including across midnight (0x0082DF70, 0x0082DB00).",
                       resource=key, cls="LightingTODMessage", attr=i, kind="float",
                       objs=keys, names=labels, min=0.0, max=1.0)


def build(root, models_path, dump):
    groups = load_groups(root)
    g = Group(groups[KEY])
    models = vehicle_models(models_path)
    entries = spec(g, models, Tables(dump))
    key = "gf2/cuba/local:simgroup:00000000"
    boundary = [o for o in groups[key]["objects"] if val(o, "TriggerBase", 4) == "boundary_fade_out"]
    assert len(boundary) == 9
    assert all(val(o, "TriggerBase", 6) == -1 and val(o, "TriggerBase", 10) == 1
               and val(o, "Base", 0) is None and val(o, "TriggerHurt", 1) == 11 for o in boundary)
    entries.append(dict(id="world.havana.boundary_interval", category="world",
                        label="Havana: boundary trigger repeat interval",
                        description="Minimum seconds between boundary_fade_out messages from each of nine "
                                    "volumes in gf2/cuba/local (default 1). For mods that activate them. "
                                    "None has Base.0 in the original data. Changing the interval alone does not "
                                    "activate the volumes. Their damage type 11 can kill instantly. "
                                    "Read from game code (0x004C1E40). Not tested on these volumes in play.",
                        cls="TriggerBase", attr=10, kind="float", objs=boundary, resource=key, min=0.1, max=10.0))
    entries.extend(lighting(groups))
    ids = [e["id"] for e in entries]
    assert len(ids) == len(set(ids)), "duplicate ids"
    print("# Curated game parameters for the \"Change game parameters\" wizard.")
    print("# Built by research/tunables.py; evidence in docs/analysis/tunables.md.")
    print("version = 1")
    for e in entries:
        print()
        print("[[tunable]]")
        print("id = %s" % json.dumps(e["id"]))
        print("category = %s" % json.dumps(e["category"]))
        print("label = %s" % json.dumps(e["label"]))
        print("description = %s" % json.dumps(e["description"]))
        if "source" in e:
            print("source = %s" % json.dumps(e["source"]))
            print("resource = %s" % json.dumps(TRB_KEY if e["source"] == "trb" else SCORE_KEYS[0]))
            if e["source"] == "trb":
                print("section = %s" % json.dumps(e["section"]))
                print("attribute = %d" % e["attr"])
            else:
                print("copies = %s" % json.dumps(SCORE_KEYS[1:]))
            print("objects = %s" % json.dumps(e["objs"]))
            print("object_names = %s" % json.dumps(e["names"]))
            print_kind(e)
            continue
        print('source = "simgroup"')
        print("resource = %s" % json.dumps(e.get("resource", KEY)))
        print("class = %s" % json.dumps(e["cls"]))
        print("attribute = %d" % e["attr"])
        objs = e["objs"]
        guids = [o["guid"] for o in objs]
        if "names" in e:
            print("objects = %s" % json.dumps(guids))
            print("object_names = %s" % json.dumps(e["names"]))
        elif len(guids) <= 4:
            notes = [obj_label(o) for o in objs]
            print("objects = [%s]  # %s" % (", ".join(json.dumps(x) for x in guids), ", ".join(notes)))
            if len(set(notes)) == len(notes):
                print("object_names = [%s]" % ", ".join(json.dumps(n) for n in notes))
        else:
            print("objects = [  # %d objects" % len(guids))
            for k in range(0, len(guids), 3):
                print("  %s," % ", ".join(json.dumps(x) for x in guids[k:k + 3]))
            print("]")
        print_kind(e)


def print_kind(e):
    print("kind = %s" % json.dumps(e["kind"]))
    if e["min"] is not None:
        print("min = %s" % fmt_value(e["min"], e["kind"]))
    if e["max"] is not None:
        print("max = %s" % fmt_value(e["max"], e["kind"]))


def obj_label(o):
    for cls, idx in (("Item", 0), ("UpgradeData", 0), ("Family", 1), ("PartedAnimated", 2), ("Bank", 2)):
        v = val(o, cls, idx)
        if isinstance(v, str):
            return v
    return cname(o)


def check(root, toml_path, dump=None):
    import tomllib
    doc = tomllib.load(open(toml_path, "rb"))
    assert doc.get("version") == 1
    groups = load_groups(root)
    tables = Tables(dump) if dump else None
    everywhere = collections.defaultdict(set)
    for key, d in groups.items():
        for o in d["objects"]:
            everywhere[o["guid"]].add(d["stream"])
    bad = 0
    seen = set()
    cats = collections.Counter()
    for t in doc["tunable"]:
        problems = []
        if t["id"] in seen:
            problems.append("duplicate id")
        seen.add(t["id"])
        cats[t["category"]] += 1
        if t["category"] not in ("weapons", "economy", "health", "police", "vehicles", "player", "crew", "world"):
            problems.append("unknown category")
        if t["source"] != "simgroup":
            if tables is None:
                continue
            if t["source"] == "trb":
                values = [tables.field(t["section"], o, t["attribute"], t["kind"]) for o in t["objects"]]
            elif t["source"] == "score_reward":
                values = [tables.cash_reward(o) for o in t["objects"]]
            else:
                values = [tables.variable(o) for o in t["objects"]]
            if any(v is None or not t["min"] <= v <= t["max"] for v in values):
                problems.append("bad value")
            bad += bool(problems)
            print("%-4s %-46s %s %s" % ("FAIL" if problems else "ok", t["id"], values[:8], problems))
            continue
        d = groups.get(t["resource"])
        if d is None:
            print("FAIL %s: no resource %s" % (t["id"], t["resource"]))
            bad += 1
            continue
        g = Group(d)
        objs = []
        if "objects" in t:
            for guid in t["objects"]:
                found = g.by_guid.get(guid)
                if not found:
                    problems.append("no object %s" % guid)
                elif len(found) > 1:
                    problems.append("object %s is not unique in the group" % guid)
                else:
                    objs.append(found[0])
        else:
            objs = [o for o in g.objects if packet(o, t["class"]) is not None]
        values = collections.Counter()
        others = set()
        for o in objs:
            p = packet(o, t["class"])
            if p is None:
                problems.append("object %s has no %s packet" % (o["guid"], t["class"]))
                continue
            a = p.get(t["attribute"])
            if a is None:
                problems.append("object %s: %s %d is default (not stored)" % (o["guid"], t["class"], t["attribute"]))
                continue
            want = {"int": "int", "bool": "int", "float": "float"}[t["kind"]]
            if a["type"] != want:
                problems.append("object %s: attribute is %s, not %s" % (o["guid"], a["type"], t["kind"]))
            v = a["value"]
            if t["kind"] == "bool" and v not in (0, 1):
                problems.append("bool value %r" % v)
            if "min" in t and v < t["min"] or "max" in t and v > t["max"]:
                problems.append("current value %r outside [%s, %s]" % (v, t.get("min"), t.get("max")))
            values[round(v, 4) if isinstance(v, float) else v] += 1
            others |= everywhere[o["guid"]] - {d["stream"]}
        status = "FAIL" if problems else "ok"
        bad += bool(problems)
        vs = ", ".join("%g×%d" % (v, n) if n > 1 else "%g" % v for v, n in sorted(values.items()))
        print("%-4s %-46s %-24s %3d  %3d obj  %s%s" % (status, t["id"], t["class"], t["attribute"], len(objs), vs,
                                                      "  [also in %d other stream(s): %s]" % (len(others), ", ".join(sorted(others))[:120]) if others else ""))
        for p in problems[:5]:
            print("     ", p)
    print("%d entries, %d failing; per category: %s" % (len(doc["tunable"]), bad, dict(cats)))
    return bad == 0


def survey(root):
    """Evidence tables for the analysis document."""
    groups = load_groups(root)
    g = Group(groups[KEY])
    print("== player weapons (Player attribute -> Gun): level, type, Gun 4 5 6 7 8 9 10 15 25 | 88 89 90 91")
    for w, refs in PLAYER_GUNS.items():
        for i in refs:
            o = g.by_guid[g.player_ref(i)][0]
            row = [val(o, "Gun", k) for k in (1, 2, 4, 5, 6, 7, 8, 9, 10, 15, 25, 88, 89, 90, 91)]
            print("Player.%d %-28s %s" % (i, val(o, "Item", 0), " ".join("%g" % v if v is not None else "-" for v in row)))
    print("== Gun copies across the corpus: objects where 6 != 88/92/96, 15 != 89, 7 != 90, 8 != 91")
    diff = collections.Counter()
    total = 0
    for d in groups.values():
        for o in d["objects"]:
            if cname(o) != "Gun":
                continue
            total += 1
            for a, bs in ((6, (88, 92, 96)), (15, (89, 93, 97)), (7, (90, 94, 98)), (8, (91, 95, 99))):
                if any(val(o, "Gun", a) != val(o, "Gun", b) for b in bs):
                    diff[a] += 1
    print(total, "Gun objects;", dict(diff))
    print("== throwables (ThrowableItem 2 5 6 7 15)")
    for t, ref in PLAYER_THROWABLES.items():
        o = g.by_guid[g.player_ref(ref)][0]
        print(t, val(o, "Item", 0), [val(o, "ThrowableItem", k) for k in (2, 5, 6, 7, 15)])
    print("== UpgradeData non-1.0 multipliers (attributes 12-62) and 21-23")
    for o in g.of_class("UpgradeData"):
        p = packet(o, "UpgradeData")
        mods = {k: a["value"] for k, a in p.items() if 12 <= k <= 62 and a["value"] != 1.0 and a["type"] == "float"}
        caps = tuple(p[k]["value"] if k in p else None for k in (21, 22, 23))
        print("%-38s cat=%s id=%s lvl=%s %s caps=%s" % (val(o, "UpgradeData", 0), val(o, "UpgradeData", 3),
                                                        val(o, "UpgradeData", 4), val(o, "UpgradeData", 5),
                                                        {k: round(v, 3) for k, v in mods.items()}, caps))
    print("== chase configs (ChaseConfig 2 3 7 8 10 11 16) per law family")
    for law in ("miami_law", "queens_law", "cuban_law"):
        for lvl in (1, 2, 3, 4):
            for cfg in g.chase_configs(lvl):
                pass
        fam = g.named("Family", "Family", 1, law)[0]
        lst = g.by_guid[val(fam, "Family", 7)][0]
        for i in range(4):
            cfg = g.by_guid[val(lst, "ChaseConfigList", i)][0]
            print(law, [val(cfg, "ChaseConfig", k) for k in (2, 3, 7, 8, 10, 11, 16)])
    print("== rival families (Family 8 18 19 20 21 23)")
    for o in g.of_class("Family"):
        print("%-18s" % val(o, "Family", 1), [val(o, "Family", k) for k in (8, 18, 19, 20, 21, 23)])
    print("== banks (Bank 0 1 2 3)")
    for o in g.of_class("Bank"):
        print([val(o, "Bank", k) for k in (0, 1, 2, 3)])


def main(argv):
    if len(argv) == 4 and argv[0] == "build":
        build(argv[1], argv[2], argv[3])
    elif len(argv) in (3, 4) and argv[0] == "check":
        sys.exit(0 if check(*argv[1:]) else 1)
    elif len(argv) == 2 and argv[0] == "survey":
        survey(argv[1])
    else:
        print(__doc__)
        sys.exit(2)


if __name__ == "__main__":
    main(sys.argv[1:])
