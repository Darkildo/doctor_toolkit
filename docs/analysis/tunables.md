# Параметры игры для мастера «Изменить параметры игры»

Список `data/gf2/tunables.toml` — параметры GF2 PC (оружие, здоровье,
полиция, машины, улучшения, экономика), которые мастер этапа 23 даёт
менять без знания форматов. Большинство — атрибуты объектов SimGroup
`gf2/globals_global:simgroup:00000000` (поток загружается всегда), доходы и
цены (этап 85) — поля ресурсов `trb` и `score`. Список собирает и проверяет
`research/tunables.py`.

## 1. Как построен список

Имена атрибутов SimGroup в исполняемом файле не хранятся (известны ~40,
`simgroup.md` §4), поэтому каждый параметр задан как «класс пакета + индекс
атрибута + объекты». Смысл выведен из данных, а не из имени:

1. **Выбор объектов не зависит от описываемого атрибута.** Оружие игрока —
   по GUID, на которые ссылается объект `Player` (атрибуты 113–145 пакета
   `Player`: 20 `Gun`, бита, удавка, молотов, динамит, бомба); улучшения —
   по имени в атрибуте 0 `UpgradeData` (`Heart Level 1`, …); семьи — по
   имени в атрибуте 1 `Family`; NPC — по модели персонажа
   (`PartedAnimated` 2, `crosato_0001_main`, `nyc_police_03`, …); машины —
   по модели (`Entity.CMD_SetModel` → metamodel в потоке
   `gf2/globalfolder/vehicles/assembly/vehicle_shared/<модель>`, найдено
   `doctor-toolkit search type:metamodel stream:vehicles`); погони — по
   цепочке `Family` (`miami_law`, `queens_law`, `cuban_law`) атрибут 7 →
   `ChaseConfigList` → четыре `ChaseConfig`.
2. **Смысл атрибута — по закономерности значений** между объектами одного
   класса: растёт с уровнем оружия, совпадает с названием улучшения,
   отличается только у «бронированной» машины и т. п. Где закономерность
   объясняет значение не однозначно, описание говорит «probably».
3. **Имя атрибута из metamodel** — только `StandardDamageComponent` 0 =
   `CMD_SetInitialHealth` (здоровье игрока, NPC и машин); это самые надёжные
   записи.
4. **Сторонние подтверждения**: таблица Cheat Engine из папки игры
   (`scripts/The Godfather II®.CT`) знает у объекта оружия поля «Damage» и
   «Rate Of Fire» рядом в памяти (смещения 0x474/0x478) и у семьи поля
   «Minimum/Maximum time before next turn» — это подтверждает, что такие
   параметры существуют, но связи «смещение в памяти → индекс атрибута» нет.
   Ghidra (MCP) в этой сессии была недоступна (соединение отклонено).

`tunables.py build` собирает TOML из списка в коде, `check` проверяет
каждую запись: ресурс есть, все объекты есть и единственны в группе, у
каждого есть пакет класса, атрибут хранится и имеет вид `kind`, значение в
пределах `min`/`max`; печатает текущие значения и есть ли тот же GUID в
других потоках. Результат: 266 записей, 0 ошибок, ни один выбранный объект
не повторяется в других потоках (копии с тем же GUID в миссиях не нужно
править).

```sh
doctor-toolkit logic-export --type simgroup -o <exp> <игра>
doctor-toolkit search --limit 0 --keys <игра> type:metamodel stream:vehicles > vehicles.txt
doctor-toolkit dump --type trb -o <dump> <игра>; doctor-toolkit dump --type score -o <dump> <игра>
python3 -I research/tunables.py build <exp> vehicles.txt <dump> > data/gf2/tunables.toml
python3 -I research/tunables.py check <exp> data/gf2/tunables.toml <dump>
python3 -I research/tunables.py survey <exp>     # таблицы доказательств ниже
```

Записи оружия покрывают все четыре уровня улучшения одним значением
(`objects` — четыре `Gun`); текущие значения по уровням — в таблице.

## 2. Записи

