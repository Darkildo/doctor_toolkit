---
type: question
status: known
confidence: exe
editions: ["1.0.789.0"]
stages: [72]
sources: ["docs/formats/resource-tables.md §4", "research/resource_tables.py", "research/light_fields.py", "docs/analysis/game-bench.md §112"]
tags: [question, resource-type, format]
updated: 2026-12-30
---
# Два массива источников света в `lighttoc`

В заголовке `u16 0x40F2`, `u16 5`, два смещения `u32` и два счётчика `u16`. Загрузчик `0x0044DD50` идёт по массивам с шагами 0xA0 и 0x130. Сначала ищет источник по GUID, при повторе увеличивает число ссылок.

В 30 ресурсах 397 коротких записей и 5 длинных (`earsboxlight_*`). Общие поля — GUID, матрица, тип, флаги, цвет, параметры, имя. Две добавочные матрицы при `+A0` и `+E0` взаимно обратны. По таблице переходов `0x0044E38C` и именам команд T3 установлены поля света и тени, включая маски в `+56` и плотность тени в `+83`. Подробности и исключения для углов — [§4.1](../../formats/resource-tables.md#41-имена-полей-по-командам-метамоделей). У `EARSLight.18` и `EARSBoxLight.1` имён нет: команд с этими номерами нет ни в одной метамодели, в файлах там ноль, чтения готовых полей в коде света не найдено.

## Связанное

- [Адреса загрузчиков и читателей](../exe/resource-tables.md)

- [Тип ресурса `lighttoc`](../resources/lighttoc.md)
- [docs/formats/resource-types.md](../../formats/resource-types.md) §8
