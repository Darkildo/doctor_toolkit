---
type: question
status: known
confidence: bench
editions: ["1.0.789.0"]
stages: [72, 75, 90]
sources: ["docs/analysis/money-and-skills.md §4", "docs/analysis/game-bench.md §106", "docs/analysis/handing-out.md §3", "docs/analysis/game-bench.md §39"]
tags: [question, items, economy]
updated: 2026-12-29
---
# `Item`: суммы подбираемых денег и лечение аптечки

`Item.4` — количество (`0x007A4520`).

- **Аптечка** (вид 29): здоровье растёт на `Item.4`, не выше предела. В одиночной игре 500, на сетевых картах 1 500; у игрока 4 500. На стенде раненый игрок получил 500, с правкой 1 200 — 1 200. Правится параметром `player.health_pack.amount`.
- **«Cash»** (вид 28): сумма идёт семье в книгу 4. Рассыпанные деньги — 100, сумки миссий — 1 000, сейфы — 1 000–4 000 по городу. На стенде +100.
- При полном здоровье аптечка лечит раненого члена команды либо не берётся (по коду).

От сложности числа не зависят: настройки сложности в игре нет — ни в текстах, ни в exe.

## Связанное

- [Класс `Item`](../classes/Item.md)
- [Деньги и навыки](../../analysis/money-and-skills.md) §4
- [Выдача предметов, денег и улучшений: адреса](../exe/items-and-money.md)
- [Опыт на стенде](../experiments/money-and-skills-on-bench.md), [прежний опыт](../experiments/trader-handing-out.md)
