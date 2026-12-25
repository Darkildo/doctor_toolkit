---
type: question
status: known
confidence: exe
editions: ["1.0.789.0"]
stages: [72, 86, 90]
sources: ["docs/analysis/tunables.md §3", "godfather2.exe 0x008001E0", "docs/formats/trb.md", "research/exe_dis.py"]
tags: [question, families]
updated: 2026-12-25
---
# `Family` 8 — урон пуль семьи по игроку

Ответ: это не общая «сила семьи», а множитель урона. `Character::OnDamage` (`0x008001E0`) у `0x00800401` умножает урон пули (вид 2) на `Family` 8 семьи стрелка, если жертва из семьи `corleone` — игрок или его люди. Других читателей у значения нет (`0x008C7630`). На здоровье врагов, их ходы и охрану оно не влияет. Прочитано в коде; в игре видно само число в памяти семьи (`+0xF0`, [game-bench.md](../../analysis/game-bench.md) §88), урон не измерен.

| Семья | Множитель |
|---|---:|
| Кармине Розато | 1,0 |
| Тони Розато | 1,05 |
| Гранадос | 1,1 |
| Мангано | 1,2 |
| Альмейда | 1,4 |

Сила в боях, которые игра считает без игрока, лежит отдельно: строка семьи ресурса [`trb`](../resources/trb.md), `+0x4C` (`0x008C0BB0`, `0x008C2BF1`, `0x008C3976`); у семьи игрока код всегда берёт 1.

Оба числа — в [таблице баланса](../../balance.md) «Семьи».

## Связанное

- [Семьи и война семей](../systems/families.md)
- [Класс `Family`](../classes/Family.md)
- [Урон и здоровье](../exe/player-damage.md)
- [docs/analysis/tunables.md](../../analysis/tunables.md) §3
