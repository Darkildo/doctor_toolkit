---
type: system
status: partial
confidence: exe
editions: ["1.0.789.0"]
stages: [72, 23, 42, 58, 59, 60, 63, 89]
sources: ["docs/analysis/tunables.md §2 «Машины», §3", "docs/analysis/performance.md §6, §9, §10.7", "docs/analysis/queens.md §2, §7, §8", "docs/formats/navigation-graph.md §4.1, §5", "docs/formats/mission-logic.md §2.3", "data/gf2/sim_classes.txt", "data/gf2/class_behavior.toml", "docs/analysis/game-bench.md §72, §124", "docs/analysis/world.md §5"]
tags: [vehicles, traffic, physics, tunables, navigation]
updated: 2026-12-30
---
# Транспорт и трафик

Шаблоны машин — объекты SimGroup в `gf2/globals_global`; трафиком города управляет `CarTrafficManager`; машины ездят по графам `graph` типа «машины».

## Что известно

- 50 объектов [AICarBehavior](../classes/AICarBehavior.md) в `globals_global` — шаблоны машин: в каждом пакеты `BaseVehicle`, `VehicleDamageComponent`, `WhiteboxCar`, аудио и пакеты физики (`DefaultEngine`, `DefaultTransmission`, `DefaultBrake`… `DefaultChassis` и ещё четыре без имени). Модель — `Entity.CMD_SetModel` → metamodel в потоке `gf2/globalfolder/vehicles/assembly/vehicle_shared/<модель>`.
- Здоровье (`StandardDamageComponent` 0 = `CMD_SetInitialHealth`): спорткары 12500; седаны, такси, универсал 15000; muscle и полицейские машины 17500; фургоны и `thug60` 20000; `thug60_armored` 22500; пикапы 25000; автозаки (`police_wagon`, `truck_heavy_02_military`) 27500; тяжёлые грузовики 30000.
- `VehicleDamageComponent` 14 — «насколько сильно машина получает урон» (probably): 0.6 спорткары, 0.55 седаны, 0.5 джип, 0.4 машины семей и фургоны, 0.3 пикапы, 0.2 автозаки, 0.1 бронированная машина семьи и тяжёлые грузовики. Бензовоз `truck_heavy_fuel` — 15000 и 0.1.
- Машина семьи — `Family` 6 → `thug60`; улучшение `Armored Thug Car` (`UpgradeData` 11) → `thug60_armored`; полицейские машины — `CrimeDefinitions` 15 (см. [полиция](police.md)).
- Физика — готовая машина Havok: пакеты `DefaultEngine`, `DefaultTransmission`, `DefaultChassis` (масса), `DefaultBrake`, `DefaultSteering`, `DefaultSuspension`, `DefaultAerodynamics`, `DefaultWheels`, `AngularVelocityDamper` заполняют её части; смысл атрибутов — в заметках этих классов, [кто их читает](../exe/vehicle-physics.md). Массу, момент и передачи [проверили в езде](../experiments/vehicle-physics-drive.md); они есть в мастере «Изменить параметры игры».
- Масса: спорткары 750, легковые 1500, фургоны и пикапы 2500, тяжёлые грузовики 4500 кг. Предел скорости задают обороты, передачи и радиус колеса, а не момент и масса.
- Кого и сколько создавать вокруг игрока, решают менеджеры `CarTrafficManager`, `ParkedCarTrafficManager` и `PedTrafficManager` (по одному на город, `…\local`): расстояния появления и исчезновения, паузы, сообщения `cars_tm_disable_spawns`, `cars_tm_enable_spawns`, `cars_tm_despawn_all`. Адреса — [трафик](../exe/traffic.md).
- Числа машин и списки моделей берутся из района — [DemographicRegion](../classes/DemographicRegion.md) (в `…\local` города и ещё около 104 в потоках районов): отдельно день, ночь (до 8 и после 19 часов) и непогода. Район пишет их поверх `TrafficManager.10`, `.11`, `.15`. Обычно 7 машин днём и 5 ночью. Чтобы машин стало больше, меняйте атрибуты 10 и 23 районов.
- Модель — случайная ячейка [WhiteboxCarList](../classes/WhiteboxCarList.md) района (до 20 ссылок на шаблоны), все заполненные поровну; повтор увеличивает долю.
- Опыт в Нью-Йорке: `cars_tm_disable_spawns` и `cars_tm_despawn_all` убрали 5 из 11 машин в 200 м (остальные 6 — припаркованные); на время кадра это почти не влияет.
- Граф дорог — `graph` с типом `0x04` (машины, 91 граф) и `0x10` (парковка, 853); машины появляются на его рёбрах и едут по ним, свойства рёбер — полосы, скорость, запреты; см. [навигационный граф](../engine/navigation-graph.md). Новый граф делает `graph-roads`; [машины по нему едут](../experiments/new-land-traffic.md).
- Материал коллизии решает, держит ли она машину: поверхность 11 (образец-дерево) — машина проваливается до днища, поверхность 18 (земля дока) — стоит (проверено в игре). Одного материала мало: на площадке этапа 89 с поверхностью 18, но с метамоделью предмета машины проваливались; с метамоделью земли города — стоят ([опыт](../experiments/new-land-traffic.md)).
- Наблюдение на стенде: машины задания (`AICarBehavior`) есть не в каждом запуске и уходят после смерти игрока.
- Lua: `GetVehicleType`, `GetVehicleSpeed`, `GetVehicleHealth`, `GetVehicleSkidEnergy` и др. (звук машин).
- Налёт на новых машинах выбирается между границами `VehicleTrafficManager` 1 и 2. Район меняет границы при входе и смене набора. Для дня менять в [DemographicRegion](../classes/DemographicRegion.md) 15 и 16. [Стенд](../../analysis/game-bench.md) §124.

## Что неизвестно

- Атрибуты `WheeledVehicle` 11–25.
- Полностью новая машина (своя модель) [работает](../experiments/new-car-own-model.md): [из чего она собрана](../exe/vehicle-model.md), [что не проверено](../questions/new-vehicle.md).
- Как погоня и полиция выбирают дорогу: известно только, что они берут тот же тип графа и свой запрет на рёбрах.

## Подробнее

- [Параметры игры](../../analysis/tunables.md) §2 «Машины», §3
- [Производительность](../../analysis/performance.md) §6, §9, §10.7
- [Нью-Йорк: устройство карты](../../analysis/queens.md) §2, §7, §8
- [Навигационный граф](../../formats/navigation-graph.md) §5