Ресурс у всех — `gf2/globals_global:simgroup:00000000`. «Значения» —
текущие, по объектам записи. Уверенность: **имя** — атрибут назван
metamodel; **сильная** — однозначная закономерность; **probably** —
описание помечено как предположение.

### Оружие (27)

Оружие игрока: `Player` 114/132/137/142 → пистолет ур. 1–4, 115/133/138/143
→ магнум, 116/134/139/144 → автомат Томпсона (`weapon_automatic_*`),
117/135/140/145 → дробовик, 113/131/136/141 → винтовка.

| id | класс.атр | значения (ур. 1–4) | доказательство | уверенность |
|---|---|---|---|---|
| `weapons.pistol.damage` | Gun.6 | 700, 800, 900, 1200 | растёт с уровнем; магнум 2000–4000, винтовка 2750–5000, автомат 235–440 — порядок по силе оружия; урон дробовика 150–275 при 10 дробинах; **игра**: автомат ур. 1 с 20000 поджёг машину вторым патроном (с 235 — 100 патронов без пожара), `game-bench.md` §31.1 | **проверено** |
| `weapons.magnum.damage` | Gun.6 | 2000, 2200, 3000, 4000 | то же | сильная (атрибут проверен) |
| `weapons.tommy_gun.damage` | Gun.6 | 235, 275, 325, 440 | то же | **проверено** |
| `weapons.shotgun.damage` | Gun.6 | 150, 180, 240, 275 | то же, урон одной дробины | сильная (атрибут проверен) |
| `weapons.rifle.damage` | Gun.6 | 2750, 3300, 4400, 5000 | то же | сильная (атрибут проверен) |
| `weapons.*.clip_size` | Gun.7 | пистолет 8,7,7,10; магнум 6; автомат 40,50,60,75; дробовик 1,2,5,6; винтовка 1,5,5,6 | целое, порядок величин магазинов (револьвер 6, Томпсон 40–75); **игра**: 13 у автомата и 3 у пистолета — счётчик «13-39», «3-9» | **проверено** |
| `weapons.*.max_ammo` | Gun.8 | пистолет 32,35,42,50; магнум 18,24,30,36; автомат 200,250,300,400; дробовик 8,12,25,30; винтовка 8,20,18,25 | целое, кратно магазину, растёт с уровнем; **игра**: при 52 и 12 выданные патроны срезаны до 52 и 12 (без правки выдача — 100 и 16, меньше предела) | **проверено** |
| `weapons.*.fire_interval` | Gun.15 | пистолет 0.15; магнум 0.6; автомат 0.09,0.08,0.07,0.06; дробовик 0.6; винтовка 0.75,0.675,0.6,0.5 | секунды между выстрелами: у автомата меньше всех и падает с уровнем | probably |
| `weapons.shotgun.pellets` | Gun.25 | 10 ×4 | 10 у всех вариантов дробовика в корпусе, 1 у всего остального оружия | probably |
| `weapons.molotov.damage` | ThrowableItem.7 | 2500 | молотов 2500 < динамит 5000 < бомба 7500 | probably |
| `weapons.dynamite.damage` | ThrowableItem.7 | 5000 | то же | probably |
| `weapons.bomb.damage` | ThrowableItem.7 | 7500 | то же | probably |
| `weapons.molotov.radius` | ThrowableItem.6 | 5 | пара 5/6 = 2.5/5, 5/7.5, 7.5/10 — внутренний и внешний радиус | probably |
| `weapons.dynamite.radius` | ThrowableItem.6 | 7.5 | то же | probably |
| `weapons.bomb.radius` | ThrowableItem.6 | 10 | то же | probably |

`weapons.*` — по четыре записи на каждый из пяти видов оружия (урон,
магазин, запас, интервал); в таблице они сведены по атрибутам.

