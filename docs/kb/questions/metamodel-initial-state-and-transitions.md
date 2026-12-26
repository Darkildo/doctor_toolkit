---
type: question
status: known
confidence: exe
editions: ["1.0.789.0"]
stages: [72, 96]
sources: ["docs/formats/metamodel.md §7", "docs/levels.md §10"]
tags: [question, metamodel, states]
updated: 2026-12-26
---
# Как движок выбирает начальное состояние metamodel и применяет переходы

Начального состояния нет. Активны одновременно все состояния, у которых выполнены все условия (`0x004A5BB0`, `0x004A59E0`); состояние без условий активно всегда. Переменные начинают с общих значений: `health` = 100 (`0x00682678`), остальные 0, кроме одной переменной bool `0x30256D83` = 1.

Переходы (`Transition`) проверяются вторым проходом: в `stateEntering` лежит маска номеров активных состояний, в `stateLeaving` — тех, что были активны когда-либо и больше не активны. Операторы (`0x004A3A10`): 0 `>`, 1 `<`, 2 `≥`, 3 `≤`, 4 `=`, 5 `≠`, 6 `(a & b) ≠ 0 или a = b`.

`distance` учитывается только у состояний с обоими концами диапазона, разных диапазонов не больше 8 (`0x004A6CF0`). Подробно — [docs/formats/metamodel.md](../../formats/metamodel.md) §7.

Редактор уровней по-прежнему показывает первое подходящее состояние.

## Связанное

- [Тип ресурса `metamodel`](../resources/metamodel.md)
- [`Destructible` показывает «обломки» после скачка на метры за кадр](destructible-debris-after-jump.md)
- [docs/formats/metamodel.md](../../formats/metamodel.md) §7
- [docs/levels.md](../../levels.md) §10
