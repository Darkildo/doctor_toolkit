---
type: question
status: known
confidence: bench
editions: ["1.0.789.0"]
stages: [72, 94, 84]
sources: ["docs/analysis/game-bench.md §80", "docs/levels.md §7.2", "docs/formats/wgi.md §1", "crates/doctor-toolkit/src/level/new_district/map.rs"]
tags: [question, ui, map]
updated: 2026-12-25
---
# Модель большой карты «Взгляда дона»

**Ответ.** Большая карта — обычные объекты в одном потоке города: `gf2\queens\global\dons_view\dv_zonestream`, `gf2\miami\global\dons_view\map_stream`, `gf2\cuba\global\dons_view\dons_view`. Его держит загруженным раздел «map» мировой сетки (маска LOD 8, [формат `wgi`](../../formats/wgi.md) §1).

- Каждая часть города — [ZoneRenderLOD](../classes/ZoneRenderLOD.md) без преобразования и без номера; у его `metamodel` одно состояние `Map` и меш в координатах мира с материалами `dv_terrain_default`, `dv_concrete`, `dv_grass`, `dv_road…`, `dv_building_default`.
- Заведение — такой же объект; его GUID равен GUID записи `bricknmortarres` (у всех записей игры). Номер в атрибуте 1 есть примерно у половины.

Новая суша — ещё один такой объект: копия любого из них со своей моделью. [Проверено в игре](../experiments/new-venue-and-district.md): остров с дорогами виден на карте рядом с городом. Делает это `district create`.

## Что осталось

Маленькая карта в углу — другая модель: `Map3dEntity` в `gf2/<город>/local` (один на город, меш с таблицей цветов; `docs/analysis/queens.md` §4) и `MinimapPart` в `metamodel` помещений. Новую сушу тулкит на неё не наносит; мод «Новый Нью-Йорк» менял меш `Map3dEntity` целиком.

## Связанное

- [Интерфейс: APX (Apt), шрифты, строки](../engine/ui-apt.md)
- [Мир: города, зоны, время суток](../systems/world.md)
- [docs/levels.md](../../levels.md) §7.2