**Копии в атрибутах 88–99.** Блоки `88..91`, `92..95`, `96..99` повторяют
(урон, интервал, магазин, запас) из атрибутов 6, 15, 7, 8. Во всём корпусе
(429 `Gun`) урон 6 отличается от копий у 37 объектов — все это винтовка
ур. 1 из набора мультиплеера (6 = 2950, копии 2750): баланс правили только
в атрибуте 6. Интервал 15 отличается от копий у 134 объектов (у винтовок
игрока 15 = 0.75/0.675, копия 89 = 1.0). Записи списка используют 6, 15, 7,
8 и копий не меняют. Код копии читает: `0x00701690` переносит блок уровня в
базовые значения, когда оружие выдают сразу с уровнем (`0x0072033E`,
предположительно сетевая игра). Таблицы баланса ([balance.md](../balance.md))
меняют копии вместе с основным числом, пока они равны.
Атрибуты 53–87 — пять блоков по 7 для оружия в руках NPC, блок выбирает
ранг (`0x00701580`); в этот список не включены, в таблице «Оружие» есть.

В `globals_global` есть второй набор из 20 `Gun` с теми же именами (GUID
`64f7c858…`), он же лежит на картах мультиплеера; игрок на него не
ссылается. Оружие, разложенное в миссиях (`…/compoundstream`, хит-миссии),
— отдельные объекты со своими значениями; какие значения действуют после
подбора такого оружия, не проверялось.

### Здоровье (4) и экипаж (6)

| id | класс.атр | объекты | значения | доказательство | уверенность |
|---|---|---|---|---|---|
| `health.player.health` | StandardDamageComponent.0 | `Player` | 4500 | `CMD_SetInitialHealth` | имя |
| `health.carmine_soldiers.health` | StandardDamageComponent.0 | 200 `CommonNPC`, модели `crosato_NNNN_*` с 1800 | 1800 | имя атрибута; капо и солдаты Кармине (3500, 4250) не входят | имя |
| `health.tony_soldiers.health` | то же | 200, `trosato_*` с 2000 | 2000 | то же | имя |
| `health.granados_soldiers.health` | то же | 200, `granadosassoc*` | 2200 | то же | имя |
| `crew.corleone_associates.health` | то же | 200, `corleoneassociate_*` | 2600 | имя атрибута; что это охрана предприятий игрока — предположение | имя / probably |
| `crew.bullet_proof_vests.multiplier` | UpgradeData.14 | `Bullet Proof Vests` | 0.8 | единственное отличие объекта от 1.0, совпадает с названием бонуса | probably |
| `crew.armor_piercing_bullets.multiplier` | UpgradeData.16 | `Armor Piercing Bullets` | 1.25 | код: урон пуль (`0x00701180`) | код |
| `crew.ammo_holsters.multiplier` | UpgradeData.17 | `Ammo Holsters` | 1.5 | код: магазин (`0x00701360`) | код |
| `crew.brass_knuckles.multiplier` | UpgradeData.18 | `Brass Knuckles` | 1.25 | код: рукопашная (`0x00803B90`) | код |
| `crew.jail_break.multiplier` | UpgradeData.13 | `Jail Break` | 0.5 | код: время в тюрьме (`0x009AA540`) | код |

Общее у `UpgradeData`: атрибут 0 — имя, 3 — категория (4 — бонусы
криминальных колец, 2 и 1 — навыки), 4 — номер в списке (бонусы колец
идут подряд 50–57, у уровней одного навыка одинаков — это не цена), 5 —
уровень, атрибуты 12–62 — множители, равные 1.0 у всех улучшений, кроме
того, к которому множитель относится.

### Игрок (20)

