---
type: question
status: known
confidence: exe
editions: ["1.0.789.0"]
stages: [72, 98]
sources: ["docs/formats/resource-tables.md §2", "research/resource_tables.py", "docs/analysis/game-bench.md §112"]
tags: [question, resource-type, format]
updated: 2026-12-29
---
# Номера материалов в `mnl`

В начале `u16 1`, `u16 13770` и два нулевых слова под указатели. `0x00441AE0` ставит их на массив ключей `u32` и на следующие за ним номера `u16`. Номера дают перестановку 1…13 770.

`0x00441B10` ищет ключ двоичным поиском, при промахе оставляет исходное значение. Вызов из `0x004C4CB0` пробует и запасной ключ. Найдены все 9 998 разных CRC-32 из заголовков `material` и все 1 343 разных имени в списках замен. Правило назначения самих номеров не установлено.

## Связанное

- [Адреса загрузчиков и читателей](../exe/resource-tables.md)

- [Тип ресурса `mnl`](../resources/mnl.md)
- [docs/formats/resource-types.md](../../formats/resource-types.md) §8
