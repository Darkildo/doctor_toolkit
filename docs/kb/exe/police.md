---
type: exe
status: partial
confidence: exe
editions: ["1.0.789.0"]
stages: [87]
sources: ["docs/analysis/police.md", "docs/analysis/game-bench.md §100", "data/gf2/class_behavior.toml", "research/exe_dis.py"]
tags: [exe, police, chase, crime]
updated: 2026-12-29
---
# Полиция: преступления, погоня, заслоны

Адреса — виртуальные, издание PC 1.0.789.0. Прочитаны декомпилятором Ghidra и `research/exe_dis.py`; главное проверено в игре ([опыт](../experiments/police-chase-on-bench.md)).

| Адрес | Что это | Источник |
|---|---|---|
| `0x0112AA1C` | данные: `CrimeManager`; `+0x193C` — зоны, `+0x1A3C` — их число, `+0x2C74` — активная зона, `+0x2C88` — `CrimeDefinitions` города | police.md §1 |
| `0x0112AF68` | данные: `ChaseManager`; `+0x164` — остаток секунд, `+0x170` — флаги, `+0x430` — жар, `+0x43C` — `ChaseConfig` | police.md §3 |
| `0x011298E4` | данные: `RoadblockManager`; `+0x54` — список `Roadblock`, `+0x64` — текущий | police.md §4 |
| `0x00782E70` | стимул → номер преступления | police.md §2 |
| `0x00787700` | записать преступление | police.md §2 |
| `0x00788920` | жар и радиус зоны; повтор — `0x00788430`, срок — `0x00788F30` | police.md §2 |
| `0x007883E0` | когда зона вызовет полицию | police.md §2 |
| `0x00785F20` | сколько полицейских и машин вызвать | police.md §2 |
| `0x00786690` | `CrimeDefinitions` по городу | police.md §6 |
| `0x00782C90` | полицейский увидел виновного | police.md §2 |
| `0x008FB600` | начать погоню по жару; по `ChaseConfig` — `0x008FB4F0` | police.md §3 |
| `0x008FA220` | уровень погони по жару; применить — `0x008FA2B0` | police.md §3 |
| `0x008FB910` | обновление погони; часы — `0x008FADF0` | police.md §3 |
| `0x008FB2C0` | новое преступление во время погони | police.md §3 |
| `0x008FAC30` | конец погони | police.md §3 |
| `0x008F95E0` | точка появления машин и заслона на пути игрока | police.md §4 |
| `0x00909BF0` | найти `Roadblock` у точки; поставить — `0x00909420`, убрать — `0x00909680` | police.md §4 |
| `0x00784720` | дать взятку; отменить — `0x00784750` | police.md §5 |
| `0x007E7780` | деньги при аресте | police.md §5 |

## Что неизвестно

Чем выбирается вид полицейского (`0x00792900`) и кто сообщает о преступлениях 7, 12, 14 и 18.

## Подробнее

- [Полиция](../../analysis/police.md)
- [Система «Полиция и закон»](../systems/police.md)