| id | класс.атр | объект | значение | доказательство | уверенность |
|---|---|---|---|---|---|
| `player.carry_more_explosives.max_molotovs` | UpgradeData.21 | `Carry More Explosives` | 8 | у всех прочих улучшений 21/22/23 = 4/3/1, у этого 8/6/2; порядок как у ссылок игрока (119 молотов, 120 динамит, 121 бомба) | probably |
| `player.carry_more_explosives.max_dynamite` | UpgradeData.22 | то же | 6 | то же | probably |
| `player.carry_more_explosives.max_bombs` | UpgradeData.23 | то же | 2 | то же | probably |
| `player.health_regen_1.multiplier` | UpgradeData.31 | `Health Regen Level 1` | 1.25 | единственное отличие от 1.0, растёт с уровнем; меню навыков игры: «Recover health 25% faster» (атрибут 2 — ключ этой строки `8214343b`) | **проверено** |
| `player.health_regen_2.multiplier` | UpgradeData.31 | `Health Regen Level 2` | 1.5 | то же | probably |
| `player.quick_heal.multiplier` | UpgradeData.12 | `Quick Heal` | 0.5 | код: время в больнице (`0x009AA540`) | код |
| `player.heart_1.bonus` | UpgradeData.35 | `Heart Level 1` | 10 | **секунды жизни после ранения** (навык Survival: «Stay alive longer after being punched or gunned down. Gives a medic more time to make a revival»; атрибут 1 — имя `41330554` «Survival», 2 — описание `6e269595` «Extend survival by {n} seconds»); **игра**: 17 → «Extend survival by 17 seconds» | **проверено** |
| `player.heart_2.bonus` | UpgradeData.35 | `Heart Level 2` | 20 | то же, секунды | сильная (атрибут проверен) |
| `player.heart_3.bonus` | UpgradeData.35 | `Heart Level 3` | 30 | то же, секунды | сильная (атрибут проверен) |
| `player.heavy_hitter_1.multiplier` | UpgradeData.32 | `Heavy Hitter Level 1` | 1.25 | код (`0x00803B90`) | код |
| `player.heavy_hitter_2.multiplier` | UpgradeData.32 | `Heavy Hitter Level 2` | 1.5 | удары 375 / 600 / 975 вместо 250 / 400 / 650 (`game-bench.md` §106) | **проверено** |
| `player.handgun_accuracy_1…3.recovery` | UpgradeData.44 | `Handgun Specialization` | 2, 3, 5 | код: скорость, с которой сходится разброс (`0x00701850`) | код |
| `player.heavy_accuracy_1…3.recovery` | UpgradeData.51 | `Heavy Weapons Specialization` | 2, 3, 5 | то же, дробовик и автомат | код |
| `player.specialty_focus_1, 2.multiplier` | UpgradeData.24 | `Specialty Focus` | 0.75, 0.5 | код: время работы (`0x008DAB60`) | код |
| `player.health_pack.amount` | Item.4 | `Health Pack` | 500 | код (`0x007A4520`); при 1 200 игрок получил 1 200 (§106) | **проверено** |

### Экономика (этап 85)

Числа основаны на данных из `docs/formats/trb.md`, `docs/formats/score.md`,
опыт — `game-bench.md` §71.

| Записи | Где | В игре | Доказательство |
|---|---|---|---|
| `economy.venue_NNN.income` (41), `rackets.*`, `fronts.*` | `trb`, строки заведений | 190…2 625 в день | код; **проверено**: 550 → 5 000 |
| `economy.fronts.racket_share` | `trb` | 0,05 | код; сумма в игре сходится |
| `economy.guards.*`, `economy.rival_guards.*` | `trb`, строки семей | — | код; **проверено**: наём и содержание у игрока |
| `economy.rings.*.income_bonus`, `…guard_cost` | `trb`, строки колец | 2 у «Наркотиков», 0; 0,65 | код; **проверено**: добавка дохода |
| `economy.price.*` (31) | `score`, обе копии | 250…10 000 | код; **проверено**: Heart Level 1 |
| `economy.reward.*` (10) | `score`, обе копии | 1 500…50 000 | код и файлы, `cash` проверен в игре ([§109](game-bench.md)) |
| `economy.loss.*` | `score` | 250, 500, 0,5 | код |
| `economy.npc_cash.*` (18) | `NPC` 20–22, шесть групп | см. [вопрос](../kb/questions/npc-money-drop.md) | код; **проверено**: солдаты Кармине |
| `economy.reduced_law_costs.*` | `UpgradeData` 19, 20 | 0,5 | код: взятка; потери при аресте и гибели |
| `economy.banks.*` | `Bank` 0, 1 | 10 000, 5 000 | код: хранилище; пополнение |
| `world.rivals.*` | `trb`, строки семей | паузы 45…1 200 с, сила 0,85…2,3 | код; наибольшая пауза и время ответа **проверены** числами сохранения |

