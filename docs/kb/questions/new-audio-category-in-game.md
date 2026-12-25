---
type: question
status: known
confidence: bench
editions: ["1.0.789.0"]
stages: [83]
sources: ["docs/formats/audio.md §13", "docs/formats/audio.md §14", "docs/analysis/game-bench.md §81"]
tags: [question, audio, mixer, bench]
updated: 2026-12-25
---
# Новая категория звука и правка микса в игре

Работают. На стенде (Гавана) в `auc` добавлена 50-я категория `DOCTOR_AMB` под `SFX`, в неё переведён новый звук банка, а в `global_default.mix` ей дан канал: при громкости 1 звук слышен, при 0 — тишина, хотя голос жив. Падений нет.

## Что не проверено

- находит ли дак `CHATTER_FOLLOWUP_DUCK` свой микс: имя микса в `auc` длиннее 31 символа, а в ресурсе `mix` обрезано;
- категория у реплики (`smb`), а не у звука банка.

## Связанное

- [Тип ресурса `auc`](../resources/auc.md)
- [Тип ресурса `mix`](../resources/mix.md)
- [Формат `mix`: смысл уровней](resource-format-mix.md)
