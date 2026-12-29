---
type: question
status: known
confidence: exe
editions: ["1.0.789.0"]
stages: [72, 88]
sources: ["docs/formats/logic-types.md §4", "docs/analysis/combat-ai.md §5", "docs/levels.md §4", "crates/doctor-toolkit/src/resource/doc/cover.rs"]
tags: [question, ai, cover]
updated: 2026-12-29
---
# Точки `covernodetable`: виды, углы и группы

**Точки: известно.** Вид — поверх, из-за правого края, из-за левого, с выходом вправо (`0x006E5BB0`); два косинуса — половины углов обзора (`0x006E5D30`, `0x006E5D60`); дальше квадраты наименьшего и наибольшего расстояния (`0x006E5D90`), место глаз и место выхода.

**Группы: известно.** Сообщение с хэшем группы переключает её точки: включённые выключает, выключенные включает (`0x006E8260`). Из 4 637 хэшей 4 455 — имена сообщений SimGroup; почти все посылает предмет, когда его разбили ([StandardDamageComponent](../classes/StandardDamageComponent.md) 4 и 5). Группа с хэшем 0 включена всегда.

**Выбор точки персонажем** — `0x006E7E80`: до 50 м, не чаще раза в секунду, ближе к себе и около 12 м от цели.

## Осталось неизвестным

- Имена 182 сообщений.
- Флаг 0x20 у 21 точки.
- В игре переключение группы не снималось: вывод сделан по коду и именам.

## Связанное

- [Тип ресурса `covernodetable`](../resources/covernodetable.md)
- [ИИ: бой, укрытия, навигация](../systems/ai.md)
- [docs/formats/logic-types.md](../../formats/logic-types.md) §4
- [Бой и ИИ людей](../../analysis/combat-ai.md) §5
