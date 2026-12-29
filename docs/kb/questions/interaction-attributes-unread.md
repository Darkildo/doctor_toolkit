---
type: question
status: unknown
confidence: exe
editions: ["1.0.789.0"]
stages: [91]
sources: ["docs/analysis/interactions.md §7", "data/gf2/class_behavior.toml"]
tags: [question, f2f, pressure, camera]
updated: 2026-12-29
---
# Непрочитанные атрибуты разговора и давления

Поле заполняется, а читатель не найден.

## Что неизвестно

- [F2FPressureSettings](../classes/F2FPressureSettings.md) 2–4, 18–20, 33, 34, 44, 45, 48–50.
- Пакет `NPC`: 1, 10–12, 17 (номер заведения), 27, 28, 32, 51, 54, 56–58 и биты 0x4, 0x20, 0x400 атрибута 9.
- [F2FCameraGlobals](../classes/F2FCameraGlobals.md): камера разговора, около 60 чисел, читатель `0x006CBB00`. Похоже на наборы «угол обзора, расстояние, высота».

## Следующий шаг

Для камеры — менять по одному числу на стенде и снимать экран во время разговора. Для `NPC` 17 — искать чтение поля, куда его пишет `0x0072C3D0` или `0x00735980`.

## Связанное

- [Взаимодействия](../../analysis/interactions.md) §7
- [CommonNPC](../classes/CommonNPC.md), [адреса](../exe/interactions.md)