Доход и охрану сохранение возвращает прежними: новые числа видны в новой
игре. Цена — и в старом сохранении: тулкит делает величину постоянной
(`score.md` §4).

### Полиция (18)

Разбор — [police.md](police.md). Погоня: `Family` `miami_law`/`queens_law`/`cuban_law` атрибут 7 →
`ChaseConfigList` → четыре `ChaseConfig` с атрибутом 16 = 1, 2, 3, 4
(уровень). Значения у трёх городов одинаковы:

| уровень | 2, секунд | 3, машин | 7, меньше трафика | 8, флаги | 10, жар от | 11, жар до |
|---|---|---|---|---|---|---|
| 1 | 20 | 1 | 1 | 7 | — | 75 |
| 2 | 40 | 2 | 2 | 5 | 75 | 150 |
| 3 | 60 | 3 | 3 | 1 | 150 | 225 |
| 4 | 80 | 3 | 3 | — | 225 | 1000 |

Атрибут 9 — список машин (`VehicleList`, на уровне 4 добавлен
`police_wagon`), 12 — `Gun` полицейских в машинах (Майами и Нью-Йорк —
дробовик ур. 1, Куба — Томпсон ур. 1); GUID-значения в мастер не входят.

| id | класс.атр | объекты | значения | уверенность |
|---|---|---|---|---|
| `police.wanted_2.heat_threshold` | ChaseConfig.10 | уровень 2 трёх городов | 75 ×3 | код |
| `police.wanted_3.heat_threshold` | ChaseConfig.10 | уровень 3 | 150 ×3 | код |
| `police.wanted_4.heat_threshold` | ChaseConfig.10 | уровень 4 | 225 ×3 | код |
| `police.wanted_4.heat_max` | ChaseConfig.11 | уровень 4 | 1000 ×3 | код |
| `police.wanted_1…4.chase_time` | ChaseConfig.2 | уровни 1–4 | 20, 40, 60, 80 | в игре: уровень 1 |
| `police.wanted_1…4.cars` | ChaseConfig.3 | уровни 1–4 | 1, 2, 3, 3 | в игре: уровень 1 |
| `police.response_delay` | CrimeDefinitions.10 | три города | 20 с | в игре |
| `police.called_cars` | CrimeDefinitions.8 | три города | 3 | в игре |
| `police.bribe_time` | CrimeDefinitions.11 | три города | 180 с | в игре |
| `police.robbery_memory` | CrimeDefinitions.57 | три города | 60 с | в игре |
| `police.officers.health` | StandardDamageComponent.0 | 65 `CommonNPC`: `miami_police_*`, `nyc_police_*`, `cuban_police_sergeant_*` | 2200 ×65 | имя |
| `police.sergeants_swat.health` | StandardDamageComponent.0 | 30: `miami/nyc_seargent_*`, `miami/nyc_swat_*` | 2750 ×30 | имя |

Порог уровня записан дважды (атрибут 11 нижнего уровня и 10 верхнего);
мастеру стоит менять их вместе.

### Машины (42)

50 объектов `AICarBehavior` в `globals_global` — шаблоны машин (в каждом
пакеты `BaseVehicle`, `VehicleDamageComponent`, `WhiteboxCar`, аудио, и
пакеты физики, например `DefaultTransmission` (`e9613cc5`) с передаточными
числами 3.21/2.176/1.475/1.0).
`CrimeDefinitions` 15 каждого города указывает на полицейскую машину
(`police_miami`, `police_queens`, `jeep60_01`), `Family` 6 — на `thug60`,
`UpgradeData` `Armored Thug Car` 11 — на `thug60_armored`.

