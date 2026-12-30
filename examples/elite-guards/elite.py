#!/usr/bin/env python3
"""elite.py DATA MOD.zip [MODULE.asi]: writes the elite guards mod; run by make.sh.

DATA is the output of `logic-export` (the SimGroup of the globals and the parts
database `player`) and of `extract` (materials, effects). What the game has the
mod changes by deltas (docs/formats/delta.md), so it merges with other mods:
new objects at the end of the group, new looks at the end of the database, new
strings and six edited filters. New resources are the clothes in the colours of
the families and the crests over the heads.

A venue draws its guards from all free men of rank 1 of its owner (0x006B2C70),
so a new SimNpc of that family and rank is all it takes to get one among them.
GUIDs come from names: a rebuilt mod keeps the people it had.
"""
import copy
import glob
import hashlib
import json
import os
import struct
import sys
import zipfile

FAMILIES = ["rosato_carmine", "rosato_tony", "granados", "mangano", "almeida"]
GAME = {"profile": "The Godfather II (PC)", "executable_size": 13840384,
        "executable_sha256": "31f579a80cfd14f42c0379bbfa5b5b7f151bb06ec5163593023ab5002b1f1286"}
TEXTS = ["856c146c:lh2:b1b6270b", "ad8bf024:lh2:f1f61759", "d70e6b6c:lh2:286368cb", "dd7d7050:lh2:9e583c54"]
TAG = "elite_guard"
# Filters that make people appear elsewhere (posts, strongholds, missions,
# cars): they get "nobody with this tag". Filters of who may use an object of
# the world stay as they are.
SPAWN_FILTERS = ["5f9bc836c0f39f1e5045525259363338", "5f9bc836fa0cc0505045525259363338",
                 "5f9bc8367a5918595045525259363338", "5f9bc836fbbeeb625045525259363338",
                 "5f9bc836a9a129765045525259363338", "6e94c836ba2e345c5045525259363338"]
# Hash of the set of components: the game keeps one layout for each hash, so a
# template with the hash of another set crashes when he appears.
COMPONENTS = {"CommonNPC": "2ad16782", "SimNpc": "6bf45bbb"}
CALM_GANGSTER = "74e3c730e45223164b4552534c414b45"  # NPCPersonality of ordinary gangsters

CLOTHES_MODEL = "99cdf03f" * 4  # metamodel 3ff0cd99: a man dressed from the parts database `player`

# Materials of `characters/allcharacters`, by the hash inside: what a part has.
SHIRT, PANTS, BUCKLE = "98199de4", "fd1410cf", "cce0feb0"
SLEEVE, LEATHER, JACKET, COAT, BIKER = "5159a7c1", "82f314db", "4f35b0c0", "933c04e2", "f5f1be4a"
CAP, FEDORA, WIDE, TIE = "c6e43e6b", "ffd6c38c", "1a8f1094", "c820bc07"
DARK_TIE = "61638758"

# The clothes of the elites: a material of the game made anew in the colours of
# each family. {name: (material it is made of, its three colours)}
CLOTHES = {
    "leather": ("d45c3c63", "outer outer outer"),
    "jacket": ("746fe0a7", "outer outer dark"),
    "coat": ("f324821c", "outer outer dark"),
    "biker": ("afba40f6", "outer outer dark"),
    "fedora": ("2ae50747", "dark hat light"),
    "cap": ("cf80a180", "hat hat light"),
    "wide": ("412115a8", "dark hat light"),
    "shirt": ("2468f769", "light light light"),
    "polo": ("4db1a82d", "light light light"),
    "turtle": ("e2115349", "dark dark dark"),
}
# How the game dresses each family: the colours of the materials in the sets of
# `fam_c_rosato` (m_007...), `fam_t_rosato` (m_002...), `fam_granados`
# (m_005...), `fam_mangano` (m_009...) and `fam_almeida` (m_006...), and
# trousers of those sets as they are. `crest` is its badge over the head.
COLOURS = {
    "rosato_carmine": {"outer": "7f4419", "dark": "51260a", "light": "f1d0ba", "hat": "51260a",
                       "pants": "236ba9a6", "crest": "fc_c_rosato_w"},
    "rosato_tony": {"outer": "5a5a5e", "dark": "333131", "light": "cccccc", "hat": "404040",
                    "pants": "861c962f", "crest": "fc_t_rosato_w"},
    "granados": {"outer": "c2933a", "dark": "573e21", "light": "eee7cf", "hat": "c2a15a",
                 "pants": "f225aece", "crest": "fc_granados_w"},
    "mangano": {"outer": "44697f", "dark": "1f3f55", "light": "b4c5cb", "hat": "3b5d68",
                "pants": "b41661a9", "crest": "fc_mangano_w"},
    "almeida": {"outer": "6b672c", "dark": "3c4022", "light": "f3e0ac", "hat": "5d4616",
                "pants": "82ffa87c", "crest": "fc_almeida_w"},
}

