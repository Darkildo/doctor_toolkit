---
type: question
status: partial
confidence: exe
editions: ["1.0.789.0"]
stages: [91]
sources: ["docs/analysis/interactions.md §7", "docs/analysis/game-bench.md §150.6", "data/gf2/class_behavior.toml", "research/npc_unread.py", "research/pressure_fields.py"]
tags: [question, f2f, pressure, camera]
updated: 2026-12-30
---
# Непрочитанные атрибуты разговора и давления

Для [F2FCameraGlobals](../classes/F2FCameraGlobals.md) прочитаны все 15 четвёрок (угол обзора, поправка поворота, смещение кадра, эффект). Выбор плана по битам камеры описан в [§5](../../analysis/interactions.md).

В [§150.6](../../analysis/game-bench.md) прочитаны `NPC` 54 (люди игрока не считают человека врагом) и 51 (событие счёта за первое ранение). У `NPC` 10–12 читателя нет. `F2FPressureSettings` 49 и 50 сужают полосу согласия, но их функции никто не вызывает; 44 и 45 не читаются.

## Что неизвестно

- [F2FPressureSettings](../classes/F2FPressureSettings.md) 2–4, 18–20, 33, 34, 48: среди 76 функций, которые могут получить набор, читателя нет.
- Использование `NPC` 32. В [§6](../../analysis/interactions.md) разобраны приоритет 1, флаги 9, номер заведения 17, сообщения 27 и 28, пропуск 32 в читателях и поиск 56–58.
- Как конкретный диалог выбирает начальный ракурс и крупность.

## Следующий шаг

Проверить в игре `NPC` 54: два врага рядом с командой, у одного 1, у другого 2, затем ранить второго.

## Связанное

- [Взаимодействия](../../analysis/interactions.md) §7
- [CommonNPC](../classes/CommonNPC.md), [адреса](../exe/interactions.md)
