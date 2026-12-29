---
type: question
status: partial
confidence: bench
editions: ["1.0.789.0"]
stages: [72, 97]
sources: ["docs/formats/cutscenes.md §2", "docs/formats/cutscenes.md §2.1", "docs/analysis/game-bench.md §107"]
tags: [question, cutscenes]
updated: 2026-12-29
---
# Слова `0x5C`–`0x68` команды `0x205` и хэш блока `0x08` роликов

**Хэш блока** — SDBM строки «путь XML`\`имя блока» в нижнем регистре: совпал у всех 260 кадров.

**Слова `0x205`** читаются, только когда флаг `+0x58` не 0 (`0x00840880`), а в игре он всегда 0:

- `0x5C` — с какого тика клипа начать. Стенд: со значением 60 клип идёт на 60 тиков впереди ([опыт](../experiments/cutscene-clips-and-proportions.md)). В данных там номер кадра начала плана в общей сцене — след выгрузки;
- `0x60` — длительность перехода из прежней позы, 8 — умолчание движка;
- `0x64`, `0x68` — режим перехода и ещё одно число; в игре всегда 1 и 0, другие значения не проверены.

## Следующий шаг

Прогнать сцену с флагом 1 и разными `0x64`, `0x68` на актёре, который меняет клип посреди кадра.

## Связанное

- [Тип ресурса `trinity_seq_master`](../resources/trinity_seq_master.md)
- [Ролики: секвенсор Trinity](../exe/cutscenes-sequencer.md)
- [docs/formats/cutscenes.md](../../formats/cutscenes.md) §8
