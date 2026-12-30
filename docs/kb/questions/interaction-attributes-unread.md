---
type: question
status: partial
confidence: exe
editions: ["1.0.789.0"]
stages: [91]
sources: ["docs/analysis/interactions.md §7", "data/gf2/class_behavior.toml"]
tags: [question, f2f, pressure, camera]
updated: 2026-12-30
---
# Непрочитанные атрибуты разговора и давления

Для [F2FCameraGlobals](../classes/F2FCameraGlobals.md) прочитаны все 15 четвёрок (угол обзора, поправка поворота, смещение кадра, эффект). Выбор плана по битам камеры описан в [§5](../../analysis/interactions.md).

## Что неизвестно

- [F2FPressureSettings](../classes/F2FPressureSettings.md) 2–4, 18–20, 33, 34, 44, 45, 48–50.
- Пакет `NPC` 10–12, 51, режим 54 и использование 32. В [§6](../../analysis/interactions.md) разобраны приоритет 1, флаги 9, номер заведения 17, сообщения 27 и 28, пропуск 32 в читателях и поиск 56–58.
- Как конкретный диалог выбирает начальный ракурс и крупность.

## Следующий шаг

Для `NPC` 10–12 проверить обращения к полям `+0x1FB4…+0x1FBC` у персонажа. У игрока по тем же смещениям лежат другие числа. Для 54 проследить поведение при смене `ChangeNPCSettings` 28, отдельно от маски роли.

## Связанное

- [Взаимодействия](../../analysis/interactions.md) §7
- [CommonNPC](../classes/CommonNPC.md), [адреса](../exe/interactions.md)
