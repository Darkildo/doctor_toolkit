#!/usr/bin/env python3
"""Builds data/gf2/enums.toml: the value lists of The Godfather II (PC
1.0.789.0) — families, cities, venues, building types, weapons, crew
specialties, crew ranks, weapon licences, sound categories, emotions.

Usage: enum_values.py <simgroup_dump_dir> <auc.bin> <pad.bin> > data/gf2/enums.toml

Inputs, all made with `doctor-toolkit dump --type <type>`:

- the SimGroups of the game (`--type simgroup`);
- one `auc` resource (the two of the game are identical);
- one `pad` resource (the two of the game list the same names).

Where each list comes from:

- family: attribute 1 of every `Family` object (gf2/globals_global). The
  engine keeps `sdbm(lower(name))` (Family+0x54, lookup 0x008C74D0);
- city: attribute 0 of every `City` object; `Building` 3 and other attributes
  hold `sdbm(lower(name))` of it;
- venue: attribute 0 of every `Building` object (the venue id that
  `CMD_SetVenueID` attributes repeat), with its city (3), owner family (4)
  and type (1) as a note;
- building_type: the names of 0x006AF820 of godfather2.exe (BUILDING_TYPES
  below), with the buildings of `Building` 1 (absent: 0);
- venue_state: the names of 0x006AF7D0 and the table 0x00E50D08 (time of every
  state and the state after it; VENUE_STATES below);
- family_category: the names of 0x008C6C10 (FAMILY_CATEGORIES below), with the
  `Family` objects of every value of attribute 0 (absent: 0);
- weapon: attribute 0 of the `Item` packet of every object that has one
  (guns, thrown and melee weapons, pick-ups), with the item type (`Item` 3);
- crew_specialty: the bits tested by 0x009630E0 of godfather2.exe, which
  returns `$crew_specialty_<name>` for each (CREW_SPECIALTIES below);
- crew_rank: the ranks the places of the player's family tree ask for
  (0x0090B0A0 and the reader of `AddPlayerFamilyMember`, 0x0090A1D0, which
  keeps 3..5; CREW_RANKS below);
- weapon_licence: the level of a made man the game keeps with his honours
  (0x008BCE30) and shows as "Weapon License" (WEAPON_LICENCES below);
- sound_category: the 49 records of the `auc` resource (name, parent group);
- emotion: the records of the `pad` resource (set `pedestrian`); each record
  holds `sdbm(lower(name))` before the name;
- talk_kind: what the player wants from a person (`NPC` 3; TALK_KINDS below);
- pressure_weak_spot: the ways to press a person (`F2FPressureSettings` 0;
  WEAK_SPOTS below);
- kill_method: numbers of the bits of NPC+0x2188 (`HitMission` 4 and 5;
  KILL_METHODS below).

The script checks what it relies on (hashes of the `pad` records, sizes of
the `auc` tables) and stops when the data disagrees.
"""
import collections
import os
import struct
import sys

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
from simgroup_survey import packets, rel  # noqa: E402

HERE = os.path.dirname(os.path.abspath(__file__))

# 0x009630E0: `if (flags & bit) return "$crew_specialty_<name>"`, in this order.
CREW_SPECIALTIES = [
    (0x04, 'demolition'),
    (0x08, 'arsonist'),
    (0x10, 'safe_cracker'),
    (0x20, 'engineer'),
    (0x40, 'medic'),
    (0x80, 'bruiser'),
]

# 0x006AF820: a switch over the type of a venue (+0xC4) returns these names.
BUILDING_TYPES = ['Business', 'Racket', 'Compound', 'Doctor', 'Bank', 'Safehouse', 'Filler', 'Police',
                  'Airport', 'Hangout']

# 0x006AF7D0: names of the states of a venue (+0x16C); 0x00E50D08: seconds in
# the state and the next one (rows of 0x10 bytes: id, next, timed, flag, f32).
VENUE_STATES = [
    ('Open', None, None),
    ('Closed', 480, 0),
    ('Repairing', 420, 0),
    ('Smoldering', 300, 2),
    ('Burning', 0, 3),
]

