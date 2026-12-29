---
type: question
status: partial
confidence: exe
editions: ["1.0.789.0"]
stages: [91]
sources: ["docs/analysis/interactions.md §3", "docs/analysis/game-bench.md §108"]
tags: [question, pressure]
updated: 2026-12-29
---
# Когда приём перестаёт давить

По коду приём подряд давит не дольше числа набора ([F2FPressureSettings](../classes/F2FPressureSettings.md) 40–43 и 46: 3–6 с), потом пауза `Player` 79 — 7,5 с (`0x007D5D10`, вызов в `0x007D5E70`). В игре удержание торговца давило 24 с без перерыва, хотя его предел — 6 с.

## Что неизвестно

- При каком условии предел действует.
- Какой приём стоит за битом 9 слова игрока `+0x249C` (атрибут 40).

## Следующий шаг

На стенде держать торговца и читать `+0x249C` и `+0x2108` игрока каждую секунду, потом то же с угрозой в захвате и с грилем.

## Связанное

- [Взаимодействия](../../analysis/interactions.md) §3
- [Адреса](../exe/interactions.md)
