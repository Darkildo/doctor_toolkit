---
type: research
status: partial
confidence: bench
editions: ["1.0.789.0"]
stages: [89]
sources: ["план исследований: решение владельца от 2026-11-16", "docs/analysis/game-bench.md §72"]
tags: [research, vehicles, traffic]
updated: 2026-12-24
---
# Этап 89: Транспорт и трафик

- Состояние: **сделано** (2026-12-24), остаток — в вопросах ниже.
- Целевое издание: только PC 1.0.789.0.

## Что нужно было выяснить

Физика (классы `DefaultEngine` `50f03f03`, `DefaultTransmission` `e9613cc5` и `34f699a5`, теперь `DefaultChassis`); выбор моделей и маршрутов трафика, граф дорог для машин (и для новой суши), парковки, полиция на машинах; новая машина в трафике.

## Что сделано

- Физика: атрибуты двигателя, коробки, массы, тормозов, руля, подвески, аэродинамики и колёс названы по коду ([exe](../exe/vehicle-physics.md)); масса, момент, главная передача и обороты [измерены в езде](../experiments/vehicle-physics-drive.md); 30 новых параметров в мастере.
- Трафик: менеджеры, районы, списки моделей, свойства рёбер ([exe](../exe/traffic.md)); объяснено, почему правка `TrafficManager` [ничего не давала](../experiments/traffic-density-no-effect.md).
- Граф дорог для новой суши: `graph-roads`, MCP `graph_roads`, кнопка в редакторе; [машины едут по нему в игре](../experiments/new-land-traffic.md).
- Не сделано: полностью новая машина ([что нужно](../questions/new-vehicle.md)), парковки на новой суше (граф типа `0x10` инструмент не делает), полиция и погоня на новых дорогах, `ZoneWorld` и `ZoneRenderLOD.1`.

## Вопросы этапа

- [Физика машин: пакеты `34f699a5`, `DefaultEngine`, `DefaultTransmission`](../questions/vehicle-physics-packets.md)
- [Смысл атрибутов `ZoneWorld`, `ZoneRenderLOD.1`, `TrafficManager.*`](../questions/zoneworld-and-traffic-attributes.md)
- [Что нужно для полностью новой машины](../questions/new-vehicle.md)
- [Машинный граф для новой суши](../questions/vehicle-graph-for-new-land.md)

## Подробнее

- [Карта исследований](../maps/research.md)
- [Как обновлять базу](../README.md)
