# Учёт предположений в данных и базе знаний

Счёт на 2026-12-30 для PC 1.0.789.0. Доказательства исправлений — в
[game-bench.md](game-bench.md) §138, здесь правила счёта, список
переименований и остаток.

```
python3 research/guess_audit.py            # рабочее дерево
python3 research/guess_audit.py --rev КОММИТ
python3 research/guess_audit.py --json     # каждая метка отдельно
```

## 1. Правила счёта

- Метка — явное `guess` в разобранном TOML: `name_conf`, `conf` и
  `confidence`. Комментарии не считаются.
- Одно поле может иметь до трёх меток: имя в `logic_schema.toml`, тип в
  `attr_types.toml`, описание в `class_behavior.toml`. Поэтому меток больше,
  чем полей. Ключ поля — хеш пакета и номер атрибута.
- Предположительные имена считаются по 3630 атрибутам из
  `simgroup_schema.txt`. Атрибут, который читает код, но которого нет в
  файлах, в это число не входит.
- Слова «догадка» и «guess» внутри описаний выводятся отдельным списком
  и в число меток не входят.
- В `docs/kb` считаются `confidence: guess` и `status: hypothesis`.
- Новая метка в таблице, которой скрипт не знает, — ошибка, а не пропуск.

Уровни: `exe` — видно в коде, `data` — сходится по всем файлам игры,
`bench` — проверено в игре. Имя уровня `exe` говорит о действии поля.
Как его называли разработчики, неизвестно.

## 2. Итог

| | До | После |
|---|---:|---:|
| Метки `guess` в TOML | 629 | 394 |
| — имена (`logic_schema`) | 249 | 165 |
| — описания (`class_behavior`) | 234 | 160 |
| — типы (`attr_types`) | 140 | 65 |
| — реакции | 2 | 0 |
| — столбцы `balance.toml` | 4 | 4 |
| Полей хотя бы с одной меткой | 366 | 218 |
| Предположительные имена из 3630 | 201 | 123 |
| Карточки `docs/kb` | 6 | 6 |

## 3. Переименованные атрибуты

Скрипты и правки, которые обращаются к атрибуту по имени, нужно обновить.
Номера прежние, доступ по номеру не меняется.

| Класс | № | Было | Стало | Почему |
|---|---:|---|---|---|
| `NPC` | 38 | `body_damage_scale` | `lower_torso_damage_scale` | только низ туловища |
| `NPC` | 39 | `lower_body_damage_scale` | `groin_damage_scale` | только пах |
| `Gun` | 100 | `impact_effect` | `tracer_effect` | след пули, а не попадание |
| `CombatBehavior` | 55 | `heavy_drop_allowed` | `melee_death_drop_chance` | холодное оружие, вероятность при смерти |
| `CombatBehavior` | 56 | `heavy_drop_chance` | `melee_hit_drop_chance` | холодное оружие, а не тяжёлое |
| `NPCCombatInitializer` | 3 | `target_health_blend` | `own_value_blend` | сравнивает с числом оружия цели, здоровья в расчёте нет |
| `TargetingWeights` | 11 | `wide_melee_check` | `aim_range_check_off` | работает при прицеливании, ненулевое значение выключает проверку |
| `Destructible` | 8 | `guid_1b4` | `impact_effect` | |
| `Destructible` | 9 | `guid_1c4` | `launch_effect` | |
| `Destructible` | 12 | `value_1ec` | `launch_distance` | |
| `Destructible` | 14 | `value_1f0` | `launch_speed` | |
| `Door` | 12 | `open_2` | `open_reverse` | открывает в другую сторону |
| `Door` | 17 | `flag_23` | `extra_audio_enabled` | |
| `Door` | 22 | `guid_380` | `extra_audio` | |
| `Building` | 21 | `clear_bit_2` | `unlock_doors` | |
| `Building` | 22 | `set_bit_2` | `lock_doors` | |
| `F2FPressureSettings` | 9 | `throw_forward` | `edge_enter_mask40` | направления в коде нет |
| `F2FPressureSettings` | 10 | `throw_side` | `edge_throw_mask40` | то же |
| `F2FPressureSettings` | 11 | `throw_forward_hard` | `edge_enter_mask20` | то же |
| `F2FPressureSettings` | 12 | `throw_side_hard` | `edge_throw_mask20` | то же |
| `F2FPressureSettings` | 14 | `hanging` | `falling` | шлёт автомат падения |
| `F2FPressureSettings` | 22 | `witnessed_a` | `witnessed_kill` | |
| `F2FPressureSettings` | 23 | `witnessed_b` | `witnessed_half_health` | |
| `F2FPressureSettings` | 35 | `shot_scale_a` | `shot_scale_head` | |
| `F2FPressureSettings` | 36 | `shot_scale_b` | `shot_scale_groin` | |
| `F2FPressureSettings` | 37 | `shot_scale_c` | `shot_scale_knee` | |
| `F2FPressureSettings` | 38 | `shot_scale_d` | `shot_scale_arm` | |
| `F2FPressureSettings` | 39 | `shot_scale_e` | `shot_scale_other` | |
| `F2FPressureSettings` | 53 | `flagged_damage` | `object_hit` | |
| `ScriptedSequence` | 2 | `on_end_2` | `on_interrupted` | |
| `SetInvulnerability` | 0 | `npc` | `target` | подходит любой объект со здоровьем |
| `UIHudObjective` | 2 | `style` | `title` | строка заголовка |

## 4. Что осталось и чего не хватает

В скобках номера атрибутов.

### 4.1 Поле хранится, а чтение не найдено

Не хватает одного: места в коде, которое читает поле объекта после
загрузки. Искать точкой останова на чтение. Поиск по смещению его не
нашёл, но это не доказывает, что поле мёртвое.

