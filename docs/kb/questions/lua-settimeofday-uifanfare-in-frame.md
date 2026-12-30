---
type: question
status: known
confidence: bench
editions: ["1.0.789.0"]
stages: [72, 45, 74]
sources: ["docs/scripts.md §9", "docs/analysis/game-bench.md §20", "docs/analysis/game-bench.md §40", "docs/analysis/game-bench.md §116.1", "data/gf2/logic_schema.toml", "godfather2.exe 0x00825920, 0x00825B90, 0x0093F130, 0x0093F240"]
tags: [question, lua, bench]
updated: 2026-12-30
---
# Как вызвать `SetTimeOfDay` и `UIFanfare` из Lua

Оба класса срабатывают в кадре. После загрузки зоны вызовите `SendMessage(имя)`, указав ровно то имя, которое записано в атрибуте 0 нужного объекта. Для раздельного управления задайте разные имена.

Это классы SimGroup. В таблице функций Lua их имён нет. Оба слушают имя из атрибута 0. У [SetTimeOfDay](../classes/SetTimeOfDay.md) обработчик `0x00825B90` передаёт параметры менеджеру времени `0x008269F0`. У [UIFanfare](../classes/UIFanfare.md) читатель `0x0093F130` кладёт хэш атрибута 1 в поле `+0x6C`, обработчик — `0x0093F240`. В §40 проверялась надпись через логику. Это другой источник сообщения.

В [опыте с Lua](../experiments/lua-clock-and-banner.md) первое сообщение перевело часы на 01:17:23, второе показало штатный текст. В контроле без добавленных объектов оба сообщения остались без слушателей.

## Связанное

- [Lua в игре](../engine/lua.md)
- [Сообщение `boundary_fade_out`](../messages/boundary-fade-out.md)
- [Свои скрипты Lua: где они запускаются и что нужно для этого](../experiments/lua-own-scripts.md)
- [docs/scripts.md](../../scripts.md) §1, §9
