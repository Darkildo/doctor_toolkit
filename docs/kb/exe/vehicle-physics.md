---
type: exe
status: partial
confidence: exe
editions: ["1.0.789.0"]
stages: [89]
sources: ["data/gf2/class_behavior.toml", "docs/analysis/tunables.md §3"]
tags: [exe, vehicles, physics, havok]
updated: 2026-12-25
---
# Физика машин: кто читает пакеты

Адреса — виртуальные, издание PC 1.0.789.0. Машина игры — готовая машина Havok (`hkpVehicleInstance`): пакеты шаблона [AICarBehavior](../classes/AICarBehavior.md) по одному заполняют её части. Имена полей взяты из описаний классов Havok, которые лежат в самом `godfather2.exe`, поэтому смысл атрибутов — не догадка по числам.

| Адрес | Что это |
|---|---|
| `0x00548D86` | [DefaultEngine](../classes/DefaultEngine.md) → `hkpVehicleDefaultEngine` |
| `0x0054723D` | [DefaultTransmission](../classes/DefaultTransmission.md) → `hkpVehicleDefaultTransmission` |
| `0x005489D7`, `0x005464CC`, `0x009F3D60` | [DefaultChassis](../classes/DefaultChassis.md): масса → машина `+0x370` → `setMass` тела Havok |
| `0x00548458` | [DefaultBrake](../classes/DefaultBrake.md) → `hkpVehicleDefaultBrake` |
| `0x00546ECB` | [DefaultSteering](../classes/DefaultSteering.md) → `hkpVehicleDefaultSteering` (градусы в файле, радианы в памяти) |
| `0x00546980` | [DefaultSuspension](../classes/DefaultSuspension.md) → `hkpVehicleDefaultSuspension` |
| `0x00548B56` | [DefaultAerodynamics](../classes/DefaultAerodynamics.md) → `hkpVehicleDefaultAerodynamics` |
| `0x005477FD` | [DefaultWheels](../classes/DefaultWheels.md) → колёса `hkpVehicleData` |
| `0x00548FDB` | [AngularVelocityDamper](../classes/AngularVelocityDamper.md) → `hkpVehicleDefaultVelocityDamper` |
| `0x0055C3B0`, `0x0055C5B0`, `0x00546CB0` | пакет [7f1d424f](../classes/class-7f1d424f.md): верхняя и нижняя точка подвески каждого колеса → точка крепления, направление, длина |
| `0x0055B540`, `0x0055BE50` | пакет [55645e11](../classes/class-55645e11.md): имена костей колёс; когда и какой эффект даёт скольжение |
| `0x0055A2E0`, `0x0055A540` | пакет [df0a26e8](../classes/class-df0a26e8.md): ответ на контакты Havok — трение о стены и землю, предел скорости, доля массы |
| `0x00857B60`, `0x00857C30` | пакет [beb24ad4](../classes/class-beb24ad4.md): мягкие контакты с неподвижными телами |
| `0x0054601F` | [WheeledVehicle](../classes/WheeledVehicle.md) 0–10 → `hkpVehicleData`; 11–25 читает `0x005447B0`, не разобрано |

Поля объекта машины: `+0x2E8` тело Havok (`+0x19C` — обратная масса, `+0x160` — центр тяжести), `+0x360` `hkpVehicleInstance`, `+0x368` её данные, `+0x370` масса, `+0x374` двигатель, `+0x37C` коробка передач.

## Что неизвестно

- Атрибуты `WheeledVehicle` 11–25.
- Имена классов пакетов `7f1d424f`, `55645e11`, `df0a26e8`, `beb24ad4`: что они делают, прочитано, имён в программе нет.

## Подробнее

- [Из чего собрана машина](vehicle-model.md)
- [Транспорт и трафик](../systems/vehicles.md)
- [Опыт: масса, момент и передачи](../experiments/vehicle-physics-drive.md)
- [Вопрос о пакетах физики](../questions/vehicle-physics-packets.md)
