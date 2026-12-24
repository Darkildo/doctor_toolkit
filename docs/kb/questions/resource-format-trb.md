---
type: question
status: known
confidence: bench
editions: ["1.0.789.0"]
stages: [72, 85, 98]
sources: ["docs/formats/trb.md", "crates/doctor-toolkit/src/resource/trb.rs", "docs/analysis/game-bench.md §71"]
tags: [question, resource-type, format]
updated: 2026-12-24
---
# Формат ресурса `trb`

Разобран: таблица стратегической игры — семьи, точки рэкета, прочие заведения, криминальные кольца, 57 общих чисел. Описание — [trb.md](../../formats/trb.md), чтение и побайтная запись — `resource::trb`.

Не названы: веса решений семей (`+0x04`…`+0x38` строки семьи), большая часть общих чисел, поле `+0x04` точки рэкета (0…2), хэш `+0x48` кольца. Тулкит хранит их без изменений.

## Связанное

- [Тип ресурса `trb`](../resources/trb.md)
- [Экономика](../systems/economy.md)
- [Семьи и война семей](../systems/families.md)
