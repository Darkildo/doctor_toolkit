---
type: question
status: known
confidence: bench
editions: ["1.0.789.0"]
stages: [75, 90]
sources: ["docs/analysis/money-and-skills.md §3.3", "docs/analysis/game-bench.md §106", "docs/formats/trb.md §3", "godfather2.exe 0x008C2F80, 0x0089C4D0, 0x0089F160"]
tags: [question, upgrades, simgroup]
updated: 2026-12-29
---
# Чем выдать навык `UpgradeData` в одиночной игре

Данными, двумя способами; оба проверены на стенде:

- **Кольцо.** В строке кольца [`trb`](../resources/trb.md) (`+0x4C`) — SDBM имени любого `UpgradeData`, не только бонуса кольца. Пока кольцо собрано, навык есть у игрока и членов семьи (`0x008C2F80`; снимает `0x008C3240`). Кольцо 4 с `Heavy Hitter Level 2` подняло удары с 250 / 400 / 650 до 375 / 600 / 975.
- **Даром в меню.** Событие [`score`](../resources/score.md), которое присваивает 0 величине `SCORE_UPGRADE_COST_…`; запускает его [ExecuteScoreEvent](../classes/ExecuteScoreEvent.md) по сообщению. В меню стало «Cost: $0», навык куплен при 500 долларах.

Сообщения «дать навык» нет, у Lua такой функции нет. [DonControlGadget](../classes/DonControlGadget.md) в одиночной игре не сработает: захват начинается только в сетевой, а навык получают другие игроки стороны (по коду). Из своего модуля — `0x007A6390(игрок, номер)`; на стенде не вызывалась.

Уровень оружия — другое «улучшение»: `GiveItemRelay` с флагом 4 ([оружие](../systems/weapons.md)).

## Связанное

- [Навыки и улучшения](../systems/upgrades.md)
- [Деньги и навыки](../../analysis/money-and-skills.md) §3
- [Класс `TestUpgrade`](../classes/TestUpgrade.md) видит только бонусы колец
- [Опыт на стенде](../experiments/money-and-skills-on-bench.md)
- [Этап 75](../research/stage-75.md), [этап 90](../research/stage-90.md)
