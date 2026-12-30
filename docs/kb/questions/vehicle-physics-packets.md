---
type: question
status: known
confidence: bench
editions: ["1.0.789.0"]
stages: [72, 89]
sources: ["data/gf2/class_behavior.toml", "data/gf2/sim_classes.txt", "docs/analysis/tunables.md §3", "docs/analysis/game-bench.md §72"]
tags: [question, vehicles, physics]
updated: 2026-12-30
---
# Физика машин: пакеты `DefaultChassis`, `DefaultEngine`, `DefaultTransmission`

**Ответ (этап 89).** Безымянный класс `34f699a5` — `DefaultChassis` (`sdbm("defaultchassis")` = `0x34F699A5`), его атрибут 0 — масса в килограммах. Код читает пакеты и заполняет ими машину Havok; имена и единицы всех атрибутов взяты из описаний классов Havok в `godfather2.exe`:

- `DefaultEngine` — обороты (сцепление, холостой ход, наибольший момент, предел), наибольший момент (4) и его доли на краях, сопротивление;
- `DefaultTransmission` — обороты переключения (0, 1), главная передача (3), четыре передачи (4–7), задний ход (8), доля момента на задние колёса (9);
- заодно названы `DefaultWheels` (`e97cfb79`), `AngularVelocityDamper` (`d891b9ac`), `DefaultBrake`, `DefaultSteering`, `DefaultSuspension`, `DefaultAerodynamics` и `WheeledVehicle` 0–10.

Массу, момент, главную передачу и обороты проверили в игре: [опыт](../experiments/vehicle-physics-drive.md).

## Что осталось

- `WheeledVehicle` 11–25 (второй читатель `0x005447B0`) — не разобраны. Пакеты `7f1d424f` (места колёс), `55645e11` (кости колёс и эффекты скольжения), `CollisionTuner` и `VehicleCollisionTuner` (контакты) прочитаны: [кто их читает](../exe/vehicle-physics.md).
- Остальные атрибуты названы по коду, в игре по одному не менялись.

## Связанное

- [Транспорт и трафик](../systems/vehicles.md)
- [Кто читает пакеты физики](../exe/vehicle-physics.md)
- [Класс `DefaultChassis`](../classes/DefaultChassis.md)
- [Класс `DefaultEngine`](../classes/DefaultEngine.md)
- [Класс `DefaultTransmission`](../classes/DefaultTransmission.md)
- [docs/analysis/tunables.md](../../analysis/tunables.md) §2
