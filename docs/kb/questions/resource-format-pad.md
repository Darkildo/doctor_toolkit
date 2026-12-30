---
type: question
status: partial
confidence: exe
editions: ["1.0.789.0"]
stages: [72, 73, 88, 98]
sources: ["docs/formats/resource-types.md §8.1", "docs/analysis/game-bench.md §121", "data/gf2/enums.toml", "research/enum_values.py", "research/pad_channels.py"]
tags: [question, resource-type, format]
updated: 2026-12-30
---
# Формат ресурса `pad`: мимика лица

`pad` — числа, по которым игра сама двигает лицо: взгляд, моргание, брови, рот (`0x007EE840`–`0x007F2990`). Два ресурса по 3 952 байта: заголовок, имя набора (`pedestrian`) и 7 записей по 556 байт — эмоции из перечисления [`emotion`](../enums/emotion.md). Набор выбирает [Sentient](../classes/Sentient.md) 5 (`0x00809330`), у всех 3 433 персонажей, кроме одного, он один и тот же.

В каждой записи 128 чисел. Разобраны четыре канала с индексами 11, 17, 23 и 29, две группы параметров век и 16 троек сдвигов с именами костей. Чтение обеих таблиц и [поля по смещениям](../../formats/resource-types.md) §8.1. В [игре](../../analysis/game-bench.md) §121 при Neutral проверили перенос Y из `+0x174` в выход `+0x444` и поле позы `orbOris_TM` в `+0xE34` игрока. При значении 1,25 в ресурсе оба поля достигли 0,00625. Расшифровка названия как «pleasure — arousal — dominance» остаётся догадкой.

## Следующий шаг

Проверить отдельные чтения чисел `0x38–0x3C`, `0x50–0x54`, `0xB8–0xD0` и `0x200–0x228` за пределами расчёта мимики. Сравнить вклад сдвига в позу `orbOris_TM` у NPC вблизи и вдали при разных уровнях детализации. Проверить видимое смещение вершин лица.

## Связанное

- [Тип ресурса `pad`](../resources/pad.md)
- [docs/formats/resource-types.md](../../formats/resource-types.md) §8.1
- [Этап 98](../research/stage-98.md)