| id | класс.атр | модели | значения | уверенность |
|---|---|---|---|---|
| `vehicles.sedans.health` | StandardDamageComponent.0 | sedan50_01/02, sedan60_01/02/03, taxi, wagon60_01 | 15000 ×7 | имя |
| `vehicles.sports_cars.health` | то же | sportscar_01/02 | 12500 ×2 | имя |
| `vehicles.muscle_cars.health` | то же | muscle60_01/02/03 | 17500 ×4 | имя |
| `vehicles.vans.health` | то же | van60_01/02 | 20000 ×2 | имя |
| `vehicles.pickups.health` | то же | truck_pickup, truck_pickup_stepside, truck_flatbed | 25000 ×3 | имя |
| `vehicles.heavy_trucks.health` | то же | truck_heavy_racket, …_queens, truck_heavy_tow | 30000 ×3 | имя |
| `vehicles.family_cars.health` | то же | thug60 | 20000 ×7 | имя |
| `vehicles.armored_family_cars.health` | то же | thug60_armored | 22500 ×4 | имя |
| `vehicles.police_cars.health` | то же | police_miami, police_queens, jeep60_01 | 17500 ×10 | имя |
| `vehicles.police_wagons.health` | то же | police_wagon, truck_heavy_02_military | 27500 ×6 | имя |
| `vehicles.family_cars.damage_factor` | VehicleDamageComponent.14 | thug60 | 0.4 ×7 | probably |
| `vehicles.armored_family_cars.damage_factor` | VehicleDamageComponent.14 | thug60_armored | 0.1 ×4 | probably |

`VehicleDamageComponent` 14: 0.6 спорткары, 0.55 седаны, 0.5 джип,
0.4 машины семей и фургоны, 0.3 пикапы, 0.2 автозаки, 0.1 бронированная
машина семьи и тяжёлые грузовики — чем крепче машина, тем меньше; поэтому
«насколько сильно машина получает урон». Бензовоз `truck_heavy_fuel`
(15000, 0.1) в группы не включён.

**Физика (этап 89).** По три параметра на каждую из десяти групп выше
(`vehicles.<группа>.mass`, `.engine_torque`, `.gearing`):

| Параметр | класс.атр | значения по группам | уверенность |
|---|---|---|---|
| `mass`, кг | DefaultChassis.0 | 750 спорткары; 1500 седаны, muscle, машины семей и полиции; 2500 фургоны, пикапы, автозаки; 4500 тяжёлые грузовики | код и игра |
| `engine_torque` | DefaultEngine.4 | седаны 175 ×4, 200 ×2, 300; спорткары 250; muscle 400; фургоны и пикапы 225; грузовики 250; семьи, полиция, автозаки 300 | код и игра |
| `gearing` | DefaultTransmission.3 | 5.875 спорткары; 6.375 muscle; 7 остальные (`sedan60_03` 6.5); 8.25 фургоны и пикапы; 10 грузовики | код и игра |

Пакеты физики заполняют машину Havok (`hkpVehicleInstance`), имена полей —
из описаний классов Havok в exe; прочие атрибуты — в
`class_behavior.toml` и заметках классов базы знаний. Замер в игре —
`game-bench.md` §72: масса ×2 — разгон до 50 миль/ч 12,5 с вместо 6,7;
момент ×2 — 4,6 с; главная передача ×2 — предел скорости 38 миль/ч вместо
76. Предел скорости = обороты (`DefaultEngine.3`) / 60 · 2π · радиус колеса
(`DefaultWheels.0`) / (главная · четвёртая передача).

Плотности трафика в списке нет: число машин задают не
`TrafficManager.10`/`.11`, а районы `DemographicRegion` (около 107 объектов
в потоках районов города) — см. `kb/systems/vehicles.md`.

### Мир

