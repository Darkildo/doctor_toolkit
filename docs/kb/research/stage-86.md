---
type: research
status: known
confidence: bench
editions: ["1.0.789.0"]
stages: [86]
sources: ["docs/analysis/families.md", "docs/analysis/game-bench.md §102", "docs/formats/trb.md §4, §10"]
tags: [research, families]
updated: 2026-12-29
---
# Этап 86: Семьи и война

- Состояние: сделано 2026-12-29.
- Целевое издание: только PC 1.0.789.0.

## Что выяснено

- Когда и куда семьи ходят, чем кончается бой без игрока, как ставится охрана: формулы и адреса — [families.md](../../analysis/families.md). Выбор цели повторён программой и совпал с игрой.
- Как управлять семьями из мода: готовые сообщения и действия [ChangeFamilySettings](../classes/ChangeFamilySettings.md).
- Имена типов и состояний заведений: [building_type](../enums/building_type.md), [venue_state](../enums/venue_state.md).
- Каким способом люди чести гибнут насовсем: [HitMission](../classes/HitMission.md).
- Девять классов вокруг семей и заведений названы по коду: [Family](../classes/Family.md), [Building](../classes/Building.md), [City](../classes/City.md) и команды к ним.

## Вопросы этапа

- [Таймеры хода семьи](../questions/family-turn-timers.md) — решён
- [Имена типов зданий](../questions/building-type-names.md) — решён
- [Капо `crosato_0051`](../questions/capo-crosato-0051-missing.md) — решён
- [`Family` 8 — урон пуль](../questions/family-strength.md) — решён раньше

## Не сделано

- Новая семья в новом городе.
- Смысл нескольких битов флагов `Family` и атрибутов 9, 17, 23.

Проверки в игре — [опыт](../experiments/family-moves.md).
