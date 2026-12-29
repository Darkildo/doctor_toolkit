---
type: question
status: known
confidence: exe
editions: ["1.0.789.0"]
stages: [72, 84, 89]
sources: ["docs/analysis/world.md §4", "docs/analysis/new-resources.md §3", "docs/formats/cutscenes.md §4.1"]
tags: [question, stream, guid]
updated: 2026-12-29
---
# GUID потоков кадров роликов и банков диалогов

GUID им **не нужен**: код просит эти потоки по имени.

- Кадры роликов — `<папочный поток>/<имя кадра>` (`0x00846B90`); новый ролик со своими потоками в игре играет.
- Банки диалогов — из менеджера диалогов (`0x006FA530`, `0x006FA720`). `0x00403A50` ищет имя во всех загруженных TOC без учёта регистра (`0x004A8310`).
- Потоки диалогов держатся в пределах 3 МБ.
- Если имени в TOC нет, GUID делается из него: хэш пути, повторённый четыре раза (`0x004D9A70`). Ни один из 2 127 хэшей TOC так не получен, то есть сборщик давал GUID по-своему; какой — для мода не важно.

## Связанное

- [Потоки `.str` и их загрузка](../engine/stream-loading.md)
- [Тип ресурса `wgi`](../resources/wgi.md)
- [docs/analysis/new-resources.md](../../analysis/new-resources.md) §3
