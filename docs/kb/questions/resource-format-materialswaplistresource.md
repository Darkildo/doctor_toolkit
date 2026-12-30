---
type: question
status: known
confidence: exe
editions: ["1.0.789.0"]
stages: [72, 96]
sources: ["docs/formats/resource-tables.md §3", "research/resource_tables.py", "research/swap_stream_words.py", "docs/analysis/game-bench.md §112", "docs/analysis/game-bench.md §155"]
tags: [question, resource-type, format]
updated: 2026-12-30
---
# Как выбирается список `materialswaplistresource` и что означает третье слово

**Список выбирает только здание зоны.** Объект `ZoneRenderLOD` берёт номер из своей строки 0 (с нуля) и список с этим номером в ресурсе своего потока (`0x008900D0`, `0x00890E40`). Персонажей и машины этот ресурс не красит, их цвета лежат в [partsdb](../resources/partsdb.md).

**Действуют два слова: старый и новый материал.** Их читает `0x00416D10`, когда часть здания появляется. Уже видимое здание замена не перекрасит.

**Третье слово у зданий не читается.** Запись та же, что у замен `partsdb`, где третье слово — материал вмятины. Его берёт только машина (`0x0099A7F0`, `0x0099CC20`, команда `0x004B8120`). В 188 ресурсах зон там число из имени потока, похожее на CRC-32 несуществующего материала. В своём моде пишите 0 или прежнее число.

Порядок действий для персонажа, машины и здания — [таблицы](../../formats/resource-tables.md) §3.2. Формула числа — §3.1. Опыт — [стенд](../../analysis/game-bench.md) §155.

## Связанное

- [Адреса загрузчиков и читателей](../exe/resource-tables.md)

- [Тип ресурса `materialswaplistresource`](../resources/materialswaplistresource.md)
- [docs/formats/resource-types.md](../../formats/resource-types.md) §8
