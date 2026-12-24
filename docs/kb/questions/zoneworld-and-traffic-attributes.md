---
type: question
status: partial
confidence: exe
editions: ["1.0.789.0"]
stages: [72, 84, 89]
sources: ["docs/analysis/performance.md §9", "docs/analysis/performance.md §6", "data/gf2/class_behavior.toml"]
tags: [question, zones, traffic]
updated: 2026-12-24
---
# Смысл атрибутов `ZoneWorld`, `ZoneRenderLOD.1`, `TrafficManager.*`

`TrafficManager.*` разобран на этапе 89: расстояния, паузы, флаги и сообщения — в заметке [класса](../classes/TrafficManager.md). Плотность машин и людей задаёт не он, а район [DemographicRegion](../classes/DemographicRegion.md): поэтому опыт с `TrafficManager.11` разницы не дал ([объяснение](../experiments/traffic-density-no-effect.md)).

`ZoneWorld` и `ZoneRenderLOD.1` остаются без ответа: числа есть, читатели не разобраны.

Этап 84 показал, что радиусы и бюджеты загрузки зон задаёт не `ZoneWorld`, а мировая сетка: радиус раздела по маске `WorldGraphMetrics` (200 / 500 / 2 000 / 5 000 м), бюджет — его атрибут 4 ([зоны](../engine/zones.md)). Читатели `ZoneWorld` и `ZoneRenderLOD` на этапах 84 и 89 не разбирались.

## Следующий шаг

Разобрать читатели `ZoneWorld` и `ZoneRenderLOD` в Ghidra.

Запланировано: [Этап 84: Загрузка зон](../research/stage-84.md), [Этап 89: Транспорт и трафик](../research/stage-89.md).

## Связанное

- [Зоны мира и их подгрузка](../engine/zones.md)
- [Транспорт и трафик](../systems/vehicles.md)
- [Класс `TrafficManager`](../classes/TrafficManager.md)
- [Плотность машин и пешеходов: атрибуты TrafficManager не дали разницы](../experiments/traffic-density-no-effect.md)
- [docs/analysis/performance.md](../../analysis/performance.md) §6, §9
