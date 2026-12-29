---
type: question
status: known
confidence: bench
editions: ["1.0.789.0"]
stages: [75, 90]
sources: ["docs/analysis/money-and-skills.md §2", "docs/analysis/game-bench.md §106", "docs/analysis/handing-out.md §4"]
tags: [question, economy, simgroup]
updated: 2026-12-29
---
# Как из логики проверить, хватает ли игроку денег

В два шага, простыми сообщениями, без игрока в данных:

1. [ExecuteScoreEvent](../classes/ExecuteScoreEvent.md) запускает событие документа [`score`](../resources/score.md): «величина := `MONEY`», «величина += −цена».
2. [TestScore](../classes/TestScore.md) сравнивает величину с числом (атрибут 1, по умолчанию 0; атрибут 2 = 6 — «не меньше») и шлёт «да» или «нет».

На стенде при цене 700: 0 и 699 — «нет», 700 и 5 000 — «да». Порог в самом `TestScore` тоже работает: 4 999 — «нет», 5 000 — «да».

Списать деньги событием счёта нельзя: отрицательная прибавка к `MONEY` деньги **прибавляет** (700 → 1 400). Списывает [MoneyAdaptor](../classes/MoneyAdaptor.md), но не больше суммы книг семьи за всё время: если она отрицательна, он тоже прибавит (700 → 2 000).

`StatAdaptor` и `ThresholdTrackingEventTransmitter` — сетевая игра, для проверки не нужны.

## Связанное

- [Деньги и навыки](../../analysis/money-and-skills.md) §2
- [Экономика: деньги, заведения, награды](../systems/economy.md)
- [Опыт на стенде](../experiments/money-and-skills-on-bench.md)
- [Этап 75](../research/stage-75.md), [этап 90](../research/stage-90.md)
