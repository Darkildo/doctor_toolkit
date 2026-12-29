---
type: question
status: known
confidence: exe
editions: ["1.0.789.0"]
stages: [72, 85, 90]
sources: ["godfather2.exe 0x0072F370, 0x007E7780, 0x009AD1A0", "docs/formats/score.md"]
tags: [question, economy, upgrades]
updated: 2026-12-29
---
# Какой бонус даёт `Reduced Law Costs` и что он умножает

По коду `UpgradeData` 19 и 20 — два множителя игрока:

- 19 (`player+0x2138`) — цена взятки полицейскому (`0x0072F370`);
- 20 (`player+0x216C`) — деньги, потерянные при аресте и гибели (`0x007E7780`).

Оба 0,5. По атрибуту 3 (категория 4) это бонус криминального кольца, но в строках колец [`trb`](../resources/trb.md) его нет. Кто выдаёт этот объект игроку, в данных не найдено; возможно, никто (догадка).

## Связанное

- [Экономика: деньги, заведения, награды](../systems/economy.md)
- [Навыки и улучшения](../systems/upgrades.md)
- [Класс `UpgradeData`](../classes/UpgradeData.md)
- [Этап 90: Навыки и улучшения](../research/stage-90.md)
- [docs/analysis/tunables.md](../../analysis/tunables.md) §3
