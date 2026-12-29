---
type: question
status: known
confidence: exe
editions: ["1.0.789.0"]
stages: [72, 94]
sources: ["docs/formats/resource-types.md §13", "research/ui_effects.py", "docs/analysis/game-bench.md §74"]
tags: [question, resource-type, format]
updated: 2026-12-29
---
# Карты действий `cec`

Загрузчик `0x00463E30` подставляет указатель на массив действий по смещению 0xC0. Записи по 128 байт отсортированы по SDBM имени в нижнем регистре. Найдено 86 действий игрока и 16 машины, 125 шагов.

У шага две пары границ направления, минимум и максимум длительности, маски требуемых и игнорируемых кнопок. Проверяет `0x00465850` с конца последовательности. Маски и индексы четырёх вариантов ответа совпали с [чтением в игре](../../analysis/game-bench.md) §74.

Состав карт печатает `research/ui_effects.py --actions`. Привязка физической клавиши и условие действия — отдельные уровни. Правки шагов в игре пока не испытывали.

## Связанное

- [Тип ресурса `cec`](../resources/cec.md)
- [docs/formats/resource-types.md](../../formats/resource-types.md) §13
