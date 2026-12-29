---
type: question
status: known
confidence: bench
editions: ["1.0.789.0"]
stages: [72, 74, 87]
sources: ["docs/analysis/police.md §7", "docs/analysis/lua-api.md §7", "docs/analysis/game-bench.md §35, §100"]
tags: [question, lua, police, vehicles]
updated: 2026-12-29
---
# Что функции полиции и транспорта Lua дают в погоне

- `GetFootPoliceIntensity()` и `GetCarPoliceIntensity()` — `0` в активной зоне преступления, `nil` вне её. Силы погони в них нет.
- `GetChaseVehicleStats(i)`, `i` 0…3 — по машинам погони: `true`, ручка звука, вид, скорость, ускорение, квадрат расстояния. Пустой номер — `false, …, 0, 0, 0, 10000000`; другой номер читается как 0.
- `GetVehicleType()` за рулём — вид машины игрока (3 — седан), у полицейского седана 8. `GetVehicleSpeed()` — скорость и `true` на заднем ходу. Пешком — 0.
- Начало и конец погони удобнее ловить сообщениями `iMsgChaseStarted` и `iMsgChaseEnded`.

В игре не вызывалась только `SetChaseVehicleSound`: по коду она меняет звук машины погони.

## Связанное

- [Полиция](../../analysis/police.md) §7, [Lua-API движка](../../analysis/lua-api.md) §7
- [Опыт на стенде](../experiments/police-chase-on-bench.md)
- [Lua в игре](../engine/lua.md), [полный список функций](../exe/lua-functions.md)
- [Полиция и закон](../systems/police.md), [транспорт](../systems/vehicles.md)