| id | класс.атр | объект | значение | уверенность |
|---|---|---|---|---|
| `world.rosato_carmine.strength` | Family.8 | `rosato_carmine` | 1.0 | **код** `0x00800401`: урон пуль семьи по игроку |
| `world.rosato_tony.strength` | Family.8 | `rosato_tony` | 1.05 | **код** `0x00800401`: урон пуль семьи по игроку |
| `world.granados.strength` | Family.8 | `granados` | 1.1 | **код** `0x00800401`: урон пуль семьи по игроку |
| `world.mangano.strength` | Family.8 | `mangano` | 1.2 | **код** `0x00800401`: урон пуль семьи по игроку |
| `world.almeida.strength` | Family.8 | `almeida` | 1.4 | **код** `0x00800401`: урон пуль семьи по игроку |
| `world.draw_distance` | ZoneWorld.3 | один на игру | 1024.0 | **игра**: дальняя плоскость отсечения, `0x00422E80` ([game-bench.md](game-bench.md) §104) |
| `world.interact.payout_top`, `.payout_bottom` | F2FPressureSettings.51, 52 | 10 наборов давления | 1.6, 1.2 | **игра**: 16 и 12 вместе — выплата в 10 раз больше ([game-bench.md](game-bench.md) §108) |
| `world.interact.hold_pressure` | F2FPressureSettings.6 | те же | 0.025, у одного 0.1 | **игра**: 0.75 и 3 в секунду |
| `world.interact.punch_pressure` | F2FPressureSettings.1 | те же | 0.015, у одного 0.03 | **игра** (без правки): 250 урона — 3.75 |
| `world.interact.hold_min`, `.hold_max` | CombatBehavior.20, 21 | `00aec758…`, 1753 человека | 9, 14 | **игра**: при 25 и 25 держится 25 с |
| `world.interact.execute_health` | CombatBehavior.61 | 7 из 8 | 0.5 | **игра**: при 1 казнь с полным здоровьем |
| `world.interact.knees_hits`, `.choke_break` | Player.24, 33 | игрок | 4, 500 | **код**: `0x007B3F30`; [interactions.md](interactions.md) §2 |

**Бой** (этап 88, [combat-ai.md](combat-ai.md)) — 14 записей
`world.combat.*`; что из них проверено в игре, сказано в описании записи.

| id | класс.атр | значение | что это |
|---|---|---|---|
| `player_bullets` | Player.40 | 1 | множитель пуль игрока |
| `other_bullets` | Player.41 | 1 | множитель всех остальных пуль |
| `offscreen_bullets` | Player.42 | 0.7 | урон игроку от стрелка не на экране |
| `in_car_bullets` | Player.112 | 0.8 | урон от пуль в машине |
| `gunshot_heard` | NPCCombatConstants.0 | 75 | слышен громкий выстрел, м |
| `steps_heard` | NPCCombatConstants.10 | 12 | слышны громкие шаги, м |
| `reaction` | NPCCombatConstants.39 | 1 | наибольшая задержка реакции — половина числа, с |
| `gangster_anger` | NPCPersonality.3 | 85 | тревога, с которой бандит дерётся |
| `gangster_calm` | NPCPersonality.0 | 0.5 | сколько тревоги бандит теряет за секунду |
| `burst_pistol`, `burst_smg` | NPCCombatInitializer.21, 22 | 4, 20 | самая длинная очередь |
| `pause_pistol`, `pause_smg` | NPCCombatInitializer.17, 18 | 0.5 | пауза между очередями, с |
| `take_cover` | NPCActionOption.5 | 80 и 56.3 | вес правил «в укрытие» |

Меткость людей — разброс оружия по рангу — правится в таблицах баланса, а не
здесь ([balance.md](../balance.md)).

У всех прочих 23 семей атрибут 8 = 1.0; у пяти соперников он растёт по
ходу сюжета, а атрибут 23 одновременно падает (60, 50, 40, 30, 20). Что
именно умножается — неизвестно.

Для света добавлено шесть параметров `world.<город>.shadow_density` и
`world.<город>.diffuse_wrap` (`cuba`, `miami`, `queens`). Это атрибуты
0 и 1 `LightingTODMessage` местной группы `gf2/<город>/local`.
Ключи выбраны по классу и отсортированы по часам, минутам и секундам
`TODMessage`. В каждом городе можно задать по отдельности значения для
04:03, 06:03, 12:03, 18:03 и 21:03. Плотность определяет долю затемнения
прямого света, обёртка — добавку к `n·l`. Между ключами значения меняются
плавно ([рендер](renderer.md) §10.2, §10.9). Правки этих ключей проверены
на данных, в игре измерены исходные значения Гаваны.

