---
type: experiment
status: known
confidence: bench
editions: ["1.0.789.0"]
stages: [90]
sources: ["docs/analysis/game-bench.md §106", "docs/analysis/money-and-skills.md"]
tags: [bench, money, upgrades, items, simgroup]
updated: 2026-12-29
---
# Деньги, навыки и аптечка на стенде (этап 90)

Нью-Йорк, `-stream gf2 queens`. Свои объекты в корне города, свои действия на месте трёх событий [`score`](../resources/score.md), кольцо 4 отдано игроку.

| Что меняли | Без правки | С правкой |
|---|---|---|
| проверка «цена 700» | — | 0 и 699 — «нет», 700 и 5 000 — «да» |
| порог `TestScore` 4 300 (при цене 700) | — | 4 999 — «нет», 5 000 — «да» |
| событие счёта «`MONEY` −700» | — | деньги **прибавились**: 700 → 1 400 |
| [MoneyAdaptor](../classes/MoneyAdaptor.md) −700 | — | 5 000 → 4 300; при отрицательной сумме книг 700 → 2 000 |
| бонус кольца 4 — `Heavy Hitter Level 2` | удары 250 / 400 / 650 | 375 / 600 / 975 |
| событие «цена Survival = 0», денег 500 | $1,000, «Not enough cash» | $0, куплен |
| `Item.4` аптечки 1 200 | +500 (дважды) | +1 200 (6 раз из 7) |

- **Полночь:** 10 000 → 7 650 при чистом доходе −2 350; 800 → 0, уволены 4 охранника из 40.
- **Сообщения игры:** `dev_miami_cash` даёт 20 000, `dev_cuba_cash` — 342 000.
- Седьмая аптечка дала на вид +500: вероятно, в тот же миг пуля сняла 700.
- `EntityDamageDealer` и `TriggerHurt` видов 3 и 5 игрока не ранили.

Не проверено: навыки, кроме рукопашной, в действии; потеря при гибели; взятка с `Reduced Law Costs`.

## Подробнее

- [Стенд](../../analysis/game-bench.md) §106
- [Деньги и навыки](../../analysis/money-and-skills.md)
- [Экономика](../systems/economy.md), [навыки](../systems/upgrades.md)
