---
type: question
status: partial
confidence: exe
editions: ["1.0.789.0"]
stages: [72, 95]
sources: ["docs/formats/vfx.md §4", "research/ui_effects.py", "crates/doctor-toolkit/src/resource/doc/effect.rs", "data/gf2/vfx_fields.toml"]
tags: [question, resource-type, format]
updated: 2026-12-29
---
# Формат ресурса `vfx`: что ещё не известно

Все 1 468 разных эффектов записываются обратно побайтно. Установлены цвета `flr` и `flc`, срок блока, имена шести редких блоков из регистрации.

В `snd` четыре слова — один GUID. `0x005F0600` сворачивает его в ключ таблицы эмиттеров `sbk`. Все 716 блоков ссылаются на существующие ключи (311 разных).

Остались поля `w_…`, поведение редких блоков, режимы 0 и 2 в `snd` и связь id ресурса с именем эффекта.

## Следующий шаг

Сравнить в игре замену всего GUID и смену режима в двух отдельных опытах. Для `elu` проследить вызов из таблицы методов `0x00E37C38`.

## Связанное

- [Тип ресурса `vfx`](../resources/vfx.md)
- [docs/formats/vfx.md](../../formats/vfx.md)
