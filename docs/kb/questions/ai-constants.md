---
type: question
status: known
confidence: exe
editions: ["1.0.789.0"]
stages: [72, 88]
sources: ["docs/analysis/combat-ai.md", "data/gf2/class_behavior.toml", "docs/analysis/game-bench.md §103"]
tags: [question, ai]
updated: 2026-12-29
---
# Параметры ИИ: `GlobalAIValueTuner`, `NPCCombatConstants`, `TargetingWeights`

**Ответ: известно.** Прочитано в коде.

- [GlobalAIValueTuner](../classes/GlobalAIValueTuner.md): 0 — как быстро мотивы возвращаются к начальным (0,5 в секунду, `0x0077D700`), 1 — множитель изменения мотивов в секунду.
- [NPCCombatConstants](../classes/NPCCombatConstants.md): слух — по два радиуса на вид звука (`0x00713200`) и срок памяти о нём; 39 — задержка реакции.
- [TargetingWeights](../classes/TargetingWeights.md): выбор цели **игроком**, а не ИИ: конус, расстояние и вес вида, положения и вооружённости человека (`0x0081A0D0`, `0x0081B900`).

ИИ людей решает по другим классам: [NPCActionOption](../classes/NPCActionOption.md), [NPCPersonality](../classes/NPCPersonality.md), [Stim](../classes/Stim.md).

## Осталось неизвестным

Что за звуки видов 3, 4 и 7–11 и кто читает атрибуты 40 и 41 у `NPCCombatConstants`.

## Связанное

- [Бой и ИИ людей](../../analysis/combat-ai.md) §1–§4
- [Адреса боя и ИИ](../exe/combat-ai.md)
- [ИИ: бой, укрытия, навигация](../systems/ai.md)
- [Этап 88](../research/stage-88.md)
