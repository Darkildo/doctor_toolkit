# Player skills

A native mod for PC 1.0.789.0: in the single-player game the player does the
work of his crew himself. He cracks safes and picks locks, plants bombs, sets
places on fire, cuts wires and fences, kicks doors in. His men can still do
all of it.

```bash
examples/player-skills/make.sh GAME_COPY OUT   # needs the 32-bit target, see build.sh
```

Writes `OUT/doctor-player-skills-VERSION.zip` for the mod manager and a sample
of the settings, `doctor_player_skills.ini`. The settings are read from
`scripts/` of the game, beside the module; the mod never writes the file.

| File | What is in it |
|---|---|
| `src/config.rs` | the settings and the six skills |
| `src/place.rs` | whether the player stands at a place and faces it |
| `src/game.rs` | addresses, the check of the exe, calls of the game's functions |
| `src/module.rs` | the two hooks and the choice of one specialty at a time |
| `description.ru.txt`, `saves.ru.txt` | what the manager shows |

## How it works

The game has two kinds of places of work. A single-player one is a
`CSACrewComponent` that only a man of the crew can be sent to. An online one is
a `CSA` object the player uses himself, and the code for it is in the
single-player game too. The module makes one such object and puts it at the
crew's place the player stands at. The game shows the prompt, plays the
animation and runs the clock. When the work is done, the module calls the
functions the game calls after a man of the crew.

The addresses and the tests are in
[`docs/analysis/game-bench.md`](../../docs/analysis/game-bench.md) §152.

## Limits

- Bringing a wounded man round needs no mod: the game lets the player do it
  whatever his specialty is. `medic = 0` takes that away.
- Online the module does nothing.
- On any other build of the exe the module changes nothing and says so in
  `scripts/doctor_platform.log`.
