---
type: question
status: known
confidence: data
editions: ["1.0.789.0"]
stages: [72, 96]
sources: ["docs/formats/metamodel.md §8", "crates/doctor-toolkit/src/resource/metamodel_write.rs"]
tags: [question, metamodel, tooling]
updated: 2026-12-26
---
# Полная запись metamodel (`encode`)

Сделано: `MetaModel::encode` пишет все 12 315 metamodel игры байт в байт (`tests/corpus/metamodel_write.rs`). На записи держится добавление, удаление и переименование состояний, переходов и уровней детализации (`resource/metamodel_states.rs`).

## Связанное

- [Тип ресурса `metamodel`](../resources/metamodel.md)
- [docs/formats/metamodel.md](../../formats/metamodel.md) §6, §8
