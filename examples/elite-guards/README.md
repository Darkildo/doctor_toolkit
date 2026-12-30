# Elite guards

Four stronger types among the people who guard the venues of the rival
families. About every seventh guard is one of them, and a venue has no more than
two at a time.

| Type | How often | How to recognise him | Health | What is different |
|---|---|---|---:|---|
| Enforcer | most often | big, open jacket, white shirt, cap, gloves | x4 | does not take cover, walks up to you and shoots more than twice as often |
| Shooter | less often | thin, suit and tie, hat, dark glasses | x3 | magnum with a narrow spread: hits much more often than the others |
| Veteran | rare | long coat, hat with a wide brim | x3 | gets back about 60 health a second |
| Arsonist | rarest | bald, glasses, short jacket, turtleneck | x3 | throws a bottle of fire every 10 to 15 seconds while he sees you or your people |

The suit has the colour the ordinary men of his family wear, and the crest of
the family hangs over his head: near only, and not through walls. On the radar
he is an arrow of the same colour while he is within 60 metres. The game shows
the name of the type when you aim at the man. Clothes and crests are those of
the game.

## Build

```sh
examples/elite-guards/make.sh "/path/to/clean/copy" elite-guards-2.0.zip
```

The copy of the game (PC 1.0.789.0) is only read. The same numbers always give
the same file. Set `DOCTOR_TOOLKIT` when `doctor-toolkit` is not in `PATH`.
The module needs `i686-w64-mingw32-gcc`; without it the mod is data only.

## Install and remove

In Open Mod Manager: **Install mod…**, choose the ZIP, agree to the code of the
mod, **Play**. To remove it turn the mod off in the list; if the mods were
written to the game folder, use **Restore originals**. From the command line:

```sh
doctor-toolkit mods install GAME elite-guards-2.0.zip
doctor-toolkit mods native GAME elite-guards --allow
doctor-toolkit mods apply GAME

doctor-toolkit mods uninstall GAME elite-guards
doctor-toolkit mods apply GAME
```

Removal puts the originals back byte for byte. Needs doctor_toolkit 1.6.0 or
newer. Version 1.0 does not have to be removed first.

An existing save works, and so does a save made with the mod after the mod is
gone: the guards are chosen again each time a venue loads and are not saved.
A save that names a person the game does not know can crash on loading, but
only in the list of accepted jobs ([save.md](../../docs/formats/save.md)). The mod adds no
`DynamicJob` and no `PersonOfInfluence`, and its people cannot get into the
jobs of the game: every filter that picks a person for the 57 jobs asks for the
family `innocent`, and all people of the mod belong to rival families.

## With and without the code

`elite_guards.asi` ([elite_guards.c](elite_guards.c)) is installed only when the
player agrees. It compares every place of the game it uses with the bytes of
the edition, and does nothing if one differs.

| | data | data and code |
|---|---|---|
| health, weapons, clothes in the colour of the family, rarity | yes | yes |
| no more than two in a venue | up to chance | always |
| bottles, crest over the head, mark on the radar | no | yes |

## Numbers

All of them are at the top of [make.sh](make.sh) and can also be set in the
environment.

| Variable | Default | Meaning |
|---|---:|---|
| `ENFORCER_COUNT`, `SHOOTER_COUNT`, `VETERAN_COUNT`, `ARSONIST_COUNT` | 18, 12, 6, 3 | people of the type in every family, 48 at most: how often you meet him. The share of all elites is `sum / (200 + sum)` |
| `ENFORCER_HEALTH`, … | 4, 3, 3, 3 | times the health of an ordinary guard of the same family (1800 to 2600) |
| `VETERAN_REGEN` | 60 | health a second |
| `ENFORCER_WEAPON`, … | none, magnum, none, none | GUID of a `Gun`; empty is the pistol of the ordinary guards |
| `SHOOTER_DAMAGE`, `SHOOTER_SPREAD` | 225, 2.5 | damage of a hit and spread of the Shooter's magnum; 325 and 6 for the pistol of the others |
| `BOTTLE_HIT`, `BOTTLE_BLAST`, `BOTTLE_RADIUS` | 300, 900, 4.5 | damage of a hit and of the blast, radius in metres; 2500, 2200 and 5 for the molotov of the game |
| `BADGE_SIZE`, `BADGE_HEIGHT`, `BADGE_DISTANCE` | 0.2, -0.35, 25 | the crest: size, height, and where it has faded out, in metres (20 metres away it is hard to see) |
| `ENFORCER_SAFETY`, `ENFORCER_AGGRESSION`, `ARSONIST_…` | 95, 25, 95, 50 | temper, 50 and 50 for the others |
| `ENFORCER_NAME`, … | Enforcer, … | the name on the screen |

Clothes and the colours of the families are in `TYPES` and `COLOURS` in
[elite.py](elite.py); the time between two bottles, the limit of a venue and
the reach of the radar are at the top of `elite_guards.c`. The text the mod
manager shows to the player is [description.ru.txt](description.ru.txt).

## How it works

The game fills a venue with free people of rank 1 of the family that owns it,
starting from a random one. The mod adds 39 people to each of the five rival
families: copies of its ordinary guards with their own health, weapon and
look, marked with the tag `elite_guard`. Six filters that pick people for
missions, strongholds and passing cars now leave that tag out. Nobody who is
already in the game is changed.

The code adds the same tag to the filter of a venue that has its two elites.
Until then a venue draws twice when the first draw brings no elite: with the
limit alone they would be 11 of 100 guards.
The crest is the sign the game itself hangs over people, with an effect of the
mod: a copy of the one for the player's men with the shield of the family. The
bottle is a weaker copy of the molotov. It is thrown at the man the Arsonist
fights, and only when nothing and nobody is in its way.

## Limits

- The share of a sixth is that of the free men. In a drive round all three
  cities (109 venue loads, 1437 guards) no venue had more than two elites, 200
  in all, 13.9%; the limit of two allows 15.2% at most. Enforcers were 108 of
  them, Shooters 46, Veterans 33 and Arsonists 13.
- Without the code there is no limit: a venue with 15 guards or more usually
  has three or four elites, and once had eight.
- The Arsonist does not throw when he is nearer than 6 metres or farther than
  27, lies, kneels, or has a wall, a car or a man in the way; he tries again
  every half a second. A bottle takes about 1600 of the 4500 health of a player
  who stands still, and knocks him down.
- One elite can be beaten alone with a level 1 tommy gun, in the open and
  without healing, the Arsonist too (12 and 15 seconds, more than half of the
  health left). A whole yard of nine men is a coin toss with or without the
  mod: an aim bot that does not take cover and has four health packs won 2 of 5
  fights with two Enforcers in it and 1 of 5 without the mod, but lost health
  faster, 182 a second against 127.
- The people a rival family sends to attack your venues come from the same
  list, so elites can be among them. The limit of two does not count there.
- The names are the same in every language.
