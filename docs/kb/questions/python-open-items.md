---
type: question
status: known
confidence: data
editions: ["1.0.789.0"]
stages: [72]
sources: ["docs/python.md §7"]
tags: [question, tooling, python]
updated: 2026-12-24
---
# Привязки Python: открытые вопросы

Библиотека пишет SimGroup и APX, добавляет ресурсы и потоки, но своих методов `Workspace` для этого в Python нет. Обходные пути: проект (JSON-исходники, патчи `[[object]]` и `[[new]]`, новые потоки), команды CLI, замена данных целиком через `set_data`. Прогресс долгих операций не передаётся (нет обратного вызова).

## Следующий шаг

Решить, нужны ли методы `Workspace` для правки SimGroup и APX, или достаточно проекта.

## Связанное

- [docs/python.md](../../python.md) §7