# The colour tells the family, the outline the type.
TYPES = {
    "enforcer": {  # big, leather jacket, flat cap
        "faces": ["unq_tommy_cipolla", "corleonerecruit_0004_v1", "corleonerecruit_0006_v1"],
        "wear": {"a_hat": "a_hat_derby", "upper_body": "upper_body_tommy", "a_glasses": "no_a_glasses",
                 "lower_body": "lower_body_pant_lnst01_belt_tnsq01", "a_hands": "a_hands_glove_classic"},
        "swaps": {LEATHER: "leather", CAP: "cap", SHIRT: "polo", SLEEVE: "polo"},
        "body": "bodyblender_fatmuscular"},
    "shooter": {  # slim, suit and tie, felt hat, dark glasses
        "faces": ["corleonerecruit_0007_v1", "corleonerecruit_0003_v1", "corleonerecruit_0005_v1"],
        "wear": {"a_hat": "a_hat_fedora", "upper_body": "upper_body_recruit_08",
                 "a_glasses": "a_glasses_classicshades", "lower_body": "lower_body_pant_lnst01", "a_hands": "hands"},
        "swaps": {JACKET: "jacket", FEDORA: "fedora", SHIRT: "shirt", TIE: DARK_TIE},
        "body": "bodyblender_skinny"},
    "veteran": {  # long open coat, shirt and tie, hat with a wide brim
        "faces": ["corleonerecruit_0008_v1", "corleonerecruit_0002_v1", "corleonerecruit_0001_v1"],
        "wear": {"a_hat": "a_hat_pimp", "upper_body": "elite_guard_coat", "a_glasses": "no_a_glasses",
                 "lower_body": "lower_body_pant_lnst01", "a_hands": "hands"},
        "swaps": {COAT: "coat", WIDE: "wide", SHIRT: "shirt", TIE: DARK_TIE},
        "body": None},
    "arsonist": {  # no hat, goggle-like glasses, short biker jacket over a high collar, gloves
        "faces": ["corleonerecruit_0004_v1", "corleonerecruit_0001_v1", "corleonerecruit_0008_v1"],
        "wear": {"a_hat": "no_a_hat", "upper_body": "upper_body_recruit_02", "a_glasses": "a_glasses_aviator",
                 "lower_body": "lower_body_pant_lnst01", "a_hands": "a_hands_glove_classic",
                 "hair": "hair_bald", "hathair": "no_hathair"},
        "swaps": {BIKER: "biker", SHIRT: "turtle"},
        "body": None},
}
NO_JEWELS = {"a_necklace": "no_a_necklace", "a_wristl": "no_a_wristl", "a_wristr": "no_a_wristr",
             "a_ringl": "no_a_ringl", "a_ringr": "no_a_ringr", "hair": "no_hair", "hathair": "hairhat_shortfull01"}
# collar, shirt and tie of the grey-suited recruit under an open long coat
COAT_PARTS = ["coat_classic_op01", "collar_dress_cl01", "shirtpart_cl01", "tie_md_jkct01"]


MOLOTOV = "28f8c858482f5e1b41545a3032373358"
# The module (elite_guards.c) knows the people and the bottle by their GUIDs.
PERSON = b"elite-guard"
BOTTLE = b"elite-bottle-001".hex()
CREW_BADGE = "f544f269"  # the effect `mm_crew`: the crest over the head of a man of the crew
EMPTY = hashlib.sha256(b"").hexdigest()


def number(kind, what):
    return float(os.environ[f"{kind.upper()}_{what}"])


def sdbm(text):
    h = 0
    for c in text.lower().encode():
        h = (c + (h << 6) + (h << 16) - h) & 0xFFFFFFFF
    return f"{h:08x}"


def guid(*name):
    return hashlib.md5("/".join(["doctor-elite-guards", *map(str, name)]).encode()).hexdigest()


