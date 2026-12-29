---
type: system
status: partial
confidence: bench
editions: ["1.0.789.0"]
stages: [72, 73, 23, 48, 60, 63, 85, 86]
sources: ["docs/analysis/families.md", "docs/analysis/game-bench.md §102", "docs/formats/trb.md §4, §10", "docs/analysis/tunables.md §1, §2 «Мир», «Полиция», §3", "docs/analysis/live-link.md §13.4", "docs/analysis/queens.md §4, §8", "data/gf2/enums.toml", "data/gf2/attr_types.toml", "docs/analysis/game-bench.md §53", "docs/formats/bricknmortarres.md"]
tags: [families, war, family, simgroup, tunables]
updated: 2026-12-29
---
# Семьи и война семей

Семья — объект SimGroup класса [Family](../classes/Family.md) в `gf2/globals_global`. Групп 28: игрок (`corleone`), пять соперников и прочие, включая «семьи закона» городов (список — [`family`](../enums/family.md)). Ходят только пять соперников: у них есть строка в [`trb`](../resources/trb.md). Полный разбор — [families.md](../../analysis/families.md).

## Что известно

- **Когда.** Семья ходит сама, когда с прошлого хода прошла наибольшая пауза (600–1200 с), или в ответ, спустя время ответа после конца боя за её точку либо после подрыва ([таймеры](../questions/family-turn-timers.md)).
- **Куда.** Очки считаются для каждого чужого заведения типов 0 и 1; берётся лучшее, случайности нет. Весят доход, разница сил, кольцо, вендетта, соседи, город игрока и слабая охрана.
- **Бой без игрока.** Раунд раз в 30 секунд, проигравший теряет человека. Сильная сторона выигрывает чаще, чем по отношению сил. Рядом с игроком боем управляют люди в мире.
- **Подрыв** решается сразу; заведение горит, тлеет 300 с, чинится 420 с.
- **Охрана.** Соперники ставят столько людей, сколько содержат на доход.
- **Люди чести.** Больница, тюрьма, время на точке — атрибуты `Family` 18–21. Насовсем человека убивает только способ из его [HitMission](../classes/HitMission.md). Уничтожает семью сообщение `Kill_…_Family`: её заведения по кругу достаются остальным, в том числе игроку.
- **Управление.** [ChangeFamilySettings](../classes/ChangeFamilySettings.md) скрывает семью, запрещает ей ходы и заставляет напасть; [ChangePersistentBuildingSettings](../classes/ChangePersistentBuildingSettings.md) выводит заведение из войны; [ChangeCitySettings](../classes/ChangeCitySettings.md) закрывает город.
- **Числа** — таблица «Семьи» в [балансе](../../balance.md): паузы, сила, охрана, больница, тюрьма. Паузы хранит сохранение, и его числа важнее.
- **Пули.** Атрибут 8 `Family` — множитель урона по игроку и его людям ([вопрос](../questions/family-strength.md)).
- **Хэш семьи** `sdbm(lower(имя))` лежит в 15 атрибутах: `Sentient` 2, `GenomeFilter` 3 и 4, `Building` 4, `ChangeFamilySettings` 0, `ChaseConfig` 0, `WhiteboxCar` 58 и других.
- **Здоровье рядовых:** Кармине 1800, Тони 2000, Гранадос 2200; солдаты и капо Кармине — 4250 и 3500.
- **Захват заведения:** `Building.25` — сообщение, которое здание шлёт, когда переходит к игроку; своё сообщение у точки семьи работает (стенд §53).
- **Погоня** `ChaseConfig` с семьёй Кармине запускается своим сообщением и вне задания, но машины появляются пустыми (стенд §53).
- **Укрепление в мире:** поток `homer/high/compoundstream` (Тони, заведение 51), бойцы появляются фазами по `TriggerBox` и `TestBuildingOwnership`.

## Что неизвестно

- Смысл битов 0–3 и 12 флагов семьи и атрибутов 5, 9, 17, 23, 24–26 `Family`.
- Новая семья в новом городе в игре не проверялась.

## Подробнее

- [Адреса](../exe/family-war.md), [люди и вендетта](../exe/family-members.md), [деньги](../exe/family-money.md)
- [Опыт на стенде](../experiments/family-moves.md)
- [Параметры игры](../../analysis/tunables.md) §1, §2 «Мир», §3
- [Нью-Йорк: устройство карты](../../analysis/queens.md) §4, §8
- Связанные заметки: [команда игрока](crew.md), [параметры](parameters.md), [экономика](economy.md), [полиция](police.md)