- `InterestingObject` 5–7, 13, 14, 20–28, 30; `SitObject` 4, 5;
  `DemographicVolume` 1; `SpawnPoint` 1
- `TargetingWeights` 5; `Destructible` 6, 20
- `ZoneWorld` 1, 4–46 (тема зон)

### 4.2 Чтение найдено, смысл значения нет

| Поля | Какого наблюдения не хватает |
|---|---|
| `NPCCombatConstants` 4–7, 12–21, 24, 25, 28, 29, 32–36, 38 | какой звук отправляет `0x0084BAA0` с видом 3, 4, 7–11 и 13; прямых вызовов у неё нет |
| `CombatBehavior` 29, 30 | что за состояние с хешем `0x01C07B25` пользуется этим сроком |
| `CombatBehavior` 35, 36 | кто читает срок человек`+0x2060`, который они задают после урона |
| `HitMission` 0 | чтение не искали |
| `CombatBehavior` 43 | в какой момент боя выбирается ответный приём (`0x0073AA80`) |
| `F2FPressureSettings` 40 | кто ставит бит 9 слова игрока `+0x249C`; найден только сброс `0x007BA19E` |
| `TargetingWeights` 64, 65, 67 | какие объекты попадают в каждый из видов цели |
| `TargetingWeights` 70, 71 | кто пишет отметку времени человек`+0x24BC` |
| `TargetingWeights` 74, 75, 77 | что возвращает `0x008D6AE0` и как меняется выбор цели при другом значении |
| `NPCCombatInitializer` 16, `NPC` 6 | замер в игре при двух разных значениях |
| `Item` 17 (столбец `melee_factor`), `Item` 31 | кто пользуется методом `0x00705B20`; что меняет 31 |
| `ChaseManager` 5, 52, 53, 55 | замер погони при двух значениях |
| `InterestingObject` 10, 16 | сколько человек займёт точку и как меняется проверка места |
| `SitObject` 3 | что возвращает метод `+0xC0` объекта, на котором сидят |
| `UIHudMiniMapMarker` 0–4, 8, 15, 19–22, 24, 26–29 | разбор функций создания метки (`0x0094CA20`, `0x0094CC00`, `0x0094CD40`, `0x0094CE60`, `0x0094CF40`, `0x00949D50`) |
| `NodeController` 0, 1 | что означают признаки узла `0x4000` и `0x8000`: 0 снимает, 1 ставит; имена «применить» и «убрать» сомнительны |
| `GuardRelay` 0, 1; `PatrolRelay` 0 | кто читает `NPCGuardComponent` `+0x24`, `+0x28` и `NPCPatrolComponent` `+0x14` |
| `TriggerHurt` 2 | смысл значений 2–4 поля `+0x38` урона; 6 подставляет всё здоровье |
| `FuncSpawn` 5 | что делает метод `+0x5C` созданного объекта с числом 429 |
| `ExecuteVFX` 9, 12; `HudIndicatorControl` 3 | что меняется на экране при другом значении |
| `PlaySound` 8, `PlayAudioStream` 6, 7, `StreamSet` 23, `SetAudioMix` 1 | разбор звукового движка за точкой передачи |
| `TrinityGameSequence` 13, `FadeScreenFx` 2, `ScoringBonus` 2, `ForwardSender` 2, `ScriptedSequence` 3, `VariableOperator` 1 | проверка действия в игре |
| `NPCRequester` 1 | пример значения: в файлах поле не задано |
| `CSystemCommands` 2–4 | 2 и 3 игра не читает, имя можно узнать только из редактора; у 4 не найдено, кто смотрит счётчик `+0x161` |

### 4.3 Типы с одним или двумя значениями

Все записанные значения подходят к названному типу, но разных значений
в файлах одно или два, а порог `attr_types.py` для уровня `data` — три.
Не хватает проверки класса цели в коде, который пользуется ссылкой.

- `Player` 1, 8–10, 159, 160; `Sentient` 72; `UpgradeData` 11, 15, 29;
  `HealthWatcher` 6; `MicrophoneManager` 0; `SafeCrackerCSA` 8, 10
- `ChangeFamilySettings` 3; `ChangePressure` 1; `NPCList` 0–4;
  `WeightedFilterList` 4; `Family` 26
- `ConversationExchange` 8; `AmbientAudioForcedSelection` 2;
  `SetAudioConfig` 0, 1; `DynamicDebrisManager` 0, 1; `0x7C32D73B` 6
- `VehicleList` 6, 7, 11, 12; `WhiteboxCarList` 2–8, 11, 14, 16, 18, 19

### 4.4 Поля соседних тем второй волны

Здесь не проверялись, чтобы две темы не правили одно и то же.

- зоны и трафик: `ZoneWorld`, `DemographicRegion` 14, 27, 40,
  `VehicleTrafficManager` 0, списки машин
- реплики и задания: `DynamicJob` 15–18, `SimpleChatterBox` 3, 4,
  `JobReward` 6, 18, `Stim` 4–6
- настройки людей: `ChangeNPCSettings` 28 (прочитан позже, game-bench.md §150.6)

### 4.5 Таблицы и карточки

- `balance.toml`: `skills.effect` и `skills.effect_2` — запасная метка
  столбца, у проверенных строк стоит своя. `rings.rebuild` — нужен замер
  времени восстановления здания с бонусом и без него.
- `native-mod-author-trust` и `native-mods-on-windows` — открытые вопросы
  о модах. В первом согласие на код уже решено владельцем, открыто, нужны ли
  подписи авторов. Второй ждёт запуска на Windows.
- `dxvk-buffer-allocation-failure` — гипотеза, нужен повтор сбоя с журналом.
- `stage-92`, `stage-93`, `stage-97` — запланированные этапы, проверять
  в них пока нечего.
