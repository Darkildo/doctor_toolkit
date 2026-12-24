---
type: question
status: partial
confidence: bench
editions: ["1.0.789.0"]
stages: [89]
sources: ["data/gf2/class_behavior.toml", "docs/analysis/new-resources.md §3", "docs/analysis/game-bench.md §72"]
tags: [question, vehicles, modding]
updated: 2026-12-24
---
# Что нужно для полностью новой машины

Новая машина с моделью игры уже работает: копия шаблона с новым GUID и своей физикой, вписанная в список района, [ездит в трафике](../experiments/new-land-traffic.md). Машину со своей моделью не собирали.

## Из чего состоит машина (данные)

- **Шаблон** — объект [AICarBehavior](../classes/AICarBehavior.md) с `Base.0` = 0 (сам в мир не ставится); у игры — в `gf2/globals_global`, но годится любой загруженный поток: модель (`Entity.1`), поток машины (`Animated.4` — GUID потока), пакеты [физики](../exe/vehicle-physics.md), здоровье, звук (`SimpleCarAudio`, `CarAudio`), посадка (`WhiteboxCar`: кости `BP_seat_FL`…, точки у дверей).
- **Поток** `gf2/globalfolder/vehicles/assembly/vehicle_shared/<модель>`: меши кузова и частей, материалы, текстуры, эффекты, `partsdb`, четыре metamodel и небольшой SimGroup.
- **Колёса**: пакет `7f1d424f` — места колёс и подвески в осях машины, `55645e11` 1–4 — имена костей `JO_wheel_FL`, `_FR`, `_KL`, `_KR`; под новый кузов меняются вместе с `DefaultWheels.0` (радиус) и центром тяжести `WheeledVehicle.1`.
- **Появление**: место в списке [WhiteboxCarList](../classes/WhiteboxCarList.md) района, обычная ссылка скрипта или объект с `Base.0` = 1 в потоке уровня.

## Чего не хватает

- Своя модель: импорт в поток `vehicle_shared` с костями, дверями и разрушаемыми частями не пробовали. Роль частей `partsdb`, четырёх metamodel и пакетов `7f1d424f`, `55645e11` 5–10, `df0a26e8`, `beb24ad4` по коду не разобрана.
- Новый поток машины: как игра находит его по `Animated.4`, видно по данным (GUID есть в TOC), в игре с новым потоком не проверено.
- Коллизия кузова: какая `hkx` нужна машине, не разобрано.

## Следующий шаг

Скопировать поток `sedan50_01` под новым именем и GUID (`add-stream`, `clone_resource`), заменить в нём один меш кузова (`model-import`), сослаться на него из копии шаблона (`Animated.4`, `Entity.1`), поставить копию на стенде объектом с `Base.0` = 1. Если машина видна и едет — менять коллизию и места колёс.

## Связанное

- [Транспорт и трафик](../systems/vehicles.md)
- [Физика машин: пакеты](vehicle-physics-packets.md)
- [Опыт: трафик на новой суше](../experiments/new-land-traffic.md)
