---
type: question
status: known
confidence: exe
editions: ["1.0.789.0"]
stages: [72]
sources: ["docs/formats/resource-tables.md §4", "research/resource_tables.py", "docs/analysis/game-bench.md §112"]
tags: [question, resource-type, format]
updated: 2026-12-29
---
# Два массива источников света в `lighttoc`

В заголовке `u16 0x40F2`, `u16 5`, два смещения `u32` и два счётчика `u16`. Загрузчик `0x0044DD50` идёт по массивам с шагами 0xA0 и 0x130. Сначала ищет источник по GUID, при повторе увеличивает число ссылок.

В 30 ресурсах 397 коротких записей и 5 длинных (`earsboxlight_*`). Общие поля — GUID, матрица, тип, флаги, цвет, параметры, имя. Две добавочные матрицы при `+A0` и `+E0` взаимно обратны. Не все параметры источника получили имена.

## Связанное

- [Адреса загрузчиков и читателей](../exe/resource-tables.md)

- [Тип ресурса `lighttoc`](../resources/lighttoc.md)
- [docs/formats/resource-types.md](../../formats/resource-types.md) §8
