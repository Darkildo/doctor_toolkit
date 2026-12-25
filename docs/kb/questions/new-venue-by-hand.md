---
type: question
status: known
confidence: bench
editions: ["1.0.789.0"]
stages: [85]
sources: ["docs/formats/bricknmortarres.md §4", "docs/formats/trb.md", "docs/analysis/game-bench.md §71, §80", "crates/doctor-toolkit/src/level/new_venue/mod.rs"]
tags: [question, economy, buildings]
updated: 2026-12-25
---
# Новое заведение: что можно данными, а что только кодом

**Ответ.** Заведение целиком делается данными: `venue create` (в окне — мастер New venue, в MCP — `create_venue`) копирует заведение игры на новое место. [В игре проверено](../experiments/new-venue-and-district.md): хозяина запугали кулаками, разговор передал заведение, в полночь пришёл доход, «Взгляд дона» показывает название и кольцо.

Для захвата руками не хватало только хозяина: своего `CommonNPC` с `NPC` 17 = номер заведения, своего `SimNpc` на него и [SpecificNpcRequester](../classes/SpecificNpcRequester.md), который зовёт этого `SimNpc` и несёт тот же номер. Разговор хозяина общий, номера в нём нет: переменные диалога заполняет код по номеру из NPC.

Образцом может быть не всякое заведение: у части хозяин или логика лежат в потоках района, и копия была бы неполной. `venue patterns` называет причину.

Кодом — только новые правила (другое условие кольца, начисление не раз в день): перехват через [платформу](../engine/native-mods.md); не делали. Подробно — [bricknmortarres.md](../../formats/bricknmortarres.md) §4.

## Связанное

- [Экономика](../systems/economy.md)
- [Тип ресурса `bricknmortarres`](../resources/bricknmortarres.md)
- [Где хранятся доходы и цены](economy-income-and-prices.md)
