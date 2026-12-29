---
type: question
status: partial
confidence: exe
editions: ["1.0.789.0"]
stages: [91]
sources: ["docs/analysis/interactions.md §4", "research/enum_values.py"]
tags: [question, execution, families]
updated: 2026-12-29
---
# Биты способа убийства без писателя

Способ — номер бита слова `+0x2188` персонажа, список [kill_method](../enums/kill_method.md). Почти все биты ставит `0x0072C050`.

## Что неизвестно

- Кто ставит биты 1, 3, 10, 11, 24, 55, 57, 58, 61 и 62: писатель не найден. По подсказкам игры 10 и 11 — взрыв и огонь, 24 — бутылка, 58 — удар громилы в спину, 61 — взрыв укрепления Мангано.
- Почему бит 61 стоит у солдата, казнённого кулаками.

## Следующий шаг

Поставить на стенде точку останова на запись `+0x2188` и убить человека взрывчаткой, бутылкой и руками громилы.

## Связанное

- [Взаимодействия](../../analysis/interactions.md) §4, [семьи](../../analysis/families.md) §7
- [HitMission](../classes/HitMission.md), [адреса](../exe/interactions.md)
