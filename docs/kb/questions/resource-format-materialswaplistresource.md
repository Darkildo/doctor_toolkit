---
type: question
status: partial
confidence: exe
editions: ["1.0.789.0"]
stages: [72, 96]
sources: ["docs/formats/resource-tables.md §3", "research/resource_tables.py", "research/swap_stream_words.py", "docs/analysis/game-bench.md §112"]
tags: [question, resource-type, format]
updated: 2026-12-30
---
# Как выбирается список `materialswaplistresource` и что означает третье слово

`resource::material_swap` читает 188 ресурсов. При загрузке `0x00890FD0` пишет в `+4` ключ потока, в `+8` ссылку на предыдущий ресурс, исправляет указатели в массиве после числа списков. В `0x008900D0` для `ZoneRenderLOD` номер из строки выбирает список с нуля через `0x00890E40`.

В 323 списках 6 531 пара. Первые два слова — старый и новый материал. Третье постоянно для одного ресурса, различно у всех 188. При выборе материала `0x004B80B0` читает первые два слова. Назначение третьего не установлено.

На оригинальных 188 потоках слово воспроизводится по пути потока с помощью CRC-32 и поправки по длине. Два ресурса задают поправку, проверены остальные 186. [Формула и границы проверки](../../formats/resource-tables.md#31-связь-третьего-слова-с-именем-потока).

## Следующий шаг

Поставить наблюдение за третьим словом в копии массива по `объект+0x1CC` после возврата из `0x008900D0` и сменить вариант модели.

## Связанное

- [Адреса загрузчиков и читателей](../exe/resource-tables.md)

- [Тип ресурса `materialswaplistresource`](../resources/materialswaplistresource.md)
- [docs/formats/resource-types.md](../../formats/resource-types.md) §8
