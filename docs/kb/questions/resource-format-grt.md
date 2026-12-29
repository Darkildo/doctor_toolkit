---
type: question
status: known
confidence: data
editions: ["1.0.789.0"]
stages: [72, 88, 98]
sources: ["docs/formats/resource-types.md §8.1"]
tags: [question, resource-type, format]
updated: 2026-12-29
---
# Формат ресурса `grt`: звуки боли и смерти

**Ответ: раскладка известна целиком.** `u32` версия 8, `u32` число 10, записи по 288 байт: имя реакции и семь файлов звука по голосам, строки по 36 байт. Реакции: `arm_break`, `death`, `exertion_grunt`, `interrupt`, `neck_punch`, `punched`, `shot`, `strangle_begin`, `strangle_sustain`, `strangle_end`. Загрузчик — `0x006A7B8D`, играет `0x00801870`.

Разбора в тулките нет: ресурс один, правится он обычным редактором байтов или заменой файла `.emx`.

## Осталось неизвестным

Где записано соответствие голоса и столбца: игра ищет его по голосу персонажа (`0x006A7890`), сама таблица не прочитана.

## Связанное

- [Тип ресурса `grt`](../resources/grt.md)
- [docs/formats/resource-types.md](../../formats/resource-types.md) §8.1
- [Этап 98](../research/stage-98.md)
