---
type: question
status: partial
confidence: exe
editions: ["1.0.789.0"]
stages: [72, 73, 88, 98]
sources: ["docs/formats/resource-types.md §8.1", "data/gf2/enums.toml", "research/enum_values.py"]
tags: [question, resource-type, format]
updated: 2026-12-29
---
# Формат ресурса `pad`: мимика лица

`pad` — числа, по которым игра сама двигает лицо: взгляд, моргание, брови, рот (`0x007EE840`–`0x007F2990`). Два ресурса по 3 952 байта: заголовок, имя набора (`pedestrian`) и 7 записей по 556 байт — эмоции из перечисления [`emotion`](../enums/emotion.md). Набор выбирает [Sentient](../classes/Sentient.md) 5 (`0x00809330`), у всех 3 433 персонажей, кроме одного, он один и тот же.

Известны каналы движения (`0x007F3200`), коэффициенты глаз и век (`0x007EF570`), насколько открыт рот, и сдвиги восьми костей лица (`0x007EFC40`) — [раскладка](../../formats/resource-types.md) §8.1. Название от «pleasure — arousal — dominance» — по-прежнему догадка.

## Следующий шаг

Дочитать остальные числа записи (смещения 0x2C–0xF0 и 0x124–0x16C) в `0x007EE840`–`0x007F2990` и изменить одно число в игре: например, рот у `Surprised`.

## Связанное

- [Тип ресурса `pad`](../resources/pad.md)
- [docs/formats/resource-types.md](../../formats/resource-types.md) §8.1
- [Этап 98](../research/stage-98.md)
