---
type: system
status: partial
confidence: bench
editions: ["1.0.789.0"]
stages: [72, 23, 45, 75, 85, 90]
sources: ["docs/analysis/money-and-skills.md §3", "docs/analysis/game-bench.md §106, §120", "docs/formats/score.md §3", "docs/formats/trb.md §3", "docs/analysis/tunables.md §2 «Здоровье и экипаж», «Игрок», «Экономика», §3", "docs/analysis/game-bench.md §20.2, §31.3", "docs/analysis/handing-out.md §5"]
tags: [upgrades, skills, upgradedata, tunables, bench]
updated: 2026-12-30
---
# Навыки и улучшения

Навыки игрока и членов семьи и бонусы криминальных колец — объекты SimGroup класса [UpgradeData](../classes/UpgradeData.md) в `gf2/globals_global`.

## Что известно

- Общие атрибуты: 0 — имя (`Heart Level 1`, …), 1 и 2 — ключи строк имени и описания (у Survival: `41330554` и `6e269595` «Extend survival by {n} seconds»), 3 — кому (0 — только игроку, 1 — только членам семьи, 2 — обоим, 4 — бонус криминального кольца), 4 — номер в списке (бонусы колец идут подряд 50–57; это не цена), 5 — уровень.
- Атрибуты 12–62 задают множители, прибавки, пределы и ссылки. Учитываются только заданные значения. Например, Extortion прибавляет 30 с к исходным 15 с показа отметки, Ready Weapon меняет шесть множителей с 1 на 1,5. [Измерения полей игрока](../../analysis/game-bench.md) §120.
- Меню навыков игры подставляет значение атрибута в строку описания (атрибут 2) — так проверяются подписи.
- Проверено в игре: `Heart Level 1/2/3` — атрибут 35 = 10, 20, 30 — секунды жизни после ранения (навык Survival), а не проценты здоровья: при 17 меню показывает «Extend survival by 17 seconds». `Health Regen Level 1` — атрибут 31 = 1.25 — «Recover health 25% faster» (уровень 2 — 1.5).
- По коду: `Quick Heal` 12 = 0.5 — время в больнице; `Jail Break` 13 = 0.5 — время в тюрьме; `Heavy Hitter Level 1/2` 32 = 1.25/1.5 — рукопашная (проверено в игре); `Carry More Explosives` 21/22/23 = 8/6/2 (молотов, динамит, бомба; у прочих улучшений 4/3/1).
- Бонусы колец (код): `Bullet Proof Vests` 14 = 0.8 — весь урон, кроме кулаков, `Armor Piercing Bullets` 16 = 1.25 — пули, `Ammo Holsters` 17 = 1.5 — магазин, `Brass Knuckles` 18 = 1.25 — рукопашная. Какой объект даёт кольцо — хэш `+0x4C` его строки в [`trb`](../resources/trb.md).
- `Reduced Law Costs` 19 и 20 = 0.5 — цена взятки и потери при аресте и гибели. [Выдача через кольцо и оплата взятки](../questions/reduced-law-costs.md) проверены на стенде, в исходном `trb` такой награды нет.
- **Цена** навыка — величина `SCORE_UPGRADE_COST_*` ресурса [`score`](../resources/score.md), её хэш — атрибут 6 `UpgradeData`. Проверено в игре: Survival за 17 вместо 1000 — и в меню, и при покупке.
- `Armored Thug Car` — атрибут 11 указывает на машину `thug60_armored` (см. [транспорт](vehicles.md)).
- Путь к меню на стенде: `live money --add 500000`, Tab (Don's View) → Family Tree → член семьи → Upgrade.

- Список улучшений семьи — номера в `семья+0x124` (число `+0x128`); его проверяет [TestUpgrade](../classes/TestUpgrade.md) (`0x009B8E80`). Навыки игрока и членов семьи — такой же список в их компоненте; номер — SDBM имени.
- **Выдать навык** в одиночной игре: любой навык — бонусом кольца в [`trb`](../resources/trb.md) или даром в меню, событием `score` «цена 0» (оба проверены, [ответ](../questions/upgrade-grant-single-player.md)). `0x007A6390` зовут только сетевой запрос и `DonControlGadget`.
- «Улучшение оружия» — другое: оружие уровнем выше выдаётся `GiveItemRelay` с флагом 4 (см. [оружие](weapons.md)).

## Что неизвестно

- [Остальные навыки](../questions/upgrade-remaining-skills.md): смысл большинства прочитан в коде ([таблица](../../analysis/money-and-skills.md) §3.1); множители 45, 52 и 59 управляют масштабом метки прицела. Первый проверен с пистолетом (§141.3), остальные два — только по коду. [Длительность удержания с Vice Grip и поля игрока](../../analysis/game-bench.md) §120 и §141.1 проверены на стенде.
- Кто выдаёт `Reduced Law Costs`: в строках колец `trb` его нет.

## Подробнее

- [Параметры игры](../../analysis/tunables.md) §2, §3
- [Стенд проверки в игре](../../analysis/game-bench.md) §31.3
- [Выдача из логики: улучшения](../../analysis/handing-out.md) §5
- Связанные заметки: [команда игрока](crew.md), [параметры](parameters.md)
