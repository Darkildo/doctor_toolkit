---
type: research
status: partial
confidence: exe
editions: ["1.0.789.0"]
stages: [95]
sources: ["docs/formats/vfx.md", "docs/formats/resource-types.md §14", "docs/analysis/renderer.md §10.2"]
tags: [research, effects]
updated: 2026-12-29
---
# Этап 95: Эффекты

- Состояние: разобраны вибрация, цвета бликов, ссылка на звук и путь ключей освещения.
- Целевое издание: только PC 1.0.789.0.

## Что выяснено

- [Эффекты](../../formats/vfx.md) содержат ссылку на эмиттер в `snd`, цвет в `flc` и два цвета в `flr`. Ключи всех 716 звуков найдены в банках.
- [Вибрация](../../formats/resource-types.md) §14 передаётся через XInput.
- Для трёх городов добавлены параметры плотности тени и обёртки света. [Сверка с прежними прогонами](../../analysis/game-bench.md) §111.

## Открытые вопросы этапа

- [Оставшиеся поля `vfx`](../questions/resource-format-vfx.md)
- [Вибрация `shk`](../questions/resource-format-shk.md) — решён
- [Поля освещения и тень в сумерки](../questions/lighting-tod-message-attrs.md) — решён

## Правила этапа

Этап обязан обновить базу знаний: вопросы получают новый статус, появляются новые заметки, у каждого утверждения есть источник. См. [как обновлять базу](../README.md) и [карту исследований](../maps/research.md).