# 0x008C6C10: names of the categories of a family (+0x50, attribute 0).
FAMILY_CATEGORIES = ['Innocent', 'Worker', 'Law', 'Gangster']

# Rank of a made man: the places of the family tree ask for 3, 3, 3, 3, 4, 4, 5;
# 0x0090B330 counts a promotion to 4 and to 5 apart. Names as the game shows them.
CREW_RANKS = [(3, 'soldier'), (4, 'capo'), (5, 'underboss')]

# 0x008BCE30: the level rises when the honours reach 10, 25 and 70; names as
# the game shows them on the upgrade screen.
WEAPON_LICENCES = [(1, 'basic'), (2, 'advanced'), (3, 'expert'), (4, 'master')]

# 0x00737790: the prompt of the interact key by the mask 1 << (n - 1) at
# NPC+0x1F98 (0x0072D500 builds it from the number of `NPC` 3).
TALK_KINDS = [
    (1, 'passer_by', 'Help, if he has a favour to ask'), (2, 'talk', 'Talk'), (3, 'merchant', 'Extort'),
    (4, 'racket_boss', 'Take over'), (5, 'police', 'Deal'), (6, 'bribe', 'Bribe'), (7, 'buy', 'Buy'),
    (8, 'flirt', 'Flirt'), (9, 'shop', 'Shop'), (10, 'crew', 'Hire, if a place is free'),
    (11, 'interrogate', 'Interrogate'), (12, 'talk_2', 'Talk'), (13, 'help', 'Help'),
]

# 0x0078B270(kind): the callers tell what every number is; the note is the key
# of the text shown when the weak spot is found (`F2FPressureSettings` 58).
WEAK_SPOTS = [
    (1, 'physical_threats', 'hud_pressure_charge'), (2, 'punches', 'hud_pressure_attacks'),
    (3, 'slams_throws_leans', 'hud_pressure_slams_leans'), (4, 'property_damage', 'hud_pressure_break_stuff'),
    (5, 'others_hurt', None), (6, 'gun_pointed', 'hud_pressure_point_gun'),
    (7, 'gun_fired', 'hud_pressure_shoot_target'), (8, 'conversation', None), (9, 'intimidating_look', None),
    (10, 'burn', 'hud_pressure_grill'), (11, 'crew_break_stuff', None), (12, 'grab', 'hud_pressure_grab'),
    (13, 'strangle', 'hud_pressure_strangle'),
]

# NPC + 0x2188 and + 0x218C. Writers and score labels: research/kill_methods.py.
# The numbers are persisted in the game data, the labels are descriptive.
KILL_METHODS = [
    (1, 'disarmed'), (2, 'shot_kneeling'), (3, 'oven'),
    (4, 'in_vehicle'), (5, 'slam_wall'), (6, 'slam_side'),
    (7, 'garrote'), (8, 'strangled'), (9, 'run_over'), (10, 'molotov'),
    (11, 'explosion'), (12, 'melee_weapon'), (13, 'headshot'), (14, 'fists'),
    (15, 'fists_held_object'), (16, 'thrown'), (17, 'fall'), (18, 'gun'),
    (19, 'rifle'), (20, 'gun_kind_14'), (21, 'gun_kind_15'), (22, 'gun_kind_16'),
    (23, 'gun_kind_17'), (24, 'breakable'), (25, 'execute_melee'),
    (26, 'execute_melee_kneeling'), (27, 'execute_fists'), (28, 'execute_fists_kneeling'),
    (29, 'execute_lead_pipe'), (30, 'execute_lead_pipe_kneeling'),
    (31, 'execute_tire_iron'), (32, 'execute_tire_iron_kneeling'),
    (33, 'execute_baton'), (34, 'execute_baton_kneeling'),
    (35, 'execute_pool_cue'), (36, 'execute_pool_cue_kneeling'),
    (37, 'execute_2x4'), (38, 'execute_2x4_kneeling'),
    (39, 'execute_rifle'), (40, 'execute_rifle_kneeling'), (41, 'execute_pistol'),
    (42, 'execute_pistol_kneeling'), (43, 'execute_magnum'), (44, 'execute_magnum_kneeling'),
    (45, 'execute_shotgun'), (46, 'execute_shotgun_kneeling'), (47, 'execute_smg'),
    (48, 'execute_smg_kneeling'),
    (49, 'execute_tommygun_alt'), (50, 'execute_tommygun_alt_kneeling'),
    (51, 'neck_snap'), (52, 'neck_snap_kneeling'),
    (53, 'gun_while_held'), (54, 'gun_while_held_kneeling'),
    (55, 'electrocution'), (56, 'drowned'), (57, 'pistol_whipped'),
    (58, 'bruiser_from_behind'), (61, 'death_handler'), (62, 'grilled'),
]


