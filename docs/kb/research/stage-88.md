---
type: research
status: known
confidence: bench
editions: ["1.0.789.0"]
stages: [88]
sources: ["docs/analysis/combat-ai.md", "docs/analysis/game-bench.md §103"]
tags: [research, ai, combat]
updated: 2026-12-29
---
# Этап 88: ИИ

- Состояние: сделано 2026-12-29.
- Целевое издание: только PC 1.0.789.0.

## Что выяснено

- Как человек решает, что делать: 143 общих правила, тревога и четыре мотива; чем отличаются бандиты, полиция, люди игрока и прохожие: [combat-ai.md](../../analysis/combat-ai.md).
- От чего зависят точность и урон, как персонаж видит, слышит и выбирает укрытие.
- Что делают группы укрытий и как игра ищет путь: [укрытия](../questions/covernodetable-meaning.md), [путь](../questions/pathfinding-on-navigation-graph.md).
- Раскладка `grt` целиком и часть чисел `pad`: [grt](../questions/resource-format-grt.md), [pad](../questions/resource-format-pad.md).
- Названы атрибуты 20 классов (`data/gf2/class_behavior.toml`), главное проверено в игре: [опыт](../experiments/combat-ai-on-bench.md).

## Вопросы этапа

- [Параметры ИИ](../questions/ai-constants.md) — отвечен
- [Группы `covernodetable`](../questions/covernodetable-meaning.md) — отвечен по коду и данным
- [Поиск пути](../questions/pathfinding-on-navigation-graph.md) — отвечен по коду
- [Формат `pad`](../questions/resource-format-pad.md) — отвечен частично
