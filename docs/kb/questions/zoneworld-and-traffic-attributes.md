---
type: question
status: partial
confidence: bench
editions: ["1.0.789.0"]
stages: [72, 84, 89]
sources: ["docs/analysis/world.md §2, §5", "docs/analysis/game-bench.md §104", "data/gf2/class_behavior.toml", "docs/analysis/performance.md §6"]
tags: [question, zones, traffic]
updated: 2026-12-29
---
# Смысл атрибутов `ZoneWorld`, `ZoneRenderLOD.1`, `TrafficManager.*`

Всё, что меняет игру, разобрано:

- [ZoneWorld](../classes/ZoneWorld.md): 0 — предел записей отрисовки, 2 и 3 — ближняя и дальняя плоскости отсечения. Дальняя (1024 м) — дальность отрисовки: при 150 дома дальше 150 м пропали. Она в мастере параметров (`world.draw_distance`). Радиусы загрузки зон задаёт не `ZoneWorld`, а мировая сетка.
- `ZoneRenderLOD.1` — номер заведения, чью оболочку показывает объект (`0x006B0EE0`); 0 — номер модели в списке ресурсов группы.
- [TrafficManager](../classes/TrafficManager.md) назван весь. Атрибут 6 — именованная группа, по ней меряется промежуток; 10 и 12 после загрузки никто не читает.
- 22 атрибута пакетов трафика у [ChaseManager](../classes/ChaseManager.md) — те же, что у менеджеров трафика.
- Плотность задаёт район [DemographicRegion](../classes/DemographicRegion.md), теперь проверено и на прохожих: 30…40 вместо 5…10 — до 29 человек вместо 10.

Осталось: наборы тумана `ZoneWorld` 4–46 хранятся, но читатель не найден; 47–52 игра пропускает; что меняют `VehicleTrafficManager` 1 и 2 (похоже на грязь), не установлено.

## Следующий шаг

Поставить `VehicleTrafficManager` 1 и 2 на крайние значения и сравнить снимки машин трафика.

## Связанное

- [Мир: зоны, трафик, вода](../../analysis/world.md) §2, §5
- [Транспорт и трафик](../systems/vehicles.md)
- [Плотность: почему правка TrafficManager не дала разницы](../experiments/traffic-density-no-effect.md)
- [Опыт на стенде](../experiments/world-zones-water-traffic.md)