def sdbm_lower(s):
    h = 0
    for c in s.lower().encode('latin1'):
        h = (c + h * 65599) & 0xFFFFFFFF
    return h


FAMILY, CITY, BUILDING, ITEM = (sdbm_lower(n) for n in ('Family', 'City', 'Building', 'Item'))
# (packet class, attribute) read as text; everything else as u32.
STRINGS = {(FAMILY, 1), (CITY, 0), (ITEM, 0), (ITEM, 31)}


def load_names():
    names = {}
    for line in open(os.path.join(HERE, '..', 'data', 'gf2', 'sim_classes.txt')):
        line = line.strip()
        if line and not line.startswith('#'):
            names[sdbm_lower(line)] = line
    return names


def objects(root):
    """Yields (stream, object class, {packet class: {index: value}})."""
    for dp, _, fns in sorted(os.walk(root)):
        stream = os.path.relpath(dp, root).replace(os.sep, '/')
        for fn in sorted(fns):
            d = open(os.path.join(dp, fn), 'rb').read()
            n, auxsz, strsz, tbl = (struct.unpack_from('<I', d, o)[0] for o in (0x18, 0x20, 0x24, 0x28))
            pk = tbl + 4 * n + auxsz + strsz
            offs = struct.unpack_from('<%dI' % n, d, tbl)
            units, _ = packets(d, pk, offs[0] if n else len(d))
            for o in offs:
                ng, npk = d[o + 0x1E], d[o + 0x1F]
                cls = struct.unpack_from('<I', d, o + 0x28)[0]
                found = {}
                for k in range(ng, ng + npk):
                    h, _, _, slots, idx = units[rel(d, o + 0x2C + 4 * k)]
                    if h not in (FAMILY, CITY, BUILDING, ITEM):
                        continue
                    attrs = {}
                    for q, i in zip(slots, idx):
                        if (h, i) in STRINGS:
                            p = rel(d, q)
                            attrs[i] = d[p:d.index(b'\0', p)].decode('latin1')
                        else:
                            attrs[i] = struct.unpack_from('<I', d, q)[0]
                    found[h] = attrs
                if found:
                    yield stream, cls, found


def cstr(d, at, size):
    return d[at:at + size].split(b'\0')[0].decode('latin1')


def sound_categories(path):
    d = open(path, 'rb').read()
    count = struct.unpack_from('<I', d, 0x10)[0]
    assert 0x20 + count * 100 <= len(d), 'auc: the category table does not fit'
    out = []
    for k in range(count):
        at = 0x20 + k * 100
        name, group = cstr(d, at, 64), cstr(d, at + 64, 36)
        assert name and group, 'auc: empty category record %d' % k
        out.append((name, group))
    return out


def emotions(path):
    d = open(path, 'rb').read()
    count, set_hash = struct.unpack_from('<II', d, 0)
    set_name = cstr(d, 0x18, 0x24)
    assert sdbm_lower(set_name) == set_hash, 'pad: the set hash is not sdbm(lower(name))'
    size = (len(d) - 0x3C) // count
    assert 0x3C + count * size == len(d), 'pad: records do not fill the resource'
    out = []
    for k in range(count):
        at = 0x3C + k * size
        name = cstr(d, at + 8, 0x30)
        assert struct.unpack_from('<I', d, at + 4)[0] == sdbm_lower(name), 'pad: bad hash of %s' % name
        out.append(name)
    return set_name, out


def q(s):
    return '"' + s.replace('\\', '\\\\').replace('"', '\\"') + '"'


