---
type: question
status: partial
confidence: bench
editions: ["1.0.789.0"]
stages: [72, 45, 74]
sources: ["docs/scripts.md §9", "docs/analysis/game-bench.md §20", "docs/analysis/game-bench.md §40", "data/gf2/logic_schema.toml", "godfather2.exe 0x00825920, 0x00825B90, 0x0093F130, 0x0093F240"]
tags: [question, lua, bench]
updated: 2026-12-29
---
# `SetTimeOfDay` и `UIFanfare` из скрипта в кадре не сверялись

Видимое действие от сообщения скрипта проверено на этапе 45 (`FadeScreenFx` через `boundary_fade_out`). `SetTimeOfDay` и `UIFanfare` по отдельности в кадре не сверялись.

Это классы SimGroup. В таблице функций Lua их имён нет. Оба слушают имя из атрибута 0. У [SetTimeOfDay](../classes/SetTimeOfDay.md) обработчик `0x00825B90` передаёт параметры менеджеру времени `0x008269F0`. У [UIFanfare](../classes/UIFanfare.md) читатель `0x0093F130` кладёт хэш атрибута 1 в поле `+0x6C`, обработчик — `0x0093F240`. В §40 проверялась надпись через логику. Это другой источник сообщения.

## Следующий шаг

В копии зоны дать классам разные уникальные входы. Из Lua посылать по одному `SendMessage(имя)`, сопоставить журнал и кадры до и после. Для времени дополнительно сверить показания часов, для надписи выбрать существующую строку.

## Связанное

- [Lua в игре](../engine/lua.md)
- [Сообщение `boundary_fade_out`](../messages/boundary-fade-out.md)
- [Свои скрипты Lua: где они запускаются и что нужно для этого](../experiments/lua-own-scripts.md)
- [docs/scripts.md](../../scripts.md) §1, §9