## 3. Что осталось неизвестным

- **Доходы, цены, взятки** — найдены (этап 85) в ресурсах `trb` и `score` и
  входят в список: `docs/formats/trb.md`, `docs/formats/score.md`. Можно менять и
  денежные награды в действиях `score` (§3 описания формата).
- **Деньги с убитых NPC** — атрибуты `NPC` 20–22, а не 25/26 (те — здоровье
  аптечки); в списке — шесть групп `economy.npc_cash.*`.
- **Наличные на месте**: `Item` «Cash» атрибут 4 (100…4000) — вероятно, суммы
  подбираемых денег; объекты почти все в локальных потоках заведений; «Health Pack» 4
  (500, в мультиплеере 1500) — сколько лечит; аптечка в списке есть. Суммы денег
  не включены: по одному объекту на заведение.
- **Остальные навыки** (разобраны на этапе 90, [money-and-skills.md](money-and-skills.md)
  §3; в списке — 24, 44, 51): Handgun/Heavy Weapons Specialization (44 = 2/3/5 и
  47 = 0.9/0.8/0.7; 51 = 2/3/5 и 54 = 0.925/0.85/0.75), Marksman (45, 46 =
  0.6; 52, 53 = 0.75), Combat Reflexes (26, 33 = 1.25/1.5; 34 = 5/6),
  Ready Weapon (36–41 = 1.5), Extortion (30 = 30), Dangerous Appearance
  (25 = 0.5), Specialty Focus (24 = 0.75/0.5), Vice Grip (28 = 0.5). Не
  включены: 47 и 54 идут в паре с 44 и 51, у 36–41 одно число на шесть
  атрибутов, смысл 25, 28, 45 и 52 не ясен.
- **Полиция** — разобрана (этап 87): [police.md](police.md). В список входят
  только проверенные в игре параметры; манёвры `ChaseManager` и расстояния
  заслонов не включены.
- **ИИ** — разобран (этап 88): [combat-ai.md](combat-ai.md). В список входят
  числа, которые действуют сразу на всех; веса отдельных правил, стимулы и
  `TargetingWeights` (прицел игрока) не включены.
- **Семьи** — разобраны (этап 86): [families.md](families.md). Атрибуты 18–21 —
  сроки людей чести: больница, тюрьма, после боя на точке, дома. Они и сила
  семьи правятся в таблице «Семьи» ([balance.md](../balance.md)); паузы между
  ходами — ещё и здесь, `world.rivals.*`.
- ~~**Машины**: скорость и масса~~ — разобрано на этапе 89, см. §2
  «Машины». Открыты атрибуты 11–25 `WheeledVehicle`.
- **metamodel и variabledictionary**: `CMD_SetInitialHealth` в metamodel
  задаёт здоровье разрушаемых частей конкретных моделей (бочки, окна) —
  для общего мастера не подходит; `variabledictionary` (26 ресурсов)
  хранит флаги сюжета и обучения (`global_tutorial_*`, `autosave_*`,
  `*_compound`), не параметры. Записей этих источников в списке нет.
- **Проверка в игре** (третья волна, `game-bench.md` §31): урон, магазин и
  запас оружия (`Gun` 6, 7, 8), Heart (`UpgradeData` 35 — секунды, а не
  проценты здоровья; подпись исправлена) и Health Regen (31) — проверены.
  Описание навыка в меню игры подставляет значение атрибута в строку,
  на которую указывает атрибут 2 `UpgradeData` («Extend survival by {n}
  seconds», «Recover health {n}% faster»): так проверяются и остальные
  навыки. **Не проверены**: `Family` 8 (сила семьи — ни в одном экране
  после старта `-stream` не видна; в данных она растёт по ходу сюжета)
  и `Reduced Law Costs` 19/20 (по коду — цена взятки и потери при аресте и
  гибели; кто выдаёт этот объект, не найдено).