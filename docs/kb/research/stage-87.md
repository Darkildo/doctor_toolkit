---
type: research
status: known
confidence: bench
editions: ["1.0.789.0"]
stages: [87]
sources: ["docs/analysis/police.md", "docs/analysis/game-bench.md §100"]
tags: [research, police]
updated: 2026-12-29
---
# Этап 87: Полиция и закон

- Состояние: сделано 2026-12-29.
- Целевое издание: только PC 1.0.789.0.

## Что выяснено

- Преступления, зоны, вызов, погоня, заслоны, арест и взятка прочитаны в коде от начала до конца: [police.md](../../analysis/police.md).
- Атрибуты восьми классов полиции названы (`data/gf2/class_behavior.toml`).
- Шесть параметров изменены и проверены в игре, 12 добавлены в список параметров и в таблицы баланса: [опыт](../experiments/police-chase-on-bench.md).

## Вопросы этапа

- [Параметры полиции](../questions/police-parameters.md) — отвечен, остались частности
- [Полиция и машины из Lua](../questions/lua-police-and-cars.md) — решён