class Object:
    """An object of the export, turned into the operation that adds it."""

    def __init__(self, source):
        self.source = source
        self.packets = {}
        for p in source["packets"]:
            values = {a["index"]: {a["type"]: a["value"]} for a in p["attrs"]}
            self.packets[p.get("class_name", p["class"])] = [p["class"], p["attr_count"], values]

    def get(self, packet, index):
        value = self.packets.get(packet, [0, 0, {}])[2].get(index)
        return None if value is None else next(iter(value.values()))

    def copy(self, new_guid, values):
        """values: {(packet, index): (type, value)}, value None for the default"""
        new = copy.deepcopy(self)
        new.guid = new_guid
        for (packet, index), (kind, value) in values.items():
            attrs = new.packets[packet][2]
            attrs.pop(index, None)
            if value is not None:
                attrs[index] = {kind: value}
        return new

    def add(self):
        s = self.source
        op = {"op": "add", "object": self.guid, "class": s["class"], "flags": s["flags"], "flags2": s["flags2"]}
        if s.get("links"):
            # the export shortens the GUID of a resource to its hash
            op["links"] = [bytes.fromhex(k)[::-1].hex() * 4 if len(k) == 8 else k for k in s["links"]]
        if s.get("components"):
            op["components"] = {"class": COMPONENTS[s["class_name"]], "count": len(s["components"]),
                                "attrs": [{"index": i, "value": {"hash": c["class"]}}
                                          for i, c in enumerate(s["components"])]}
        op["packets"] = [{"class": c, "count": n, **({"attrs": [{"index": i, "value": v[i]} for i in sorted(v)]}
                                                    if v else {})} for c, n, v in self.packets.values()]
        return op



