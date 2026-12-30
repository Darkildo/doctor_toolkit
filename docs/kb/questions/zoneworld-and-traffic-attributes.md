---
type: question
status: partial
confidence: bench
editions: ["1.0.789.0"]
stages: [72, 84, 89]
sources: ["docs/analysis/world.md §2, §5", "docs/analysis/game-bench.md §104, §124, §145", "data/gf2/class_behavior.toml", "docs/analysis/performance.md §6", "docs/formats/resource-tables.md §3", "research/zone_material_lists.py", "research/zone_exe_readers.py"]
tags: [question, zones, traffic]
updated: 2026-12-30
---
# Смысл атрибутов `ZoneWorld`, `ZoneRenderLOD.1`, `TrafficManager.*`

## Подтверждённые параметры и их ограничения

- [ZoneWorld](../classes/ZoneWorld.md): 0 — предел записей отрисовки, 2 и 3 — ближняя и дальняя плоскости отсечения. Дальняя (1024 м) — дальность отрисовки: при 150 дома дальше 150 м пропали. Она в мастере параметров (`world.draw_distance`). Радиусы загрузки зон задаёт не `ZoneWorld`, а мировая сетка.
- `ZoneRenderLOD.1` — номер заведения, чью оболочку показывает объект (`0x006B0EE0`). Строка в атрибуте 0 выбирает [список замен материалов](../../formats/resource-tables.md) §3. Все 323 номера сверены по 188 потокам.
- [TrafficManager](../classes/TrafficManager.md) назван весь. Атрибут 6 — именованная группа, по ней меряется промежуток; 10 и 12 после загрузки никто не читает.
- 22 атрибута пакетов трафика у [ChaseManager](../classes/ChaseManager.md) — те же, что у менеджеров трафика.
- Плотность задаёт район [DemographicRegion](../classes/DemographicRegion.md), теперь проверено и на прохожих: 30…40 вместо 5…10 — до 29 человек вместо 10.
- [VehicleTrafficManager](../classes/VehicleTrafficManager.md) 1 и 2 ограничивают случайную силу налёта на новой машине. Район переписывает обе границы. Для дня менять в районе 15 и 16, для ночи 28 и 29, для непогоды 41 и 42. Проверка днём при одинаковых границах дала заданное число у всех девяти машин, на красной машине с ростом числа сильнее видны пятна на двери.

**`ZoneWorld` 1 и 4–46 игра не использует.** Слово цвета и три набора тумана только хранятся: перебраны все обращения к объекту. На стенде густой пурпурный туман в этих полях картинку не изменил ([прогоны](../../analysis/game-bench.md) §145). Туман меняют через `SetFogMessage`. Поля 47–52 игра пропускает.

## Следующий шаг

Проверить вид машин в погоне, ночью и в непогоду.

## Связанное

- [Мир: зоны, трафик, вода](../../analysis/world.md) §2, §5
- [Транспорт и трафик](../systems/vehicles.md)
- [Плотность: почему правка TrafficManager не дала разницы](../experiments/traffic-density-no-effect.md)
- [Опыт на стенде](../experiments/world-zones-water-traffic.md)
