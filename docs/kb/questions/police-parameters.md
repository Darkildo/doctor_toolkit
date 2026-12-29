---
type: question
status: partial
confidence: bench
editions: ["1.0.789.0"]
stages: [72, 87]
sources: ["docs/analysis/police.md", "docs/analysis/game-bench.md §100", "data/gf2/class_behavior.toml"]
tags: [question, police]
updated: 2026-12-29
---
# Параметры полиции: `CrimeDefinitions`, `RoadblockManager`, `ChaseConfig`, `ChaseManager`, `WitnessCrime`

Все атрибуты самих этих классов прочитаны в коде и названы; главные проверены в игре.

- `CrimeDefinitions`: 29 общих чисел города и 22 вида преступлений по восемь: свидетели, радиус, прибавка радиуса, жар, срок памяти, повтор по времени и расстоянию, дальность свидетеля.
- `RoadblockManager`: 50, 75, 155, 225 и 105 — расстояния в метрах, а не пороги жара; 10 — секунды.
- `ChaseConfig`: 2 — длина погони, 3 — число машин, 7 — насколько меньше трафика, 8 — флаги (заслоны, обгон, появление впереди).
- `ChaseManager`: манёвры машин, появление, таблица «преступление во время погони».
- `WitnessCrime` 3 — радиус поиска свидетелей.

## Следующий шаг

Найти, кто сообщает о преступлениях 7, 12, 14 и 18: перехватить `0x00787700` на стенде и записать номера во время обычной игры и заданий. Прочитать `0x00792900` — выбор вида полицейского. Проверить полицию в новом городе со своим `CrimeDefinitions`.

## Связанное

- [Полиция](../../analysis/police.md), [система](../systems/police.md), [адреса](../exe/police.md)
- [Опыт на стенде](../experiments/police-chase-on-bench.md)
- [Класс `CrimeDefinitions`](../classes/CrimeDefinitions.md), [`RoadblockManager`](../classes/RoadblockManager.md), [`ChaseConfig`](../classes/ChaseConfig.md), [`ChaseManager`](../classes/ChaseManager.md), [`WitnessCrime`](../classes/WitnessCrime.md)
- [Этап 87](../research/stage-87.md)