def people(objects):
    """The operations on the globals: templates, people, temper, the Shooter's gun, filters."""
    everyone = [Object(o) for o in objects]
    by_guid = {o.source["guid"]: o for o in everyone}
    templates = {o.source["guid"]: o for o in everyone if o.source.get("class_name") == "CommonNPC"}
    ops = [{"op": "set", "object": f, "attribute": f"{by_guid[f].packets['GenomeFilter'][0]}.6",
            "new": {"hash": sdbm(TAG)}} for f in SPAWN_FILTERS]
    temper = {kind: guid("temper", kind) for kind in ("enforcer", "arsonist")}
    for kind, name in temper.items():
        ops.append(by_guid[CALM_GANGSTER].copy(name, {
            ("NPCPersonality", 5): ("float", number(kind, "SAFETY")),
            ("NPCPersonality", 7): ("float", number(kind, "AGGRESSION"))}).add())
    guns = {kind: os.environ[f"{kind.upper()}_WEAPON"] for kind in TYPES}
    if guns["shooter"]:
        magnum = by_guid[guns["shooter"]]
        guns["shooter"] = guid("gun", "shooter")
        ops.append(magnum.copy(guns["shooter"], {
            ("Gun", 55): ("float", number("shooter", "DAMAGE")),
            ("Gun", 57): ("float", number("shooter", "SPREAD")),
            ("Gun", 58): ("float", number("shooter", "SPREAD") / 2)}).add())
    ops.append(by_guid[MOLOTOV].copy(BOTTLE, {
        ("ThrowableItem", 2): ("float", number("bottle", "HIT")),
        ("ThrowableItem", 6): ("float", number("bottle", "RADIUS")),
        ("ThrowableItem", 5): ("float", number("bottle", "RADIUS") / 2),
        ("ThrowableItem", 7): ("float", number("bottle", "BLAST"))}).add())
    count = {kind: int(number(kind, "COUNT")) for kind in TYPES}
    if max(count.values()) > 48:
        sys.exit("no type may have more than 48 people in a family (EACH in elite_guards.c)")
    elites = sum(count.values())
    for family in FAMILIES:
        # ordinary men: rank 1, a pistol, no part in the story
        men = [o for o in everyone if o.source.get("class_name") == "SimNpc" and o.get("SimNpc", 1) in templates
               and o.get("SimNpc", 6) is None]
        men = [m for m in men for t in [templates[m.get("SimNpc", 1)]]
               if t.get("Sentient", 2) == sdbm(family) and t.get("Sentient", 1) == 1]
        print(f"{family}: {len(men)} ordinary, {elites} elite, {elites / (len(men) + elites):.1%}")
        before = 0
        for kind in TYPES:
            weapon = guns[kind]
            for n in range(count[kind]):
                # a different man each time: they differ in voice
                man = men[(before + n) * len(men) // elites]
                body = templates[man.get("SimNpc", 1)]
                look = f"elite_{kind}_{family}_{n % len(TYPES[kind]['faces']) + 1}"
                new = {
                    ("NPC", 2): ("string", f"elite_{kind}_{family}_{n + 1:02}"),
                    ("NPC", 18): ("hash", sdbm(f"elite_{kind}")),
                    ("Entity", 1): ("guid", CLOTHES_MODEL),
                    ("PartedAnimated", 0): ("string", look),
                    ("PartedAnimated", 1): ("string", "elite"),
                    ("PartedAnimated", 2): ("string", look),
                    ("StandardDamageComponent", 0): (
                        "float", body.get("StandardDamageComponent", 0) * number(kind, "HEALTH")),
                }
                if weapon:
                    new["NPC", 14] = new["CommonNPC", 1] = ("guid", weapon)
                if kind in temper:
                    new["NPC", 55] = ("guid", temper[kind])
                if kind == "veteran":
                    new["Sentient", 27] = ("float", number(kind, "REGEN"))
                template = guid(family, kind, n, "template")
                person = PERSON + bytes([list(TYPES).index(kind), FAMILIES.index(family), n, 0, 0])
                ops.append(body.copy(template, new).add())
                ops.append(man.copy(person.hex(), {
                    ("SimNpc", 1): ("guid", template), ("SimNpc", 6): ("hash", sdbm(TAG))}).add())
            before += count[kind]
    return {"format": 1, "kind": "simgroup", "ops": ops}


def looks(db):
    """The operations on the parts database: a coat, a preset and a set for each face of a type in each family."""
    slots = [s if isinstance(s, str) else s["name"] for s in db["slots"]]
    variants = [v["name"] for v in db["variants"]]
    sets = {s["name"]: s for s in db["sets"]}
    ops = [{"op": "add_variant", "name": "elite_guard_coat", "parts": COAT_PARTS}]
    presets, items, new_sets = [], [], []
    for family, (kind, look) in ((f, t) for f in FAMILIES for t in TYPES.items()):
        for i, face in enumerate(look["faces"]):
            name = f"elite_{kind}_{family}_{i + 1}"
            base = sets[face]
            wear = {**NO_JEWELS, **look["wear"]}
            choices = [{"slot": s, "variants": [wear.get(s) or variants[c["variants"][0]]]}
                       for c in base["choices"] for s in [slots[c["slot"]]]]
            use = base["presets"][0]
            swaps = {s["from"]: s["to"] for s in db["presets"][use["preset"]]["items"][use["items"][0]]["swaps"]}
            swaps[PANTS] = swaps[BUCKLE] = COLOURS[family]["pants"]
            swaps.update({a: sdbm(f"elite_{b}_{family}") if b in CLOTHES else b for a, b in look["swaps"].items()})
            item = {"op": "add_item", "preset": name, "name": "elite"}
            if look["body"]:
                item["blender"] = look["body"]
            item["swaps"] = [{"from": a, "to": b} for a, b in swaps.items()]
            presets.append({"op": "add_preset", "name": name})
            items.append(item)
            new_sets.append({"op": "add_set", "name": name, "choices": choices,
                             "presets": [{"preset": name, "items": ["elite"]}]})
    return {"format": 2, "kind": "partsdb", "ops": ops + presets + items + new_sets}


def material(raw, name, colours):
    """A material of the game under a new name with other tint colours."""
    raw = bytearray(raw)
    struct.pack_into("<2I", raw, 8, *[int(sdbm(name), 16)] * 2)
    count = struct.unpack_from("<H", raw, 0x46)[0]
    values = (0x60 + 12 * count + 15) & ~15
    for i in range(count):
        parameter, kind, at = struct.unpack_from("<IHH", raw, 0x60 + 12 * i)
        if f"{parameter:08x}" in TINTS and kind == 3:
            colour = colours[TINTS.index(f"{parameter:08x}")]
            struct.pack_into("<3f", raw, values + at, *[c / 255 for c in bytes.fromhex(colour)])
    return bytes(raw)


TINTS = ["82d44cb0", "f5d37c26", "6cda2d9c"]  # g_TintColor0..2


def badge(raw, name, crest):
    """The crest over the head: the badge of the crew with the crest of a family.

    It hangs a little higher and larger, and from 25 m on it is gone.
    """
    raw = bytearray(raw)
    raw[0:16] = name.encode().ljust(16, b"\0")
    raw[0x70:0x80] = crest.encode().ljust(16, b"\0")
    struct.pack_into("<I", raw, 0x14, struct.unpack_from("<I", raw, 0x14)[0] | 0x200000)
    struct.pack_into("<f", raw, 0x24, number("badge", "DISTANCE"))
    for at in (0xFC, 0x1FC):  # size, size_most
        struct.pack_into("<f", raw, at, number("badge", "SIZE"))
    struct.pack_into("<f", raw, 0x104, number("badge", "HEIGHT"))
    return bytes(raw)


def new_resources(data):
    """{key: (bytes, memory policy)} of the materials and the badges."""
    materials, badges = {}, None
    for path in glob.glob(f"{data}/**/*_material_*.bin", recursive=True):
        raw = open(path, "rb").read()
        materials[f"{struct.unpack_from('<I', raw, 8)[0]:08x}"] = raw
    badges = open(glob.glob(f"{data}/**/*_vfx_{CREW_BADGE}.bin", recursive=True)[0], "rb").read()
    out = {}
    for family in FAMILIES:
        for name, (base, colours) in CLOTHES.items():
            new = f"elite_{name}_{family}"
            tints = [COLOURS[family][c] for c in colours.split()]
            out[f"gf2/globalfolder/characters/allcharacters:material:{sdbm('resource ' + new)}"] = (
                material(materials[base], new, tints), 0x67456B5C, 16)
        out[f"gf2/globals_global:vfx:{sdbm('elite badge ' + family)}"] = (
            badge(badges, f"eg_{FAMILIES.index(family)}", COLOURS[family]["crest"]), 0x5393AC01, 32)
    return out


def names():
    return {"format": 1, "kind": "lh2", "ops": [
        {"op": "add", "hash": sdbm(f"elite_{k}"), "texts": [{"language": "0", "text": os.environ[f"{k.upper()}_NAME"]}]}
        for k in TYPES]}


SAVES = ("Работает и на старом сохранении, новая игра не нужна: охрану игра набирает заново при каждой загрузке "
         "заведения. После снятия мода сохранение продолжает работать, элитных больше нет. "
         "Принятые услуги этому не мешают: людей мода игра для услуг не берёт.")


def main():
    data, out = sys.argv[1:3]
    module = sys.argv[3] if len(sys.argv) > 3 else None

    def export(pattern, name=None):
        for path in glob.glob(f"{data}/**/{pattern}", recursive=True):
            with open(path, encoding="utf-8") as f:
                doc = json.load(f)
            if name is None or doc["name"] == name:
                return doc
        sys.exit(f"{pattern} is not in the export")

    parts = {"gf2/globals_global:simgroup:00000000": people(export("*_simgroup_00000000.json")["objects"]),
             "gf2/globalfolder/characters/allcharacters:partsdb:21272486": looks(export("*_partsdb_*.json", "player"))}
    parts.update({f"gf2/text/{t}": names() for t in TEXTS})
    payloads, resources = {}, []
    for order, (key, (raw, policy, alignment)) in enumerate(new_resources(data).items()):
        digest = hashlib.sha256(raw).hexdigest()
        payloads[digest] = raw
        resources.append({"key": key, "payload": {"sha256": digest, "size": len(raw)}, "label": "Elite guards",
                          "original": {"sha256": EMPTY, "size": 0},
                          "added": {"mem_policy": policy, "alignment": alignment, "order": 5000000 + order}})
    for key, doc in parts.items():
        raw = json.dumps(doc, ensure_ascii=False, separators=(",", ":")).encode()
        digest = hashlib.sha256(raw).hexdigest()
        payloads[digest] = raw
        resources.append({"key": key, "payload": {"sha256": digest, "size": len(raw)}, "label": "Elite guards",
                          "delta": {"kind": doc["kind"], "format": doc["format"]}})
    manifest = {"format": "doctor-toolkit-mod", "format_version": 8, "id": "elite-guards", "name": "Элитная охрана / Elite guards",
                "version": "2.0.0", "author": "",
                "description": open(os.path.join(os.path.dirname(os.path.abspath(__file__)), "description.ru.txt"),
                                    encoding="utf-8").read().strip(),
                "saves": SAVES, "game": GAME, "resources": resources, "requires_manager": ">=1.6.0"}
    if module:
        raw = open(module, "rb").read()
        digest = hashlib.sha256(raw).hexdigest()
        payloads[digest] = raw
        manifest["native"] = {"edition": "1.0.789.0", "platform_abi": 1, "modules": [
            {"file": os.path.basename(module), "payload": {"sha256": digest, "size": len(raw)},
             "label": "Не больше двух элитных на заведение, бутылки Поджигателя, гербы и отметки"}]}
    os.makedirs(os.path.dirname(os.path.abspath(out)), exist_ok=True)
    with zipfile.ZipFile(out, "w", zipfile.ZIP_DEFLATED) as z:
        files = [("mod.json", json.dumps(manifest, ensure_ascii=False, indent=2).encode())]
        for name, raw in files + [(f"payloads/{d}", r) for d, r in sorted(payloads.items())]:
            z.writestr(zipfile.ZipInfo(name), raw, zipfile.ZIP_DEFLATED)


if __name__ == "__main__":
    main()
