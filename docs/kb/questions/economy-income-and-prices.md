---
type: question
status: known
confidence: bench
editions: ["1.0.789.0"]
stages: [72, 85]
sources: ["docs/formats/trb.md", "docs/formats/score.md", "docs/analysis/game-bench.md §71", "crates/doctor-toolkit/tests/corpus.rs"]
tags: [question, economy]
updated: 2026-12-24
---
# Где хранятся доходы предприятий и рэкета, цены улучшений, взятки

Ответ: всё лежит в данных `gf2/globals_global`, код эти числа только читает.

| Число | Где | Чем подтверждено |
|---|---|---|
| доход заведения в день | ресурс [`trb`](../resources/trb.md), строка заведения | игра: 550 → 5000, начислено в полночь |
| цена найма и содержания охранника | `trb`, строка семьи | игра |
| доля дохода рэкета у прочих заведений (5 %) | `trb`, `+0x10` | код и сумма в игре |
| бонусы криминальных колец | `trb`, строка кольца | игра — добавка к доходу; остальное — код |
| цена навыка, лицензии, взятки | ресурс [`score`](../resources/score.md), величина | игра — цена навыка; остальное — код |
| потери при аресте и гибели | `score` | код |

Раскладка — [trb.md](../../formats/trb.md), [score.md](../../formats/score.md). Опыт — [доход и цена в игре](../experiments/economy-income-and-price.md).

Прежнее предположение «в Lua или в коде» неверно: `bricknmortarres` дохода не хранит, скрипты Lua цен не задают.

## Связанное

- [Экономика: деньги, заведения, награды](../systems/economy.md)
- [Новое заведение: что можно данными](new-venue-by-hand.md)
- [Класс `Building`](../classes/Building.md)
- [Класс `JobReward`](../classes/JobReward.md)
- [Тип ресурса `bricknmortarres`](../resources/bricknmortarres.md)
- [docs/analysis/tunables.md](../../analysis/tunables.md) §3