def main(root, auc, pad):
    class_names = load_names()
    families, cities, buildings = [], [], []
    categories = collections.Counter()
    items = collections.defaultdict(collections.Counter)
    for stream, cls, found in objects(root):
        if cls == FAMILY:
            families.append(found[FAMILY][1])
            categories[found[FAMILY].get(0, 0)] += 1
        if cls == CITY:
            cities.append((found[CITY][0], stream))
        if cls == BUILDING:
            buildings.append((found[BUILDING], stream))
        if ITEM in found and found[ITEM].get(0):
            a = found[ITEM]
            items[a[0]][(class_names.get(cls, '%08x' % cls), a.get(3), a.get(31))] += 1
    assert len(set(f.lower() for f in families)) == len(families), 'two families share a name'
    family_by_hash = {sdbm_lower(f): f for f in families}
    city_by_hash = {sdbm_lower(c): c for c, _ in cities}

    out = sys.stdout
    w = out.write
    w('# Value lists of The Godfather II (PC 1.0.789.0). Generated by\n')
    w('# research/enum_values.py from the game files and godfather2.exe; do not edit\n')
    w('# by hand. The lists become Rust types (crates/doctor-toolkit/build.rs), Python\n')
    w('# stubs, JSON Schema, drop-down lists and notes of the knowledge base.\n#\n')
    w('# [<enum>] title, ru (title for the Russian notes), kind, source, source_ru (the\n')
    w('# source for the Russian notes), conf, values.\n')
    w('# kind: how an attribute stores a value — "hash" (sdbm(lower(name)) as u32),\n')
    w('# "name" (the text), "int" (the number `value`), "bits" (the bit mask `value`).\n')
    w('# conf: exe (seen in the code), data (read from the game files), guess.\n')
    w('# values: name (absent when not known), value, note (key=value facts: city,\n')
    w('# owner, type and stream of a venue; class, objects and item31 — the animation\n')
    w('# set — of an item; `-` when the game sets none).\n')

    def section(key, title, ru, kind, source, source_ru, conf, values):
        w('\n[%s]\ntitle = %s\nru = %s\nkind = %s\nsource = %s\nsource_ru = %s\nconf = %s\nvalues = [\n'
          % (key, q(title), q(ru), q(kind), q(source), q(source_ru), q(conf)))
        for v in values:
            fields = []
            if v.get('name') is not None:
                fields.append('name = ' + q(v['name']))
            if v.get('value') is not None:
                fields.append('value = %d' % v['value'])
            if v.get('note'):
                fields.append('note = ' + q(v['note']))
            w('  { ' + ', '.join(fields) + ' },\n')
        w(']\n')

    section('family', 'Families', 'Семьи', 'hash',
            'attribute 1 of the Family objects of gf2/globals_global; the engine keeps '
            'sdbm(lower(name)) at Family+0x54 (lookup 0x008C74D0)',
            'атрибут 1 объектов Family в gf2/globals_global; движок хранит sdbm(lower(имя)) в '
            'Family+0x54 (поиск 0x008C74D0)', 'data',
            [{'name': f} for f in families])

    section('city', 'Cities', 'Города', 'hash',
            'attribute 0 of the City objects; Building 3 and other attributes hold sdbm(lower(name))',
            'атрибут 0 объектов City; Building 3 и другие атрибуты хранят sdbm(lower(имя)); в примечании '
            '— поток объекта City',
            'data', [{'name': c, 'note': 'stream=' + s}
                     for c, s in sorted(cities, key=lambda x: (x[1].startswith('gf2/') is False, x[1]))])

    venues = collections.OrderedDict()
    types = collections.defaultdict(list)
    for a, stream in sorted(buildings, key=lambda b: (b[0].get(0, 0), b[1])):
        vid = a.get(0, 0)
        city = city_by_hash.get(a.get(3))
        owner = family_by_hash.get(a.get(4)) if 4 in a else None
        assert city is not None, 'Building %d: attribute 3 is not a city' % vid
        assert 4 not in a or owner is not None, 'Building %d: attribute 4 is not a family' % vid
        types[a.get(1)].append(vid)
        note = 'city=%s owner=%s type=%s stream=%s' % (city, owner or '-', a.get(1, '-'), stream)
        venues.setdefault(vid, []).append(note)
    section('venue', 'Venues (buildings)', 'Заведения (здания)', 'int',
            'attribute 0 of the Building objects (the id CMD_SetVenueID attributes repeat); '
            'note: city (Building 3), owner family in the data (Building 4), type (Building 1), stream, '
            'more_objects (other Building objects with the same id)',
            'атрибут 0 объектов Building (тот же номер повторяют атрибуты CMD_SetVenueID); в примечании — '
            'город `city` (Building 3), семья-владелец по данным `owner` (Building 4), тип `type` '
            '(Building 1), поток `stream`, `more_objects` — сколько ещё объектов Building с этим номером',
            'data', [{'value': vid, 'note': notes[0] + (' more_objects=%d' % (len(notes) - 1)
                                                         if len(notes) > 1 else '')}
                     for vid, notes in venues.items()])

    def ranges(ids):
        ids = sorted(set(ids))
        return 'buildings=%d ids=%d..%d' % (len(ids), ids[0], ids[-1])
    by_type = {}
    for t, ids in types.items():
        by_type.setdefault(t or 0, []).extend(ids)
    section('building_type', 'Building types', 'Типы зданий', 'int',
            'names of 0x006AF820 of godfather2.exe; buildings: attribute 1 of the Building objects (absent: 0)',
            'имена — функция 0x006AF820 godfather2.exe; здания — атрибут 1 объектов Building (не задан — 0); '
            'в примечании — число зданий `buildings` и границы их номеров `ids`',
            'exe', [{'name': n, 'value': t, 'note': ranges(by_type[t])} for t, n in enumerate(BUILDING_TYPES)])

    section('venue_state', 'Venue states', 'Состояния заведений', 'int',
            'names of 0x006AF7D0 of godfather2.exe, field +0x16C of a venue; times: table 0x00E50D08',
            'имена — функция 0x006AF7D0 godfather2.exe, поле +0x16C заведения; `seconds` и `next` — '
            'сколько секунд длится состояние и какое идёт за ним (таблица 0x00E50D08)',
            'exe', [{'name': n, 'value': v, 'note': '-' if t is None else 'seconds=%d next=%d' % (t, nx)}
                    for v, (n, t, nx) in enumerate(VENUE_STATES)])

    section('family_category', 'Family categories', 'Виды групп `Family`', 'int',
            'names of 0x008C6C10 of godfather2.exe; objects: attribute 0 of the Family objects (absent: 0)',
            'имена — функция 0x008C6C10 godfather2.exe; `families` — число объектов Family с этим значением '
            'атрибута 0 (не задан — 0)',
            'exe', [{'name': n, 'value': v, 'note': 'families=%d' % categories[v]}
                    for v, n in enumerate(FAMILY_CATEGORIES)])

    weapons = []
    for name, uses in sorted(items.items(), key=lambda kv: kv[0].lower()):
        classes = sorted({c for c, _, _ in uses})
        numbers = sorted({n for _, n, _ in uses if n is not None})
        anims = sorted({a for _, _, a in uses if a})
        note = 'class=%s objects=%d' % ('/'.join(classes), sum(uses.values()))
        if anims:
            note += ' item31=' + '/'.join(anims)
        weapons.append({'name': name, 'value': numbers[0] if len(numbers) == 1 else None, 'note': note})
    section('weapon', 'Weapons and items', 'Оружие и предметы', 'name',
            'attribute 0 of the Item packet of Gun, ThrowableItem and Item objects; value: Item 3 '
            '(item type number)',
            'атрибут 0 пакета Item у объектов Gun, ThrowableItem и Item; число — Item 3 (номер типа '
            'предмета); в примечании — класс объекта `class`, число объектов `objects`, набор анимаций '
            '`item31` (Item 31)',
            'data', weapons)

    section('crew_specialty', 'Crew specialties', 'Специализации команды', 'bits',
            'bits of the crew slot field +0x10 tested by 0x009630E0 of godfather2.exe, which returns '
            'the text key $crew_specialty_<name>',
            'биты поля +0x10 места команды, которые проверяет 0x009630E0 в godfather2.exe и возвращает '
            'ключ текста $crew_specialty_<имя>', 'exe',
            [{'name': n, 'value': b} for b, n in CREW_SPECIALTIES])

    section('crew_rank', 'Ranks of made men', 'Ранги людей чести', 'int',
            'rank a place of the family tree of the player asks for (0x0090B0A0); AddPlayerFamilyMember 2 '
            '(the reader 0x0090A1D0 keeps 3..5), Sentient 1 of a character template',
            'ранг, которого просит место древа семьи игрока (0x0090B0A0); AddPlayerFamilyMember 2 '
            '(читатель 0x0090A1D0 оставляет 3…5), Sentient 1 шаблона персонажа', 'exe',
            [{'name': n, 'value': v} for v, n in CREW_RANKS])

    section('weapon_licence', 'Weapon licences', 'Оружейные лицензии', 'int',
            'level of a made man in the record of his honours (0x008BCF90, byte +0x28): it starts from '
            'the flags of his SimNpc (0x00790150: bit 3 gives 2, bit 4 gives 3) and rises with honours '
            '(0x008BCE30: 10, 25, 70)',
            'уровень человека чести в записи его заслуг (0x008BCF90, байт +0x28): начальный — по флагам '
            'его SimNpc (0x00790150: бит 3 — 2, бит 4 — 3), растёт с заслугами (0x008BCE30: 10, 25, 70)',
            'exe', [{'name': n, 'value': v} for v, n in WEAPON_LICENCES])

    section('sound_category', 'Sound categories', 'Категории звука', 'name',
            'records of the auc resource (gf2/globals_global, gf2/frontend): name[64], parent group[36]',
            'записи ресурса auc (gf2/globals_global, gf2/frontend): имя[64], родительская группа[36] '
            '(`group` в примечании)',
            'data', [{'name': n, 'note': 'group=' + g} for n, g in sound_categories(auc)])

    set_name, emo = emotions(pad)
    section('emotion', 'Emotions', 'Эмоции', 'hash',
            'records of the pad resource (set `%s`, gf2/globals_global); each record holds '
            'sdbm(lower(name))' % set_name,
            'записи ресурса pad (набор `%s`, gf2/globals_global); в каждой записи лежит '
            'sdbm(lower(имя))' % set_name, 'data', [{'name': n} for n in emo])

    section('talk_kind', 'What the player wants from a person', 'Чего игрок хочет от человека', 'int',
            'prompt of the interact key chosen by 0x00737790 of godfather2.exe from NPC+0x1F98 = '
            '1 << (n - 1) (0x0072D500); the names are ours; note: the prompt',
            'подсказку у клавиши действия выбирает 0x00737790 в godfather2.exe по NPC+0x1F98 = 1 << (n − 1) '
            '(0x0072D500); имена наши; `prompt` — подсказка в игре', 'exe',
            [{'name': n, 'value': v, 'note': 'prompt=' + t} for v, n, t in TALK_KINDS])

    section('pressure_weak_spot', 'Weak spots', 'Слабые места', 'int',
            'number the callers of 0x0078B270 of godfather2.exe pass for every way to press; the names '
            'are ours; note: the text key shown when the spot is found',
            'число, которое передают в 0x0078B270 godfather2.exe приёмы давления; имена наши; `text` — '
            'ключ строки «слабое место найдено»', 'exe',
            [dict({'name': n, 'value': v}, **({'note': 'text=' + t} if t else {})) for v, n, t in WEAK_SPOTS])

    section('kill_method', 'Ways to kill', 'Способы убийства', 'int',
            'bits of NPC+0x2188 and NPC+0x218C in godfather2.exe (0x0072C050, 0x00733080, 0x007C522A). '
            'Names follow score events and code. Bit 61 is set on entry to the death handler.',
            'биты NPC+0x2188 и NPC+0x218C в godfather2.exe (0x0072C050, 0x00733080, 0x007C522A). '
            'Имена по событиям score и коду. Бит 61 ставится при входе в обработчик смерти.', 'exe',
            [{'name': n, 'value': v} for v, n in KILL_METHODS])


if __name__ == '__main__':
    if len(sys.argv) != 4:
        sys.exit(__doc__)
    main(*sys.argv[1:])
