---
type: research
status: known
confidence: bench
editions: ["1.0.789.0"]
stages: [85]
sources: ["docs/formats/trb.md", "docs/formats/score.md", "docs/formats/bricknmortarres.md §4.1", "docs/analysis/game-bench.md §71"]
tags: [research, economy]
updated: 2026-12-24
---
# Этап 85: Экономика

- Состояние: сделано 2026-12-24.
- Целевое издание: только PC 1.0.789.0.

## Что выяснено

- Доход и охрана заведений, цена охраны, бонусы колец, темп семей — ресурс [`trb`](../resources/trb.md); цены навыков, лицензий и взяток, потери при аресте и гибели — [`score`](../resources/score.md); деньги с убитых — `NPC` 19–22. В коде игры этих чисел нет.
- Доход, цена навыка, цена охраны, добавка кольца, деньги с убитого, новое заведение в кольце и на «Взгляде дона» проверены в игре: [опыт](../experiments/economy-income-and-price.md).
- Тулкит: чтение и запись `trb`, значения `score`, 119 параметров, `venue economy` и `set_venue_economy`.

## Вопросы этапа

- [Где хранятся доходы предприятий и рэкета, цены улучшений, взятки](../questions/economy-income-and-prices.md) — решён
- [Деньги с убитых NPC](../questions/npc-money-drop.md) — решён
- [Что умножает `Reduced Law Costs`](../questions/reduced-law-costs.md) — решён по коду
- [Формат ресурса `bricknmortarres`](../questions/resource-format-bricknmortarres.md) — решён раньше
- [Новое заведение: что можно данными](../questions/new-venue-by-hand.md) — открыт захват руками

## Подробнее

- [Карта исследований](../maps/research.md)
- [Как обновлять базу](../README.md)
