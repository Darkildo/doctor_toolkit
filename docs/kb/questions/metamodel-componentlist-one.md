---
type: question
status: known
confidence: exe
editions: ["1.0.789.0"]
stages: [72, 96]
sources: ["docs/formats/metamodel.md §2.1", "godfather2.exe 0x00483410, 0x00482680, 0x004826F0"]
tags: [question, metamodel]
updated: 2026-12-29
---
# Значение 1 в середине `ComponentList` metamodel

1 — число компонентов. Список — `{номер набора, число, классы компонентов}`; в игре это всегда один `StandardDamageComponent` (`dc51ebb1`). Номер набора `9f3fa445` — SDBM байтов массива классов, а не класс SimGroup.

Готовый набор игра ищет по номеру (`0x00482680`), поэтому после правки классов номер надо пересчитать. Класс, которого нет в реестре компонентов, игра не проверяет (`0x00482CE0` вернёт −1) — ожидается падение, в игре не пробовали.

## Связанное

- [Тип ресурса `metamodel`](../resources/metamodel.md)
- [docs/formats/metamodel.md](../../formats/metamodel.md) §5
