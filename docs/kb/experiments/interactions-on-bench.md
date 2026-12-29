---
type: experiment
status: known
confidence: bench
editions: ["1.0.789.0"]
stages: [91]
sources: ["docs/analysis/game-bench.md §108", "docs/analysis/interactions.md"]
tags: [bench, grab, pressure, execution, tunables]
updated: 2026-12-29
---
# Запугивание, захват и казнь на стенде (этап 91)

Нью-Йорк, старт у аэропорта. В 2,5 м от игрока стоит одна копия торговца или солдата; игрок бьёт, держит, говорит. Давление и биты читались из памяти.

| Что меняли | Без правки | С правкой |
|---|---|---|
| [PressureComponent](../classes/PressureComponent.md) 0: набор со слабым местом «захват» | держать — 0,75 в секунду | 3 в секунду, слабое место найдено, +25 % |
| [F2FPressureSettings](../classes/F2FPressureSettings.md) 51 и 52: × 10 | $1600 | $16000 |
| [ChangePressure](../classes/ChangePressure.md): полоса 40–80, давление 60 | отказ | согласие с первого разговора |
| полоса 3–6, держать до 12 | — | отказ, у заведения бит 25 |
| [CombatBehavior](../classes/CombatBehavior.md) 20 и 21: 9 и 14 → 25 и 25 | держится 13,2 и 13,9 с | 25,4 и 25,5 с |
| [CombatBehavior](../classes/CombatBehavior.md) 17 и 18: → 20 | 13,2 и 13,9 с | 10,4 с: не действует |
| [CombatBehavior](../classes/CombatBehavior.md) 61: 0,5 → 1 | целого не казнить | казнён с полным здоровьем |
| то же и бит 0x40 в `NPC` 9 | — | казни нет |

- **`ChangePressure` без границ** обнуляет полосу: хозяин отказывает.
- **Номер заведения** — из `NPCRequester` 0. Только с `NPC` 17 выплата $0.
- **`iMsgRevealRandomIntel`** из консоли открывает подсказку о человеке чести.

## Подробнее

- [Взаимодействия](../../analysis/interactions.md), [стенд](../../analysis/game-bench.md) §108
- [Адреса](../exe/interactions.md)
