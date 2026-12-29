---
type: question
status: known
confidence: exe
editions: ["1.0.789.0"]
stages: [72, 98]
sources: ["docs/formats/resource-tables.md §1", "research/resource_tables.py", "docs/analysis/game-bench.md §112"]
tags: [question, resource-type, format]
updated: 2026-12-29
---
# Как `ism` выбирает эффект по событию и поверхности

Загрузчик `0x004351D0` принимает версию 3. Таблица из 92 × 36 индексов `u16` ведёт к 227 результатам по 32 байта. У каждого первые 16 байт — GUID существующего `vfx`. Начало таблицы в файле — `0x20`.

`0x004352C0` считает SDBM имени в нижнем регистре. `0x00435300` по хэшу события и номеру поверхности находит строку и столбец. У строки 57 (`footstep_male_step_hard`) код 7 даёт эффект шага по траве, 10 — по воде.

Нулевой индекс в 1 812 ячейках указывает на `impact_default`. Резервный ответ при ошибке поиска — отдельная запись в памяти. Полный список исходных имён событий не восстановлен.

## Связанное

- [Адреса загрузчиков и читателей](../exe/resource-tables.md)

- [Тип ресурса `ism`](../resources/ism.md)
- [docs/formats/resource-types.md](../../formats/resource-types.md) §8
